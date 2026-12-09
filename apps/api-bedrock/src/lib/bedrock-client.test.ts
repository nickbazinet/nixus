import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { BedrockRuntimeClient } from "@aws-sdk/client-bedrock-runtime";

import {
  MAX_CACHE_CHECKPOINTS,
  cachesMessages,
  createBedrockPort,
  setRuntimeClientForTesting,
  modelId,
  normalizeConverseStream,
  normalizeStopReason,
  toConverseMessages,
  toConverseSystem,
  toConverseToolConfig,
  type BedrockStreamEvent,
} from "./bedrock-client.ts";
import {
  OPERATION_LIMITS,
  type PreparedMessage,
  type PreparedSystemBlock,
  type PreparedToolSpec,
} from "./validation.ts";

/*
 * The server-owned model: a cross-region inference profile, which is legal again now
 * that the service makes no Runtime CountTokens call - the one capability profiles do
 * not carry. Streaming is all this adapter does.
 */
const MODEL_ID = "us.anthropic.claude-sonnet-4-6";

async function collect(
  events: Record<string, unknown>[]
): Promise<BedrockStreamEvent[]> {
  const out: BedrockStreamEvent[] = [];
  for await (const event of normalizeConverseStream(toAsync(events))) {
    out.push(event);
  }
  return out;
}

async function* toAsync(
  events: Record<string, unknown>[]
): AsyncGenerator<Record<string, unknown>> {
  for (const event of events) yield event;
}

describe("stop reason normalization is a closed mapping", () => {
  it("passes through every reason the client union names", () => {
    expect(normalizeStopReason("end_turn")).toBe("end_turn");
    expect(normalizeStopReason("max_tokens")).toBe("max_tokens");
    expect(normalizeStopReason("stop_sequence")).toBe("stop_sequence");
    expect(normalizeStopReason("content_filtered")).toBe("content_filtered");
    expect(normalizeStopReason("guardrail_intervened")).toBe("guardrail_intervened");
    expect(normalizeStopReason("model_context_window_exceeded")).toBe(
      "model_context_window_exceeded"
    );
    expect(normalizeStopReason("tool_use")).toBe("tool_use");
  });

  it("maps every other AWS reason to other rather than leaking a new literal", () => {
    // These are real AWS StopReason values with no client-union counterpart.
    for (const reason of ["malformed_tool_use", "malformed_model_output"]) {
      expect(normalizeStopReason(reason)).toBe("other");
    }
  });

  it("maps an absent or unrecognized reason to other", () => {
    expect(normalizeStopReason(undefined)).toBe("other");
    expect(normalizeStopReason("a_reason_aws_adds_next_year")).toBe("other");
    expect(normalizeStopReason("")).toBe("other");
  });

  /* Regression: an object-literal lookup inherits from Object.prototype, so these
   * keys resolved to inherited functions, slipped past `?? "other"`, and put a
   * non-CloudAiStopReason value on the wire. */
  it("never resolves an inherited Object.prototype key to a non-stop-reason", () => {
    for (const inherited of [
      "constructor",
      "toString",
      "valueOf",
      "hasOwnProperty",
      "__proto__",
      "__defineGetter__",
      "isPrototypeOf",
      "propertyIsEnumerable",
    ]) {
      const resolved = normalizeStopReason(inherited);
      expect(resolved, `${inherited} must not leak a prototype member`).toBe(
        "other"
      );
      expect(typeof resolved).toBe("string");
    }
  });
});

describe("system prompt translation", () => {
  it("wraps a non-empty prompt in a text block", () => {
    expect(toConverseSystem([{ text: "be helpful" }])).toEqual([
      { text: "be helpful" },
    ]);
  });

  it("omits the system block entirely for an empty prompt", () => {
    expect(toConverseSystem([{ text: "" }])).toBeUndefined();
  });

  it("places the 1h checkpoint before the 5m one, each after the text it caches", () => {
    const system: PreparedSystemBlock[] = [
      { text: "stable", cacheTtl: "1h" },
      { text: "volatile", cacheTtl: "5m" },
    ];

    expect(toConverseSystem(system, true)).toEqual([
      { text: "stable" },
      { cachePoint: { type: "default", ttl: "1h" } },
      { text: "volatile" },
      { cachePoint: { type: "default", ttl: "5m" } },
    ]);
  });

  it("places no checkpoint when caching is switched off, but keeps every block", () => {
    const system: PreparedSystemBlock[] = [
      { text: "stable", cacheTtl: "1h" },
      { text: "volatile", cacheTtl: "5m" },
    ];

    expect(toConverseSystem(system, false)).toEqual([
      { text: "stable" },
      { text: "volatile" },
    ]);
  });
});

describe("message checkpoint", () => {
  const turns: PreparedMessage[] = [
    { role: "user", content: [{ type: "text", text: "one" }] },
    { role: "assistant", content: [{ type: "text", text: "two" }] },
    { role: "user", content: [{ type: "text", text: "three" }] },
  ];

  it("adds a 5m checkpoint to the last message only", () => {
    const converse = toConverseMessages(turns, true);

    expect(converse[2]!.content).toEqual([
      { text: "three" },
      { cachePoint: { type: "default", ttl: "5m" } },
    ]);
    expect(converse[0]!.content).toEqual([{ text: "one" }]);
    expect(converse[1]!.content).toEqual([{ text: "two" }]);
  });

  it("adds none by default", () => {
    expect(toConverseMessages(turns).at(-1)!.content).toEqual([{ text: "three" }]);
  });

  it("is a chat-only decision that needs a cache block, and the kill switch overrides it", () => {
    const asked: PreparedSystemBlock[] = [{ text: "s", cacheTtl: "1h" }];

    expect(cachesMessages("chat", asked, true)).toBe(true);
    expect(cachesMessages("chat", asked, false)).toBe(false);
    for (const operation of [
      "statement_import",
      "project_advice",
      "trends_insight",
    ] as const) {
      expect(cachesMessages(operation, asked, true), operation).toBe(false);
    }
  });

  it("leaves a chat with a plain string system, as an older desktop sends, uncached", () => {
    expect(cachesMessages("chat", [{ text: "plain" }], true)).toBe(false);
  });
});

describe("message translation into Converse shapes", () => {
  it("maps text blocks and preserves roles and order", () => {
    const messages: PreparedMessage[] = [
      { role: "user", content: [{ type: "text", text: "one" }] },
      { role: "assistant", content: [{ type: "text", text: "two" }] },
    ];

    expect(toConverseMessages(messages)).toEqual([
      { role: "user", content: [{ text: "one" }] },
      { role: "assistant", content: [{ text: "two" }] },
    ]);
  });

  it("maps an image block to a bytes source with its declared format", () => {
    const bytes = new Uint8Array([1, 2, 3]);
    const converse = toConverseMessages([
      { role: "user", content: [{ type: "image", format: "jpeg", bytes }] },
    ]);

    expect(converse[0]!.content).toEqual([
      { image: { format: "jpeg", source: { bytes } } },
    ]);
  });

  /* The adapter forwards the name the validation boundary resolved from the operation, and
   * invents nothing: a hardcoded name here would silently override the per-operation rule. */
  it("forwards the document name resolved at the validation boundary", () => {
    const bytes = new Uint8Array([9]);

    for (const name of ["statement", "attachment"]) {
      const converse = toConverseMessages([
        { role: "user", content: [{ type: "document", format: "pdf", name, bytes }] },
      ]);

      expect(converse[0]!.content, name).toEqual([
        { document: { format: "pdf", name, source: { bytes } } },
      ]);
    }
  });

  /* Each declared format must reach Converse as itself, or a CSV is handed to the model
   * labelled as a PDF and parsed as nothing. */
  it("translates every declared document format into its Converse counterpart", () => {
    const bytes = new Uint8Array([1]);

    for (const format of ["pdf", "csv", "txt", "xls", "xlsx"] as const) {
      const converse = toConverseMessages([
        {
          role: "user",
          content: [{ type: "document", format, name: "attachment", bytes }],
        },
      ]);

      expect(converse[0]!.content, format).toEqual([
        { document: { format, name: "attachment", source: { bytes } } },
      ]);
    }
  });

  it("keeps a mixed statement_import message in wire order", () => {
    const bytes = new Uint8Array([4]);
    const converse = toConverseMessages([
      {
        role: "user",
        content: [
          { type: "text", text: "categorize" },
          { type: "document", format: "pdf", name: "statement", bytes },
        ],
      },
    ]);

    expect(converse[0]!.content?.map((block) => Object.keys(block)[0])).toEqual([
      "text",
      "document",
    ]);
  });

  it("maps tool_use and tool_result to their Converse blocks", () => {
    const converse = toConverseMessages([
      { role: "user", content: [{ type: "text", text: "compare" }] },
      {
        role: "assistant",
        content: [
          { type: "text", text: "checking" },
          { type: "tool_use", toolUseId: "tooluse_1", name: "query_expenses", input: { limit: 5 } },
        ],
      },
      {
        role: "user",
        content: [
          { type: "tool_result", toolUseId: "tooluse_1", status: "success", text: "12 rows" },
          { type: "text", text: "go on" },
        ],
      },
    ]);

    expect(converse[1]!.content).toEqual([
      { text: "checking" },
      { toolUse: { toolUseId: "tooluse_1", name: "query_expenses", input: { limit: 5 } } },
    ]);
    expect(converse[2]!.content).toEqual([
      {
        toolResult: {
          toolUseId: "tooluse_1",
          status: "success",
          content: [{ text: "12 rows" }],
        },
      },
      { text: "go on" },
    ]);
  });

  it("carries an error status through to the tool result", () => {
    const converse = toConverseMessages([
      {
        role: "user",
        content: [{ type: "tool_result", toolUseId: "t", status: "error", text: "Unknown category." }],
      },
    ]);

    expect(converse[0]!.content).toEqual([
      { toolResult: { toolUseId: "t", status: "error", content: [{ text: "Unknown category." }] } },
    ]);
  });
});

describe("tool configuration", () => {
  const tools: PreparedToolSpec[] = [
    { name: "query_expenses", description: "Lists expenses.", inputSchema: { type: "object" } },
    {
      name: "create_expense",
      description: "Proposes an expense.",
      inputSchema: { type: "object", properties: { amount_cents: { type: "integer" } } },
    },
  ];

  it("builds one toolSpec per tool, with the schema under `json` and no toolChoice", () => {
    const config = toConverseToolConfig(tools, false);

    expect(config).toEqual({
      tools: [
        {
          toolSpec: {
            name: "query_expenses",
            description: "Lists expenses.",
            inputSchema: { json: { type: "object" } },
          },
        },
        {
          toolSpec: {
            name: "create_expense",
            description: "Proposes an expense.",
            inputSchema: {
              json: { type: "object", properties: { amount_cents: { type: "integer" } } },
            },
          },
        },
      ],
    });
    expect(config).not.toHaveProperty("toolChoice");
  });

  it("adds a 1h checkpoint after the last tool when caching is requested", () => {
    expect(toConverseToolConfig(tools, true)!.tools.at(-1)).toEqual({
      cachePoint: { type: "default", ttl: "1h" },
    });
    expect(toConverseToolConfig(tools, true)!.tools).toHaveLength(3);
  });

  it("builds no config at all for an empty tool list", () => {
    expect(toConverseToolConfig([], true)).toBeUndefined();
    expect(toConverseToolConfig([], false)).toBeUndefined();
  });
});

describe("stream normalization", () => {
  it("surfaces message_start as its own event so the handler can commit on it", async () => {
    const events = await collect([
      { messageStart: { role: "assistant" } },
      { contentBlockDelta: { delta: { text: "hi" } } },
      { messageStop: { stopReason: "end_turn" } },
      { metadata: { usage: { inputTokens: 12, outputTokens: 3 } } },
    ]);

    expect(events).toEqual([
      { kind: "message_start" },
      { kind: "delta", text: "hi" },
      { kind: "stop", stopReason: "end_turn" },
      {
        kind: "usage",
        inputTokens: 12,
        outputTokens: 3,
        cacheReadInputTokens: 0,
        cacheWriteInputTokens: 0,
      },
    ]);
  });

  it("maps the cache read and write counts from the usage metadata", async () => {
    const events = await collect([
      {
        metadata: {
          usage: {
            inputTokens: 7,
            outputTokens: 3,
            cacheReadInputTokens: 2048,
            cacheWriteInputTokens: 512,
          },
        },
      },
    ]);

    expect(events).toEqual([
      {
        kind: "usage",
        inputTokens: 7,
        outputTokens: 3,
        cacheReadInputTokens: 2048,
        cacheWriteInputTokens: 512,
      },
    ]);
  });

  it("treats a non-numeric cache count as zero", async () => {
    const events = await collect([
      { metadata: { usage: { cacheReadInputTokens: "9", cacheWriteInputTokens: NaN } } },
    ]);

    expect(events.at(-1)).toMatchObject({
      cacheReadInputTokens: 0,
      cacheWriteInputTokens: 0,
    });
  });

  it("ignores block start and stop framing that carries no output", async () => {
    const events = await collect([
      { messageStart: {} },
      { contentBlockStart: { start: {} } },
      { contentBlockDelta: { delta: { text: "a" } } },
      { contentBlockStop: {} },
      { messageStop: { stopReason: "max_tokens" } },
    ]);

    expect(events.map((event) => event.kind)).toEqual([
      "message_start",
      "delta",
      "stop",
    ]);
  });

  it("drops non-text deltas rather than emitting empty output", async () => {
    const events = await collect([
      { messageStart: {} },
      { contentBlockDelta: { delta: { toolUse: { input: "{}" } } } },
      { contentBlockDelta: { delta: { text: "" } } },
      { contentBlockDelta: { delta: {} } },
      { contentBlockDelta: {} },
      { contentBlockDelta: { delta: { text: "real" } } },
    ]);

    expect(events).toEqual([
      { kind: "message_start" },
      { kind: "delta", text: "real" },
    ]);
  });

  it("defaults missing usage numbers to zero instead of undefined", async () => {
    const events = await collect([
      { messageStart: {} },
      { messageStop: { stopReason: "end_turn" } },
      { metadata: {} },
    ]);

    expect(events.at(-1)).toEqual({
      kind: "usage",
      inputTokens: 0,
      outputTokens: 0,
      cacheReadInputTokens: 0,
      cacheWriteInputTokens: 0,
    });
  });

  it("reports a max_tokens stop explicitly rather than as a silent truncation", async () => {
    const events = await collect([
      { messageStart: {} },
      { contentBlockDelta: { delta: { text: "partial" } } },
      { messageStop: { stopReason: "max_tokens" } },
      { metadata: { usage: { inputTokens: 5, outputTokens: 4096 } } },
    ]);

    expect(events).toContainEqual({ kind: "stop", stopReason: "max_tokens" });
  });

  it("throws on every in-stream AWS exception so the handler can classify it", async () => {
    const exceptions = [
      "internalServerException",
      "modelStreamErrorException",
      "validationException",
      "throttlingException",
      "serviceUnavailableException",
    ];

    for (const exception of exceptions) {
      await expect(
        collect([{ messageStart: {} }, { [exception]: { message: "x" } }])
      ).rejects.toThrow();
    }
  });

  it("throws before message_start when the failure arrives first, keeping it pre-output", async () => {
    await expect(
      collect([{ internalServerException: { message: "x" } }])
    ).rejects.toThrow(/internal server exception/);
  });
});

describe("tool stream normalization", () => {
  it("emits tool_use_start at the block start and tool_use at the block stop", async () => {
    const events = await collect([
      { messageStart: {} },
      {
        contentBlockStart: {
          contentBlockIndex: 1,
          start: { toolUse: { toolUseId: "tooluse_1", name: "query_expenses" } },
        },
      },
      { contentBlockDelta: { contentBlockIndex: 1, delta: { toolUse: { input: '{"limit":5}' } } } },
      { contentBlockStop: { contentBlockIndex: 1 } },
      { messageStop: { stopReason: "tool_use" } },
    ]);

    expect(events).toEqual([
      { kind: "message_start" },
      { kind: "tool_use_start", toolUseId: "tooluse_1", name: "query_expenses" },
      {
        kind: "tool_use",
        toolUseId: "tooluse_1",
        name: "query_expenses",
        inputJson: '{"limit":5}',
      },
      { kind: "stop", stopReason: "tool_use" },
    ]);
  });

  it("joins input split across deltas into the raw JSON text", async () => {
    const events = await collect([
      {
        contentBlockStart: {
          contentBlockIndex: 0,
          start: { toolUse: { toolUseId: "t1", name: "n" } },
        },
      },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { toolUse: { input: '{"start_da' } } } },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { toolUse: { input: 'te":"2026-1' } } } },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { toolUse: { input: '2-01"}' } } } },
      { contentBlockStop: { contentBlockIndex: 0 } },
    ]);

    expect(events.at(-1)).toEqual({
      kind: "tool_use",
      toolUseId: "t1",
      name: "n",
      inputJson: '{"start_date":"2026-12-01"}',
    });
  });

  it("turns a tool that streamed no input into an empty object", async () => {
    const events = await collect([
      {
        contentBlockStart: {
          contentBlockIndex: 0,
          start: { toolUse: { toolUseId: "t1", name: "n" } },
        },
      },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { toolUse: { input: "" } } } },
      { contentBlockStop: { contentBlockIndex: 0 } },
    ]);

    expect(events.at(-1)).toMatchObject({ kind: "tool_use", inputJson: "{}" });
  });

  it("keeps text interleaved with two tool blocks in stream order, each with its own input", async () => {
    const events = await collect([
      { messageStart: {} },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { text: "Checking " } } },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { text: "both." } } },
      { contentBlockStop: { contentBlockIndex: 0 } },
      {
        contentBlockStart: {
          contentBlockIndex: 1,
          start: { toolUse: { toolUseId: "tooluse_a", name: "query_expenses" } },
        },
      },
      { contentBlockDelta: { contentBlockIndex: 1, delta: { toolUse: { input: '{"month":' } } } },
      { contentBlockDelta: { contentBlockIndex: 1, delta: { toolUse: { input: '"this"}' } } } },
      { contentBlockStop: { contentBlockIndex: 1 } },
      {
        contentBlockStart: {
          contentBlockIndex: 2,
          start: { toolUse: { toolUseId: "tooluse_b", name: "query_expenses" } },
        },
      },
      { contentBlockDelta: { contentBlockIndex: 2, delta: { toolUse: { input: '{"month":"last"}' } } } },
      { contentBlockStop: { contentBlockIndex: 2 } },
      { messageStop: { stopReason: "tool_use" } },
    ]);

    expect(events).toEqual([
      { kind: "message_start" },
      { kind: "delta", text: "Checking " },
      { kind: "delta", text: "both." },
      { kind: "tool_use_start", toolUseId: "tooluse_a", name: "query_expenses" },
      { kind: "tool_use", toolUseId: "tooluse_a", name: "query_expenses", inputJson: '{"month":"this"}' },
      { kind: "tool_use_start", toolUseId: "tooluse_b", name: "query_expenses" },
      { kind: "tool_use", toolUseId: "tooluse_b", name: "query_expenses", inputJson: '{"month":"last"}' },
      { kind: "stop", stopReason: "tool_use" },
    ]);
  });

  it("accumulates two tool blocks whose deltas interleave by index", async () => {
    const events = await collect([
      { contentBlockStart: { contentBlockIndex: 0, start: { toolUse: { toolUseId: "a", name: "n" } } } },
      { contentBlockStart: { contentBlockIndex: 1, start: { toolUse: { toolUseId: "b", name: "n" } } } },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { toolUse: { input: '{"x":' } } } },
      { contentBlockDelta: { contentBlockIndex: 1, delta: { toolUse: { input: '{"y":2}' } } } },
      { contentBlockDelta: { contentBlockIndex: 0, delta: { toolUse: { input: "1}" } } } },
      { contentBlockStop: { contentBlockIndex: 0 } },
      { contentBlockStop: { contentBlockIndex: 1 } },
    ]);

    expect(events.filter((event) => event.kind === "tool_use")).toEqual([
      { kind: "tool_use", toolUseId: "a", name: "n", inputJson: '{"x":1}' },
      { kind: "tool_use", toolUseId: "b", name: "n", inputJson: '{"y":2}' },
    ]);
  });

  it("emits nothing when a non-tool block stops, and drops reasoning", async () => {
    const events = await collect([
      { contentBlockDelta: { contentBlockIndex: 0, delta: { reasoningContent: { text: "hmm" } } } },
      { contentBlockStop: { contentBlockIndex: 0 } },
      { contentBlockStop: {} },
    ]);

    expect(events).toEqual([]);
  });

  it("ignores a tool input delta for a block that never started", async () => {
    const events = await collect([
      { contentBlockDelta: { contentBlockIndex: 3, delta: { toolUse: { input: "{}" } } } },
      { contentBlockStop: { contentBlockIndex: 3 } },
    ]);

    expect(events).toEqual([]);
  });

  it("ignores a tool block start that lacks an id or a name", async () => {
    const events = await collect([
      { contentBlockStart: { contentBlockIndex: 0, start: { toolUse: { name: "n" } } } },
      { contentBlockStart: { contentBlockIndex: 1, start: { toolUse: { toolUseId: "t" } } } },
      { contentBlockStop: { contentBlockIndex: 0 } },
      { contentBlockStop: { contentBlockIndex: 1 } },
    ]);

    expect(events).toEqual([]);
  });
});

describe("model selection is server-owned", () => {
  it("reads the model from the environment and refuses to run without it", () => {
    const previous = process.env.BEDROCK_MODEL_ID;
    try {
      process.env.BEDROCK_MODEL_ID = MODEL_ID;
      expect(modelId()).toBe(MODEL_ID);

      delete process.env.BEDROCK_MODEL_ID;
      expect(() => modelId()).toThrow(/BEDROCK_MODEL_ID/);
    } finally {
      if (previous === undefined) delete process.env.BEDROCK_MODEL_ID;
      else process.env.BEDROCK_MODEL_ID = previous;
    }
  });

  /* Quota is per request, so there is no token-counting call to make and nothing left
   * that requires a bare foundation model. An inference profile is the deliberate
   * choice, and the adapter must not second-guess it. */
  it("accepts a cross-region inference profile id without special-casing it", () => {
    const previous = process.env.BEDROCK_MODEL_ID;
    try {
      process.env.BEDROCK_MODEL_ID = "us.anthropic.claude-sonnet-4-6";
      expect(modelId()).toBe("us.anthropic.claude-sonnet-4-6");
    } finally {
      if (previous === undefined) delete process.env.BEDROCK_MODEL_ID;
      else process.env.BEDROCK_MODEL_ID = previous;
    }
  });

  /* The region belongs to the SDK's own resolution now: the profile is a us-east-1
   * profile and the Lambda runs in us-east-1, so a second source of truth for it could
   * only ever disagree with the stack. */
  it("reads no region of its own from the environment", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./bedrock-client.ts", import.meta.url)),
      "utf8"
    );

    expect(source).not.toContain("BEDROCK_REGION");
    expect(source).not.toContain("CountTokensCommand");
    expect(source).not.toContain("countInputTokens");
  });
});

/*
 * Exercises the real `createBedrockPort` through the runtime-client seam, so the
 * actual SDK command inputs are asserted. The pure translation helpers above can
 * all be correct while the port still forgets to pass `system` to CountTokens or an
 * output ceiling to ConverseStream - neither of which any of them would catch.
 */
describe("createBedrockPort builds the real SDK commands", () => {
  /* eslint-disable @typescript-eslint/no-explicit-any */
  class FakeRuntimeClient {
    readonly sent: { input: any; options: any }[] = [];
    private readonly queued: any[] = [];

    queue(response: any): this {
      this.queued.push(response);
      return this;
    }

    async send(command: { input: any }, options?: any): Promise<any> {
      this.sent.push({ input: command.input, options });
      const next = this.queued.shift();
      if (next instanceof Error) throw next;
      return next ?? {};
    }

    asClient(): BedrockRuntimeClient {
      return this as unknown as BedrockRuntimeClient;
    }
  }
  /* eslint-enable @typescript-eslint/no-explicit-any */

  let client: FakeRuntimeClient;

  const messages: PreparedMessage[] = [
    { role: "user", content: [{ type: "text", text: "how is my budget?" }] },
  ];

  beforeEach(() => {
    client = new FakeRuntimeClient();
    setRuntimeClientForTesting(client.asClient());
    process.env.BEDROCK_MODEL_ID = MODEL_ID;
  });

  afterEach(() => {
    setRuntimeClientForTesting(undefined);
    delete process.env.BEDROCK_MODEL_ID;
  });

  it("sends ConverseStream with the operation's server-owned output ceiling", async () => {
    async function* stream() {
      yield { messageStart: { role: "assistant" } };
      yield { contentBlockDelta: { delta: { text: "ok" } } };
      yield { messageStop: { stopReason: "end_turn" } };
    }
    client.queue({ stream: stream() });

    const events: BedrockStreamEvent[] = [];
    for await (const event of createBedrockPort().converseStream({
      operation: "chat",
      system: [{ text: "You are a budgeting assistant." }],
      messages,
      tools: [],
      maxOutputTokens: OPERATION_LIMITS.chat.outputTokens,
    })) {
      events.push(event);
    }

    const input = client.sent[0]!.input;
    expect(input.modelId).toBe(MODEL_ID);
    expect(input.system).toEqual([{ text: "You are a budgeting assistant." }]);
    // Without maxTokens the model would use its own default, silently ignoring the
    // per-operation ceiling the architecture makes server-owned (AD-8).
    expect(input.inferenceConfig).toEqual({ maxTokens: 4096 });

    expect(events.map((event) => event.kind)).toEqual([
      "message_start",
      "delta",
      "stop",
    ]);
  });

  it("sends the system checkpoints and the message checkpoint for chat, and none when switched off", async () => {
    async function* stream() {
      yield { messageStop: { stopReason: "end_turn" } };
    }
    const system: PreparedSystemBlock[] = [
      { text: "stable", cacheTtl: "1h" },
      { text: "volatile", cacheTtl: "5m" },
    ];

    for (const flag of [undefined, "false"]) {
      client = new FakeRuntimeClient();
      setRuntimeClientForTesting(client.asClient());
      client.queue({ stream: stream() });
      if (flag === undefined) delete process.env.PROMPT_CACHE_ENABLED;
      else process.env.PROMPT_CACHE_ENABLED = flag;

      for await (const _event of createBedrockPort().converseStream({
        operation: "chat",
        system,
        messages,
        tools: [],
        maxOutputTokens: OPERATION_LIMITS.chat.outputTokens,
      })) {
        void _event;
      }

      const input = client.sent[0]!.input;
      const checkpoints =
        JSON.stringify(input.system).split("cachePoint").length -
        1 +
        JSON.stringify(input.messages).split("cachePoint").length -
        1;
      if (flag === undefined) {
        expect(input.system).toEqual([
          { text: "stable" },
          { cachePoint: { type: "default", ttl: "1h" } },
          { text: "volatile" },
          { cachePoint: { type: "default", ttl: "5m" } },
        ]);
        expect(input.messages.at(-1).content.at(-1)).toEqual({
          cachePoint: { type: "default", ttl: "5m" },
        });
        expect(checkpoints).toBe(3);
      } else {
        expect(checkpoints).toBe(0);
      }
    }
    delete process.env.PROMPT_CACHE_ENABLED;
  });

  it("places no checkpoint anywhere for a chat whose system carries no cache block", async () => {
    async function* stream() {
      yield { messageStop: { stopReason: "end_turn" } };
    }
    client.queue({ stream: stream() });

    for await (const _event of createBedrockPort().converseStream({
      operation: "chat",
      system: [{ text: "plain" }],
      messages,
      tools: [],
      maxOutputTokens: OPERATION_LIMITS.chat.outputTokens,
    })) {
      void _event;
    }

    const input = client.sent[0]!.input;
    expect(input.system).toEqual([{ text: "plain" }]);
    expect(JSON.stringify(input.messages)).not.toContain("cachePoint");
  });

  it("places no checkpoint for a non-chat operation even when a block asks for one", async () => {
    async function* stream() {
      yield { messageStop: { stopReason: "end_turn" } };
    }
    client.queue({ stream: stream() });

    for await (const _event of createBedrockPort().converseStream({
      operation: "trends_insight",
      system: [{ text: "plain", cacheTtl: "1h" }],
      messages,
      tools: [],
      maxOutputTokens: OPERATION_LIMITS.trends_insight.outputTokens,
    })) {
      void _event;
    }

    const input = client.sent[0]!.input;
    expect(JSON.stringify(input)).not.toContain("cachePoint");
  });

  it("passes each operation's own ceiling through unchanged", async () => {
    for (const [operation, limits] of Object.entries(OPERATION_LIMITS)) {
      client = new FakeRuntimeClient();
      setRuntimeClientForTesting(client.asClient());

      async function* empty() {
        yield { messageStop: { stopReason: "end_turn" } };
      }
      client.queue({ stream: empty() });

      for await (const _event of createBedrockPort().converseStream({
        operation: operation as keyof typeof OPERATION_LIMITS,
        system: [{ text: "s" }],
        messages,
        tools: [],
        maxOutputTokens: limits.outputTokens,
      })) {
        void _event;
      }

      expect(
        client.sent[0]!.input.inferenceConfig.maxTokens,
        `${operation} ceiling`
      ).toBe(limits.outputTokens);
    }
  });

  /* One Bedrock call per request is the whole cost model: quota charges one unit per
   * ConverseStream, so a second upstream call would either be uncharged work or a
   * double charge. Asserting the count is what keeps a "cheap little preflight" from
   * being added back. */
  it("makes exactly one Bedrock call per request, and it is ConverseStream", async () => {
    async function* stream() {
      yield { messageStart: { role: "assistant" } };
      yield { messageStop: { stopReason: "end_turn" } };
    }
    client.queue({ stream: stream() });

    for await (const _event of createBedrockPort().converseStream({
      operation: "chat",
      system: [{ text: "s" }],
      messages,
      tools: [],
      maxOutputTokens: OPERATION_LIMITS.chat.outputTokens,
    })) {
      void _event;
    }

    expect(client.sent).toHaveLength(1);
    const input = client.sent[0]!.input;
    expect(input.modelId).toBe(MODEL_ID);
    // A CountTokens command would carry `input.converse`; ConverseStream carries the
    // messages at the top level.
    expect(input.input).toBeUndefined();
    expect(input.messages).toBeDefined();
  });

  it("threads the abort signal into ConverseStream so the soft deadline can cancel it", async () => {
    async function* stream() {
      yield { messageStop: { stopReason: "end_turn" } };
    }
    client.queue({ stream: stream() });
    const controller = new AbortController();

    for await (const _event of createBedrockPort().converseStream({
      operation: "chat",
      system: [{ text: "s" }],
      messages,
      tools: [],
      maxOutputTokens: 1024,
      abortSignal: controller.signal,
    })) {
      void _event;
    }

    expect(client.sent[0]!.options.abortSignal).toBe(controller.signal);
  });

  it("refuses a ConverseStream response carrying no event stream", async () => {
    client.queue({});

    await expect(async () => {
      for await (const _event of createBedrockPort().converseStream({
        operation: "chat",
        system: [{ text: "s" }],
        messages,
        tools: [],
        maxOutputTokens: 1024,
      })) {
        void _event;
      }
    }).rejects.toThrow(/no event stream/);
  });

  it("never lets a client-supplied field reach the SDK command", async () => {
    async function* stream() {
      yield { messageStop: { stopReason: "end_turn" } };
    }
    client.queue({ stream: stream() });
    for await (const _event of createBedrockPort().converseStream({
      operation: "chat",
      system: [{ text: "s" }],
      messages,
      tools: [],
      maxOutputTokens: 1024,
    })) {
      void _event;
    }

    const serialized = JSON.stringify(client.sent[0]!.input);
    expect(serialized).not.toContain("client_request_id");
    expect(serialized).not.toContain("max_tokens");
    expect(serialized).not.toContain("temperature");
  });

  describe("tools", () => {
    const tools: PreparedToolSpec[] = [
      { name: "query_expenses", description: "Lists expenses.", inputSchema: { type: "object" } },
    ];
    const cachedSystem: PreparedSystemBlock[] = [
      { text: "stable", cacheTtl: "1h" },
      { text: "volatile", cacheTtl: "5m" },
    ];

    async function send(
      args: Partial<Parameters<ReturnType<typeof createBedrockPort>["converseStream"]>[0]>
    ): Promise<{ input: Record<string, unknown>; events: BedrockStreamEvent[] }> {
      async function* stream() {
        yield { messageStart: {} };
        yield { messageStop: { stopReason: "tool_use" } };
      }
      client = new FakeRuntimeClient();
      setRuntimeClientForTesting(client.asClient());
      client.queue({ stream: stream() });

      const events: BedrockStreamEvent[] = [];
      for await (const event of createBedrockPort().converseStream({
        operation: "chat",
        system: [{ text: "plain" }],
        messages,
        tools: [],
        maxOutputTokens: OPERATION_LIMITS.chat.outputTokens,
        ...args,
      })) {
        events.push(event);
      }
      return { input: client.sent[0]!.input as Record<string, unknown>, events };
    }

    function checkpointCount(input: Record<string, unknown>): number {
      return JSON.stringify(input).split("cachePoint").length - 1;
    }

    it("sends no toolConfig key at all when the request has no tools", async () => {
      const { input } = await send({ system: cachedSystem });

      expect(Object.keys(input).sort()).toEqual([
        "inferenceConfig",
        "messages",
        "modelId",
        "system",
      ]);
      expect(input).not.toHaveProperty("toolConfig");
    });

    it("sends toolConfig with a trailing 1h checkpoint, and four checkpoints in total", async () => {
      const { input, events } = await send({ system: cachedSystem, tools });

      expect(input.toolConfig).toEqual({
        tools: [
          {
            toolSpec: {
              name: "query_expenses",
              description: "Lists expenses.",
              inputSchema: { json: { type: "object" } },
            },
          },
          { cachePoint: { type: "default", ttl: "1h" } },
        ],
      });
      expect(input.toolConfig).not.toHaveProperty("toolChoice");
      expect(events.map((event) => event.kind)).toEqual(["message_start", "stop"]);

      // Order of the whole prompt is tools, system, messages: lifetimes must not increase.
      const ttls = [
        ...(input.toolConfig as { tools: object[] }).tools,
        ...(input.system as object[]),
        ...(input.messages as { content: object[] }[]).flatMap((m) => m.content),
      ].flatMap((block) =>
        "cachePoint" in block ? [(block.cachePoint as { ttl: string }).ttl] : []
      );
      expect(ttls).toEqual(["1h", "1h", "5m", "5m"]);
      expect(ttls.length).toBeLessThanOrEqual(MAX_CACHE_CHECKPOINTS);
      expect(checkpointCount(input)).toBe(MAX_CACHE_CHECKPOINTS);
    });

    it("places no tool checkpoint when the system carries no cache block", async () => {
      const { input } = await send({ tools });

      expect(input.toolConfig).toEqual({
        tools: [
          {
            toolSpec: {
              name: "query_expenses",
              description: "Lists expenses.",
              inputSchema: { json: { type: "object" } },
            },
          },
        ],
      });
      expect(checkpointCount(input)).toBe(0);
    });

    it("places no tool checkpoint when the cache kill switch is off", async () => {
      process.env.PROMPT_CACHE_ENABLED = "false";
      try {
        const { input } = await send({ system: cachedSystem, tools });

        expect((input.toolConfig as { tools: object[] }).tools).toHaveLength(1);
        expect(checkpointCount(input)).toBe(0);
      } finally {
        delete process.env.PROMPT_CACHE_ENABLED;
      }
    });

    it("still makes exactly one Bedrock call for a request with tools", async () => {
      await send({ system: cachedSystem, tools });

      expect(client.sent).toHaveLength(1);
    });
  });
});

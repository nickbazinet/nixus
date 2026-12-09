import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import type {
  CloudAiContent,
  CloudAiErrorCode,
  CloudAiErrorResponse,
  CloudAiFrame,
  CloudAiInvokeRequest,
  CloudAiMessage,
  CloudAiOperation,
  CloudAiStatusResponse,
  CloudAiStopReason,
  CloudAiSystemBlock,
  CloudAiToolSpec,
} from "./cloud-ai";

/* A `Record<Union, true>` is the compile-time lock on a closed union: adding a
 * member makes the literal below miss a key, removing one makes it excess. The
 * single `as` recovers the literal key type that `Object.keys` erases. */
function unionMembers<T extends string>(coverage: Record<T, true>): readonly T[] {
  return Object.keys(coverage) as T[];
}

const OPERATIONS = unionMembers<CloudAiOperation>({
  chat: true,
  statement_import: true,
  project_advice: true,
  trends_insight: true,
});

const STOP_REASONS = unionMembers<CloudAiStopReason>({
  end_turn: true,
  max_tokens: true,
  stop_sequence: true,
  content_filtered: true,
  guardrail_intervened: true,
  model_context_window_exceeded: true,
  tool_use: true,
  other: true,
});

const ERROR_CODES = unionMembers<CloudAiErrorCode>({
  validation: true,
  unauthorized: true,
  reauthentication_required: true,
  premium_required: true,
  payload_too_large: true,
  quota_exhausted: true,
  hosted_unavailable: true,
  unsupported_encoding: true,
});

function assertNever(value: never): never {
  throw new Error(`unhandled variant: ${JSON.stringify(value)}`);
}

function frameFamily(frame: CloudAiFrame): string {
  switch (frame.type) {
    case "meta":
      return `meta:${frame.operation}:${frame.request_id}`;
    case "delta":
      return `delta:${frame.text}`;
    case "tool_use_start":
      return `tool_use_start:${frame.tool_use_id}:${frame.name}`;
    case "tool_use":
      return `tool_use:${frame.tool_use_id}:${frame.name}:${frame.input_json}`;
    case "end":
      return `end:${frame.stop_reason}:${frame.input_tokens}:${frame.output_tokens}:${frame.cache_read_input_tokens}:${frame.cache_write_input_tokens}`;
    case "error":
      return `error:${frame.code}:${frame.message}`;
    default:
      return assertNever(frame);
  }
}

function contentPayload(content: CloudAiContent): string {
  switch (content.type) {
    case "text":
      return `text:${content.text}`;
    case "image":
      return `${content.format}:${content.data_base64}`;
    case "document":
      return `${content.format}:${content.data_base64}`;
    case "tool_use":
      return `tool_use:${content.tool_use_id}:${content.name}:${JSON.stringify(content.input)}`;
    case "tool_result":
      return `tool_result:${content.tool_use_id}:${content.status}:${content.text}`;
    default:
      return assertNever(content);
  }
}

const CLIENT_REQUEST_ID = "3f2504e0-4f89-41d3-9a0c-0305e82c3301";
const TEXT_BLOCK: CloudAiContent = { type: "text", text: "Budget check-in" };
const TURNS: readonly CloudAiMessage[] = [
  { role: "user", content: [TEXT_BLOCK] },
  { role: "assistant", content: [{ type: "text", text: "12% over." }] },
];

function invokeRequest(
  operation: CloudAiOperation,
  messages: readonly CloudAiMessage[] = TURNS
): CloudAiInvokeRequest {
  return {
    operation,
    system: "You are the Nixus finance assistant.",
    messages,
    client_request_id: CLIENT_REQUEST_ID,
  };
}

describe("CloudAiInvokeRequest", () => {
  it("accepts every closed operation with role/content messages and a UUID request id", () => {
    const requests = OPERATIONS.map((operation) => invokeRequest(operation));

    expect(requests.map((request) => request.operation)).toEqual([
      "chat",
      "statement_import",
      "project_advice",
      "trends_insight",
    ]);
    expect(requests.map((request) => request.messages.map((m) => m.role))).toEqual(
      OPERATIONS.map(() => ["user", "assistant"])
    );
    expect(requests.every((r) => r.client_request_id === CLIENT_REQUEST_ID)).toBe(
      true
    );
  });

  it("accepts a plain string or cache-flagged blocks for `system`, with the same four keys", () => {
    const blocks: readonly CloudAiSystemBlock[] = [
      { type: "text", text: "stable instructions", cache: true },
      { type: "text", text: "today and the user's data", cache: true },
    ];
    const plain = invokeRequest("chat");
    const blocked: CloudAiInvokeRequest = { ...plain, system: blocks };

    expect(typeof plain.system).toBe("string");
    expect(Array.isArray(blocked.system)).toBe(true);
    expect(Object.keys(blocked).sort()).toEqual(Object.keys(plain).sort());
    expect(Object.keys(blocks[0]!).sort()).toEqual(["cache", "text", "type"]);
  });

  it("carries no client-selected model or token controls", () => {
    expect(Object.keys(invokeRequest("chat")).sort()).toEqual([
      "client_request_id",
      "messages",
      "operation",
      "system",
    ]);
  });

  it("is four required fields plus an optional `tools` that old requests simply omit", () => {
    const tool: CloudAiToolSpec = {
      name: "query_expenses",
      description: "Lists expenses.",
      input_schema: { type: "object" },
    };
    const withTools: CloudAiInvokeRequest = { ...invokeRequest("chat"), tools: [tool] };

    expect(Object.keys(withTools).sort()).toEqual([
      "client_request_id",
      "messages",
      "operation",
      "system",
      "tools",
    ]);
    expect(Object.keys(tool).sort()).toEqual(["description", "input_schema", "name"]);
  });
});

describe("CloudAiContent", () => {
  it("represents statement media as base64 message content, documents unnamed", () => {
    const media: readonly CloudAiContent[] = [
      { type: "image", format: "png", data_base64: "aW1hZ2UtcG5n" },
      { type: "image", format: "jpeg", data_base64: "aW1hZ2UtanBlZw==" },
      { type: "document", format: "pdf", data_base64: "ZG9jLXBkZg==" },
    ];
    const request = invokeRequest("statement_import", [
      { role: "user", content: [TEXT_BLOCK, media[2]] },
    ]);

    expect([TEXT_BLOCK, ...media].map(contentPayload)).toEqual([
      "text:Budget check-in",
      "png:aW1hZ2UtcG5n",
      "jpeg:aW1hZ2UtanBlZw==",
      "pdf:ZG9jLXBkZg==",
    ]);
    expect(Object.keys(media[2]).sort()).toEqual([
      "data_base64",
      "format",
      "type",
    ]);
    expect(request.messages[0].content).toHaveLength(2);
  });

  it("represents a tool round trip as tool_use and tool_result blocks", () => {
    const blocks: readonly CloudAiContent[] = [
      { type: "tool_use", tool_use_id: "tooluse_1", name: "query_expenses", input: { limit: 5 } },
      { type: "tool_result", tool_use_id: "tooluse_1", status: "success", text: "12 rows" },
      { type: "tool_result", tool_use_id: "tooluse_2", status: "error", text: "Unknown category." },
    ];

    expect(blocks.map(contentPayload)).toEqual([
      'tool_use:tooluse_1:query_expenses:{"limit":5}',
      "tool_result:tooluse_1:success:12 rows",
      "tool_result:tooluse_2:error:Unknown category.",
    ]);
    expect(Object.keys(blocks[0]!).sort()).toEqual(["input", "name", "tool_use_id", "type"]);
    expect(Object.keys(blocks[1]!).sort()).toEqual(["status", "text", "tool_use_id", "type"]);
  });
});

describe("CloudAiFrame", () => {
  it("discriminates meta, delta, tool_use_start, tool_use, end, and error frames on `type`", () => {
    const frames: readonly CloudAiFrame[] = [
      { type: "meta", operation: "chat", request_id: "req-1" },
      { type: "delta", text: "Groceries" },
      { type: "tool_use_start", tool_use_id: "tooluse_1", name: "query_expenses" },
      {
        type: "tool_use",
        tool_use_id: "tooluse_1",
        name: "query_expenses",
        input_json: '{"limit":5}',
      },
      {
        type: "end",
        stop_reason: "tool_use",
        input_tokens: 1200,
        output_tokens: 340,
        cache_read_input_tokens: 2048,
        cache_write_input_tokens: 0,
      },
      { type: "error", code: "hosted_unavailable", message: "upstream failed" },
    ];

    expect(frames.map(frameFamily)).toEqual([
      "meta:chat:req-1",
      "delta:Groceries",
      "tool_use_start:tooluse_1:query_expenses",
      'tool_use:tooluse_1:query_expenses:{"limit":5}',
      "end:tool_use:1200:340:2048:0",
      "error:hosted_unavailable:upstream failed",
    ]);
  });

  it("closes the stop-reason union used by the end frame", () => {
    const ends = STOP_REASONS.map<CloudAiFrame>((stop_reason) => ({
      type: "end",
      stop_reason,
      input_tokens: 1,
      output_tokens: 1,
      cache_read_input_tokens: 0,
      cache_write_input_tokens: 0,
    }));

    expect(ends.map(frameFamily)).toEqual([
      "end:end_turn:1:1:0:0",
      "end:max_tokens:1:1:0:0",
      "end:stop_sequence:1:1:0:0",
      "end:content_filtered:1:1:0:0",
      "end:guardrail_intervened:1:1:0:0",
      "end:model_context_window_exceeded:1:1:0:0",
      "end:tool_use:1:1:0:0",
      "end:other:1:1:0:0",
    ]);
  });
});

describe("CloudAiErrorCode", () => {
  it("closes the pre-output error envelope code set", () => {
    const envelopes = ERROR_CODES.map<CloudAiErrorResponse>((code) => ({
      error: { code, message: `rejected: ${code}`, request_id: "req-2" },
    }));

    expect(envelopes.map((envelope) => envelope.error.code)).toEqual([
      "validation",
      "unauthorized",
      "reauthentication_required",
      "premium_required",
      "payload_too_large",
      "quota_exhausted",
      "hosted_unavailable",
      "unsupported_encoding",
    ]);
    expect(Object.keys(envelopes[0].error).sort()).toEqual([
      "code",
      "message",
      "request_id",
    ]);
  });
});

describe("CloudAiStatusResponse", () => {
  it("exposes snake_case quota fields with `charged_count` as the net authority", () => {
    const status: CloudAiStatusResponse = {
      premium: true,
      monthly_request_limit: 1000,
      charged_count: 40,
      period: "2026-08",
    };

    expect(
      Math.max(0, status.monthly_request_limit - status.charged_count)
    ).toBe(960);
    expect(Object.keys(status).sort()).toEqual([
      "charged_count",
      "monthly_request_limit",
      "period",
      "premium",
    ]);
  });
});

/*
 * `cloud-ai.fixtures.json` is the canonical wire sample shared with the desktop's Rust tests
 * and with the api-bedrock validator tests, so a field renamed on one side fails on the
 * other. The shared tsconfig does not import JSON, so the file is read and its shape is
 * asserted structurally against tables that are exhaustive over the contract unions.
 */
const FRAME_KEYS = {
  meta: ["operation", "request_id", "type"],
  delta: ["text", "type"],
  tool_use_start: ["name", "tool_use_id", "type"],
  tool_use: ["input_json", "name", "tool_use_id", "type"],
  end: [
    "cache_read_input_tokens",
    "cache_write_input_tokens",
    "input_tokens",
    "output_tokens",
    "stop_reason",
    "type",
  ],
  error: ["code", "message", "type"],
} satisfies Record<CloudAiFrame["type"], readonly string[]>;

const CONTENT_KEYS = {
  text: ["text", "type"],
  image: ["data_base64", "format", "type"],
  document: ["data_base64", "format", "type"],
  tool_use: ["input", "name", "tool_use_id", "type"],
  tool_result: ["status", "text", "tool_use_id", "type"],
} satisfies Record<CloudAiContent["type"], readonly string[]>;

interface CloudAiFixtures {
  readonly requests: Readonly<Record<string, CloudAiInvokeRequest>>;
  readonly frames: Readonly<Record<string, readonly CloudAiFrame[]>>;
}

const FIXTURES = JSON.parse(
  readFileSync(
    join(dirname(fileURLToPath(import.meta.url)), "cloud-ai.fixtures.json"),
    "utf8"
  )
) as CloudAiFixtures;

function sortedKeys(value: object): string[] {
  return Object.keys(value).sort();
}

describe("cloud-ai.fixtures.json", () => {
  it("holds the canonical request and frame samples", () => {
    expect(Object.keys(FIXTURES.requests)).toEqual([
      "chat_with_tools",
      "chat_tool_round_trip",
      "chat_tool_round_trip_with_attachment",
    ]);
    expect(Object.keys(FIXTURES.frames)).toEqual(["tool_turn", "text_turn"]);
  });

  it("keeps every request to the closed field sets of the contract", () => {
    for (const [name, request] of Object.entries(FIXTURES.requests)) {
      expect(sortedKeys(request), name).toEqual([
        "client_request_id",
        "messages",
        "operation",
        "system",
        "tools",
      ]);
      expect(request.operation, name).toBe("chat");
      for (const tool of request.tools ?? []) {
        expect(sortedKeys(tool), name).toEqual(["description", "input_schema", "name"]);
        expect(tool.name).toMatch(/^[a-zA-Z0-9_-]{1,64}$/);
        expect(tool.input_schema.type).toBe("object");
      }
      for (const message of request.messages) {
        expect(["user", "assistant"], name).toContain(message.role);
        for (const block of message.content) {
          expect(sortedKeys(block), `${name} ${block.type}`).toEqual(CONTENT_KEYS[block.type]);
        }
      }
    }
  });

  it("covers a request with no tool blocks, a round trip, and a round trip with an attachment", () => {
    const blockTypes = (name: string): string[] =>
      FIXTURES.requests[name]!.messages.flatMap((message) =>
        message.content.map((block) => block.type)
      );

    expect(blockTypes("chat_with_tools")).toEqual(["text"]);
    expect(blockTypes("chat_tool_round_trip")).toEqual([
      "text",
      "text",
      "tool_use",
      "tool_use",
      "tool_result",
      "tool_result",
      "text",
    ]);
    expect(blockTypes("chat_tool_round_trip_with_attachment")).toEqual([
      "text",
      "document",
      "tool_use",
      "tool_result",
    ]);
  });

  it("keeps every frame to the closed field set of its type", () => {
    for (const [name, frames] of Object.entries(FIXTURES.frames)) {
      expect(frames[0]?.type, name).toBe("meta");
      expect(frames[frames.length - 1]?.type, name).toBe("end");
      for (const frame of frames) {
        expect(sortedKeys(frame), `${name} ${frame.type}`).toEqual(FRAME_KEYS[frame.type]);
      }
    }
  });

  it("ends the tool turn on the tool_use stop reason and sends tool frames only there", () => {
    const toolTurn = FIXTURES.frames.tool_turn!;
    const textTurn = FIXTURES.frames.text_turn!;

    expect(toolTurn.map((frame) => frame.type)).toEqual([
      "meta",
      "delta",
      "tool_use_start",
      "tool_use",
      "end",
    ]);
    expect(toolTurn[toolTurn.length - 1]).toMatchObject({ stop_reason: "tool_use" });
    expect(textTurn.map((frame) => frame.type)).toEqual(["meta", "delta", "end"]);

    const toolFrame = toolTurn.find((frame) => frame.type === "tool_use");
    expect(toolFrame && "input_json" in toolFrame && JSON.parse(toolFrame.input_json)).toMatchObject({
      category: "Groceries",
    });
  });
});

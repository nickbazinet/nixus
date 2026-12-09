import {
  BedrockRuntimeClient,
  ConverseStreamCommand,
} from "@aws-sdk/client-bedrock-runtime";
import type {
  ContentBlock,
  Message,
  SystemContentBlock,
  Tool,
  ToolInputSchema,
  ToolUseBlock,
} from "@aws-sdk/client-bedrock-runtime";

import type { CloudAiOperation, CloudAiStopReason } from "@nixus/shared";

import {
  type PreparedContent,
  type PreparedMessage,
  type PreparedSystemBlock,
  type PreparedToolSpec,
} from "./validation.ts";

/*
 * Bedrock adapter. Translates the snake_case public wire union into the SDK's
 * Converse-shaped types - the SDK's own field naming is never part of the public
 * contract - and normalizes the stream into the events the handler needs.
 */

export type BedrockStreamEvent =
  /** The exact commit event (AD-7). Nothing may be written to the response before this. */
  | { readonly kind: "message_start" }
  | { readonly kind: "delta"; readonly text: string }
  /** The model began a tool call. Only the handler decides whether a client may see it. */
  | {
      readonly kind: "tool_use_start";
      readonly toolUseId: string;
      readonly name: string;
    }
  /** A finished tool call: `inputJson` is the raw JSON the model produced, `"{}"` if none. */
  | {
      readonly kind: "tool_use";
      readonly toolUseId: string;
      readonly name: string;
      readonly inputJson: string;
    }
  | { readonly kind: "stop"; readonly stopReason: CloudAiStopReason }
  | {
      readonly kind: "usage";
      /** With prompt caching, uncached input only. */
      readonly inputTokens: number;
      readonly outputTokens: number;
      readonly cacheReadInputTokens: number;
      readonly cacheWriteInputTokens: number;
    };

export interface ConverseStreamArgs {
  readonly operation: CloudAiOperation;
  readonly system: readonly PreparedSystemBlock[];
  readonly messages: readonly PreparedMessage[];
  /** Empty means no `toolConfig` at all, which is the call every request made before tools. */
  readonly tools: readonly PreparedToolSpec[];
  readonly maxOutputTokens: number;
  readonly abortSignal?: AbortSignal;
}

export interface BedrockPort {
  converseStream(args: ConverseStreamArgs): AsyncIterable<BedrockStreamEvent>;
}

/*
 * Every Converse stopReason AWS can return, mapped into the closed client union.
 * Anything unlisted becomes `other` so a new AWS literal can never reach the
 * desktop as an unrecognized string.
 */
/*
 * A Map, not an object literal: a plain-object lookup inherits from
 * Object.prototype, so a `stopReason` of "constructor" or "toString" would resolve
 * to an inherited function instead of `undefined`, defeat the `?? "other"` guard,
 * and hand a non-`CloudAiStopReason` value to the desktop.
 */
const STOP_REASONS: ReadonlyMap<string, CloudAiStopReason> = new Map([
  ["end_turn", "end_turn"],
  ["max_tokens", "max_tokens"],
  ["stop_sequence", "stop_sequence"],
  ["content_filtered", "content_filtered"],
  ["guardrail_intervened", "guardrail_intervened"],
  ["model_context_window_exceeded", "model_context_window_exceeded"],
  ["tool_use", "tool_use"],
] satisfies readonly (readonly [string, CloudAiStopReason])[]);

export function normalizeStopReason(
  reason: string | undefined
): CloudAiStopReason {
  if (reason === undefined) return "other";
  return STOP_REASONS.get(reason) ?? "other";
}

/**
 * The kill switch for prompt caching (`PromptCacheEnabled` in the template). Anything but
 * the literal "false" keeps caching on, which is the template default. When off, `cache`
 * flags are still accepted and simply place no checkpoint.
 */
export function promptCacheEnabled(): boolean {
  return process.env.PROMPT_CACHE_ENABLED !== "false";
}

export function toConverseSystem(
  system: readonly PreparedSystemBlock[],
  cacheEnabled: boolean = promptCacheEnabled()
): SystemContentBlock[] | undefined {
  const out: SystemContentBlock[] = [];
  for (const block of system) {
    // Bedrock rejects an empty system block; the contract permits an empty string,
    // so an empty prompt means "no system block" rather than a malformed call.
    if (block.text.length === 0) continue;
    out.push({ text: block.text });
    // A checkpoint is placed after the text it caches. The server picks the lifetime, and
    // the 1h block always precedes the 5m one, which is the order Bedrock requires.
    if (cacheEnabled && block.cacheTtl !== undefined) {
      out.push({ cachePoint: { type: "default", ttl: block.cacheTtl } });
    }
  }
  return out.length === 0 ? undefined : out;
}

function toConverseContent(block: PreparedContent): ContentBlock {
  switch (block.type) {
    case "text":
      return { text: block.text };
    case "image":
      return {
        image: { format: block.format, source: { bytes: block.bytes } },
      };
    case "document":
      return {
        document: {
          format: block.format,
          // Resolved from the operation at the validation boundary (AD-8), never from the
          // caller: a client-supplied name is a prompt-injection vector and a path leak.
          name: block.name,
          source: { bytes: block.bytes },
        },
      };
    case "tool_use":
      return {
        toolUse: {
          toolUseId: block.toolUseId,
          name: block.name,
          // The SDK types this as a document value; validation proved it a plain object.
          input: block.input as ToolUseBlock["input"],
        },
      };
    case "tool_result":
      return {
        toolResult: {
          toolUseId: block.toolUseId,
          status: block.status,
          content: [{ text: block.text }],
        },
      };
  }
}

/*
 * Bedrock allows four cache checkpoints per request, and they must run longest-lived first:
 *   tools 1h -> system 1h -> system 5m -> last message 5m.
 * That is exactly four, so validation capping system `cache` blocks at two is what keeps
 * this from ever overflowing. The tools checkpoint exists only when the request asked for
 * caching (see `cachesMessages`) and comes first because Bedrock reads tools, then system,
 * then messages.
 */
export const MAX_CACHE_CHECKPOINTS = 4;

export function toConverseToolConfig(
  tools: readonly PreparedToolSpec[],
  cacheTools: boolean
): { tools: Tool[] } | undefined {
  if (tools.length === 0) return undefined;
  const converse: Tool[] = tools.map((tool) => ({
    toolSpec: {
      name: tool.name,
      description: tool.description,
      inputSchema: {
        json: tool.inputSchema as ToolInputSchema.JsonMember["json"],
      },
    },
  }));
  if (cacheTools) {
    converse.push({ cachePoint: { type: "default", ttl: "1h" } });
  }
  return { tools: converse };
}

export function toConverseMessages(
  messages: readonly PreparedMessage[],
  cacheLastMessage: boolean = false
): Message[] {
  const converse: Message[] = messages.map((message) => ({
    role: message.role,
    content: message.content.map(toConverseContent),
  }));

  // The server's own 5-minute checkpoint on the newest message: the next call of a tool
  // turn, and a quick follow-up, both start with everything up to here.
  const last = converse.at(-1);
  if (cacheLastMessage && last?.content !== undefined) {
    last.content.push({ cachePoint: { type: "default", ttl: "5m" } });
  }
  return converse;
}

/**
 * Chat only (any other operation is a single call, so a write would never be read), and only
 * when the request asked for caching with a `cache` block. A string `system` is an older
 * desktop: it keeps getting exactly the call it always did, with no checkpoint anywhere.
 */
export function cachesMessages(
  operation: CloudAiOperation,
  system: readonly PreparedSystemBlock[],
  cacheEnabled: boolean = promptCacheEnabled()
): boolean {
  return (
    cacheEnabled &&
    operation === "chat" &&
    system.some((block) => block.cacheTtl !== undefined)
  );
}

export function modelId(): string {
  const id = process.env.BEDROCK_MODEL_ID;
  if (!id) {
    throw new Error("BEDROCK_MODEL_ID is not configured");
  }
  return id;
}

let runtimeClient: BedrockRuntimeClient | undefined;

/* No explicit region: the model is a us-east-1 cross-region inference profile and the
 * Lambda runs in us-east-1, so the SDK's own resolution is correct and one less thing
 * can disagree with the stack. */
function getRuntimeClient(): BedrockRuntimeClient {
  if (!runtimeClient) {
    runtimeClient = new BedrockRuntimeClient({});
  }
  return runtimeClient;
}

export function setRuntimeClientForTesting(
  client: BedrockRuntimeClient | undefined
): void {
  runtimeClient = client;
}

export function createBedrockPort(): BedrockPort {
  return {
    converseStream(args) {
      return streamConverse(args);
    },
  };
}

async function* streamConverse(
  args: ConverseStreamArgs
): AsyncGenerator<BedrockStreamEvent> {
  const { operation, system, messages, tools, maxOutputTokens, abortSignal } = args;
  const cacheEnabled = promptCacheEnabled();
  const cacheRequested = cachesMessages(operation, system, cacheEnabled);
  const toolConfig = toConverseToolConfig(tools, cacheRequested);

  const response = await getRuntimeClient().send(
    new ConverseStreamCommand({
      modelId: modelId(),
      // Validation already refuses a cache block on any other operation; this keeps the
      // adapter honest on its own rather than leaning on a check two modules away.
      system: toConverseSystem(system, cacheEnabled && operation === "chat"),
      messages: toConverseMessages(messages, cacheRequested),
      // Spread, so a request without tools carries no `toolConfig` key at all.
      ...(toolConfig === undefined ? {} : { toolConfig }),
      // Output ceilings are enforced by the Converse call itself, never by the
      // client, and a max_tokens stop is reported explicitly in the end frame.
      inferenceConfig: { maxTokens: maxOutputTokens },
    }),
    { abortSignal }
  );

  const stream = response.stream;
  if (!stream) {
    throw new Error("ConverseStream returned no event stream");
  }

  yield* normalizeConverseStream(stream);
}

/* Exported so the handler's specs can drive the exact AWS event shapes without a
 * live Bedrock call. The parameter is `unknown` because the SDK's own
 * ConverseStreamOutput union members carry `never`-typed sibling keys that no
 * structural type can describe; narrowing here is the honest boundary. */
export async function* normalizeConverseStream(
  stream: AsyncIterable<unknown>
): AsyncGenerator<BedrockStreamEvent> {
  /* Tool input arrives as string fragments per content block; text and tool blocks can
   * interleave, so each tool block is accumulated under its own index and flushed at its
   * own stop. */
  const toolBlocks = new Map<
    number,
    { readonly toolUseId: string; readonly name: string; input: string }
  >();

  for await (const event of stream) {
    for (const [field, message] of STREAM_EXCEPTIONS) {
      if (fieldOf(event, field) !== undefined) {
        throw new Error(message);
      }
    }

    if (fieldOf(event, "messageStart") !== undefined) {
      yield { kind: "message_start" };
      continue;
    }

    const contentBlockStart = fieldOf(event, "contentBlockStart");
    if (contentBlockStart !== undefined) {
      const toolUse = fieldOf(fieldOf(contentBlockStart, "start"), "toolUse");
      const toolUseId = fieldOf(toolUse, "toolUseId");
      const name = fieldOf(toolUse, "name");
      if (typeof toolUseId === "string" && typeof name === "string") {
        toolBlocks.set(blockIndexOf(contentBlockStart), { toolUseId, name, input: "" });
        yield { kind: "tool_use_start", toolUseId, name };
      }
      continue;
    }

    const contentBlockDelta = fieldOf(event, "contentBlockDelta");
    if (contentBlockDelta !== undefined) {
      const delta = fieldOf(contentBlockDelta, "delta");
      const text = fieldOf(delta, "text");
      // Reasoning deltas carry no text and are not part of this wire contract.
      if (typeof text === "string" && text.length > 0) {
        yield { kind: "delta", text };
      }
      const toolInput = fieldOf(fieldOf(delta, "toolUse"), "input");
      const toolBlock = toolBlocks.get(blockIndexOf(contentBlockDelta));
      if (toolBlock !== undefined && typeof toolInput === "string") {
        toolBlock.input += toolInput;
      }
      continue;
    }

    const contentBlockStop = fieldOf(event, "contentBlockStop");
    if (contentBlockStop !== undefined) {
      const index = blockIndexOf(contentBlockStop);
      const toolBlock = toolBlocks.get(index);
      if (toolBlock !== undefined) {
        toolBlocks.delete(index);
        yield {
          kind: "tool_use",
          toolUseId: toolBlock.toolUseId,
          name: toolBlock.name,
          // A tool with no parameters streams no input at all.
          inputJson: toolBlock.input.length === 0 ? "{}" : toolBlock.input,
        };
      }
      continue;
    }

    const messageStop = fieldOf(event, "messageStop");
    if (messageStop !== undefined) {
      const stopReason = fieldOf(messageStop, "stopReason");
      yield {
        kind: "stop",
        stopReason: normalizeStopReason(
          typeof stopReason === "string" ? stopReason : undefined
        ),
      };
      continue;
    }

    const metadata = fieldOf(event, "metadata");
    if (metadata !== undefined) {
      const usage = fieldOf(metadata, "usage");
      yield {
        kind: "usage",
        inputTokens: finiteOrZero(fieldOf(usage, "inputTokens")),
        outputTokens: finiteOrZero(fieldOf(usage, "outputTokens")),
        cacheReadInputTokens: finiteOrZero(fieldOf(usage, "cacheReadInputTokens")),
        cacheWriteInputTokens: finiteOrZero(fieldOf(usage, "cacheWriteInputTokens")),
      };
    }
  }
}

const STREAM_EXCEPTIONS: readonly (readonly [string, string])[] = [
  ["internalServerException", "Bedrock internal server exception"],
  ["modelStreamErrorException", "Bedrock model stream error"],
  ["validationException", "Bedrock validation exception"],
  ["throttlingException", "Bedrock throttling exception"],
  ["serviceUnavailableException", "Bedrock service unavailable"],
];

function fieldOf(value: unknown, name: string): unknown {
  if (typeof value !== "object" || value === null) return undefined;
  return (value as Record<string, unknown>)[name];
}

function blockIndexOf(event: unknown): number {
  const index = fieldOf(event, "contentBlockIndex");
  return typeof index === "number" ? index : 0;
}

function finiteOrZero(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

import type {
  CloudAiDocumentFormat,
  CloudAiErrorCode,
  CloudAiImageFormat,
  CloudAiOperation,
  CloudAiRole,
} from "@nixus/shared";

/*
 * Closed request boundary (AD-8). Nothing past this module ever sees an unvalidated
 * field, and no error message it produces contains prompt, response, or attachment
 * content - only shapes and positions (AD-11).
 */

export const OPERATIONS: readonly CloudAiOperation[] = [
  "chat",
  "statement_import",
  "project_advice",
  "trends_insight",
];

const KIB = 1024;
const MIB = 1024 * 1024;

export interface OperationLimits {
  /** Serialized request JSON, excluding base64 media payloads. */
  readonly serializedJsonBytes: number;
  readonly outputTokens: number;
}
/*
 * Input is bounded in bytes, not tokens: quota is one unit per request, so the ceilings
 * below plus MAX_DECODED_MEDIA_BYTES are computed from the request itself, before any
 * reservation and without an upstream call. Output stays token-bounded because only the
 * model can enforce it, through inferenceConfig.maxTokens.
 */
export const OPERATION_LIMITS: Readonly<
  Record<CloudAiOperation, OperationLimits>
> = {
  chat: { serializedJsonBytes: 1 * MIB, outputTokens: 4096 },
  statement_import: {
    serializedJsonBytes: 256 * KIB,
    outputTokens: 8192,
  },
  project_advice: {
    serializedJsonBytes: 256 * KIB,
    outputTokens: 1024,
  },
  trends_insight: {
    serializedJsonBytes: 256 * KIB,
    outputTokens: 1024,
  },
};

export const MAX_DECODED_MEDIA_BYTES = 4 * MIB;

/**
 * The fixed Bedrock document name per operation. Never a client-supplied file name: that
 * is both a prompt-injection vector and a path leak.
 *
 * Operation-specific because the label is part of what the model reads. `statement_import`
 * keeps `statement`, unchanged from before chat attachments existed, so the extraction
 * prompt it has always seen is untouched.
 */
export const DOCUMENT_NAMES: Readonly<Record<CloudAiOperation, string>> = {
  chat: "attachment",
  statement_import: "statement",
  project_advice: "attachment",
  trends_insight: "attachment",
};

const IMAGE_FORMATS: readonly CloudAiImageFormat[] = ["png", "jpeg"];

/**
 * Document formats per operation, not one global list.
 *
 * `statement_import` takes statement PDFs, CSV exports, Excel workbooks, and plain-text
 * exports. The desktop sends TSV and OFX/QFX/QBO bank downloads as `txt`, because Bedrock
 * has no native format for them. An empty list means the operation takes no document at all.
 */
const DOCUMENT_FORMATS: Readonly<
  Record<CloudAiOperation, readonly CloudAiDocumentFormat[]>
> = {
  chat: ["pdf", "csv", "txt", "xls", "xlsx"],
  statement_import: ["pdf", "csv", "txt", "xls", "xlsx"],
  project_advice: [],
  trends_insight: [],
};

const ROLES: readonly CloudAiRole[] = ["user", "assistant"];

const TEXT_ONLY_OPERATIONS: readonly CloudAiOperation[] = [
  "project_advice",
  "trends_insight",
];

/** Two cached system blocks, the server's own message checkpoint and one on the tools make
 *  Bedrock's four checkpoints, so this ceiling and the tools checkpoint cannot overflow it. */
const MAX_SYSTEM_BLOCKS = 3;
const MAX_CACHED_SYSTEM_BLOCKS = 2;
const CACHE_TTL_BY_POSITION: readonly CacheTtl[] = ["1h", "5m"];
/** Only chat repeats its prompt within the cache lifetime; elsewhere a write is a pure surcharge. */
const CACHEABLE_OPERATIONS: readonly CloudAiOperation[] = ["chat"];

const REQUEST_FIELDS = [
  "operation",
  "system",
  "messages",
  "client_request_id",
  "tools",
] as const;

const MAX_TOOLS = 16;
const MAX_TOOL_DESCRIPTION_BYTES = 4 * KIB;
/** The tool-name pattern, and Bedrock's own `toolUseId` pattern, which happens to be the same. */
const TOOL_NAME_PATTERN = /^[a-zA-Z0-9_-]{1,64}$/;
const TOOL_USE_ID_PATTERN = /^[a-zA-Z0-9_-]{1,64}$/;

export interface PreOutputFailure {
  readonly code: CloudAiErrorCode;
  readonly status: number;
  readonly message: string;
}

export type PreparedContent =
  | { readonly type: "text"; readonly text: string }
  | {
      readonly type: "image";
      readonly format: CloudAiImageFormat;
      readonly bytes: Uint8Array;
    }
  | {
      readonly type: "document";
      readonly format: CloudAiDocumentFormat;
      /** Resolved from the operation here, so the Bedrock adapter never has to know it. */
      readonly name: string;
      readonly bytes: Uint8Array;
    }
  | {
      readonly type: "tool_use";
      readonly toolUseId: string;
      readonly name: string;
      readonly input: Readonly<Record<string, unknown>>;
    }
  | {
      readonly type: "tool_result";
      readonly toolUseId: string;
      readonly status: "success" | "error";
      readonly text: string;
    };

export interface PreparedMessage {
  readonly role: CloudAiRole;
  readonly content: readonly PreparedContent[];
}

/** The server's own lifetimes: a client can ask for a checkpoint, never choose how long it lives. */
export type CacheTtl = "1h" | "5m";

export interface PreparedSystemBlock {
  readonly text: string;
  /** Present when a checkpoint follows this block. */
  readonly cacheTtl?: CacheTtl;
}

export interface PreparedToolSpec {
  readonly name: string;
  readonly description: string;
  readonly inputSchema: Readonly<Record<string, unknown>>;
}

export interface PreparedInvokeRequest {
  readonly operation: CloudAiOperation;
  /** A string `system` becomes one uncached block, so old clients are handled exactly as before. */
  readonly system: readonly PreparedSystemBlock[];
  readonly clientRequestId: string;
  readonly messages: readonly PreparedMessage[];
  /** Empty when the request carried none, which is also what every older desktop sends. */
  readonly tools: readonly PreparedToolSpec[];
  readonly limits: OperationLimits;
}

export type ValidationResult =
  | { readonly ok: true; readonly value: PreparedInvokeRequest }
  | { readonly ok: false; readonly failure: PreOutputFailure };

function invalid(message: string): ValidationResult {
  return { ok: false, failure: { code: "validation", status: 400, message } };
}

function tooLarge(message: string): ValidationResult {
  return {
    ok: false,
    failure: { code: "payload_too_large", status: 413, message },
  };
}

/**
 * AD-8 step 0. A compressed body would make every downstream byte ceiling
 * meaningless, so anything other than an absent or `identity` encoding is refused
 * before the body is even parsed.
 */
export function checkContentEncoding(
  headers: Readonly<Record<string, string | undefined>> | undefined
): PreOutputFailure | undefined {
  const header = Object.entries(headers ?? {}).find(
    ([name]) => name.toLowerCase() === "content-encoding"
  );
  const value = header?.[1]?.trim().toLowerCase();
  if (value === undefined || value === "" || value === "identity") {
    return undefined;
  }
  return {
    code: "unsupported_encoding",
    status: 415,
    message: "Content-Encoding must be absent or identity.",
  };
}

const BASE64_PATTERN = /^[A-Za-z0-9+/]*={0,2}$/;

/*
 * RFC 4122 shape without pinning the version nibble: `client_request_id` is
 * tracing-only, so rejecting a future UUID version would break tracing without
 * protecting anything.
 */
const UUID_PATTERN =
  /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;

/** Decoded length from the encoded length, so an oversized attachment is refused before it is materialized in memory. */
export function base64DecodedByteLength(encoded: string): number {
  if (encoded.length === 0) return 0;
  const padding = encoded.endsWith("==") ? 2 : encoded.endsWith("=") ? 1 : 0;
  return (encoded.length / 4) * 3 - padding;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return (
    typeof value === "object" && value !== null && !Array.isArray(value)
  );
}

function unknownFields(
  value: Record<string, unknown>,
  allowed: readonly string[]
): string[] {
  return Object.keys(value).filter((key) => !allowed.includes(key));
}

interface RawMedia {
  readonly encoded: string;
}

function validateContentBlock(
  raw: unknown,
  operation: CloudAiOperation,
  role: CloudAiRole,
  hasTools: boolean,
  where: string,
  media: RawMedia[]
): PreparedContent | PreOutputFailure {
  if (!isPlainObject(raw)) {
    return { code: "validation", status: 400, message: `${where} is not an object.` };
  }

  const type = raw.type;
  if (type === "text") {
    const extra = unknownFields(raw, ["type", "text"]);
    if (extra.length > 0) {
      return {
        code: "validation",
        status: 400,
        message: `${where} has unknown field(s): ${extra.join(", ")}.`,
      };
    }
    if (typeof raw.text !== "string") {
      return { code: "validation", status: 400, message: `${where} text must be a string.` };
    }
    return { type: "text", text: raw.text };
  }

  if (type === "image" || type === "document") {
    if (TEXT_ONLY_OPERATIONS.includes(operation)) {
      return {
        code: "validation",
        status: 400,
        message: `${where} type '${type}' is not permitted for operation '${operation}'.`,
      };
    }
    const extra = unknownFields(raw, ["type", "format", "data_base64"]);
    if (extra.length > 0) {
      return {
        code: "validation",
        status: 400,
        message: `${where} has unknown field(s): ${extra.join(", ")}.`,
      };
    }

    // Unreachable for an empty list: TEXT_ONLY_OPERATIONS above already returned for both
    // operations whose format list is empty, and IMAGE_FORMATS is never empty.
    const allowedFormats: readonly string[] =
      type === "image" ? IMAGE_FORMATS : DOCUMENT_FORMATS[operation];
    if (typeof raw.format !== "string" || !allowedFormats.includes(raw.format)) {
      return {
        code: "validation",
        status: 400,
        // Names the operation because the same format is legal on another one: a `csv`
        // rejected here is rejected for `statement_import` specifically, not universally.
        message: `${where} format for operation '${operation}' must be one of: ${allowedFormats.join(", ")}.`,
      };
    }

    const encoded = raw.data_base64;
    if (typeof encoded !== "string" || encoded.length === 0) {
      return {
        code: "validation",
        status: 400,
        message: `${where} data_base64 must be a non-empty string.`,
      };
    }
    if (encoded.length % 4 !== 0 || !BASE64_PATTERN.test(encoded)) {
      return {
        code: "validation",
        status: 400,
        message: `${where} data_base64 is not valid base64.`,
      };
    }
    if (base64DecodedByteLength(encoded) > MAX_DECODED_MEDIA_BYTES) {
      return {
        code: "payload_too_large",
        status: 413,
        message: `${where} exceeds the ${MAX_DECODED_MEDIA_BYTES}-byte decoded media ceiling.`,
      };
    }

    media.push({ encoded });
    const bytes = new Uint8Array(Buffer.from(encoded, "base64"));
    // A lenient decoder can silently drop characters; a length mismatch means the
    // payload was not the base64 it claimed to be.
    if (bytes.byteLength !== base64DecodedByteLength(encoded)) {
      return {
        code: "validation",
        status: 400,
        message: `${where} data_base64 is not valid base64.`,
      };
    }

    return type === "image"
      ? { type: "image", format: raw.format as CloudAiImageFormat, bytes }
      : {
          type: "document",
          format: raw.format as CloudAiDocumentFormat,
          name: DOCUMENT_NAMES[operation],
          bytes,
        };
  }

  if (type === "tool_use" || type === "tool_result") {
    return validateToolBlock(raw, type, operation, role, hasTools, where);
  }

  return {
    code: "validation",
    status: 400,
    message: hasTools
      ? `${where} type must be one of: text, image, document, tool_use, tool_result.`
      : `${where} type must be one of: text, image, document.`,
  };
}

function badBlock(message: string): PreOutputFailure {
  return { code: "validation", status: 400, message };
}

/**
 * Tool blocks are content (AD-11): ids, names and inputs are never echoed, only the
 * position and the rule that failed.
 */
function validateToolBlock(
  raw: Record<string, unknown>,
  type: "tool_use" | "tool_result",
  operation: CloudAiOperation,
  role: CloudAiRole,
  hasTools: boolean,
  where: string
): PreparedContent | PreOutputFailure {
  if (operation !== "chat") {
    return badBlock(`${where} type '${type}' is not permitted for operation '${operation}'.`);
  }
  if (!hasTools) {
    return badBlock(`${where} type '${type}' requires the request to carry 'tools'.`);
  }
  const expectedRole = type === "tool_use" ? "assistant" : "user";
  if (role !== expectedRole) {
    return badBlock(`${where} type '${type}' is only permitted on a '${expectedRole}' message.`);
  }

  const extra = unknownFields(
    raw,
    type === "tool_use"
      ? ["type", "tool_use_id", "name", "input"]
      : ["type", "tool_use_id", "status", "text"]
  );
  if (extra.length > 0) {
    return badBlock(`${where} has unknown field(s): ${extra.join(", ")}.`);
  }
  const toolUseId = raw.tool_use_id;
  if (typeof toolUseId !== "string" || !TOOL_USE_ID_PATTERN.test(toolUseId)) {
    return badBlock(`${where} tool_use_id must match ${TOOL_USE_ID_PATTERN.source}.`);
  }

  if (type === "tool_use") {
    const name = raw.name;
    if (typeof name !== "string" || !TOOL_NAME_PATTERN.test(name)) {
      return badBlock(`${where} name must match ${TOOL_NAME_PATTERN.source}.`);
    }
    if (!isPlainObject(raw.input)) {
      return badBlock(`${where} input must be an object.`);
    }
    return { type: "tool_use", toolUseId, name, input: raw.input };
  }

  const status = raw.status;
  if (status !== "success" && status !== "error") {
    return badBlock(`${where} status must be one of: success, error.`);
  }
  // Bedrock refuses a blank result after the quota unit is reserved, which would surface as
  // an outage; whitespace-only counts as blank.
  if (typeof raw.text !== "string" || raw.text.trim().length === 0) {
    return badBlock(`${where} text must be a non-empty string.`);
  }
  return { type: "tool_result", toolUseId, status, text: raw.text };
}

/**
 * Optional `tools`: chat only, 1-16 closed entries. Runs before any reservation like every
 * other shape check, so a mistake is `validation` (never a refunded `hosted_unavailable`
 * that would fall back to BYO and hide the bug). Descriptions and schemas are content
 * (AD-11) and are never echoed.
 */
function validateTools(
  raw: unknown,
  operation: CloudAiOperation
): readonly PreparedToolSpec[] | PreOutputFailure {
  if (operation !== "chat") {
    return badBlock(`tools is not permitted for operation '${operation}'.`);
  }
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_TOOLS) {
    return badBlock(`tools must be an array of 1 to ${MAX_TOOLS} entries.`);
  }

  const tools: PreparedToolSpec[] = [];
  const names = new Set<string>();
  for (const [index, tool] of raw.entries()) {
    const where = `tools[${index}]`;
    if (!isPlainObject(tool)) return badBlock(`${where} is not an object.`);

    const extra = unknownFields(tool, ["name", "description", "input_schema"]);
    if (extra.length > 0) {
      return badBlock(`${where} has unknown field(s): ${extra.join(", ")}.`);
    }
    const name = tool.name;
    if (typeof name !== "string" || !TOOL_NAME_PATTERN.test(name)) {
      return badBlock(`${where} name must match ${TOOL_NAME_PATTERN.source}.`);
    }
    if (names.has(name)) {
      return badBlock(`${where} repeats the name of an earlier tool.`);
    }
    names.add(name);

    const description = tool.description;
    if (typeof description !== "string" || description.length === 0) {
      return badBlock(`${where} description must be a non-empty string.`);
    }
    if (Buffer.byteLength(description, "utf8") > MAX_TOOL_DESCRIPTION_BYTES) {
      return badBlock(
        `${where} description is over the ${MAX_TOOL_DESCRIPTION_BYTES}-byte limit.`
      );
    }
    const schema = tool.input_schema;
    if (!isPlainObject(schema) || schema.type !== "object") {
      return badBlock(`${where} input_schema must be an object whose type is 'object'.`);
    }
    tools.push({ name, description, inputSchema: schema });
  }
  return tools;
}

function isFailure<T extends object>(value: T | PreOutputFailure): value is PreOutputFailure {
  return "code" in value && "status" in value;
}

function badSystem(message: string): PreOutputFailure {
  return { code: "validation", status: 400, message };
}

/**
 * AD-8 amendment: `system` is a string, or 1-3 closed text blocks of which at most two
 * carry `cache` and only `chat` may carry any. Runs before any reservation, so a refused
 * block form is never charged. Messages name positions and shapes only (AD-11).
 */
function validateSystem(
  raw: unknown,
  operation: CloudAiOperation
): readonly PreparedSystemBlock[] | PreOutputFailure {
  if (typeof raw === "string") return [{ text: raw }];

  if (!Array.isArray(raw)) {
    return badSystem("system must be a string or an array of text blocks.");
  }
  if (raw.length === 0 || raw.length > MAX_SYSTEM_BLOCKS) {
    return badSystem(`system must have between 1 and ${MAX_SYSTEM_BLOCKS} blocks.`);
  }

  const blocks: PreparedSystemBlock[] = [];
  let cached = 0;

  for (const [index, block] of raw.entries()) {
    const where = `system[${index}]`;
    if (!isPlainObject(block)) return badSystem(`${where} is not an object.`);

    const extra = unknownFields(block, ["type", "text", "cache"]);
    if (extra.length > 0) {
      return badSystem(`${where} has unknown field(s): ${extra.join(", ")}.`);
    }
    if (block.type !== "text") return badSystem(`${where} type must be 'text'.`);
    if (typeof block.text !== "string" || block.text.length === 0) {
      return badSystem(`${where} text must be a non-empty string.`);
    }
    if (block.cache !== undefined && block.cache !== true) {
      return badSystem(`${where} cache must be true when present.`);
    }

    if (block.cache === true) {
      if (!CACHEABLE_OPERATIONS.includes(operation)) {
        return badSystem(`${where} cache is not permitted for operation '${operation}'.`);
      }
      if (cached >= MAX_CACHED_SYSTEM_BLOCKS) {
        return badSystem(
          `system has more than ${MAX_CACHED_SYSTEM_BLOCKS} cache blocks.`
        );
      }
      blocks.push({ text: block.text, cacheTtl: CACHE_TTL_BY_POSITION[cached]! });
      cached += 1;
    } else {
      blocks.push({ text: block.text });
    }
  }

  return blocks;
}

function isMedia(block: PreparedContent): boolean {
  return block.type === "image" || block.type === "document";
}

/**
 * A user message that holds only tool results is skipped: it is the desktop's answer to a
 * tool call, not something the user just sent, so it cannot carry the attachment.
 */
function newestUserTextMessageIndex(messages: readonly PreparedMessage[]): number {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index]!;
    if (message.role === "user" && message.content.some(isText)) return index;
  }
  return -1;
}

function isText(block: PreparedContent): boolean {
  return block.type === "text";
}

/**
 * Chat carries conversation history, so unlike `statement_import` it cannot be pinned to
 * a single message. The attachment is ephemeral read-only context for the turn the user
 * just sent: allowing it on an older turn would let a caller replay media the desktop
 * never persisted, and allowing several would multiply the media ceiling per request.
 *
 * "The turn the user just sent" is the newest user message that has a text block, because
 * a tool turn ends with user messages that only carry tool results.
 */
function validateChatShape(
  messages: readonly PreparedMessage[]
): PreOutputFailure | undefined {
  const mediaCount = messages.reduce(
    (total, message) => total + message.content.filter(isMedia).length,
    0
  );
  if (mediaCount === 0) return undefined;
  if (mediaCount > 1) {
    return {
      code: "validation",
      status: 400,
      message: "chat accepts at most one image-or-document block per request.",
    };
  }

  const carrier = messages.findIndex((message) => message.content.some(isMedia));
  if (!messages[carrier]!.content.some(isText)) {
    return {
      code: "validation",
      status: 400,
      message:
        "chat's attachment-carrying message must also contain a text block.",
    };
  }

  if (carrier !== newestUserTextMessageIndex(messages)) {
    const block = messages[carrier]!.content.findIndex(isMedia);
    return {
      code: "validation",
      status: 400,
      // Carries the offending position, like every block-level failure above: without it a
      // misplaced attachment is the one rejection a caller cannot locate in its own payload.
      message: `messages[${carrier}].content[${block}] is an image-or-document block, which must be on the newest 'user' message that has a text block.`,
    };
  }

  return undefined;
}

function validateStatementImportShape(
  messages: readonly PreparedMessage[]
): PreOutputFailure | undefined {
  if (messages.length !== 1) {
    return {
      code: "validation",
      status: 400,
      message: "statement_import accepts exactly one message.",
    };
  }
  const message = messages[0]!;
  if (message.role !== "user") {
    return {
      code: "validation",
      status: 400,
      message: "statement_import's single message must have role 'user'.",
    };
  }
  const textBlocks = message.content.filter((block) => block.type === "text");
  const mediaBlocks = message.content.filter(isMedia);
  if (
    textBlocks.length !== 1 ||
    mediaBlocks.length !== 1 ||
    message.content.length !== 2
  ) {
    return {
      code: "validation",
      status: 400,
      message:
        "statement_import accepts exactly one text block and exactly one image-or-document block.",
    };
  }
  return undefined;
}

/**
 * Anthropic's Messages API - which the selected foundation model
 * `anthropic.claude-sonnet-4-6`, reached through its US inference profile, implements -
 * operates on alternating user/assistant turns beginning with `user`. Bedrock rejects a
 * history that opens with the assistant or repeats a role.
 *
 * Caught here, at step 1, so a malformed history is a canonical `400 validation`
 * before any quota unit is reserved. Left to `ConverseStream` it would surface as
 * a generic exception and be classified `503 hosted_unavailable` - which the closed
 * table treats as an outage, so the desktop would fall back to BYO and be rejected
 * there for the identical reason, having spent a quota unit on the way.
 *
 * A TRAILING assistant turn is deliberately allowed: prefilling the response with a
 * final assistant message is a documented, supported pattern.
 */
function validateTurnOrder(
  messages: readonly PreparedMessage[]
): PreOutputFailure | undefined {
  if (messages[0]!.role !== "user") {
    return {
      code: "validation",
      status: 400,
      message: "messages must begin with a 'user' turn.",
    };
  }

  for (let index = 1; index < messages.length; index += 1) {
    if (messages[index]!.role === messages[index - 1]!.role) {
      return {
        code: "validation",
        status: 400,
        message: `messages must alternate roles; messages[${index}] repeats '${messages[index]!.role}'.`,
      };
    }
  }

  return undefined;
}

/**
 * Bedrock refuses an unpaired tool call, and it does so after the quota unit is reserved:
 * the refund would surface as an outage and send the desktop to BYO, hiding the bug. So the
 * pairing is proven here. Runs after `validateTurnOrder`, so a user message always follows
 * an assistant one. Messages name positions only (AD-11).
 *
 * - every `tool_result` answers a `tool_use` of the assistant message right before it;
 * - every `tool_use` followed by a user message is answered there, exactly once;
 * - a trailing assistant message holds no `tool_use`, because nothing could answer it;
 * - a user message lists its `tool_result` blocks before any other block, which is what
 *   Bedrock requires.
 */
function validateToolPairing(
  messages: readonly PreparedMessage[]
): PreOutputFailure | undefined {
  for (const [index, message] of messages.entries()) {
    if (message.role === "assistant") {
      const failure = validateToolUses(messages, index);
      if (failure) return failure;
    } else {
      const failure = validateToolResults(messages, index);
      if (failure) return failure;
    }
  }
  return undefined;
}

function validateToolUses(
  messages: readonly PreparedMessage[],
  index: number
): PreOutputFailure | undefined {
  const message = messages[index]!;
  const next = messages[index + 1];
  const answered = new Set(
    next?.content.flatMap((block) =>
      block.type === "tool_result" ? [block.toolUseId] : []
    )
  );
  const seen = new Set<string>();

  for (const [blockIndex, block] of message.content.entries()) {
    if (block.type !== "tool_use") continue;
    const where = `messages[${index}].content[${blockIndex}]`;
    if (seen.has(block.toolUseId)) {
      return badBlock(`${where} repeats a tool_use_id used earlier in the same message.`);
    }
    seen.add(block.toolUseId);

    if (next === undefined) {
      return badBlock(`${where} is a tool_use in the last message, which nothing can answer.`);
    }
    if (!answered.has(block.toolUseId)) {
      return badBlock(`${where} is a tool_use that messages[${index + 1}] does not answer.`);
    }
  }
  return undefined;
}

function validateToolResults(
  messages: readonly PreparedMessage[],
  index: number
): PreOutputFailure | undefined {
  const message = messages[index]!;
  const previous = messages[index - 1];
  const asked = new Set(
    previous?.content.flatMap((block) =>
      block.type === "tool_use" ? [block.toolUseId] : []
    )
  );
  const answered = new Set<string>();
  let otherBlockSeen = false;

  for (const [blockIndex, block] of message.content.entries()) {
    if (block.type !== "tool_result") {
      otherBlockSeen = true;
      continue;
    }
    const where = `messages[${index}].content[${blockIndex}]`;
    if (otherBlockSeen) {
      return badBlock(`${where} is a tool_result after another kind of block; tool_result blocks must come first.`);
    }
    if (!asked.has(block.toolUseId)) {
      return badBlock(
        `${where} is a tool_result that answers no tool_use in the message right before it.`
      );
    }
    if (answered.has(block.toolUseId)) {
      return badBlock(`${where} answers a tool_use that an earlier block already answered.`);
    }
    answered.add(block.toolUseId);
  }
  return undefined;
}

export function validateInvokeRequest(rawBody: string | undefined): ValidationResult {
  if (rawBody === undefined || rawBody.length === 0) {
    return invalid("Request body is required.");
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(rawBody);
  } catch {
    return invalid("Request body is not valid JSON.");
  }

  if (!isPlainObject(parsed)) {
    return invalid("Request body must be a JSON object.");
  }

  const extra = unknownFields(parsed, REQUEST_FIELDS);
  if (extra.length > 0) {
    // Catches a client-supplied model id or token-limit override too: neither
    // exists in the contract, so presence is a validation error (AD-8).
    return invalid(`Request has unknown field(s): ${extra.join(", ")}.`);
  }

  const operation = parsed.operation;
  if (
    typeof operation !== "string" ||
    !OPERATIONS.includes(operation as CloudAiOperation)
  ) {
    return invalid(`operation must be one of: ${OPERATIONS.join(", ")}.`);
  }
  const typedOperation = operation as CloudAiOperation;

  const system = validateSystem(parsed.system, typedOperation);
  if (isFailure(system)) return { ok: false, failure: system };

  let tools: readonly PreparedToolSpec[] = [];
  if (parsed.tools !== undefined) {
    const result = validateTools(parsed.tools, typedOperation);
    if (isFailure(result)) return { ok: false, failure: result };
    tools = result;
  }

  const clientRequestId = parsed.client_request_id;
  if (typeof clientRequestId !== "string" || !UUID_PATTERN.test(clientRequestId)) {
    return invalid("client_request_id must be a UUID string.");
  }

  const rawMessages = parsed.messages;
  if (!Array.isArray(rawMessages) || rawMessages.length === 0) {
    return invalid("messages must be a non-empty array.");
  }

  const media: RawMedia[] = [];
  const messages: PreparedMessage[] = [];

  for (const [messageIndex, rawMessage] of rawMessages.entries()) {
    const where = `messages[${messageIndex}]`;
    if (!isPlainObject(rawMessage)) {
      return invalid(`${where} is not an object.`);
    }
    const messageExtra = unknownFields(rawMessage, ["role", "content"]);
    if (messageExtra.length > 0) {
      return invalid(`${where} has unknown field(s): ${messageExtra.join(", ")}.`);
    }
    const role = rawMessage.role;
    if (typeof role !== "string" || !ROLES.includes(role as CloudAiRole)) {
      return invalid(`${where} role must be one of: ${ROLES.join(", ")}.`);
    }
    const rawContent = rawMessage.content;
    if (!Array.isArray(rawContent) || rawContent.length === 0) {
      return invalid(`${where} content must be a non-empty array.`);
    }

    const content: PreparedContent[] = [];
    for (const [blockIndex, rawBlock] of rawContent.entries()) {
      const result = validateContentBlock(
        rawBlock,
        typedOperation,
        role as CloudAiRole,
        tools.length > 0,
        `${where}.content[${blockIndex}]`,
        media
      );
      if (isFailure(result)) return { ok: false, failure: result };
      content.push(result);
    }

    messages.push({ role: role as CloudAiRole, content });
  }

  if (typedOperation === "statement_import") {
    const failure = validateStatementImportShape(messages);
    if (failure) return { ok: false, failure };
  }

  if (typedOperation === "chat") {
    const failure = validateChatShape(messages);
    if (failure) return { ok: false, failure };
  }

  const turnOrder = validateTurnOrder(messages);
  if (turnOrder) return { ok: false, failure: turnOrder };

  const pairing = validateToolPairing(messages);
  if (pairing) return { ok: false, failure: pairing };

  const limits = OPERATION_LIMITS[typedOperation];
  const mediaBytes = media.reduce(
    (total, entry) => total + Buffer.byteLength(entry.encoded, "utf8"),
    0
  );
  const serializedBytes = Buffer.byteLength(rawBody, "utf8") - mediaBytes;
  if (serializedBytes > limits.serializedJsonBytes) {
    return tooLarge(
      `Request JSON excluding media is ${serializedBytes} bytes, over the ${limits.serializedJsonBytes}-byte ceiling for '${typedOperation}'.`
    );
  }

  return {
    ok: true,
    value: {
      operation: typedOperation,
      system,
      clientRequestId,
      messages,
      tools,
      limits,
    },
  };
}

/**
 * Canonical hosted-AI wire contract shared by the `@nixus/api-bedrock` Lambda and
 * the desktop `HostedBedrockAdapter`. Wire JSON is snake_case at the public API
 * boundary; the AWS SDK's own Converse payload naming is never part of this contract.
 *
 * Every union here is deliberately closed so that a new server-side literal cannot
 * reach a consumer without a compile error on both sides.
 */

export type CloudAiOperation =
  | "chat"
  | "statement_import"
  | "project_advice"
  | "trends_insight";

export type CloudAiImageFormat = "png" | "jpeg";

/**
 * Kept to the Bedrock-native subset the desktop offers, so a format that reaches the
 * Lambda is one the model can parse rather than one it rejects after a quota unit is spent.
 */
export type CloudAiDocumentFormat = "pdf" | "csv" | "txt" | "xls" | "xlsx";

export interface CloudAiTextContent {
  readonly type: "text";
  readonly text: string;
}

export interface CloudAiImageContent {
  readonly type: "image";
  readonly format: CloudAiImageFormat;
  readonly data_base64: string;
}

/** No client-supplied `name`: the Lambda always supplies a fixed, neutral document name. */
export interface CloudAiDocumentContent {
  readonly type: "document";
  readonly format: CloudAiDocumentFormat;
  readonly data_base64: string;
}

/**
 * A tool the model may call, offered on `chat` requests only. `name` matches
 * `^[a-zA-Z0-9_-]{1,64}$` and is unique within the request; `input_schema` is a JSON Schema
 * object whose `type` is `"object"`. The server only relays specs: tool ownership stays on
 * the desktop.
 */
export interface CloudAiToolSpec {
  readonly name: string;
  readonly description: string;
  readonly input_schema: Readonly<Record<string, unknown>>;
}

/**
 * A tool call the model made on an earlier turn, replayed in an assistant message. Accepted
 * only when the request carries `tools`. `tool_use_id` matches `^[a-zA-Z0-9_-]{1,64}$`.
 */
export interface CloudAiToolUseContent {
  readonly type: "tool_use";
  readonly tool_use_id: string;
  readonly name: string;
  readonly input: Readonly<Record<string, unknown>>;
}

/**
 * The answer to one `tool_use`, in the user message right after it. Accepted only when the
 * request carries `tools`. `text` is never empty (Bedrock refuses a blank result), and every
 * `tool_result` block comes before any other block of its message.
 */
export interface CloudAiToolResultContent {
  readonly type: "tool_result";
  readonly tool_use_id: string;
  readonly status: "success" | "error";
  readonly text: string;
}

export type CloudAiContent =
  | CloudAiTextContent
  | CloudAiImageContent
  | CloudAiDocumentContent
  | CloudAiToolUseContent
  | CloudAiToolResultContent;

export type CloudAiRole = "user" | "assistant";

export interface CloudAiMessage {
  readonly role: CloudAiRole;
  readonly content: readonly CloudAiContent[];
}

/**
 * One block of a chat system prompt. `cache` asks for the prompt up to and including this
 * block to be cached; it never picks a lifetime, because the server owns those (the first
 * cached block gets one hour, the second five minutes). Accepted for `chat` only.
 */
export interface CloudAiSystemBlock {
  readonly type: "text";
  readonly text: string;
  readonly cache?: true;
}

/**
 * `POST /v1/ai/invoke` request body. Closed: unknown top-level fields are rejected
 * server-side, and neither a model id nor a token limit exists here — those are
 * server-owned. `client_request_id` is a UUIDv4 used for tracing only, never as an
 * auth or idempotency token.
 *
 * `system` is a plain string, or blocks. A string is always valid and is what every
 * operation but `chat` sends.
 *
 * The field set is four required fields plus optional `tools`. `tools` is `chat` only and
 * holds 1-16 entries; it is REQUIRED whenever any message carries a `tool_use` or
 * `tool_result` block. A request without `tools` is answered exactly as before this field
 * existed, so an older desktop is unaffected.
 */
export interface CloudAiInvokeRequest {
  readonly operation: CloudAiOperation;
  readonly system: string | readonly CloudAiSystemBlock[];
  readonly messages: readonly CloudAiMessage[];
  readonly client_request_id: string;
  readonly tools?: readonly CloudAiToolSpec[];
}

/** `GET /v1/ai/status` response. `period` is a UTC `YYYY-MM` period key. */
export interface CloudAiStatusResponse {
  readonly premium: boolean;
  readonly monthly_request_limit: number;
  readonly charged_count: number;
  readonly period: string;
}

export type CloudAiErrorCode =
  | "validation"
  | "unauthorized"
  | "reauthentication_required"
  | "premium_required"
  | "payload_too_large"
  | "quota_exhausted"
  | "hosted_unavailable"
  | "unsupported_encoding";

/**
 * Pre-output error envelope: the only body a failure before the stream commit
 * point may return, carried alongside a real HTTP status. API Gateway's own
 * authorizer rejections are configured to emit this same shape.
 */
export interface CloudAiErrorResponse {
  readonly error: {
    readonly code: CloudAiErrorCode;
    readonly message: string;
    readonly request_id: string;
  };
}

/** Normalized stop reason: every Converse `stopReason` maps into this set, unknown ones to `other`. */
export type CloudAiStopReason =
  | "end_turn"
  | "max_tokens"
  | "stop_sequence"
  | "content_filtered"
  | "guardrail_intervened"
  | "model_context_window_exceeded"
  /** The model wants tools run. Only possible when the request carried `tools`. */
  | "tool_use"
  | "other";

/** First NDJSON frame; emitted only once `ConverseStream` reaches `messageStart`. */
export interface CloudAiMetaFrame {
  readonly type: "meta";
  readonly operation: CloudAiOperation;
  readonly request_id: string;
}

export interface CloudAiDeltaFrame {
  readonly type: "delta";
  readonly text: string;
}

export interface CloudAiEndFrame {
  readonly type: "end";
  readonly stop_reason: CloudAiStopReason;
  /** With prompt caching this counts only uncached input. */
  readonly input_tokens: number;
  readonly output_tokens: number;
  /** Observability only: never a gate and never a bill. Zero when nothing was cached. */
  readonly cache_read_input_tokens: number;
  readonly cache_write_input_tokens: number;
}

/**
 * The model started a tool call. Sent ONLY when the request carried `tools`: an older
 * desktop treats an unknown frame type as a parse error, which after `meta` is a charged
 * failure, and an older desktop never sends `tools`.
 */
export interface CloudAiToolUseStartFrame {
  readonly type: "tool_use_start";
  readonly tool_use_id: string;
  readonly name: string;
}

/**
 * A finished tool call, sent ONLY when the request carried `tools`. `input_json` is the raw
 * JSON text the model produced (`"{}"` when it produced none); the consumer parses and
 * validates it like any other model output.
 */
export interface CloudAiToolUseFrame {
  readonly type: "tool_use";
  readonly tool_use_id: string;
  readonly name: string;
  readonly input_json: string;
}

/** Terminal in-band failure; only possible after `meta` has been sent. */
export interface CloudAiErrorFrame {
  readonly type: "error";
  readonly code: CloudAiErrorCode;
  readonly message: string;
}

export type CloudAiFrame =
  | CloudAiMetaFrame
  | CloudAiDeltaFrame
  | CloudAiToolUseStartFrame
  | CloudAiToolUseFrame
  | CloudAiEndFrame
  | CloudAiErrorFrame;

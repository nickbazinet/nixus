import type { UIMessage, UIMessageChunk } from "ai";
import type { ChatActionOutcome } from "@/lib/chatActions";
import { MEMORY_TOOL, type MemoryAction, type MemoryScope } from "@/lib/chatMemory";

/**
 * The events `ai/chat_stream.rs` sends down one turn's `Channel`. snake_case because that is the
 * Rust side's IPC contract; `toUiChunks` is the only place that turns them into AI SDK chunks, so
 * an SDK change never reaches the backend.
 */
export type ChatStreamEvent =
  | { type: "turn_started"; conversation_id: number }
  | { type: "text_delta"; text: string }
  | { type: "tool_started"; call_id: string; tool: string }
  | {
      type: "tool_finished";
      call_id: string;
      tool: string;
      summary: ToolSummary;
      is_error: boolean;
    }
  | { type: "action_proposed"; call_id: string; action_type: string; preview: ActionPreview }
  /** A note was saved, rewritten or deleted. Never carries the note itself. */
  | { type: "memory_changed"; call_id: string; action: MemoryAction; scope: MemoryScope }
  | { type: "step_started" }
  | { type: "finished"; reason: FinishReason }
  | { type: "failed"; error: unknown };

/** `lookup_limit`: the answer stopped because the assistant still wanted a lookup on its last call. */
export type FinishReason = "completed" | "stopped" | "lookup_limit";

/**
 * What a proposed action will do, as values: `ai/action_preview.rs` builds it from validated
 * parameters and the database, so a card shows names (never an id) and never a label the model
 * wrote. Fields are worded with i18n keys and `cents` is formatted for the user's currency.
 */
export type PreviewField =
  | "merchant"
  | "amount"
  | "category"
  | "date"
  | "group"
  | "target"
  | "target_placeholder"
  | "account"
  | "balance"
  | "asset"
  | "value"
  | "name"
  | "institution"
  | "account_type"
  | "currency";

export type PreviewValue =
  | { type: "text"; value: string }
  | { type: "cents"; value: number }
  | { type: "date"; value: string }
  | { type: "category"; value: string }
  | { type: "account"; value: string };

export interface PreviewRow {
  field: PreviewField;
  value: PreviewValue;
}

export interface ActionPreview {
  rows: PreviewRow[];
  /** A batch lists one entry per action instead of rows of its own. */
  items: { action_type: string; rows: PreviewRow[] }[];
}

/** Where a proposal stands. Only `pending` can still be confirmed. */
export type ProposalState = "pending" | "confirmed" | "cancelled" | "failed";

/** What a tool actually ran with, as structured values the UI words and translates. */
export interface ToolSummary {
  applied: Record<string, unknown>;
  row_count: number;
  truncated: boolean;
}

export interface ChatMetadata {
  /** The user stopped the answer, so what is shown is only the part that had streamed. */
  stopped?: boolean;
  /** Set on a legacy card that has been confirmed, cancelled or passed over. */
  actionOutcome?: ChatActionOutcome;
  /** A line the app wrote after a card (its result or a cancellation), not a model answer. */
  note?: boolean;
  /** The line is the app's record of a cancelled or failed card, worded in the UI language. */
  noteKind?: "cancelled" | "failed";
  /** The answer stopped after the last permitted lookup, so what is shown may be incomplete. */
  lookupLimit?: boolean;
}

export type ChatDataParts = {
  /** Transient: tells the hook which conversation the turn belongs to. */
  conversation: { conversation_id: number };
  /** Transient: a note changed, so whatever shows the count has to read it again. */
  memory: { call_id: string };
};

export type ChatUiMessage = UIMessage<ChatMetadata, ChatDataParts>;

export function isTerminalEvent(event: ChatStreamEvent): boolean {
  return event.type === "finished" || event.type === "failed";
}

/** The mutable part of the mapping: which text part is open, so each delta lands in it. */
export interface ChunkState {
  textId: string | null;
  textCount: number;
}

export function newChunkState(): ChunkState {
  return { textId: null, textCount: 0 };
}

function closeText(state: ChunkState): UIMessageChunk[] {
  if (state.textId === null) return [];
  const id = state.textId;
  state.textId = null;
  return [{ type: "text-end", id }];
}

/**
 * One backend event as the AI SDK chunks it stands for.
 *
 * `state` is the only memory: a text part stays open across deltas and closes on whatever ends
 * it (a tool, a proposal, a new step, the turn's end), and a tool call is always a dynamic one
 * because the client declares no tools.
 */
export function toUiChunks(event: ChatStreamEvent, state: ChunkState): UIMessageChunk[] {
  switch (event.type) {
    case "turn_started":
      return [
        { type: "start" },
        {
          type: "data-conversation",
          data: { conversation_id: event.conversation_id },
          transient: true,
        },
      ];

    case "text_delta": {
      const chunks: UIMessageChunk[] = [];
      if (state.textId === null) {
        state.textCount += 1;
        state.textId = `text-${state.textCount}`;
        chunks.push({ type: "text-start", id: state.textId });
      }
      chunks.push({ type: "text-delta", id: state.textId, delta: event.text });
      return chunks;
    }

    case "tool_started":
      return [
        ...closeText(state),
        {
          type: "tool-input-available",
          toolCallId: event.call_id,
          toolName: event.tool,
          input: {},
          dynamic: true,
        },
      ];

    case "tool_finished":
      return [
        event.is_error
          ? { type: "tool-output-error", toolCallId: event.call_id, errorText: "error", dynamic: true }
          : {
              type: "tool-output-available",
              toolCallId: event.call_id,
              output: event.summary,
              dynamic: true,
            },
      ];

    /* A proposal is an approval request, not a tool that ran: the part waits in
     * `approval-requested` with the preview as its input. `sendAutomaticallyWhen` is never set on
     * the chat, so answering it is a local change plus one command, and no model call. */
    case "action_proposed":
      return [
        ...closeText(state),
        {
          type: "tool-input-available",
          toolCallId: event.call_id,
          toolName: event.action_type,
          input: event.preview,
          dynamic: true,
        },
        { type: "tool-approval-request", approvalId: event.call_id, toolCallId: event.call_id },
      ];

    /* A "Remembered" line, not a lookup: a finished tool part the message renders as its own quiet
     * line with an Undo. The transient data part is only the signal that the count changed. */
    case "memory_changed":
      return [
        ...closeText(state),
        {
          type: "tool-input-available",
          toolCallId: event.call_id,
          toolName: MEMORY_TOOL,
          input: { action: event.action, scope: event.scope },
          dynamic: true,
        },
        {
          type: "tool-output-available",
          toolCallId: event.call_id,
          output: { action: event.action, scope: event.scope, undone: false },
          dynamic: true,
        },
        { type: "data-memory", data: { call_id: event.call_id }, transient: true },
      ];

    case "step_started":
      return [...closeText(state), { type: "finish-step" }, { type: "start-step" }];

    case "finished":
      return [
        ...closeText(state),
        event.reason === "stopped"
          ? { type: "finish", messageMetadata: { stopped: true } }
          : event.reason === "lookup_limit"
            ? { type: "finish", messageMetadata: { lookupLimit: true } }
            : { type: "finish" },
      ];

    case "failed":
      return [...closeText(state), { type: "error", errorText: JSON.stringify(event.error) }];
  }
}

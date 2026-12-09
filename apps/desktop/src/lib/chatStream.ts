import type { UIMessage, UIMessageChunk } from "ai";
import type { ChatActionOutcome } from "@/lib/chatActions";

/**
 * The events `ai/chat_stream.rs` sends down one turn's `Channel`. snake_case because that is the
 * Rust side's IPC contract; `toUiChunks` is the only place that turns them into AI SDK chunks, so
 * an SDK change never reaches the backend.
 */
export type ChatStreamEvent =
  | { type: "turn_started"; conversation_id: number }
  | { type: "text_delta"; text: string }
  | { type: "action_pending" }
  | { type: "tool_started"; call_id: string; tool: string }
  | { type: "tool_finished"; call_id: string; tool: string; summary: ToolSummary }
  | { type: "step_started" }
  | { type: "finished"; reason: "completed" | "stopped" }
  | { type: "failed"; error: unknown };

/** What a tool actually ran with, as structured values the UI words and translates. */
export interface ToolSummary {
  applied: Record<string, unknown>;
  row_count: number;
  truncated: boolean;
}

export interface ChatMetadata {
  /** The user stopped the answer, so what is shown is only the part that had streamed. */
  stopped?: boolean;
  /** Set on a card that has been confirmed, cancelled or passed over. */
  actionOutcome?: ChatActionOutcome;
  /** A line the app wrote after a card (its result or a cancellation), not a model answer. */
  note?: boolean;
}

export type ChatDataParts = {
  /** Transient: tells the hook which conversation the turn belongs to. */
  conversation: { conversation_id: number };
  /** Present on a message while an action card is still streaming. */
  "action-pending": Record<string, never>;
};

export type ChatUiMessage = UIMessage<ChatMetadata, ChatDataParts>;

export const ACTION_PENDING_PART = "data-action-pending";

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
 * it (a tool, a new step, the turn's end), and a tool call is always a dynamic one because the
 * client declares no tools.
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

    case "action_pending":
      return [{ type: ACTION_PENDING_PART, id: "action", data: {} }];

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
        {
          type: "tool-output-available",
          toolCallId: event.call_id,
          output: event.summary,
          dynamic: true,
        },
      ];

    case "step_started":
      return [...closeText(state), { type: "finish-step" }, { type: "start-step" }];

    case "finished":
      return [
        ...closeText(state),
        event.reason === "stopped"
          ? { type: "finish", messageMetadata: { stopped: true } }
          : { type: "finish" },
      ];

    case "failed":
      return [...closeText(state), { type: "error", errorText: JSON.stringify(event.error) }];
  }
}

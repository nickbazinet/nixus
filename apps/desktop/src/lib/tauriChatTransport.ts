import { Channel, invoke } from "@tauri-apps/api/core";
import type { ChatRequestOptions, ChatTransport, UIMessageChunk } from "ai";
import {
  isTerminalEvent,
  newChunkState,
  toUiChunks,
  type ChatStreamEvent,
  type ChatUiMessage,
} from "@/lib/chatStream";

export interface ChatTurnResult {
  conversation_id: number;
  user_message_id: number;
}

/** What one turn asks of the backend. `send` stores a new message; the others re-run the last one. */
export type ChatTurnRequest =
  | {
      mode: "send";
      message: string;
      conversationId: number | null;
      agentId: string;
      attachmentPath: string | null;
    }
  | {
      mode: "retry" | "regenerate";
      conversationId: number;
      agentId: string;
      attachmentPath: string | null;
    };

/** The body `useAgentChat` attaches to a request; the transport reads it back as a turn. */
export interface ChatRequestBody {
  mode: ChatTurnRequest["mode"];
  agent_id: string;
  conversation_id: number | null;
  attachment_path: string | null;
}

/** How long a rejected turn waits for its own terminal event before the rejection speaks. */
const TERMINAL_GRACE_MS = 50;

function commandArgs(request: ChatTurnRequest, turnId: string, channel: Channel<ChatStreamEvent>) {
  const base = {
    turn_id: turnId,
    agent_id: request.agentId,
    attachment_path: request.attachmentPath,
    on_event: channel,
  };
  if (request.mode === "send") {
    return {
      command: "send_chat_message",
      args: { ...base, message: request.message, conversation_id: request.conversationId },
    };
  }
  return {
    command: request.mode === "retry" ? "retry_chat_turn" : "regenerate_chat_turn",
    args: { ...base, conversation_id: request.conversationId },
  };
}

/**
 * Runs one chat turn and hands every event of it to `onEvent`, in order.
 *
 * The lower-level half of the transport, shared by `TauriChatTransport` and the Home composer,
 * which keeps its own message model. Each call owns a fresh `Channel`, so a turn can never hear
 * another turn's events. Aborting asks the backend to stop the turn and does not tear the channel
 * down: the backend still sends the terminal event.
 *
 * Resolves with the command's result, or `null` when the turn was aborted before it started.
 * Rejects with the command's own error, which `onEvent` has also received as a `failed` event.
 */
export async function streamChatTurn(
  request: ChatTurnRequest,
  onEvent: (event: ChatStreamEvent) => void,
  signal?: AbortSignal
): Promise<ChatTurnResult | null> {
  if (signal?.aborted) return null;

  const turnId = crypto.randomUUID();
  const channel = new Channel<ChatStreamEvent>();
  channel.onmessage = onEvent;

  const { command, args } = commandArgs(request, turnId, channel);
  const stop = () => {
    void invoke("cancel_chat_turn", { turn_id: turnId }).catch(() => {});
  };
  signal?.addEventListener("abort", stop, { once: true });

  try {
    return await invoke<ChatTurnResult>(command, args);
  } finally {
    signal?.removeEventListener("abort", stop);
  }
}

function textOf(message: ChatUiMessage | undefined): string {
  if (!message) return "";
  return message.parts.map((part) => (part.type === "text" ? part.text : "")).join("");
}

function turnFromBody(
  body: ChatRequestBody,
  trigger: "submit-message" | "regenerate-message",
  messages: ChatUiMessage[]
): ChatTurnRequest {
  const attachmentPath = body.attachment_path ?? null;
  if (trigger === "submit-message") {
    return {
      mode: "send",
      message: textOf(messages[messages.length - 1]),
      conversationId: body.conversation_id,
      agentId: body.agent_id,
      attachmentPath,
    };
  }
  if (body.conversation_id === null) {
    throw new Error("Only a conversation that exists can be run again");
  }
  return {
    mode: body.mode === "retry" ? "retry" : "regenerate",
    conversationId: body.conversation_id,
    agentId: body.agent_id,
    attachmentPath,
  };
}

/**
 * Feeds `useChat` from the Rust turn loop. The browser never calls a model: it sends the new
 * message text and the backend rebuilds the history from SQLite, so the message list `useChat`
 * holds is for display only and is never sent.
 */
export class TauriChatTransport implements ChatTransport<ChatUiMessage> {
  /**
   * The previous turn's command, settled. A Stop returns before the backend has saved the partial
   * answer, and the next turn must not store its question ahead of it.
   */
  private previous: Promise<unknown> = Promise.resolve();

  async sendMessages({
    trigger,
    messages,
    abortSignal,
    body,
  }: {
    trigger: "submit-message" | "regenerate-message";
    messages: ChatUiMessage[];
    abortSignal: AbortSignal | undefined;
  } & ChatRequestOptions): Promise<ReadableStream<UIMessageChunk>> {
    await this.previous;

    const request = turnFromBody(body as ChatRequestBody, trigger, messages);
    const state = newChunkState();
    const own = new AbortController();
    const abort = () => own.abort();
    abortSignal?.addEventListener("abort", abort, { once: true });

    let done = false;
    const close = (controller: ReadableStreamDefaultController<UIMessageChunk>) => {
      if (done) return;
      done = true;
      abortSignal?.removeEventListener("abort", abort);
      controller.close();
    };

    return new ReadableStream<UIMessageChunk>({
      start: (controller) => {
        const onEvent = (event: ChatStreamEvent) => {
          if (done) return;
          for (const chunk of toUiChunks(event, state)) controller.enqueue(chunk);
          if (isTerminalEvent(event)) close(controller);
        };

        const turn = streamChatTurn(request, onEvent, own.signal);
        this.previous = turn.catch(() => {});

        // The terminal event normally closes the stream first. These only matter when the command
        // settles without one, which is a rejection raised before the turn could report itself.
        turn.then(
          () => setTimeout(() => close(controller), TERMINAL_GRACE_MS),
          (error: unknown) =>
            setTimeout(() => {
              if (done) return;
              for (const chunk of toUiChunks({ type: "failed", error }, state)) {
                controller.enqueue(chunk);
              }
              close(controller);
            }, TERMINAL_GRACE_MS)
        );
      },
      cancel: () => {
        done = true;
        abortSignal?.removeEventListener("abort", abort);
        own.abort();
      },
    });
  }

  async reconnectToStream(): Promise<ReadableStream<UIMessageChunk> | null> {
    return null;
  }
}

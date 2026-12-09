import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useQueryClient } from "@tanstack/react-query";
import { useChat } from "@ai-sdk/react";
import { isTextUIPart } from "ai";
import { useTranslation } from "react-i18next";
import { parseActionFromContent, type ActionPayload } from "@/components/chat/ActionCard";
import { queryKeys } from "@/lib/constants";
import {
  chatActionInvalidationKeys,
  inferChatActionOutcomes,
  type ChatActionOutcome,
} from "@/lib/chatActions";
import { narrowChatError, type ChatError } from "@/lib/chatError";
import type { ChatUiMessage, ToolSummary } from "@/lib/chatStream";
import {
  TauriChatTransport,
  type ChatRequestBody,
  type ChatTurnRequest,
} from "@/lib/tauriChatTransport";

export type { ChatError } from "@/lib/chatError";

/**
 * A file selected for the next message. Lives only here and in the composer's React
 * state: nothing about it is persisted, so a reopened conversation has no trace of it.
 */
export interface ChatAttachment {
  readonly path: string;
  readonly name: string;
}

interface StoredChatMessage {
  id: number;
  role: "user" | "assistant";
  content: string;
  /** The lookups that led to this answer, rebuilt by the backend from the stored exchange. */
  tool_steps?: { tool: string; summary: ToolSummary }[];
}

interface UseAgentChatOptions {
  agentId: string;
  initialConversationId?: number;
}

function textMessage(
  id: string,
  role: "user" | "assistant",
  text: string,
  actionOutcome?: ChatActionOutcome,
  toolSteps: NonNullable<StoredChatMessage["tool_steps"]> = []
): ChatUiMessage {
  return {
    id,
    role,
    parts: [
      ...toolSteps.map((step, index): ChatUiMessage["parts"][number] => ({
        type: "dynamic-tool",
        toolName: step.tool,
        toolCallId: `${id}-tool-${index}`,
        state: "output-available",
        input: {},
        output: step.summary,
      })),
      { type: "text", text, state: "done" },
    ],
    ...(actionOutcome ? { metadata: { actionOutcome } } : {}),
  };
}

/** Stored rows as messages, with each settled card collapsed to what became of it. */
export function historyToUiMessages(history: readonly StoredChatMessage[]): ChatUiMessage[] {
  const outcomes = inferChatActionOutcomes(
    history,
    (content) => parseActionFromContent(content) !== null
  );
  return history.map((row, index) =>
    textMessage(`db-${row.id}`, row.role, row.content, outcomes.get(index), row.tool_steps)
  );
}

function hasContent(message: ChatUiMessage): boolean {
  return message.parts.some(
    (part) => (isTextUIPart(part) ? part.text !== "" : part.type !== "step-start")
  );
}

/** An assistant message that never produced anything is not a turn the user should see. */
function withoutEmptyAssistant(messages: ChatUiMessage[]): ChatUiMessage[] {
  const last = messages[messages.length - 1];
  return last?.role === "assistant" && !hasContent(last) ? messages.slice(0, -1) : messages;
}

/** Drops the exchange the backend refused to take, so the transcript matches the conversation. */
function withoutLastExchange(messages: ChatUiMessage[]): ChatUiMessage[] {
  const kept = withoutEmptyAssistant(messages);
  return kept[kept.length - 1]?.role === "user" ? kept.slice(0, -1) : kept;
}

/**
 * Drives one chat conversation: the AI SDK's `useChat` state machine fed by the Rust turn loop.
 * The browser never calls a model — `TauriChatTransport` sends the new message text and Rust
 * rebuilds the history from SQLite.
 */
export function useAgentChat({ agentId, initialConversationId }: UseAgentChatOptions) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [transport] = useState(() => new TauriChatTransport());
  const [chatId] = useState(() => crypto.randomUUID());
  const [conversationId, setConversationId] = useState<number | null>(
    initialConversationId ?? null
  );
  const [chatError, setChatError] = useState<ChatError | null>(null);
  const [loading, setLoading] = useState(false);

  // `useChat` keeps the callbacks it was created with, so they read what changes through refs.
  const conversationIdRef = useRef(conversationId);
  conversationIdRef.current = conversationId;
  const agentIdRef = useRef(agentId);
  agentIdRef.current = agentId;
  const handlers = useRef<{
    onConversation: (id: number) => void;
    onError: (error: Error) => void;
    onAbort: (messageId: string) => void;
  }>({ onConversation: () => {}, onError: () => {}, onAbort: () => {} });

  const chat = useChat<ChatUiMessage>({
    id: chatId,
    transport,
    onData: (part) => {
      if (part.type === "data-conversation") {
        handlers.current.onConversation(part.data.conversation_id);
      }
    },
    onError: (error) => handlers.current.onError(error),
    onFinish: ({ isAbort, message }) => {
      if (isAbort) handlers.current.onAbort(message.id);
    },
  });
  const {
    messages,
    setMessages,
    status,
    sendMessage: submit,
    regenerate: runAgain,
    stop: halt,
  } = chat;
  const streaming = status === "submitted" || status === "streaming";

  handlers.current = {
    onConversation: (id) => {
      const isNew = conversationIdRef.current === null;
      conversationIdRef.current = id;
      setConversationId(id);
      if (isNew) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.chatConversations(agentId) });
      }
    },
    onError: (error) => {
      const narrowed = narrowChatError(error);
      setChatError(narrowed);
      setMessages((prev) =>
        narrowed.type === "attachment" ? withoutLastExchange(prev) : withoutEmptyAssistant(prev)
      );
    },
    onAbort: (messageId) => {
      setMessages((prev) =>
        prev.map((message) =>
          message.id === messageId
            ? { ...message, metadata: { ...message.metadata, stopped: true } }
            : message
        )
      );
    },
  };

  // Load existing messages when resuming a conversation
  useEffect(() => {
    if (!initialConversationId) return;
    let cancelled = false;
    setLoading(true);
    invoke<StoredChatMessage[]>("get_chat_messages", { conversation_id: initialConversationId })
      .then((history) => {
        if (!cancelled) setMessages(historyToUiMessages(history));
      })
      .catch((error: unknown) => {
        if (!cancelled) setChatError(narrowChatError(error));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // `setMessages` is not stable across renders; the conversation is what this load is about.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialConversationId]);

  const bodyFor = useCallback(
    (mode: ChatTurnRequest["mode"], attachment?: ChatAttachment): ChatRequestBody => ({
      mode,
      agent_id: agentIdRef.current,
      conversation_id: conversationIdRef.current,
      attachment_path: attachment?.path ?? null,
    }),
    []
  );

  const sendMessage = useCallback(
    (text: string, attachment?: ChatAttachment) => {
      if (!text.trim() || streaming) return;
      setChatError(null);
      void submit({ text }, { body: bodyFor("send", attachment) });
    },
    [submit, streaming, bodyFor]
  );

  /**
   * Runs the last question again after a turn that produced no answer. A question that never
   * reached the backend (no conversation yet) is sent as new instead: there is nothing stored to
   * re-run.
   */
  const retry = useCallback(
    (attachment?: ChatAttachment) => {
      if (streaming) return;
      setChatError(null);

      const question = messages[messages.length - 1]?.role === "user" ? messages[messages.length - 1] : undefined;
      if (conversationIdRef.current === null && question) {
        void submit(
          { text: question.parts.filter(isTextUIPart).map((part) => part.text).join(""), messageId: question.id },
          { body: bodyFor("send", attachment) }
        );
        return;
      }
      void runAgain({ body: bodyFor("retry", attachment) });
    },
    [messages, submit, runAgain, streaming, bodyFor]
  );

  /** Replaces the last answer with a fresh one to the same question. */
  const regenerate = useCallback(
    (attachment?: ChatAttachment) => {
      if (streaming) return;
      setChatError(null);
      void runAgain({ body: bodyFor("regenerate", attachment) });
    },
    [runAgain, streaming, bodyFor]
  );

  const stop = useCallback(() => {
    void halt();
  }, [halt]);

  const last = messages[messages.length - 1];
  const beforeLast = messages[messages.length - 2];
  const settled = !streaming && !loading && conversationId !== null;
  /** The last turn has no saved answer: it failed, or it was stopped before any text. */
  const canRetry =
    !streaming && !loading && (last?.role === "user" || chatError?.recoverable === true);
  /**
   * One answer after the last question. A second assistant message is a card's own note, and the
   * backend refuses to delete an answer that has been acted on.
   */
  const canRegenerate =
    settled && last?.role === "assistant" && beforeLast?.role === "user" && hasContent(last);

  const markCard = (messageId: string, outcome: ChatActionOutcome) =>
    setMessages((prev) =>
      prev.map((message) =>
        message.id === messageId
          ? { ...message, metadata: { ...message.metadata, actionOutcome: outcome } }
          : message
      )
    );

  const failureNote = (error: unknown) => {
    const message = (error as { message?: string } | null)?.message;
    return textMessage(
      crypto.randomUUID(),
      "assistant",
      t("chat.actionFailed", { message: message ?? t("chat.actionFailedFallback") })
    );
  };

  const confirmAction = useCallback(
    async (messageId: string, payload: ActionPayload) => {
      try {
        const result = await invoke<{ message: string }>("execute_chat_action", {
          action_type: payload.action_type,
          params: payload.params,
          conversation_id: conversationId ?? 0,
        });

        markCard(messageId, "confirmed");
        setMessages((prev) => [...prev, textMessage(crypto.randomUUID(), "assistant", result.message)]);

        for (const key of chatActionInvalidationKeys(payload.action_type)) {
          void queryClient.invalidateQueries({ queryKey: key });
        }
      } catch (err: unknown) {
        setMessages((prev) => [...prev, failureNote(err)]);
      }
    },
    // `markCard` and `failureNote` close over only stable setters and `t`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversationId, queryClient, t]
  );

  /* Persisted, not just local: the command writes the fixed server-side note the model reads next
   * turn, which is what stops it re-proposing the identical card. It accepts only conversation and
   * action type — no caller text can reach the transcript the model treats as instruction. Marked
   * handled before the await so the user's intent holds even if persistence fails. */
  const cancelAction = useCallback(
    async (messageId: string, payload: ActionPayload) => {
      markCard(messageId, "cancelled");
      setMessages((prev) => [
        ...prev,
        textMessage(crypto.randomUUID(), "assistant", t("chat.actionCancelled")),
      ]);

      try {
        await invoke("record_chat_action_cancelled", {
          conversation_id: conversationId ?? 0,
          action_type: payload.action_type,
        });
      } catch (err: unknown) {
        setMessages((prev) => [...prev, failureNote(err)]);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversationId, t]
  );

  return {
    messages,
    streaming,
    loading,
    chatError,
    setChatError,
    sendMessage,
    stop,
    retry,
    regenerate,
    canRetry,
    canRegenerate,
    confirmAction,
    cancelAction,
  };
}

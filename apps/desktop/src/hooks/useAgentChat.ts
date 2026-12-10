import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useQueryClient } from "@tanstack/react-query";
import { useChat } from "@ai-sdk/react";
import { isDynamicToolUIPart, isTextUIPart } from "ai";
import { useTranslation } from "react-i18next";
import { parseActionFromContent, type ActionPayload } from "@/components/chat/ActionCard";
import { queryKeys } from "@/lib/constants";
import {
  chatActionInvalidationKeys,
  inferChatActionOutcomes,
  isChatActionType,
  type ChatActionOutcome,
} from "@/lib/chatActions";
import { narrowChatError, type ChatError } from "@/lib/chatError";
import {
  isMemoryPart,
  memoryOutput,
  memoryPart,
  type MemoryAction,
  type MemoryScope,
} from "@/lib/chatMemory";
import { proposalPart, type DynamicToolPart } from "@/lib/chatProposal";
import type {
  ActionPreview,
  ChatUiMessage,
  ProposalState,
  ToolSummary,
} from "@/lib/chatStream";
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

/** One part of a stored message, as `get_chat_transcript` rebuilds it from the stored rows. */
export type TranscriptPart =
  | { type: "text"; text: string }
  | { type: "tool"; call_id: string; tool: string; summary: ToolSummary; is_error: boolean }
  | {
      type: "proposal";
      call_id: string;
      action_type: string;
      preview: ActionPreview | null;
      state: ProposalState;
    }
  | { type: "memory"; call_id: string; action: MemoryAction; scope: MemoryScope; undone: boolean }
  | { type: "lookup_limit" };

export interface TranscriptMessage {
  id: number;
  role: "user" | "assistant";
  parts: TranscriptPart[];
  /** The line the app wrote after a card was acted on. */
  note?: ProposalState;
}

interface UseAgentChatOptions {
  agentId: string;
  initialConversationId?: number;
}

type MessagePart = ChatUiMessage["parts"][number];

function textMessage(
  id: string,
  role: "user" | "assistant",
  text: string,
  metadata?: ChatUiMessage["metadata"]
): ChatUiMessage {
  return {
    id,
    role,
    parts: [{ type: "text", text, state: "done" }],
    ...(metadata ? { metadata } : {}),
  };
}

function partFromTranscript(part: TranscriptPart): MessagePart | null {
  switch (part.type) {
    case "text":
      return { type: "text", text: part.text, state: "done" };
    case "tool":
      return part.is_error
        ? {
            type: "dynamic-tool",
            toolName: part.tool,
            toolCallId: part.call_id,
            state: "output-error",
            input: {},
            errorText: "error",
          }
        : {
            type: "dynamic-tool",
            toolName: part.tool,
            toolCallId: part.call_id,
            state: "output-available",
            input: {},
            output: part.summary,
          };
    case "proposal":
      return proposalPart(part.call_id, part.action_type, part.preview, part.state);
    case "memory":
      return memoryPart(part.call_id, part.action, part.scope, part.undone);
    case "lookup_limit":
      return null;
  }
}

/**
 * The stored conversation as messages, parts and all, so a reloaded conversation shows the same
 * lookups, cards and notes the live one did. A card from before native tools is still plain text
 * with a fence in it, and the next row decides how it ended.
 */
export function transcriptToUiMessages(transcript: readonly TranscriptMessage[]): ChatUiMessage[] {
  const plainText = (message: TranscriptMessage) =>
    message.parts.map((part) => (part.type === "text" ? part.text : "")).join("");

  const outcomes = inferChatActionOutcomes(
    transcript.map((message) => ({ role: message.role, content: plainText(message) })),
    (content) => parseActionFromContent(content) !== null
  );

  return transcript.map((message, index): ChatUiMessage => {
    const metadata: NonNullable<ChatUiMessage["metadata"]> = {};
    const outcome = outcomes.get(index);
    if (outcome) metadata.actionOutcome = outcome;
    if (message.note === "cancelled" || message.note === "failed") metadata.noteKind = message.note;
    if (message.note) metadata.note = true;
    if (message.parts.some((part) => part.type === "lookup_limit")) metadata.lookupLimit = true;

    return {
      id: `db-${message.id}`,
      role: message.role,
      parts: message.parts.flatMap((part) => partFromTranscript(part) ?? []),
      ...(Object.keys(metadata).length > 0 ? { metadata } : {}),
    };
  });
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
    onMemory: () => void;
    onError: (error: Error) => void;
    onAbort: (messageId: string) => void;
  }>({ onConversation: () => {}, onMemory: () => {}, onError: () => {}, onAbort: () => {} });

  const chat = useChat<ChatUiMessage>({
    id: chatId,
    transport,
    onData: (part) => {
      if (part.type === "data-conversation") {
        handlers.current.onConversation(part.data.conversation_id);
      }
      if (part.type === "data-memory") handlers.current.onMemory();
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
    onMemory: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.aiMemoryStatus });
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
    invoke<TranscriptMessage[]>("get_chat_transcript", { conversation_id: initialConversationId })
      .then((transcript) => {
        if (!cancelled) setMessages(transcriptToUiMessages(transcript));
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

  /** One proposal's part, changed in place wherever it sits. */
  const setProposal = (callId: string, change: (part: DynamicToolPart) => DynamicToolPart) =>
    setMessages((prev) =>
      prev.map((message) => ({
        ...message,
        parts: message.parts.map((part) =>
          isDynamicToolUIPart(part) && part.toolCallId === callId ? change(part) : part
        ),
      }))
    );

  const previewOfPart = (part: DynamicToolPart): ActionPreview | null =>
    (part.input as ActionPreview | null | undefined) ?? null;

  /**
   * Confirms a proposal by its id. The command is handed the id and nothing else: Rust runs the
   * parameters it stored when it checked the proposal, so a card can only do what it showed. No
   * model call follows; the line the app writes is the answer.
   */
  const confirmProposal = useCallback(
    async (callId: string, actionType: string) => {
      setProposal(callId, (part) => ({
        type: "dynamic-tool",
        toolName: part.toolName,
        toolCallId: callId,
        state: "approval-responded",
        input: part.input,
        approval: { id: callId, approved: true },
      }));
      try {
        const result = await invoke<{ message: string }>("execute_chat_action", {
          conversation_id: conversationId ?? 0,
          tool_use_id: callId,
        });

        setProposal(callId, (part) =>
          proposalPart(callId, actionType, previewOfPart(part), "confirmed")
        );
        setMessages((prev) => [
          ...prev,
          textMessage(crypto.randomUUID(), "assistant", result.message, { note: true }),
        ]);

        if (isChatActionType(actionType)) {
          for (const key of chatActionInvalidationKeys(actionType)) {
            void queryClient.invalidateQueries({ queryKey: key });
          }
        }
      } catch (err: unknown) {
        setProposal(callId, (part) =>
          proposalPart(callId, actionType, previewOfPart(part), "failed")
        );
        setMessages((prev) => [...prev, failureNote(err)]);
      }
    },
    // `setProposal`, `failureNote` close over stable setters and `t`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversationId, queryClient, t]
  );

  /* Marked cancelled before the await, so the user's decision holds even if recording it fails.
   * The command writes the fixed line the model reads next turn, which is what stops it proposing
   * the same card again. */
  const cancelProposal = useCallback(
    async (callId: string, actionType: string) => {
      setProposal(callId, (part) =>
        proposalPart(callId, actionType, previewOfPart(part), "cancelled")
      );
      setMessages((prev) => [
        ...prev,
        textMessage(crypto.randomUUID(), "assistant", t("chat.actionCancelled"), { note: true }),
      ]);

      try {
        await invoke("record_chat_action_cancelled", {
          conversation_id: conversationId ?? 0,
          tool_use_id: callId,
        });
      } catch (err: unknown) {
        setMessages((prev) => [...prev, failureNote(err)]);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversationId, t]
  );

  /**
   * Reverts one saved, changed or forgotten note. The command is handed the call's id and nothing
   * else: Rust reads what the change was from the row that recorded it. It rejects when the change
   * can't be undone any more, and the line decides how to say so.
   */
  const undoMemory = useCallback(
    async (callId: string) => {
      await invoke("undo_ai_memory_change", {
        conversation_id: conversationId ?? 0,
        tool_use_id: callId,
      });

      setMessages((prev) =>
        prev.map((message) => ({
          ...message,
          parts: message.parts.map((part) => {
            if (!isDynamicToolUIPart(part) || !isMemoryPart(part) || part.toolCallId !== callId) {
              return part;
            }
            const output = memoryOutput(part);
            return output ? memoryPart(callId, output.action, output.scope, true) : part;
          }),
        }))
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.aiMemoryStatus });
    },
    // `setMessages` is not stable across renders; the conversation is what this acts on.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversationId, queryClient]
  );

  /** A card from before native tools, confirmed the old way: by the type and params it carried. */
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
    confirmProposal,
    cancelProposal,
    undoMemory,
  };
}

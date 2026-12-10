import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, RefreshCw } from "lucide-react";
import { isDynamicToolUIPart, isTextUIPart, type DynamicToolUIPart } from "ai";
import {
  Message,
  MessageAction,
  MessageActions,
  MessageContent,
  MessageResponse,
} from "@/components/ai-elements/message";
import { Shimmer } from "@/components/ai-elements/shimmer";
import { ProposalCard } from "@/components/chat/ProposalCard";
import { isChatActionType } from "@/lib/chatActions";
import { isMemoryPart } from "@/lib/chatMemory";
import { MemoryNote } from "@/components/chat/MemoryNote";
import {
  ActionCard,
  parseActionFromContent,
  stripActionFence,
  useActionCardCopy,
  type ActionPayload,
} from "@/components/chat/ActionCard";
import { ToolGroup } from "@/components/chat/ToolGroup";
import { useSentenceAnnouncement } from "@/components/chat/useSentenceAnnouncement";
import { markdownToPlainText } from "@/lib/markdownText";
import type { ChatUiMessage } from "@/lib/chatStream";

interface ChatMessageProps {
  message: ChatUiMessage;
  /** The model is still producing this message. */
  streaming?: boolean;
  /** Copy and Regenerate under the answer. The floating bar shows neither. */
  showActions?: boolean;
  onRegenerate?: () => void;
  /** A legacy card, from a conversation that predates native tools. */
  onConfirm?: (payload: ActionPayload) => void;
  onCancel?: (payload: ActionPayload) => void;
  /** A proposal, confirmed or cancelled by its id: the webview never sends its parameters. */
  onConfirmProposal?: (callId: string, actionType: string) => void;
  onCancelProposal?: (callId: string, actionType: string) => void;
  /** Reverts a "Remembered" line by its call id. */
  onUndoMemory?: (callId: string) => Promise<void>;
}

const COPIED_FOR_MS = 2000;

type RenderedPart =
  | { kind: "part"; part: MessagePart; index: number }
  | { kind: "tools"; parts: DynamicToolUIPart[] };

/** A note the assistant saved is its own quiet line, neither a lookup to group nor a card to answer. */
function isLookup(part: MessagePart): part is DynamicToolUIPart {
  return isDynamicToolUIPart(part) && !isProposal(part) && !isMemoryPart(part);
}

/** Consecutive lookups become one group, so six searches read as one quiet line, not six boxes. */
function groupLookups(parts: readonly MessagePart[]): RenderedPart[] {
  const out: RenderedPart[] = [];
  parts.forEach((part, index) => {
    if (isLookup(part)) {
      const last = out[out.length - 1];
      if (last?.kind === "tools") last.parts.push(part);
      else out.push({ kind: "tools", parts: [part] });
    } else {
      out.push({ kind: "part", part, index });
    }
  });
  return out;
}

/** A proposal is the one kind of tool part that is a card to answer rather than a step to read. */
type MessagePart = ChatUiMessage["parts"][number];

function isProposal(part: MessagePart): boolean {
  return isDynamicToolUIPart(part) && isChatActionType(part.toolName);
}

/** Writes the answer to the clipboard and says so for a moment, in text a screen reader gets too. */
function useCopy(text: string) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      return;
    }
    setCopied(true);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setCopied(false), COPIED_FOR_MS);
  };

  return { copied, copy };
}

export function ChatMessage({
  message,
  streaming = false,
  showActions = false,
  onRegenerate,
  onConfirm,
  onCancel,
  onConfirmProposal,
  onCancelProposal,
  onUndoMemory,
}: ChatMessageProps) {
  const { t } = useTranslation();
  const isUser = message.role === "user";

  const noteKind = message.metadata?.noteKind;
  const text = useMemo(
    () =>
      noteKind === "cancelled"
        ? t("chat.actionCancelled")
        : noteKind === "failed"
          ? t("chat.actionFailed", { message: t("chat.actionFailedFallback") })
          : message.parts
              .filter(isTextUIPart)
              .map((part) => part.text)
              .join(""),
    [message.parts, noteKind, t]
  );
  const action = useMemo(() => (isUser ? null : parseActionFromContent(text)), [isUser, text]);
  const card = useActionCardCopy(action);
  const outcome = message.metadata?.actionOutcome;
  const copyText = stripActionFence(text);

  const announcement = useSentenceAnnouncement(
    markdownToPlainText(copyText),
    !isUser,
    streaming
  );
  const { copied, copy } = useCopy(copyText);

  if (isUser) {
    return (
      <Message from="user">
        <MessageContent from="user" className="break-words whitespace-pre-wrap">
          {text}
        </MessageContent>
      </Message>
    );
  }

  const rendered = groupLookups(message.parts);
  const lastPart = message.parts[message.parts.length - 1];
  const waiting =
    streaming &&
    (lastPart === undefined ||
      // A lookup still running shimmers in its own line; between lookups the assistant is thinking.
      (isLookup(lastPart) &&
        lastPart.state !== "input-streaming" &&
        lastPart.state !== "input-available") ||
      lastPart.type === "step-start" ||
      (isTextUIPart(lastPart) && lastPart.text === ""));

  // A card brings its own chrome, so the bubble around it drops to nothing. A message that is
  // only a proposal (no words of its own) is exactly that.
  const proposalOnly =
    message.parts.some(isProposal) &&
    !message.parts.some((part) => isTextUIPart(part) && part.text !== "");
  const ownChrome = (action !== null && card !== null && !outcome) || proposalOnly;
  const settled = !streaming && copyText !== "";
  const actionsShown = showActions && settled;
  // A saved note is an icon with the answer's other actions. Where those are not shown (the
  // floating bar, an answer with no text) it sits on a row of its own.
  const memoryNotes = message.parts.filter(
    (part): part is DynamicToolUIPart => isDynamicToolUIPart(part) && isMemoryPart(part)
  );
  const notes = memoryNotes.map((part) => (
    <MemoryNote key={part.toolCallId} part={part} onUndo={onUndoMemory} />
  ));

  return (
    <Message from="assistant">
      <MessageContent from="assistant" bare={ownChrome}>
        <p className="sr-only" aria-live="polite" data-testid="chat-live-region">
          {announcement}
        </p>

        {rendered.map((item) => {
          if (item.kind === "tools") {
            return <ToolGroup key={item.parts[0].toolCallId} parts={item.parts} />;
          }
          const { part, index } = item;
          if (isMemoryPart(part)) return null;
          if (isDynamicToolUIPart(part)) {
            return (
              <ProposalCard
                key={part.toolCallId}
                part={part}
                onConfirm={onConfirmProposal}
                onCancel={onCancelProposal}
              />
            );
          }
          if (isTextUIPart(part) && !action && part.text !== "") {
            const shown = noteKind ? text : part.text;
            // Words written before a lookup are the assistant narrating, not the answer: quieter.
            const narration = message.parts
              .slice(index + 1)
              .some((later) => isDynamicToolUIPart(later) && !isMemoryPart(later));
            return (
              <div key={index} className={narration ? "text-ink-dim" : undefined}>
                <MessageResponse isAnimating={streaming && index === message.parts.length - 1}>
                  {shown}
                </MessageResponse>
              </div>
            );
          }
          return null;
        })}

        {action && card && (
          <ActionCard
            payload={action}
            copy={card}
            handled={outcome !== undefined}
            outcome={outcome}
            onConfirm={onConfirm}
            onCancel={onCancel}
          />
        )}

        {waiting && (
          <div role="status" aria-label={t("chat.thinking")} data-testid="thinking-indicator">
            <Shimmer className="text-caption">{t("chat.thinking")}</Shimmer>
          </div>
        )}

        {message.metadata?.lookupLimit && (
          <p className="text-caption text-ink-faint" data-testid="chat-lookup-limit">
            {t("chat.lookupLimitReached")}
          </p>
        )}

        {message.metadata?.stopped && (
          <p className="text-caption text-ink-faint" data-testid="chat-stopped">
            {t("chat.stopped")}
          </p>
        )}

        {!actionsShown && notes.length > 0 && <div className="-ml-1.5 flex gap-1">{notes}</div>}

        {actionsShown && (
          <MessageActions className="-ml-1.5 mt-0.5">
            <MessageAction
              label={copied ? t("chat.copied") : t("chat.copy")}
              onClick={() => void copy()}
              data-testid="chat-copy"
            >
              {copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
            </MessageAction>
            {onRegenerate && (
              <MessageAction
                label={t("chat.regenerate")}
                onClick={onRegenerate}
                data-testid="chat-regenerate"
              >
                <RefreshCw aria-hidden="true" />
              </MessageAction>
            )}
            {notes}
          </MessageActions>
        )}
      </MessageContent>
    </Message>
  );
}

/**
 * The assistant's row while nothing of its answer exists yet. The AI SDK only creates the assistant
 * message once its first content arrives, so between sending and that first token the transcript
 * would end on the user's own message with nothing to say the model is working.
 */
export function ThinkingMessage() {
  const { t } = useTranslation();
  return (
    <Message from="assistant">
      <MessageContent from="assistant">
        <div role="status" aria-label={t("chat.thinking")} data-testid="thinking-indicator">
          <Shimmer className="text-caption">{t("chat.thinking")}</Shimmer>
        </div>
      </MessageContent>
    </Message>
  );
}

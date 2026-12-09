import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, RefreshCw } from "lucide-react";
import { isDynamicToolUIPart, isTextUIPart } from "ai";
import {
  Message,
  MessageAction,
  MessageActions,
  MessageContent,
  MessageResponse,
} from "@/components/ai-elements/message";
import { Shimmer } from "@/components/ai-elements/shimmer";
import {
  ActionCard,
  parseActionFromContent,
  stripActionFence,
  useActionCardCopy,
  type ActionPayload,
} from "@/components/chat/ActionCard";
import { ToolStep } from "@/components/chat/ToolStep";
import { useSentenceAnnouncement } from "@/components/chat/useSentenceAnnouncement";
import { markdownToPlainText } from "@/lib/markdownText";
import { ACTION_PENDING_PART, type ChatUiMessage } from "@/lib/chatStream";

interface ChatMessageProps {
  message: ChatUiMessage;
  /** The model is still producing this message. */
  streaming?: boolean;
  /** Copy and Regenerate under the answer. The floating bar shows neither. */
  showActions?: boolean;
  onRegenerate?: () => void;
  onConfirm?: (payload: ActionPayload) => void;
  onCancel?: (payload: ActionPayload) => void;
}

const COPIED_FOR_MS = 2000;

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
}: ChatMessageProps) {
  const { t } = useTranslation();
  const isUser = message.role === "user";

  const text = useMemo(
    () =>
      message.parts
        .filter(isTextUIPart)
        .map((part) => part.text)
        .join(""),
    [message.parts]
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

  const preparing = !action && message.parts.some((part) => part.type === ACTION_PENDING_PART);
  const lastPart = message.parts[message.parts.length - 1];
  const waiting =
    streaming &&
    !preparing &&
    (lastPart === undefined ||
      isDynamicToolUIPart(lastPart) ||
      lastPart.type === "step-start" ||
      (isTextUIPart(lastPart) && lastPart.text === ""));

  // An action card brings its own chrome, so the bubble around it drops to nothing.
  const ownChrome = action !== null && card !== null && !outcome;
  const settled = !streaming && copyText !== "";

  return (
    <Message from="assistant">
      <MessageContent from="assistant" bare={ownChrome}>
        <p className="sr-only" aria-live="polite" data-testid="chat-live-region">
          {announcement}
        </p>

        {message.parts.map((part, index) => {
          if (isDynamicToolUIPart(part)) return <ToolStep key={part.toolCallId} part={part} />;
          if (isTextUIPart(part) && !action && part.text !== "") {
            return (
              <MessageResponse
                key={index}
                isAnimating={streaming && index === message.parts.length - 1}
              >
                {part.text}
              </MessageResponse>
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

        {preparing && (
          <div role="status" data-testid="action-preparing">
            <Shimmer className="text-caption">{t("chat.preparingAction")}</Shimmer>
          </div>
        )}

        {waiting && (
          <div role="status" aria-label={t("chat.thinking")} data-testid="thinking-indicator">
            <Shimmer className="text-caption">{t("chat.thinking")}</Shimmer>
          </div>
        )}

        {message.metadata?.stopped && (
          <p className="text-caption text-ink-faint" data-testid="chat-stopped">
            {t("chat.stopped")}
          </p>
        )}

        {showActions && settled && (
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

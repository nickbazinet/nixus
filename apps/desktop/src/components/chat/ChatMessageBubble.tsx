import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Message, MessageContent, MessageResponse } from "@/components/ai-elements/message";
import { Shimmer } from "@/components/ai-elements/shimmer";
import {
  ActionCard,
  parseActionFromContent,
  useActionCardCopy,
  type ActionPayload,
} from "@/components/chat/ActionCard";
import { useSentenceAnnouncement } from "@/components/chat/useSentenceAnnouncement";
import type { ChatActionOutcome } from "@/lib/chatActions";
import { markdownToPlainText } from "@/lib/markdownText";

interface ChatMessageBubbleProps {
  role: "user" | "assistant";
  content: string;
  isStreaming?: boolean;
  actionHandled?: boolean;
  /** Once set, the card is settled and collapses to a one-line record of what happened. */
  actionOutcome?: ChatActionOutcome;
  onConfirm?: (payload: ActionPayload) => void;
  onCancel?: (payload: ActionPayload) => void;
}

/**
 * A transcript entry held as one string, which is the Home composer's own message model. The chat
 * surfaces render a `UIMessage` through `ChatMessage` instead; both draw an answer and a card the
 * same way because they share the pieces underneath.
 */
export function ChatMessageBubble({
  role,
  content,
  isStreaming,
  actionHandled,
  actionOutcome,
  onConfirm,
  onCancel,
}: ChatMessageBubbleProps) {
  const { t } = useTranslation();
  const isUser = role === "user";
  const isThinking = !isUser && isStreaming && content === "";
  const action = useMemo(() => (isUser ? null : parseActionFromContent(content)), [content, isUser]);
  const card = useActionCardCopy(action);
  const announcement = useSentenceAnnouncement(
    markdownToPlainText(content),
    !isUser,
    isStreaming === true
  );

  // An action card brings its own card chrome, so the bubble around it drops to nothing.
  const ownChrome = action !== null && card !== null && !actionOutcome;

  return (
    <Message from={role}>
      <MessageContent from={role} bare={ownChrome}>
        {!isUser && (
          <p className="sr-only" aria-live="polite" data-testid="chat-live-region">
            {announcement}
          </p>
        )}

        {isUser ? (
          content
        ) : isThinking ? (
          <div role="status" aria-label={t("chat.thinking")} data-testid="thinking-indicator">
            <Shimmer className="text-caption">{t("chat.thinking")}</Shimmer>
          </div>
        ) : action && card ? (
          <ActionCard
            payload={action}
            copy={card}
            handled={actionHandled}
            outcome={actionOutcome}
            onConfirm={onConfirm}
            onCancel={onCancel}
          />
        ) : (
          <MessageResponse isAnimating={isStreaming === true}>{content}</MessageResponse>
        )}
      </MessageContent>
    </Message>
  );
}

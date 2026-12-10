import { useState, useEffect, useMemo, useCallback } from "react";
import { createFileRoute, Link, useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { format, subMonths } from "date-fns";
import { fr as frLocale } from "date-fns/locale";
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Button,
  Card,
  EmptyState,
  IconChip,
  focusRing,
} from "@nixus/shared";
import { cn } from "@/lib/utils";
import { SURFACE_HEADING_ID } from "@/components/shared/PageHeader";
import { Suggestion } from "@/components/ai-elements/suggestion";
import {
  MessageScroller,
  MessageScrollerButton,
  MessageScrollerContent,
  MessageScrollerItem,
  MessageScrollerProvider,
  MessageScrollerViewport,
} from "@/components/ai-elements/message-scroller";
import { ChatComposer } from "@/components/chat/ChatComposer";
import { ChatMessage, ThinkingMessage } from "@/components/chat/ChatMessage";
import { ConversationListPanel } from "@/components/chat/ConversationListPanel";
import { useAgentChat } from "@/hooks/useAgentChat";
import { useChatAttachment } from "@/hooks/useChatAttachment";
import { CarGate } from "@/components/car/CarGate";
import { CAR_AGENT_ID, useAgents, setLastUsedAgentId } from "@/lib/agents";
import { hostedAiMessageKey, hostedAiNeedsSignIn } from "@/lib/appError";

export const Route = createFileRoute("/ai/$agentId")({
  component: AgentChatPage,
  validateSearch: (search: Record<string, unknown>): { conversation?: number } => {
    const conv = Number(search.conversation);
    return Number.isInteger(conv) && conv > 0 ? { conversation: conv } : {};
  },
});

interface ChatPanelProps {
  agentId: string;
  initialConversationId: number | undefined;
  onNewChat: () => void;
}

function ChatPanel({ agentId, initialConversationId, onNewChat }: ChatPanelProps) {
  const { t, i18n } = useTranslation();
  const { agents } = useAgents();
  const agent = agents.find((a) => a.id === agentId);
  const {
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
  } = useAgentChat({ initialConversationId, agentId });

  const attachments = useChatAttachment();
  const [sendCount, setSendCount] = useState(0);

  /* Narrowed to the attachment refusal on purpose: the composer's clear is about the file the user
   * just changed, and must not silently discard a not_configured or hosted_ai alert. */
  const clearSendError = useCallback(() => {
    setChatError((prev) => (prev?.type === "attachment" ? null : prev));
  }, [setChatError]);

  const dateLocale = i18n.language.startsWith("fr") ? frLocale : undefined;
  const today = useMemo(() => new Date(), []);
  const freshnessDate = format(today, "PPP", { locale: dateLocale });
  const previousMonth = format(subMonths(today, 1), "LLLL", { locale: dateLocale });

  /* The one boundary every send passes through — the composer's submit AND the starter buttons,
   * which call this directly. Clearing here rather than in the composer is what stops a starter
   * send from leaving a previous attachment refusal standing beside its answer. */
  const send = (text: string) => {
    const trimmed = text.trim();
    if (trimmed !== "" && !streaming) {
      clearSendError();
      sendMessage(trimmed, attachments.attachment ?? undefined);
      setSendCount((n) => n + 1);
    }
  };

  /* An attachment refusal is drawn by the composer, not in the message area, and it withdraws both
   * optimistic turns — so it leaves a genuinely empty conversation and the starters have to stay.
   * Every other error DOES occupy the message area, where the starter card would collide with it. */
  const messageAreaError = chatError !== null && chatError.type !== "attachment";
  const showStarters =
    messages.length === 0 && !messageAreaError && initialConversationId === undefined && agent;
  /* Registry-owned: a new agent ships its own empty-state copy as locale rows, never as a branch
   * here. `month` is passed to every starter because only some of them interpolate it. */
  const starterPrompts = (agent?.starterKeys ?? []).map((key) =>
    t(key, { month: previousMonth })
  );

  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center gap-3 border-b border-line pb-4">
        {agent && <IconChip icon={agent.icon} size="lg" />}
        <div className="min-w-0">
          {/* The shell's skip link and its route-change focus move both target this id, so the
            * chat surface needs the same heading contract as PageHeader gives every other route. */}
          <h1
            id={SURFACE_HEADING_ID}
            data-surface-heading=""
            tabIndex={-1}
            className={cn("truncate font-display text-h1 text-ink", focusRing)}
          >
            {agent ? t(agent.nameKey) : agentId}
          </h1>
          {agent && (
            <p className="truncate text-caption text-ink-dim">{t(agent.descriptionKey)}</p>
          )}
        </div>
      </div>

      {/* The scroller follows a streaming answer only while the reader is at the bottom. Its
        * content is the `role="log"` list, deliberately without aria-live: streaming announcements
        * are published per sentence by each message itself, so a live region here would
        * re-announce every token. The viewport is the one element that scrolls. */}
      <MessageScrollerProvider autoScroll defaultScrollPosition="end">
        <MessageScroller>
          <MessageScrollerViewport
            aria-label={t("chat.messageLog")}
            data-testid="chat-message-area"
          >
            <MessageScrollerContent>
              {showStarters && agent && (
                <Card className="mx-auto w-full max-w-2xl">
                  <EmptyState
                    className="max-w-xl"
                    icon={<agent.icon />}
                    title={t(agent.readyKey)}
                    description={t(agent.scopeKey)}
                  >
                    <div className="mt-5 flex flex-wrap justify-center gap-2">
                      {starterPrompts.map((prompt) => (
                        <Suggestion
                          key={prompt}
                          suggestion={prompt}
                          onClick={send}
                          data-testid="chat-starter-prompt"
                        />
                      ))}
                    </div>
                  </EmptyState>
                </Card>
              )}

              {messages.map((message, index) => {
                const isLast = index === messages.length - 1;
                return (
                  <MessageScrollerItem key={message.id} messageId={message.id}>
                    <ChatMessage
                      message={message}
                      streaming={streaming && isLast && message.role === "assistant"}
                      showActions
                      onRegenerate={
                        isLast && canRegenerate
                          ? () => regenerate(attachments.attachment ?? undefined)
                          : undefined
                      }
                      onConfirm={(payload) => confirmAction(message.id, payload)}
                      onCancel={(payload) => cancelAction(message.id, payload)}
                      onConfirmProposal={confirmProposal}
                      onCancelProposal={cancelProposal}
                      onUndoMemory={undoMemory}
                    />
                  </MessageScrollerItem>
                );
              })}

              {streaming && messages[messages.length - 1]?.role === "user" && (
                <MessageScrollerItem>
                  <ThinkingMessage />
                </MessageScrollerItem>
              )}

              {messages.length > 0 && !streaming && (
                <MessageScrollerItem>
                  <p className="pl-11 text-caption text-ink-faint" data-testid="chat-freshness">
                    {t("chat.freshness", { date: freshnessDate })}
                  </p>
                </MessageScrollerItem>
              )}

              {canRetry && !chatError && (
                <MessageScrollerItem>
                  <div className="pl-11">
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => retry(attachments.attachment ?? undefined)}
                      data-testid="chat-retry"
                    >
                      {t("chat.retry")}
                    </Button>
                  </div>
                </MessageScrollerItem>
              )}

              {chatError?.type === "not_configured" && (
                <MessageScrollerItem>
                  <Alert variant="info" className="mx-auto max-w-md">
                    <AlertTitle>{t("settings.notConfiguredPrompt")}</AlertTitle>
                    <AlertDescription className="mt-2 flex flex-wrap gap-2">
                      <Button size="sm" render={<Link to="/settings" />}>
                        {t("settings.openSettings")}
                      </Button>
                    </AlertDescription>
                  </Alert>
                </MessageScrollerItem>
              )}
              {chatError?.type === "hosted_ai" && chatError.code && (
                <MessageScrollerItem>
                  <Alert variant="over" className="mx-auto max-w-md">
                    <AlertTitle>{t(hostedAiMessageKey(chatError.code))}</AlertTitle>
                    <AlertDescription className="mt-2 flex flex-wrap gap-2">
                      {hostedAiNeedsSignIn(chatError.code) && (
                        <Button size="sm" render={<Link to="/settings" />}>
                          {t("settings.openSettings")}
                        </Button>
                      )}
                      {chatError.recoverable && canRetry && (
                        <RetryButton onRetry={() => retry(attachments.attachment ?? undefined)} />
                      )}
                    </AlertDescription>
                  </Alert>
                </MessageScrollerItem>
              )}
              {chatError?.type === "validation" && (
                <MessageScrollerItem>
                  <Alert variant="over" className="mx-auto max-w-md">
                    <AlertTitle>{t("chat.conversationNotFound")}</AlertTitle>
                    <AlertDescription className="mt-2">
                      <Button size="sm" variant="outline" onClick={onNewChat}>
                        {t("chat.startNew")}
                      </Button>
                    </AlertDescription>
                  </Alert>
                </MessageScrollerItem>
              )}
              {chatError?.type === "generic" && (
                <MessageScrollerItem>
                  <Alert variant="over" className="mx-auto max-w-md" data-testid="chat-error">
                    <AlertTitle>{t("chat.genericError")}</AlertTitle>
                    {canRetry && (
                      <AlertDescription className="mt-2">
                        <RetryButton onRetry={() => retry(attachments.attachment ?? undefined)} />
                      </AlertDescription>
                    )}
                  </Alert>
                </MessageScrollerItem>
              )}
            </MessageScrollerContent>
          </MessageScrollerViewport>
          <MessageScrollerButton label={t("chat.jumpToLatest")} />
        </MessageScroller>
      </MessageScrollerProvider>

      <ChatComposer
        onSend={send}
        streaming={streaming}
        onStop={stop}
        busy={streaming || loading}
        attachments={attachments}
        sendErrorKey={
          chatError?.type === "attachment" ? chatError.messageKey ?? null : null
        }
        onClearSendError={clearSendError}
        sendCount={sendCount}
      />
    </div>
  );
}

function RetryButton({ onRetry }: { onRetry: () => void }) {
  const { t } = useTranslation();
  return (
    <Button size="sm" variant="outline" onClick={onRetry} data-testid="chat-retry">
      {t("chat.retry")}
    </Button>
  );
}

function AgentChatPage() {
  const { t } = useTranslation();
  const { agentId } = Route.useParams();
  const { conversation } = Route.useSearch();
  const navigate = useNavigate();
  const { agents, fetching } = useAgents();
  const agent = agents.find((a) => a.id === agentId);

  /* Only a known agent is remembered — the validation `getLastUsedAgentId` gave up when the agent
   * list became async is re-homed here, the one place that holds the fetched list. */
  useEffect(() => {
    if (agent) setLastUsedAgentId(agent.id);
  }, [agent]);

  const [activeConversationId, setActiveConversationId] = useState<number | null>(
    conversation ?? null
  );
  const [chatKey, setChatKey] = useState(0);

  /* Pending is not the same as unknown: the seeded list resolves immediately, so 404-ing before
   * the real one lands would reject every agent except the seed. */
  if (!agent && fetching) {
    return null;
  }

  if (!agent) {
    return (
      <div className="mx-auto w-full max-w-[1280px] px-page-x">
        <Card>
          <EmptyState
            title={t("chat.agentNotFound")}
            action={
              <Button variant="outline" render={<Link to="/ai" />}>
                {t("chat.backToAgents")}
              </Button>
            }
          />
        </Card>
      </div>
    );
  }

  const handleSelectConversation = (id: number) => {
    setActiveConversationId(id);
    setChatKey((k) => k + 1);
    navigate({
      to: "/ai/$agentId",
      params: { agentId },
      search: { conversation: id },
      replace: true,
    });
  };

  const handleNewChat = () => {
    setActiveConversationId(null);
    setChatKey((k) => k + 1);
    navigate({
      to: "/ai/$agentId",
      params: { agentId },
      search: {},
      replace: true,
    });
  };

  const content = (
    <div className="flex h-full min-h-0 overflow-hidden">
      {/* Same 1280 measure as every other surface so the rail lines up with the sub-tabs above it.
        * Nothing here carries bottom padding: the composer has to reach the viewport edge. */}
      <div className="mx-auto flex h-full min-h-0 w-full max-w-[1280px] gap-grid-gap overflow-hidden px-page-x">
        <aside
          className="flex w-64 shrink-0 flex-col overflow-hidden rounded-t-2xl border border-b-0 border-line bg-card"
          aria-label={t("chat.conversationHistory")}
        >
          <ConversationListPanel
            agentId={agentId}
            activeConversationId={activeConversationId}
            onSelectConversation={handleSelectConversation}
            onNewChat={handleNewChat}
          />
        </aside>
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <ChatPanel
            key={chatKey}
            agentId={agentId}
            initialConversationId={activeConversationId ?? undefined}
            onNewChat={handleNewChat}
          />
        </div>
      </div>
    </div>
  );

  return agentId === CAR_AGENT_ID ? <CarGate>{content}</CarGate> : content;
}

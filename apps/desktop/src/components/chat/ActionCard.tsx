import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Ban, CircleCheck, CircleDashed } from "lucide-react";
import { Button, Card, CardContent } from "@nixus/shared";
import {
  hasValidChatActionParams,
  isChatActionType,
  type ChatActionOutcome,
  type ChatActionType,
} from "@/lib/chatActions";
import { describeHomeChange } from "@/lib/homeSurface";

export interface ActionPayload {
  action: true;
  action_type: ChatActionType;
  display: {
    label: string;
    details: { field: string; value: string }[];
  };
  params: Record<string, unknown>;
}

/**
 * The action card a message proposes, or `null` when it proposes none the app can run.
 *
 * An `action_type` outside `CHAT_ACTION_TYPES`, or params that type's guard rejects, yields `null` on
 * purpose: the backend refuses both, so drawing the card would give the user a Confirm whose only
 * outcome is an error. Surrounding prose still renders, so the turn is intact — it just stops
 * offering an action that cannot happen.
 */
export function parseActionFromContent(content: string): ActionPayload | null {
  const actionMatch = content.match(/```action\s*\n?([\s\S]*?)```/);
  if (actionMatch) {
    try {
      const parsed = JSON.parse(actionMatch[1].trim());
      if (
        parsed.action === true &&
        isChatActionType(parsed.action_type) &&
        parsed.display &&
        parsed.params &&
        hasValidChatActionParams(parsed.action_type, parsed.params)
      ) {
        return parsed as ActionPayload;
      }
    } catch {
      // Not valid JSON
    }
  }
  return null;
}

/** The text of a message without its action fence, which the card replaces. */
export function stripActionFence(content: string): string {
  return content.replace(/```action\s*\n?[\s\S]*?```/g, "").trim();
}

/**
 * What a card says, worded in the UI language. A Home Surface card is worded from its validated
 * params, so the label always names exactly the widget that will change.
 */
export function useActionCardCopy(payload: ActionPayload | null) {
  const { t } = useTranslation();
  return useMemo(() => {
    if (!payload) return null;
    if (payload.action_type === "propose_home_surface_change") {
      return describeHomeChange(payload.params, t);
    }
    return {
      ...payload.display,
      confirmLabel: t("chat.confirmAdd"),
      hint: t("chat.confirmCardHint"),
    };
  }, [payload, t]);
}

type ActionCardCopy = NonNullable<ReturnType<typeof useActionCardCopy>>;

interface ActionCardProps {
  payload: ActionPayload;
  copy: ActionCardCopy;
  handled?: boolean;
  /** Once set, the card is settled and collapses to a one-line record of what happened. */
  outcome?: ChatActionOutcome;
  onConfirm?: (payload: ActionPayload) => void;
  onCancel?: (payload: ActionPayload) => void;
}

export function ActionCard({
  payload,
  copy,
  handled,
  outcome,
  onConfirm,
  onCancel,
}: ActionCardProps) {
  const { t } = useTranslation();

  if (outcome) {
    return (
      <p
        className="flex items-start gap-2 text-caption"
        data-testid="action-confirmation-collapsed"
        data-outcome={outcome}
      >
        <OutcomeIcon outcome={outcome} />
        <span className="min-w-0 text-ink">
          {copy.label} <span className="text-ink-dim">· {t(`chat.actionOutcome.${outcome}`)}</span>
        </span>
      </p>
    );
  }

  return (
    <Card data-testid="action-confirmation-card">
      <CardContent>
        <h4 className="font-display text-h2 text-ink">{copy.label}</h4>
        <dl className="mt-3 space-y-0">
          {copy.details.map((detail, i) => (
            <div
              key={i}
              className="flex justify-between gap-3 border-b border-line py-2 text-caption last:border-b-0"
            >
              <dt className="text-ink-dim">{detail.field}</dt>
              <dd className="money font-semibold text-ink">{detail.value}</dd>
            </div>
          ))}
        </dl>
        {/* The model never writes on its own: it proposes, this card waits, the user
          * approves. The hint says so rather than leaving it to be inferred. */}
        <p className="mt-3 text-caption text-ink-dim">{copy.hint}</p>
        <div className="mt-4 flex gap-2">
          <Button
            size="sm"
            onClick={() => onConfirm?.(payload)}
            disabled={handled}
            aria-disabled={handled || undefined}
            data-testid="action-confirm-button"
          >
            {copy.confirmLabel}
          </Button>
          <Button
            size="sm"
            variant="outline"
            onClick={() => onCancel?.(payload)}
            disabled={handled}
            aria-disabled={handled || undefined}
            data-testid="action-cancel-button"
          >
            {t("common.cancel")}
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}

function OutcomeIcon({ outcome }: { outcome: ChatActionOutcome }) {
  if (outcome === "confirmed") {
    return <CircleCheck className="mt-px size-4 shrink-0 text-good" aria-hidden="true" />;
  }
  if (outcome === "cancelled") {
    return <Ban className="mt-px size-4 shrink-0 text-ink-dim" aria-hidden="true" />;
  }
  return <CircleDashed className="mt-px size-4 shrink-0 text-ink-dim" aria-hidden="true" />;
}

import { useTranslation } from "react-i18next";
import type { DynamicToolUIPart } from "ai";
import { Ban, CircleCheck, CircleDashed } from "lucide-react";
import { CardContent } from "@nixus/shared";
import {
  Confirmation,
  ConfirmationAccepted,
  ConfirmationAction,
  ConfirmationActions,
  ConfirmationRejected,
  ConfirmationRequest,
  ConfirmationTitle,
} from "@/components/ai-elements/confirmation";
import { useFormatCurrency } from "@/hooks/useFormatCurrency";
import { ACCOUNT_TYPE_KEYS } from "@/lib/accountUtils";
import type { ActionPreview, PreviewRow, PreviewValue } from "@/lib/chatStream";

interface ProposalCardProps {
  part: DynamicToolUIPart;
  onConfirm?: (callId: string, actionType: string) => void;
  onCancel?: (callId: string, actionType: string) => void;
}

/** The preview rides in as the part's input; anything else means there is nothing to show. */
function previewOf(input: unknown): ActionPreview | null {
  if (typeof input !== "object" || input === null) return null;
  const candidate = input as Partial<ActionPreview>;
  return Array.isArray(candidate.rows) && Array.isArray(candidate.items)
    ? (candidate as ActionPreview)
    : null;
}

function PreviewLines({ rows }: { rows: PreviewRow[] }) {
  const { t, i18n } = useTranslation();
  const formatCurrency = useFormatCurrency();

  const show = (field: PreviewRow["field"], value: PreviewValue): string => {
    switch (value.type) {
      case "cents":
        return formatCurrency(value.value);
      case "date": {
        const date = new Date(`${value.value}T00:00:00`);
        return Number.isNaN(date.getTime())
          ? value.value
          : date.toLocaleDateString(i18n.language, { dateStyle: "medium" });
      }
      case "text":
        return field === "account_type" && ACCOUNT_TYPE_KEYS[value.value]
          ? t(ACCOUNT_TYPE_KEYS[value.value])
          : value.value;
      default:
        return value.value;
    }
  };

  return (
    <dl className="space-y-0">
      {rows.map((row, index) => (
        <div
          key={index}
          className="flex justify-between gap-3 border-b border-line py-2 text-caption last:border-b-0"
        >
          <dt className="text-ink-dim">{t(`chat.action.field.${row.field}`)}</dt>
          <dd className="money font-semibold text-ink">{show(row.field, row.value)}</dd>
        </div>
      ))}
    </dl>
  );
}

/**
 * One action the assistant proposes. The card is worded here, from the values the app validated
 * and looked up: field names are i18n keys, amounts follow the user's currency, and nothing the
 * model wrote is shown. Confirming sends only the proposal's id, so what is written is exactly what
 * was proposed and checked.
 */
export function ProposalCard({ part, onConfirm, onCancel }: ProposalCardProps) {
  const { t } = useTranslation();
  const preview = previewOf(part.input);
  const actionType = part.toolName;
  const title =
    preview && preview.items.length > 0
      ? t("chat.action.batchTitle", { count: preview.items.length })
      : t(`chat.action.type.${actionType}`, { defaultValue: actionType });
  const responding = part.state === "approval-responded";

  const outcome =
    part.state === "output-available"
      ? "confirmed"
      : part.state === "output-denied"
        ? "cancelled"
        : "failed";

  return (
    <Confirmation state={part.state} data-testid="action-proposal" data-call-id={part.toolCallId}>
      <ConfirmationRequest state={part.state}>
        <CardContent>
          <ConfirmationTitle>{title}</ConfirmationTitle>
          <div className="mt-3" data-testid="action-proposal-preview">
            {preview === null ? (
              <p className="text-caption text-ink-dim">{t("chat.action.stale")}</p>
            ) : preview.items.length > 0 ? (
              <ol className="space-y-3">
                {preview.items.map((item, index) => (
                  <li key={index}>
                    <p className="text-caption font-semibold text-ink">
                      {t(`chat.action.type.${item.action_type}`, { defaultValue: item.action_type })}
                    </p>
                    <PreviewLines rows={item.rows} />
                  </li>
                ))}
              </ol>
            ) : (
              <PreviewLines rows={preview.rows} />
            )}
          </div>
          {/* The assistant never writes on its own: it proposes, this card waits, the user approves. */}
          <p className="mt-3 text-caption text-ink-dim">{t("chat.confirmCardHint")}</p>
          <ConfirmationActions>
            <ConfirmationAction
              onClick={() => onConfirm?.(part.toolCallId, actionType)}
              disabled={responding || preview === null}
              data-testid="action-confirm-button"
            >
              {t("chat.action.confirm")}
            </ConfirmationAction>
            <ConfirmationAction
              variant="outline"
              onClick={() => onCancel?.(part.toolCallId, actionType)}
              disabled={responding}
              data-testid="action-cancel-button"
            >
              {t("common.cancel")}
            </ConfirmationAction>
          </ConfirmationActions>
        </CardContent>
      </ConfirmationRequest>

      <ConfirmationAccepted state={part.state}>
        <SettledLine title={title} outcome="confirmed" />
      </ConfirmationAccepted>
      <ConfirmationRejected state={part.state}>
        <SettledLine title={title} outcome={outcome} />
      </ConfirmationRejected>
    </Confirmation>
  );
}

/** A settled card collapses to one line, so the transcript reads as a record of what happened. */
function SettledLine({
  title,
  outcome,
}: {
  title: string;
  outcome: "confirmed" | "cancelled" | "failed";
}) {
  const { t } = useTranslation();
  const Icon = outcome === "confirmed" ? CircleCheck : outcome === "cancelled" ? Ban : CircleDashed;

  return (
    <p
      className="flex items-start gap-2 px-3 py-2 text-caption"
      data-testid="action-confirmation-collapsed"
      data-outcome={outcome}
    >
      <Icon
        className={outcome === "confirmed" ? "mt-px size-4 shrink-0 text-good" : "mt-px size-4 shrink-0 text-ink-dim"}
        aria-hidden="true"
      />
      <span className="min-w-0 text-ink">
        {title} <span className="text-ink-dim">· {t(`chat.actionOutcome.${outcome}`)}</span>
      </span>
    </p>
  );
}

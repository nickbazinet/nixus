import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CheckCircle2, Info, XCircle } from "lucide-react";
import { cn } from "@/lib/utils";
import type { HouseholdEligibility } from "@/hooks/useHouseholdAdmin";

/**
 * FR-1's checklist (mockup `10-set-ineligible`), and the same component inside the Join dialog
 * (mockup `13-invite-received`) so the invitee reads the identical two facts in the identical
 * order as the inviter.
 *
 * Only unmet requirements are listed. It names the CAPABILITY and never a tier as the error: the title is "a plan that includes
 * Household", and the body of the unmet row says the plan does not include the shared ledger yet.
 * A paying subscriber on a plan without it is still a subscriber, and "upgrade to premium" would
 * be wrong for them (billing AD-12).
 *
 * `role="status"` on the list rather than an `aria-live` region per row: the rows change together
 * when a capability is granted or sync is turned on, and three separate announcements of one
 * change read as three changes.
 */
export function HouseholdEligibilityChecklist({
  eligibility,
  planAction,
  syncAction,
  showPartnerNote = true,
  compact = false,
  testId = "household-eligibility",
}: {
  readonly eligibility: HouseholdEligibility;
  readonly planAction?: ReactNode;
  readonly syncAction?: ReactNode;
  readonly showPartnerNote?: boolean;
  readonly compact?: boolean;
  readonly testId?: string;
}) {
  const { t } = useTranslation();

  // A met requirement is noise: the list only ever shows what is still in the way, plus the
  // standing note that the partner needs the same.
  const rows: {
    id: string;
    met: boolean | null;
    title: string;
    body: string;
    action?: ReactNode;
  }[] = [
    {
      id: "plan",
      met: eligibility.plan,
      title: t("household.checkPlanTitle"),
      body: eligibility.plan
        ? t("household.checkPlanMet")
        : t("household.checkPlanMissing"),
      action: eligibility.plan ? undefined : planAction,
    },
    {
      id: "sync",
      met: eligibility.sync,
      title: t("household.checkSyncTitle"),
      body: eligibility.sync
        ? t("household.checkSyncMet")
        : t("household.checkSyncMissing"),
      action: eligibility.sync ? undefined : syncAction,
    },
  ];

  const unmet = rows.filter((row) => row.met !== true);
  rows.length = 0;
  rows.push(...unmet);

  if (showPartnerNote) {
    rows.push({
      id: "partner",
      met: null,
      title: t("household.checkPartnerTitle"),
      body: t("household.checkPartnerBody"),
    });
  }

  return (
    <div
      role="status"
      className="divide-y divide-line rounded-lg border border-line bg-glass"
      data-testid={testId}
    >
      {rows.map((row) => (
        <div
          key={row.id}
          className={cn(
            "flex items-start gap-3 px-card-pad",
            compact ? "py-2.5" : "py-3.5"
          )}
          data-testid={`${testId}-${row.id}`}
          data-met={row.met === null ? "note" : row.met ? "true" : "false"}
        >
          <RowIcon met={row.met} />
          <div className="min-w-0 flex-1">
            <p className="text-label text-ink">{row.title}</p>
            {!compact && (
              <p className="mt-0.5 text-caption text-ink-dim">{row.body}</p>
            )}
          </div>
          {row.action !== undefined && row.action !== null ? (
            <div className="shrink-0">{row.action}</div>
          ) : null}
        </div>
      ))}
    </div>
  );
}

function RowIcon({ met }: { readonly met: boolean | null }) {
  if (met === null) {
    return (
      <Info
        aria-hidden="true"
        className="mt-0.5 size-4 shrink-0 text-ink-dim"
      />
    );
  }

  return met ? (
    <CheckCircle2
      aria-hidden="true"
      className="mt-0.5 size-4 shrink-0 text-positive"
    />
  ) : (
    <XCircle
      aria-hidden="true"
      className="mt-0.5 size-4 shrink-0 text-caution-ink"
    />
  );
}

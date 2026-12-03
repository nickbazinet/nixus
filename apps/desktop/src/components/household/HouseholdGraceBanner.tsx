import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Clock, Info } from "lucide-react";
import {
  Alert,
  AlertDescription,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  focusRing,
} from "@nixus/shared";
import { toast } from "sonner";
import {
  useGraceAccessRecheck,
  useHouseholdGrace,
  useHouseholdViewOnly,
} from "@/hooks/useHousehold";
import { useOpenBillingPortal } from "@/lib/billing";
import { formatHouseholdDeadline } from "@/lib/householdFormat";
import { cn } from "@/lib/utils";

/**
 * FR-41's two banners, in one always-mounted component (mockups `17-grace-lapsed`,
 * `18-grace-partner`).
 *
 * ONE component for both audiences because they are one fact seen from two sides, and the
 * exclusivity matters: a member must never read the partner's reassurance about themselves. The
 * audience is decided once, in `useHouseholdGrace`.
 *
 * It renders nothing — and asks for nothing beyond the status every surface already reads —
 * unless the shared ledger is open and somebody is in grace. That is what keeps it mountable in
 * the shell, where it belongs: the banner is about the LEDGER, not about one surface, and mockup
 * 17 draws it on Spending while mockup 18 draws it on Today.
 */
export function HouseholdGraceBanner() {
  const grace = useHouseholdGrace();
  const viewOnly = useHouseholdViewOnly();

  // AC 3: the re-check runs only while this computer's own access is read-only, so the partner's
  // banner and every other surface in the app cost no request. (`audience === "lapsed"` is the
  // same fact; `viewOnly` is the one the command itself refuses on, so it is the one asked here.)
  useGraceAccessRecheck(viewOnly);

  if (grace.audience === "lapsed") return <LapsedBanner />;
  if (grace.audience === "partner") return <PartnerBanner />;

  return null;
}

/** Keyed on the deadline: a second grace window is news again, not a banner already dismissed. */
function partnerDismissalKey(name: string, endsAt: string): string {
  return `nixus:household-grace-partner.v1:${name}:${endsAt}`;
}

/**
 * One substring of a finished sentence, in bold — the deadline, which is the fact the member acts
 * on. Found in the RENDERED string rather than assembled from fragments, so the sentence stays one
 * translatable unit and a locale that puts the date elsewhere still gets the emphasis in the right
 * place. No match (an unexpected format) renders the plain sentence rather than nothing.
 */
function WithEmphasis({
  text,
  emphasis,
  testId,
}: {
  text: string;
  emphasis: string;
  testId: string;
}) {
  const at = text.indexOf(emphasis);
  if (at < 0) return <>{text}</>;

  return (
    <>
      {text.slice(0, at)}
      <strong className="font-bold text-ink" data-testid={testId}>
        {emphasis}
      </strong>
      {text.slice(at + emphasis.length)}
    </>
  );
}

/**
 * The lapsed member's caution banner: the exact end date, `Renew plan` (primary) and
 * `What happens?`.
 *
 * NOT dismissible, deliberately, and the one place this story departs from "every banner can be
 * closed": it is the only statement of why the ledger stopped accepting changes, and the member
 * has a week to act on it. `role="status"` rather than `alert` — nothing has failed, and an
 * assertive announcement on every navigation would be an alarm about a week-long state.
 */
function LapsedBanner() {
  const { t, i18n } = useTranslation();
  const grace = useHouseholdGrace();
  const portal = useOpenBillingPortal();
  const [explaining, setExplaining] = useState(false);

  const date = formatHouseholdDeadline(grace.graceEndsAt, i18n.language);

  return (
    <Alert
      variant="caution"
      icon={<Clock />}
      role="status"
      className="mb-section-gap items-center"
      data-testid="household-grace-banner"
    >
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
        <AlertDescription className="min-w-0 flex-1">
          {/* Mockup `17-grace-lapsed` leads with the fact in bold and bolds the deadline inside
           * the sentence. The lead is its own key and the date is found in the rendered string
           * rather than bolded inside the copy: a translator cannot lose either, and a date that
           * could not be parsed leaves the rest of the sentence standing. */}
          <strong className="font-bold text-ink" data-testid="household-grace-lead">
            {t("household.graceLapsedLead")}
          </strong>{" "}
          {date ? (
            <WithEmphasis
              text={t("household.graceLapsedDated", {
                household: grace.householdName,
                date,
              })}
              emphasis={date}
              testId="household-grace-date"
            />
          ) : (
            t("household.graceLapsed", { household: grace.householdName })
          )}
        </AlertDescription>
        <div className="flex shrink-0 items-center gap-2">
          <Button
            size="sm"
            onClick={() =>
              portal.mutate(undefined, {
                onError: () => toast.error(t("billing.errorUnavailable")),
              })
            }
            disabled={portal.isPending}
            data-testid="household-grace-renew"
          >
            {portal.isPending ? t("billing.opening") : t("household.graceRenew")}
          </Button>
          <Button
            size="sm"
            variant="outline"
            onClick={() => setExplaining(true)}
            data-testid="household-grace-explain"
          >
            {t("household.graceWhatHappens")}
          </Button>
        </div>
      </div>

      <Dialog open={explaining} onOpenChange={setExplaining}>
        <DialogContent data-testid="household-grace-explainer">
          <DialogHeader>
            <DialogTitle>{t("household.graceExplainerTitle")}</DialogTitle>
            <DialogDescription>
              {date
                ? t("household.graceExplainerBodyDated", {
                    household: grace.householdName,
                    date,
                  })
                : t("household.graceExplainerBody", {
                    household: grace.householdName,
                  })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setExplaining(false)}>
              {t("household.graceExplainerClose")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Alert>
  );
}

/**
 * The partner's glass info banner: dismissible, and it never says WHY the plan ended.
 *
 * The copy is written from what the household status carries, and the status carries no reason
 * (`household::state::PartnerStanding`) — so the omission is structural rather than a rule this
 * component remembers to follow. Gender-neutral wording, unlike the mockup's "she": the roster
 * holds a display name and nothing else, and guessing is worse than neutral prose.
 */
function PartnerBanner() {
  const { t, i18n } = useTranslation();
  const grace = useHouseholdGrace();
  const storageKey = partnerDismissalKey(grace.partnerName, grace.graceEndsAt);
  const [dismissed, setDismissed] = useState(() => {
    try {
      return localStorage.getItem(storageKey) === "true";
    } catch {
      return false;
    }
  });

  if (dismissed) return null;

  const date = formatHouseholdDeadline(grace.graceEndsAt, i18n.language);

  const dismiss = () => {
    try {
      localStorage.setItem(storageKey, "true");
    } catch {
      // No storage: the banner returns on the next visit, which is the safe direction for
      // information about the household the partner shares.
    }
    setDismissed(true);
  };

  return (
    <Alert
      variant="info"
      icon={<Info />}
      role="status"
      className="mb-section-gap items-center"
      data-testid="household-grace-partner-banner"
    >
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
        <AlertDescription className="min-w-0 flex-1">
          {date
            ? t("household.gracePartnerDated", {
                name: grace.partnerName,
                household: grace.householdName,
                date,
              })
            : t("household.gracePartner", {
                name: grace.partnerName,
                household: grace.householdName,
              })}
        </AlertDescription>
        <button
          type="button"
          onClick={dismiss}
          className={cn(
            "shrink-0 rounded-md px-2 py-1 text-caption text-ink-dim hover:text-ink",
            focusRing
          )}
          data-testid="household-grace-partner-dismiss"
        >
          {t("household.graceDismiss")}
        </button>
      </div>
    </Alert>
  );
}

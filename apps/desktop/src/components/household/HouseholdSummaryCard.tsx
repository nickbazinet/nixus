import { useTranslation } from "react-i18next";
import { ArrowRight } from "lucide-react";
import { Button, Card, formatMoney } from "@nixus/shared";
import { AccountAvatar } from "@/components/auth/AccountAvatar";
import { useActiveProfile } from "@/hooks/useDatasets";
import { useUserAvatar } from "@/hooks/useProfile";
import { deriveProfileSource } from "@/lib/profileSource";
import { useHouseholdSwitcher } from "@/hooks/useHousehold";
import { useHouseholdSummary, type HouseholdSummaryModel } from "@/hooks/useHouseholdSummary";
import { useValuesHidden } from "@/contexts/ValuesVisibilityContext";

/** "As of today 9:14" / "As of 1 Dec 9:14" — the time the figures were read, never now. */
function asOfLabel(iso: string, locale: string): string {
  const taken = new Date(iso);
  if (Number.isNaN(taken.getTime())) return "";

  const time = taken.toLocaleTimeString(locale, {
    hour: "numeric",
    minute: "2-digit",
  });
  const sameDay = taken.toDateString() === new Date().toDateString();

  return sameDay
    ? time
    : `${taken.toLocaleDateString(locale, { day: "numeric", month: "short" })} ${time}`;
}

/**
 * The household glance on a member's personal Today (FR-37, UX-DR14, mockup `07-p-today`).
 *
 * It is a CACHE on screen and says so: one dataset is open at a time (AD-6), so these figures were
 * read when the member last had the shared ledger open and the card prints that moment rather than
 * implying it is live. The only live thing on it is the partner's line, which says that something
 * has happened since — never what.
 *
 * A non-member renders nothing at all (FR-35's rule for the switcher, applied to this card): a
 * surface that explained what a household is to somebody who is not in one would be an
 * advertisement on their own Today.
 */
export function HouseholdSummaryCard() {
  const model = useHouseholdSummary();

  // The profile and avatar reads live in the INNER component on purpose: a hook runs as soon as
  // its component mounts, so resolving them here would make every non-member's personal Today
  // invoke `get_user_profile` / `get_user_avatar` for a card that renders nothing — the exact
  // always-mounted-component cost D11 forbids.
  if (!model.visible) return null;

  return <VisibleHouseholdSummaryCard model={model} />;
}

function VisibleHouseholdSummaryCard({
  model,
}: {
  model: HouseholdSummaryModel;
}) {
  const { t, i18n } = useTranslation();
  const { hidden } = useValuesHidden();
  const switcher = useHouseholdSwitcher();

  // The member's own picture, exactly as the header resolves it: no network call, and the
  // household's name is the monogram's fallback for a profile with no picture.
  const activeProfile = useActiveProfile();
  const source = deriveProfileSource(activeProfile.data);
  const avatar = useUserAvatar({ sourceKey: source.source_key });

  const householdName = model.householdName;
  const summary = model.summary;
  const amountHidden = t("common.amountHidden");
  const money = (cents: number) =>
    hidden ? amountHidden : formatMoney({ cents, locale: i18n.language });

  const asOf = summary ? asOfLabel(summary.as_of, i18n.language) : "";
  const changed =
    summary?.partner_changed && model.partnerName
      ? t("household.summaryChangedSince", { name: model.partnerName })
      : null;

  return (
    <Card data-testid="household-summary-card">
      {/* `p-card-pad`, the real token: the previous `p-card-padding` named no `--spacing-*` entry,
       * so Tailwind emitted nothing and the Open button sat flush against the card's right edge. */}
      <div className="flex flex-wrap items-center gap-4 p-card-pad">
        <span className="flex items-center" aria-hidden="true">
          <AccountAvatar
            avatar={avatar.data ?? null}
            premium={false}
            sizeClassName="size-9"
            alt=""
            imageTestId="household-summary-avatar-me-image"
            placeholderTestId="household-summary-avatar-me"
            name={householdName}
          />
          <span className="-ml-3">
            <AccountAvatar
              avatar={null}
              premium={false}
              sizeClassName="size-9"
              alt=""
              imageTestId="household-summary-avatar-partner-image"
              placeholderTestId="household-summary-avatar-partner"
              name={model.partnerName ?? householdName}
            />
          </span>
        </span>

        <div className="min-w-0 flex-1">
          <p className="truncate font-display text-base font-bold">
            {householdName}
          </p>
          <p
            className="truncate text-sm text-muted-foreground"
            data-testid="household-summary-subline"
          >
            {summary
              ? [t("household.summaryAsOf", { time: asOf }), changed]
                  .filter(Boolean)
                  .join(" · ")
              : t("household.summaryNeverOpened", { name: householdName })}
          </p>
        </div>

        {summary ? (
          <div className="flex items-center gap-8">
            <div>
              <p className="text-caption font-semibold text-muted-foreground">
                {t("household.summaryNetWorth")}
              </p>
              <p className="font-display text-xl font-bold" data-testid="household-summary-net-worth">
                {money(summary.net_worth_cents)}
              </p>
            </div>
            <div>
              <p className="text-caption font-semibold text-muted-foreground">
                {t("household.summaryBudgetLeft")}
              </p>
              <p className="font-display text-xl font-bold" data-testid="household-summary-budget-left">
                {money(summary.budget_left_cents)}
              </p>
            </div>
          </div>
        ) : null}

        <Button
          onClick={() => switcher.select("household")}
          disabled={switcher.pending}
          data-testid="household-summary-open"
        >
          {t("household.summaryOpen", { name: householdName })}
          <ArrowRight data-icon="inline-end" aria-hidden="true" />
        </Button>
      </div>
    </Card>
  );
}

import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { ChartPie, History, Flag, Landmark, Users, Wallet } from "lucide-react";
import {
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Money,
  Skeleton,
  formatMoney,
} from "@nixus/shared";
import { MetricTile } from "@/components/shared/MetricTile";
import { PageHeader } from "@/components/shared/PageHeader";
import { FromMemberChip } from "@/components/household/FromMemberChip";
import { useBudgetSummary } from "@/hooks/useDashboard";
import { useInHouseholdView } from "@/hooks/useHousehold";
import { useHouseholdMe } from "@/hooks/useHouseholdAdmin";
import { useHouseholdContributions } from "@/hooks/useHouseholdContributions";
import { useHouseholdFeed, type HouseholdFeedEntry } from "@/hooks/useHouseholdToday";
import { useCurrentNetWorth, useRecentNetWorthSnapshots } from "@/hooks/useNetWorth";
import { usePeriod } from "@/hooks/usePeriod";
import { useSavingsProjectsSummary } from "@/hooks/useProjects";
import { useValuesHidden } from "@/contexts/ValuesVisibilityContext";
import { relativeChangeAge } from "@/lib/householdAttribution";
import { splitHouseholdNetWorth } from "@/lib/householdNetWorth";

/**
 * Household Today (FR-14, UX-DR13, mockup `01-hh-today`): three stats, what the partner changed
 * while this computer was away, and who brings what.
 *
 * A SEPARATE SURFACE rather than the personal dashboard with household branches, because nearly
 * every card of that one answers a question about ONE person — the financial-health waterfall, the
 * year-to-date, the spending breakdown — and the shared ledger's question is different: where do
 * we stand, and what did the other person do. The route picks between the two (`routes/index.tsx`),
 * so neither component carries the other's hooks or pays for its reads.
 */
export function HouseholdToday() {
  const { t, i18n } = useTranslation();
  const { hidden, maskProps } = useValuesHidden();
  const { year, month } = usePeriod();
  const { inHousehold } = useInHouseholdView();

  const netWorth = useCurrentNetWorth();
  const snapshots = useRecentNetWorthSnapshots(12);
  const budget = useBudgetSummary(year, month);
  const projects = useSavingsProjectsSummary();
  const contributions = useHouseholdContributions();
  const feed = useHouseholdFeed();

  // The roster is read HERE rather than taken from `useHouseholdContributions().nameOf`: that one
  // asks for the roster only once there is a shared item to label, and this surface has to name
  // the author of every change even in a household where nobody shares anything personal.
  const me = useHouseholdMe({ enabled: inHousehold });
  const nameOf = (memberSub: string) =>
    me.data?.membership?.members.find(
      (candidate) => candidate.member_sub === memberSub
    )?.display_name ?? null;

  const amountHidden = t("common.amountHidden");
  const money = (cents: number, sign?: "always") =>
    hidden ? amountHidden : formatMoney({ cents, locale: i18n.language, sign });

  const monthLabel = new Date(year, month - 1).toLocaleDateString(i18n.language, {
    month: "long",
  });

  const split = splitHouseholdNetWorth(netWorth.data, contributions.mySub);
  const delta = monthDelta(netWorth.data?.total_cents, snapshots.data, year, month);

  return (
    <div className="flex flex-col gap-grid-gap" data-testid="household-today">
      <PageHeader
        title={t("nav.today")}
        // Mockup `01-hh-today`: "⌂ OUR HOME · TODAY", and no month navigator. The kicker names
        // THIS surface rather than the Finance module the route derives, because the household
        // name already occupies the slot the module would have explained — and the shared ledger's
        // opening question ("what changed while I was away") is not a question about a month, so a
        // period control here would offer to move a view that does not read the period.
        eyebrow={t("nav.today")}
        period={false}
        subtitle={subtitleOf(t, feed.entries, nameOf, feed.mySub)}
        actions={
          <Button
            variant="outline"
            render={<Link to="/settings/household" />}
            data-testid="household-settings-btn"
          >
            <Users data-icon="inline-start" aria-hidden="true" />
            {t("household.todaySettings")}
          </Button>
        }
      />

      {/* The three figures the household opens on, in the order of the question they answer: what
          are we worth, what is left this month, what are we saving for. */}
      <div className="grid gap-grid-gap md:grid-cols-3">
        <MetricTile
          featured
          icon={Landmark}
          label={t("household.summaryNetWorth")}
          value={<Money cents={netWorth.data?.total_cents ?? 0} locale={i18n.language} {...maskProps} />}
          caption={
            delta === null
              ? undefined
              : delta === 0
                ? t("household.todayDeltaFlat")
                : t(delta > 0 ? "household.todayDeltaUp" : "household.todayDeltaDown", {
                    amount: money(Math.abs(delta)),
                  })
          }
          href="/wealth/net-worth"
          linkLabel={`${t("household.summaryNetWorth")}: ${money(netWorth.data?.total_cents ?? 0)}`}
          isLoading={netWorth.isPending}
          data-testid="household-today-net-worth"
        />
        <MetricTile
          icon={Wallet}
          label={t("household.todayBudgetLeft", { month: monthLabel })}
          value={<Money cents={budget.data?.remaining_cents ?? 0} locale={i18n.language} {...maskProps} />}
          caption={t("household.todayBudgetCaption", {
            amount: money(budget.data?.total_target_cents ?? 0),
          })}
          href="/spending/budget"
          isLoading={budget.isPending}
          data-testid="household-today-budget"
        />
        <MetricTile
          icon={Flag}
          label={t("household.todayProjects")}
          value={<Money cents={projects.data?.total_saved_cents ?? 0} locale={i18n.language} {...maskProps} />}
          caption={t("household.todayProjectsCaption", {
            count: projects.data?.active_project_count ?? 0,
          })}
          href="/wealth/projects"
          isLoading={projects.isPending}
          data-testid="household-today-projects"
        />
      </div>

      <div className="grid gap-grid-gap lg:grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)] lg:items-start">
        <ChangeFeed feed={feed} nameOf={nameOf} />
        <WhoBringsWhat split={split} nameOf={nameOf} isLoading={netWorth.isPending} />
      </div>
    </div>
  );
}

/**
 * The header's one sentence. It names the member only when every change is one person's and the
 * roster can name them: "somebody made 3 changes" would be true and useless, and naming the wrong
 * person on a surface about trust is the one thing this line must never do.
 */
function subtitleOf(
  t: (key: string, options?: Record<string, unknown>) => string,
  entries: HouseholdFeedEntry[],
  nameOf: (sub: string) => string | null,
  mySub: string | null
): string {
  const stands = t("household.todayStands");
  if (entries.length === 0) return stands;

  const authors = new Set(entries.map((entry) => entry.member_sub));
  // Never this member's own name: "Nicolas made 3 changes since you last looked" tells the person
  // who made them about themselves in the third person (UX-DR4).
  const name =
    authors.size === 1 && entries[0].member_sub !== mySub
      ? nameOf(entries[0].member_sub)
      : null;

  return name
    ? `${stands} ${t("household.todayChangesBy", { name, count: entries.length })}`
    : `${stands} ${t("household.todayChanges", { count: entries.length })}`;
}

/**
 * FR-14: up to ten human-readable lines, each one a member, an action, an entity, an amount and a
 * relative time. The sentence is built from the entry's KIND, so a row whose shape nobody has
 * written prose for cannot reach the surface (the Rust allow-list is the other half of that).
 */
function ChangeFeed({
  feed,
  nameOf,
}: {
  feed: ReturnType<typeof useHouseholdFeed>;
  nameOf: (sub: string) => string | null;
}) {
  const { t, i18n } = useTranslation();
  const { hidden } = useValuesHidden();

  const amountHidden = t("common.amountHidden");
  const money = (cents: number) =>
    hidden ? amountHidden : formatMoney({ cents, locale: i18n.language });

  return (
    <Card data-testid="household-change-feed">
      <CardHeader>
        <CardTitle icon={History}>{t("household.todayFeedTitle")}</CardTitle>
      </CardHeader>
      <CardContent>
        {feed.isLoading ? (
          <Skeleton rows={4} />
        ) : feed.entries.length === 0 ? (
          <p className="text-body text-ink-dim" data-testid="household-feed-empty">
            {feed.since
              ? t("household.todayFeedEmpty", {
                  time: relativeChangeAge(feed.since, i18n.language) ?? feed.since,
                })
              : t("household.todayFeedEmptyFirst")}
          </p>
        ) : (
          <ul className="flex flex-col">
            {feed.entries.map((entry) => (
              <li
                key={`${entry.kind}-${entry.row_id}`}
                className="flex items-start justify-between gap-3 border-b border-line py-3 last:border-b-0"
                data-testid="household-feed-entry"
              >
                <div className="min-w-0">
                  <p className="text-body text-ink">
                    {t(sentenceKeyOf(entry, entry.member_sub === feed.mySub), {
                      name: nameOf(entry.member_sub) ?? t("household.todayFeedSomeone"),
                      entity: entry.entity,
                      detail: entry.detail ?? "",
                      amount: entry.amount_cents === null ? amountHidden : money(entry.amount_cents),
                    })}
                  </p>
                  <p className="text-caption text-ink-dim">
                    {relativeChangeAge(entry.changed_at, i18n.language)}
                  </p>
                </div>
                {/* UX-DR4: the same avatar chip the budget rows carry (39.3), never a grey
                  * sentence — the month-end question is WHOSE card this was, and the roster's
                  * faces are the two the header already shows. */}
                {entry.from_member_sub && (
                  <span className="shrink-0" data-testid="household-feed-from-chip">
                    <FromMemberChip
                      name={nameOf(entry.from_member_sub)}
                      isMine={entry.from_member_sub === feed.mySub}
                    />
                  </span>
                )}
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}

/**
 * One i18n key per (kind, action) pair — and a parallel `…Mine` sentence for the member's own
 * changes, so "You added…" is a whole sentence rather than "You" interpolated into "{{name}} a
 * ajouté" (UX-DR13: the feed reads as prose in both locales, never as fragments).
 */
function sentenceKeyOf(entry: HouseholdFeedEntry, isMine: boolean): string {
  const kind =
    entry.kind === "project_contribution"
      ? "Project"
      : entry.kind === "expense"
        ? "Expense"
        : entry.kind === "account"
          ? "Account"
          : "Asset";
  const action = entry.action === "added" ? "Added" : "Updated";

  return `household.todayFeed${kind}${action}${isMine ? "Mine" : ""}`;
}

/**
 * FR-21 / UX-DR13: the contribution split, as one bar and a named legend.
 *
 * The figures are 38.4's partition (`splitHouseholdNetWorth`), so the legend's rows sum to the
 * household net worth in the stat above by construction instead of by three independent sums that
 * can disagree by a cent. A negative or zero section takes no band — a bar cannot draw a debt —
 * but it keeps its legend row, because "my share is below zero" is exactly what a member needs to
 * read rather than have hidden.
 */
function WhoBringsWhat({
  split,
  nameOf,
  isLoading,
}: {
  split: ReturnType<typeof splitHouseholdNetWorth>;
  nameOf: (sub: string) => string | null;
  isLoading: boolean;
}) {
  const { t, i18n } = useTranslation();
  const { maskProps } = useValuesHidden();

  const rows = [
    { key: "joint", label: t("household.donutJoint"), cents: split.jointCents, step: 4 },
    ...(split.mine
      ? [
          {
            key: `mine-${split.mine.member_sub}`,
            label: t("household.donutYourShares"),
            cents: split.mine.net_cents,
            step: 2,
          },
        ]
      : []),
    ...split.others.map((member, index) => ({
      key: member.member_sub,
      label: t("household.donutMemberShares", {
        name: nameOf(member.member_sub) ?? t("household.todayFeedSomeone"),
      }),
      cents: member.net_cents,
      step: 6 + index,
    })),
  ];

  const positive = rows.filter((row) => row.cents > 0);
  const total = positive.reduce((sum, row) => sum + row.cents, 0);

  return (
    <Card data-testid="household-who-brings-what">
      <CardHeader>
        <CardTitle icon={ChartPie}>{t("household.todayWhoBringsWhat")}</CardTitle>
      </CardHeader>
      <CardContent>
        {isLoading ? (
          <Skeleton rows={3} />
        ) : (
          <>
            <div
              className="flex h-3 overflow-hidden rounded-full bg-track"
              aria-hidden="true"
              data-testid="household-split-bar"
            >
              {positive.map((row, index) => (
                <div
                  key={row.key}
                  data-chart-segment=""
                  data-testid="household-split-segment"
                  style={{
                    flexGrow: total > 0 ? row.cents / total : 1,
                    flexBasis: 0,
                    minWidth: 2,
                    backgroundColor: `var(--chart-${row.step})`,
                    borderLeft: index > 0 ? "1px solid var(--card)" : undefined,
                  }}
                />
              ))}
            </div>

            <dl className="mt-4 flex flex-col" data-testid="household-split-legend">
              {rows.map((row) => (
                <div
                  key={row.key}
                  className="flex items-baseline justify-between gap-3 py-2"
                  data-testid="household-split-legend-item"
                >
                  <dt className="flex min-w-0 items-center gap-2 text-body text-ink">
                    <span
                      aria-hidden="true"
                      className="size-2 shrink-0 rounded-full"
                      style={{ backgroundColor: `var(--chart-${row.step})` }}
                    />
                    <span className="truncate">{row.label}</span>
                  </dt>
                  <dd className="money shrink-0 font-bold text-ink">
                    <Money cents={row.cents} locale={i18n.language} {...maskProps} />
                  </dd>
                </div>
              ))}
            </dl>

            <p className="mt-2 text-caption text-ink-dim">{t("household.todaySharesNote")}</p>
          </>
        )}
      </CardContent>
    </Card>
  );
}

/**
 * What the month has added to the household's net worth, from the last snapshot taken BEFORE this
 * month began — never from the previous row of the series, which may be yesterday's.
 *
 * `null` when no such snapshot exists: a household that started this month has no month to compare
 * with, and showing the whole balance as this month's gain would be a lie by arithmetic.
 */
function monthDelta(
  totalCents: number | undefined,
  snapshots: { snapshot_date: string; total_cents: number }[] | undefined,
  year: number,
  month: number
): number | null {
  if (totalCents === undefined || !snapshots?.length) return null;

  const firstOfMonth = `${year}-${String(month).padStart(2, "0")}-01`;
  const before = snapshots.filter((snapshot) => snapshot.snapshot_date < firstOfMonth);
  if (before.length === 0) return null;

  const start = before[before.length - 1];
  return totalCents - start.total_cents;
}

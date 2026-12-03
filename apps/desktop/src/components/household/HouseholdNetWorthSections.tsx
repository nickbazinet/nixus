import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { ArrowRight, Clock, House } from "lucide-react";
import {
  Card,
  CardAction,
  CardContent,
  CardHeader,
  CardTitle,
  Money,
} from "@nixus/shared";
import { AccountAvatar } from "@/components/auth/AccountAvatar";
import { useMaskProps } from "@/contexts/ValuesVisibilityContext";
import { relativeChangeAge } from "@/lib/householdAttribution";
import {
  displayAmountCents,
  type ContributionGroup,
} from "@/lib/householdContributions";
import type { HouseholdNetWorthSplit } from "@/lib/householdNetWorth";

/**
 * UX-DR10 / FR-22: the household's net worth as three sections — Joint, Your shares, and each
 * partner's shares — whose subtotals sum to the hero total (mockup `04-hh-networth`).
 *
 * The subtotals are NOT computed here. Every member figure is the one Rust folded from the cached
 * projections and the Joint figure is the remainder of the hero total, so the cards are a
 * partition of the number above them rather than three sums that could disagree with it. What
 * this component owns is the itemisation: which rows make a section up, and the two things only a
 * section can say — where a member edits what they share, and how old a partner's figures are.
 */
interface SectionLine {
  key: string;
  label: string;
  caption?: string | null;
  cents: number;
}

function SectionCard({
  title,
  icon,
  subtotalCents,
  lines,
  emptyLabel,
  footer,
  testId,
}: {
  title: React.ReactNode;
  icon?: React.ReactNode;
  subtotalCents: number;
  lines: SectionLine[];
  emptyLabel?: string;
  footer?: React.ReactNode;
  testId: string;
}) {
  const { i18n } = useTranslation();
  const maskProps = useMaskProps();

  return (
    <Card data-testid={testId}>
      <CardHeader>
        <CardTitle>
          <span className="flex items-center gap-2">
            {icon}
            {title}
          </span>
        </CardTitle>
        <CardAction className="self-center">
          <span
            className="money text-h2 font-bold text-ink"
            data-testid={`${testId}-subtotal`}
          >
            <Money
              cents={subtotalCents}
              locale={i18n.language}
              {...maskProps}
            />
          </span>
        </CardAction>
      </CardHeader>
      <CardContent>
        {lines.length === 0 && emptyLabel ? (
          <p className="py-3.5 text-caption text-ink-dim">{emptyLabel}</p>
        ) : (
          <ul>
            {lines.map((line) => (
              <li
                key={line.key}
                className="flex items-center gap-3 border-b border-line py-3.5 last:border-b-0"
                data-testid={`${testId}-line`}
              >
                <div className="min-w-0 flex-1">
                  <p className="truncate text-label text-ink">{line.label}</p>
                  {line.caption && (
                    <p className="truncate text-caption text-ink-dim">
                      {line.caption}
                    </p>
                  )}
                </div>
                <span className="money shrink-0 text-label font-bold text-ink">
                  <Money
                    cents={line.cents}
                    locale={i18n.language}
                    {...maskProps}
                  />
                </span>
              </li>
            ))}
          </ul>
        )}
        {footer}
      </CardContent>
    </Card>
  );
}

/**
 * One member's shared items as lines: the same amounts the Accounts and Assets pages show.
 *
 * A RESIDUAL line closes the gap between the rows and the subtotal. The subtotal is Rust's own
 * figure and it counts every shared item, while `ContributionGroup` deliberately drops stock
 * holdings from its itemisation (UX-DR9: listing them would expose a partner's book line by line)
 * — so without this line a member who shares a holding would see a card whose rows add up to less
 * than its own total, which is the one thing a section card may never do.
 */
function memberLines(
  group: ContributionGroup | null,
  subtotalCents: number,
  otherLabel: string
): SectionLine[] {
  if (!group) return [];

  const lines = [...group.accounts, ...group.assets].map((item) => ({
    key: item.source_uuid,
    label: item.name,
    caption: item.institution,
    cents: displayAmountCents(item),
  }));

  const residual =
    subtotalCents - lines.reduce((sum, line) => sum + line.cents, 0);
  if (residual !== 0) {
    lines.push({
      key: "other-shared",
      label: otherLabel,
      caption: null,
      cents: residual,
    });
  }

  return lines;
}

export function HouseholdNetWorthSections({
  split,
  mine,
  others,
  nameOf,
  jointLines,
}: {
  split: HouseholdNetWorthSplit;
  mine: ContributionGroup | null;
  others: ContributionGroup[];
  nameOf: (memberSub: string) => string | null;
  /** The household's own holdings and debts, itemised by the page that already groups them. */
  jointLines: SectionLine[];
}) {
  const { t, i18n } = useTranslation();

  return (
    <div
      className="grid gap-grid-gap md:grid-cols-2 xl:grid-cols-3"
      data-testid="household-net-worth-sections"
    >
      <SectionCard
        testId="household-net-worth-joint"
        title={t("household.donutJoint")}
        icon={<House className="size-4 text-ink-dim" aria-hidden="true" />}
        subtotalCents={split.jointCents}
        lines={jointLines}
      />

      {/* Always rendered, even with nothing in it: this card is where a member goes to START
        * sharing, and an absent card would answer "why is my share not here?" with silence. */}
      <SectionCard
        testId="household-net-worth-mine"
        title={t("household.donutYourShares")}
        subtotalCents={split.mine?.net_cents ?? 0}
        lines={memberLines(
          mine,
          split.mine?.net_cents ?? 0,
          t("household.netWorthOtherShared")
        )}
        emptyLabel={t("household.netWorthNothingShared")}
        footer={
          <Link
            to="/settings/household"
            className="mt-3 inline-flex items-center gap-1 text-label font-bold text-brand-ink underline underline-offset-2"
            data-testid="household-net-worth-choose-shares"
          >
            {t("household.netWorthChooseShares")}
            <ArrowRight className="size-4" aria-hidden="true" />
          </Link>
        }
      />

      {split.others.map((member) => {
        const group =
          others.find((candidate) => candidate.memberSub === member.member_sub) ??
          null;
        const name = nameOf(member.member_sub);
        const age = group?.asOf
          ? relativeChangeAge(group.asOf, i18n.language)
          : null;

        return (
          <SectionCard
            key={member.member_sub}
            testId="household-net-worth-member"
            title={
              <span className="flex items-center gap-2">
                {name && (
                  <AccountAvatar
                    avatar={null}
                    premium={false}
                    sizeClassName="size-6"
                    alt=""
                    name={name}
                    imageTestId="household-net-worth-member-avatar-image"
                    placeholderTestId="household-net-worth-member-avatar"
                  />
                )}
                {name
                  ? t("household.donutMemberShares", { name })
                  : t("household.sharedByMemberUnnamed")}
              </span>
            }
            subtotalCents={member.net_cents}
            lines={memberLines(
              group,
              member.net_cents,
              t("household.netWorthOtherShared")
            )}
            emptyLabel={t("household.netWorthMemberSharesNothing")}
            footer={
              // The partner's figures are as old as the projection they published, and this is the
              // one place that says so: a number with no age reads as current (UX-DR6).
              age && (
                <p
                  className="mt-3 flex items-center gap-1.5 text-caption text-ink-dim"
                  data-testid="household-net-worth-member-as-of"
                >
                  <Clock className="size-3.5 shrink-0" aria-hidden="true" />
                  {t("household.sharedAsOf", { age })}
                </p>
              )
            }
          />
        );
      })}
    </div>
  );
}

export type { SectionLine };

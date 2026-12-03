import type { MemberContribution, NetWorthCurrent } from "@/lib/types";

/**
 * FR-21 / FR-22 / UX-DR10: the household's net worth, split into the three sections the Net worth
 * page shows.
 *
 * THE SUBTOTALS CANNOT FAIL TO SUM TO THE HERO TOTAL, and that is the whole reason this lives
 * here rather than in the page. Every member figure is Rust's own (`NetWorthCurrent.members`,
 * folded from the cached projections with the debt and stock rules `db::household` owns), and the
 * Joint figure is DERIVED as the remainder — so the three cards are a partition of one number
 * instead of three independent sums that can disagree by a cent.
 */
export interface HouseholdNetWorthSplit {
  /** The hero figure: joint plus every member's share. */
  totalCents: number;
  /** The household's own accounts and assets minus its own debts. */
  jointCents: number;
  /** This member's own share, or `null` when they share nothing. */
  mine: MemberContribution | null;
  /** Every other member's, in the order Rust ordered them (by `member_sub`). */
  others: MemberContribution[];
}

const EMPTY: HouseholdNetWorthSplit = {
  totalCents: 0,
  jointCents: 0,
  mine: null,
  others: [],
};

export function splitHouseholdNetWorth(
  netWorth: NetWorthCurrent | undefined,
  mySub: string | null
): HouseholdNetWorthSplit {
  if (!netWorth) return EMPTY;

  const members = netWorth.members ?? [];
  const shared = members.reduce((sum, member) => sum + member.net_cents, 0);

  return {
    totalCents: netWorth.total_cents,
    jointCents: netWorth.total_cents - shared,
    // "Mine" is decided by the `member_sub` the household dataset knows itself by, never by the
    // install: a member's second computer is still them (36.11's rule).
    mine: members.find((member) => member.member_sub === mySub) ?? null,
    others: members.filter((member) => member.member_sub !== mySub),
  };
}

/** The three sections' subtotals, in render order — what the page asserts its hero against. */
export function sectionSubtotals(split: HouseholdNetWorthSplit): number[] {
  return [
    split.jointCents,
    ...(split.mine ? [split.mine.net_cents] : []),
    ...split.others.map((member) => member.net_cents),
  ];
}

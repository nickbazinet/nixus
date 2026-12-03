import type { HouseholdProjectionItem } from "@nixus/shared";
import { householdProjectionItemAmountCents } from "@nixus/shared";
import { isLiabilityAccountType } from "@/lib/accountUtils";
import { STOCK_ASSET_TYPE } from "@/lib/assetUtils";

/**
 * FR-18 / UX-DR6: the partner's shared items, as the household view reads them.
 *
 * One cached projection item, labelled with the member who shares it. The item members are the
 * projection contract's own (`@nixus/shared`), so `householdProjectionItemAmountCents` stays the
 * only place the kind-to-money rule lives on this side too.
 */
export interface HouseholdContribution extends HouseholdProjectionItem {
  readonly member_sub: string;
}

/** The shared items of ONE member, split the way the two surfaces render them. */
export interface ContributionGroup {
  memberSub: string;
  /** Decided by the caller against `household_me`'s own sub — a member's second computer is them. */
  isMine: boolean;
  /** Accounts and liability accounts, in the order the cache gave them. */
  accounts: HouseholdContribution[];
  /**
   * Passive assets, WITHOUT stock holdings: a holding lives inside an account whose balance is
   * what its owner shares, so itemizing it here would both expose another person's book line by
   * line and count the same money twice (UX-DR9).
   */
  assets: HouseholdContribution[];
  /** The newest `as_of` among this member's items: how current their half of the picture is. */
  asOf: string | null;
}

/** A liability is an account TYPE, so the debt side of a projection is read off `item_type`. */
export function isDebtContribution(item: HouseholdContribution): boolean {
  return item.kind === "account" && isLiabilityAccountType(item.item_type);
}

/**
 * The item's contribution as the surface shows it: a debt is NEGATIVE.
 *
 * The stored sign is whatever the owner's ledger holds (a card balance may be either), so it is
 * normalised here rather than trusted — the row and the group subtotal must not disagree about
 * which way a debt points.
 */
export function displayAmountCents(item: HouseholdContribution): number {
  const amount = householdProjectionItemAmountCents(item);
  if (amount === null) return 0;

  return isDebtContribution(item) ? -Math.abs(amount) : amount;
}

function newest(first: string | null, second: string): string | null {
  if (first === null) return second;
  return second > first ? second : first;
}

/**
 * Groups the cache by member, mine first.
 *
 * Mine first because the mockup reads that way only after the partners': `02-hh-accounts` puts
 * "Shared by you" last, under the member groups, so the caller renders `others` then `mine`. The
 * ORDER inside a member is the cache's own (member, kind, name), so two renders of the same data
 * list the same rows in the same places.
 */
export function groupContributions(
  items: HouseholdContribution[],
  mySub: string | null
): { mine: ContributionGroup | null; others: ContributionGroup[] } {
  const byMember = new Map<string, ContributionGroup>();

  for (const item of items) {
    const group = byMember.get(item.member_sub) ?? {
      memberSub: item.member_sub,
      isMine: mySub !== null && item.member_sub === mySub,
      accounts: [],
      assets: [],
      asOf: null,
    };

    if (item.kind === "account") group.accounts.push(item);
    else if (item.item_type !== STOCK_ASSET_TYPE) group.assets.push(item);

    group.asOf = newest(group.asOf, item.as_of);
    byMember.set(item.member_sub, group);
  }

  const groups = [...byMember.values()];

  return {
    mine: groups.find((group) => group.isMine) ?? null,
    others: groups.filter((group) => !group.isMine),
  };
}

/** The asset side of one member's shared ACCOUNTS: what the Shared by members card counts. */
export function sharedAccountAssetsCents(group: ContributionGroup): number {
  return group.accounts
    .filter((item) => !isDebtContribution(item))
    .reduce((sum, item) => sum + displayAmountCents(item), 0);
}

/** What one member's shared accounts OWE, always positive. */
export function sharedDebtsCents(group: ContributionGroup): number {
  return group.accounts
    .filter(isDebtContribution)
    .reduce((sum, item) => sum + Math.abs(displayAmountCents(item)), 0);
}

/** One member's shared passive assets. */
export function sharedAssetsCents(group: ContributionGroup): number {
  return group.assets.reduce((sum, item) => sum + displayAmountCents(item), 0);
}

/** A group's own subtotal, net: the figure beside "Shared by <Name>" on Accounts. */
export function groupNetCents(group: ContributionGroup): number {
  return group.accounts.reduce((sum, item) => sum + displayAmountCents(item), 0);
}

/** Everything one member brings to the household's assets — accounts and things they own. */
export function memberAssetShareCents(group: ContributionGroup): number {
  return sharedAccountAssetsCents(group) + sharedAssetsCents(group);
}

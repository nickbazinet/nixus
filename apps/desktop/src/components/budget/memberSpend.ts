import type { BudgetCategoryStatus, Expense } from "@/lib/types";

/**
 * Mockup `06-hh-budget`'s segmented filter (FR-24, UX-DR4, UX-DR12).
 *
 * `members` is "added by members": the household copies of expenses one of us paid from a personal
 * card (`expenses.from_member_sub`, written by 39.1's ingest). `joint` is everything else — what
 * was paid from an account the household holds.
 */
export type MemberSpendFilter = "everyone" | "joint" | "members";

export const MEMBER_SPEND_FILTERS = [
  "everyone",
  "joint",
  "members",
] as const satisfies readonly MemberSpendFilter[];

/** Was this row added by a member from their own card? `addedBy` holds only such rows. */
export function isAddedByMember(
  expense: Expense,
  addedBy: Map<number, string>
): boolean {
  return addedBy.has(expense.id);
}

/** What the members added this month, whatever segment is on screen — the sub-line's figure. */
export function addedByMembersCents(
  expenses: Expense[],
  addedBy: Map<number, string>
): number {
  return expenses.reduce(
    (sum, expense) => (addedBy.has(expense.id) ? sum + expense.amount_cents : sum),
    0
  );
}

/** The month's rows, narrowed to the selected segment. `everyone` is the input untouched. */
export function expensesForFilter(
  expensesByCategory: Record<number, Expense[]>,
  addedBy: Map<number, string>,
  filter: MemberSpendFilter
): Record<number, Expense[]> {
  if (filter === "everyone") return expensesByCategory;
  const wanted = filter === "members";

  return Object.fromEntries(
    Object.entries(expensesByCategory).map(([categoryId, expenses]) => [
      categoryId,
      expenses.filter((expense) => isAddedByMember(expense, addedBy) === wanted),
    ])
  );
}

/**
 * Each category's spend, restated for the segment on screen, so group totals and the KPI row agree
 * with the rows underneath them.
 *
 * Recomputed from the ROWS rather than asked of the database again: the same expenses the surface
 * is already showing are the ones the figure is made of, so a segment can never disagree with its
 * own list — and no new SQL path can drift from `get_budget_status`.
 *
 * A savings-project line keeps its figure under `joint` and reads 0 under `members`: its "spent" is
 * money set aside through project contributions, which no member adds from a personal card.
 */
export function statusesForFilter(
  statuses: BudgetCategoryStatus[],
  expensesByCategory: Record<number, Expense[]>,
  filter: MemberSpendFilter
): BudgetCategoryStatus[] {
  if (filter === "everyone") return statuses;

  return statuses.map((status) => {
    if (status.project_id != null) {
      return filter === "members" ? { ...status, spent_cents: 0 } : status;
    }
    const spent = (expensesByCategory[status.id] ?? []).reduce(
      (sum, expense) => sum + expense.amount_cents,
      0
    );
    return { ...status, spent_cents: spent };
  });
}

/** The segment's own "Spent so far", summed from the categories it restated. */
export function spentCentsOf(statuses: BudgetCategoryStatus[]): number {
  return statuses.reduce((sum, status) => sum + status.spent_cents, 0);
}

/**
 * Where the selection is kept, PER HOUSEHOLD: a member who belongs to one household today and
 * another tomorrow must not inherit "Added by members" from the other one's review.
 */
export function memberSpendFilterKey(householdId: string | null): string {
  return `nixus.household.budgetFilter.${householdId ?? "none"}`;
}

/** A stored value this build does not recognise falls back to the whole picture. */
export function parseMemberSpendFilter(value: string | null): MemberSpendFilter {
  return MEMBER_SPEND_FILTERS.find((filter) => filter === value) ?? "everyone";
}

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import { useHouseholdStatus, useInHouseholdView } from "@/hooks/useHousehold";

/** One household budget category, as `household_budget_categories` answers it. */
export interface HouseholdCategory {
  name: string;
  group_name: string;
  identity: string | null;
}

/** One expense of this ledger that is in the household budget. */
export interface AssignedExpense {
  expense_id: number;
  category_name: string;
}

/**
 * FR-24: may this surface offer "Add to household budget" at all?
 *
 * An ACTIVE member in their PERSONAL view, and nothing else. `grace` is deliberately excluded —
 * HD-9 brokers a read-only session, so the message could never be published — and the household
 * view has nothing to assign. The backend refuses regardless (`commands::household_budget`), so a
 * stale `true` costs an honest refusal and never a wrong write.
 */
export function useCanAssignToHousehold(): boolean {
  const status = useHouseholdStatus().data ?? null;
  const { inHousehold } = useInHouseholdView();

  return (
    !inHousehold &&
    status?.member_status === "active" &&
    status?.household_id != null
  );
}

/** The expense ids this ledger shows the `In household budget` chip on. */
export function useAssignedExpenses() {
  const enabled = useCanAssignToHousehold();

  return useQuery({
    queryKey: queryKeys.household.assignedExpenses,
    queryFn: () => invoke<AssignedExpense[]>("household_assigned_expenses"),
    enabled,
    retry: false,
  });
}

/**
 * The last-known household categories for the picker.
 *
 * Read from this computer's cache, so it answers offline and while the personal ledger is the open
 * one (`household::categories`). An empty list is a member who has not opened the shared ledger
 * here yet, which the dialog says in words rather than treating as an error.
 */
export function useHouseholdCategories() {
  const enabled = useCanAssignToHousehold();

  return useQuery({
    queryKey: queryKeys.household.budgetCategories,
    queryFn: () => invoke<HouseholdCategory[]>("household_budget_categories"),
    enabled,
    retry: false,
  });
}

/**
 * The household category whose name matches the personal one, case-insensitively (FR-24).
 *
 * The same rule the ingest resolves by (39.1), so what the `Same name` chip claims is what the
 * household will actually do with the message.
 */
export function matchHouseholdCategory(
  categories: HouseholdCategory[],
  personalCategoryName: string | undefined
): HouseholdCategory | undefined {
  if (!personalCategoryName) return undefined;
  const needle = personalCategoryName.trim().toLowerCase();

  return categories.find(
    (category) => category.name.trim().toLowerCase() === needle
  );
}

function useInvalidate() {
  const queryClient = useQueryClient();

  return () => {
    queryClient.invalidateQueries({ queryKey: queryKeys.household.all });
    queryClient.invalidateQueries({ queryKey: queryKeys.expenses });
    queryClient.invalidateQueries({ queryKey: queryKeys.budgetGroups });
  };
}

export function useAssignToHousehold() {
  const invalidate = useInvalidate();

  return useMutation({
    mutationFn: (input: {
      expense_ids: number[];
      category_name: string;
      category_identity: string | null;
    }) => invoke<number>("household_assign_expenses", input),
    onSuccess: invalidate,
  });
}

export function useRemoveFromHouseholdBudget() {
  const invalidate = useInvalidate();

  return useMutation({
    mutationFn: (expenseIds: number[]) =>
      invoke<number>("household_remove_from_budget", {
        expense_ids: expenseIds,
      }),
    onSuccess: invalidate,
  });
}

/**
 * Deleting an assigned original, with the member's answer to the two-way prompt (FR-26).
 *
 * One command rather than an unassign followed by a delete: both halves are one transaction, so
 * there is no order in which the original is gone and the household still holds a copy nothing
 * can remove.
 */
export function useDeleteAssignedExpense() {
  const invalidate = useInvalidate();

  return useMutation({
    mutationFn: (input: { expense_id: number; keep_household_copy: boolean }) =>
      invoke<void>("household_delete_assigned_expense", input),
    onSuccess: invalidate,
  });
}

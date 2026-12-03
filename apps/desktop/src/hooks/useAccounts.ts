import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import type {
  Account,
  CreateAccountInput,
  UpdateAccountBalanceInput,
  UpdateAccountInput,
} from "@/lib/types";

export function useAccounts() {
  return useQuery({
    queryKey: queryKeys.accounts,
    queryFn: () => invoke<Account[]>("get_accounts"),
  });
}

export function useCreateAccount() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: CreateAccountInput) =>
      invoke<Account>("create_account", {
        name: input.name,
        institution: input.institution,
        account_type: input.account_type,
        currency: input.currency,
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.accounts });
      queryClient.invalidateQueries({ queryKey: queryKeys.netWorthCurrent });
      queryClient.invalidateQueries({ queryKey: queryKeys.netWorthSnapshotsRecent });
      queryClient.invalidateQueries({ queryKey: queryKeys.financialHealth });
    },
  });
}

export function useUpdateAccountBalance() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: UpdateAccountBalanceInput) =>
      invoke<Account>("update_account_balance", {
        id: input.id,
        balance_cents: input.balance_cents,
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.accounts });
      queryClient.invalidateQueries({ queryKey: queryKeys.netWorthCurrent });
      queryClient.invalidateQueries({ queryKey: queryKeys.netWorthSnapshotsRecent });
      queryClient.invalidateQueries({ queryKey: queryKeys.financialHealth });
    },
  });
}

export function useUpdateAccount() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: UpdateAccountInput) =>
      invoke<Account>("update_account", {
        id: input.id,
        name: input.name,
        institution: input.institution,
        account_type: input.account_type,
        currency: input.currency,
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.accounts });
      queryClient.invalidateQueries({ queryKey: queryKeys.financialHealth });
    },
  });
}

export function useDeleteAccount() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (id: number) => invoke<void>("delete_account", { id }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.accounts });
      queryClient.invalidateQueries({ queryKey: queryKeys.netWorthCurrent });
      queryClient.invalidateQueries({ queryKey: queryKeys.netWorthSnapshotsRecent });
      queryClient.invalidateQueries({ queryKey: queryKeys.financialHealth });
      // Deleting an account nulls the link on recurring income templates, so a cached row would
      // keep sending the dead account_id on its next toggle.
      queryClient.invalidateQueries({
        queryKey: queryKeys.recurringIncomeTemplates,
      });
    },
  });
}

/**
 * FR-17: the share flag on one account.
 *
 * It invalidates `accounts` and nothing else: the flag is a privacy decision, not a balance, so no
 * net-worth figure, no financial-health score and no budget reading changes with it (FR-21 keeps
 * personal net worth untouched by sharing). The backend writes that one column and nothing more.
 */
export function useSetAccountShared() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: { id: number; share_with_household: boolean }) =>
      invoke<Account>("set_account_share_with_household", {
        id: input.id,
        share_with_household: input.share_with_household,
      }),
    // The row the command answered with replaces its entry at once: the switch is a controlled
    // input, so it only moves when the list does, and waiting for a refetch left it looking
    // pressed-and-ignored.
    onSuccess: (updated) => {
      queryClient.setQueryData<Account[]>(queryKeys.accounts, (list) =>
        list?.map((account) => (account.id === updated.id ? updated : account))
      );
      queryClient.invalidateQueries({ queryKey: queryKeys.accounts });
    },
  });
}

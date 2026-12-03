import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import { useInHouseholdView, isHouseholdMember, useHouseholdStatus } from "@/hooks/useHousehold";

/** `household::duplicates::DuplicatePrompt`, snake_case off the wire. */
export interface DuplicatePrompt {
  household_account_id: number;
  household_identity: string;
  household_name: string;
  institution: string;
  account_type: string;
  personal_identity: string;
  personal_name: string;
  personal_institution: string;
  personal_balance_cents: number;
  personal_currency: string;
  /** The member who moved the account in. The surface resolves the NAME from the roster. */
  moved_by_sub: string;
}

export interface BlockedRemoval {
  personal_name: string;
  reason: string;
}

export interface DuplicateState {
  prompts: DuplicatePrompt[];
  blocked: BlockedRemoval[];
}

/** The three answers, spelled as `household::duplicates` spells them. */
export const DUPLICATE_VERDICTS = {
  yes: "yes",
  no: "no",
  later: "later",
} as const;

export type DuplicateVerdict =
  (typeof DUPLICATE_VERDICTS)[keyof typeof DUPLICATE_VERDICTS];

/**
 * FR-33: the duplicate callouts for household Accounts, and the removals a project-funding block
 * refused.
 *
 * Household view only and only for a member: the command answers empty everywhere else, so this
 * is the difference between one wasted IPC call per Accounts render and none. A rejection degrades
 * to "no callout" — a suggestion must never cost the member their accounts list.
 */
export function useDuplicateState(): DuplicateState {
  const { inHousehold } = useInHouseholdView();
  const status = useHouseholdStatus().data ?? null;

  const query = useQuery({
    queryKey: queryKeys.household.duplicatePrompts,
    queryFn: () => invoke<DuplicateState>("household_duplicate_prompts"),
    enabled: inHousehold && isHouseholdMember(status),
    retry: false,
  });

  return query.data ?? { prompts: [], blocked: [] };
}

/**
 * Records one answer. The `Yes` delete itself happens on the next personal activation (the
 * publisher loop carries it out), so this mutation's success means "written down", never "removed"
 * — which is why the callout's footnote talks about the 30-day undo rather than a result.
 */
export function useResolveDuplicate() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: {
      prompt: DuplicatePrompt;
      verdict: DuplicateVerdict;
    }) =>
      invoke<void>("household_resolve_duplicate", {
        household_identity: input.prompt.household_identity,
        personal_identity: input.prompt.personal_identity,
        personal_name: input.prompt.personal_name,
        verdict: input.verdict,
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.household.duplicatePrompts,
      });
    },
  });
}

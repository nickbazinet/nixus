import { useQuery } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import {
  isHouseholdMember,
  useHouseholdStatus,
  useInHouseholdView,
} from "@/hooks/useHousehold";

/** `commands::household_summary::HouseholdSummaryView`, snake_case off the wire. */
export interface HouseholdSummaryAnswer {
  household_id: string;
  household_name: string;
  net_worth_cents: number;
  budget_left_cents: number;
  /** RFC 3339, the moment the figures were read off the shared ledger. */
  as_of: string;
  /** FR-37: a household head has been seen since those figures were taken. */
  partner_changed: boolean;
  partner_name: string | null;
}

export interface HouseholdSummaryModel {
  /** FR-37: a non-member has no card at all, not an empty one. */
  visible: boolean;
  householdName: string;
  /** `null` for a member who has never opened the household on this computer. */
  summary: HouseholdSummaryAnswer | null;
  /** The partner's name, for the "made changes since then" line. */
  partnerName: string | null;
  isLoading: boolean;
}

/**
 * The household glance on a member's personal Today (FR-37, UX-DR14).
 *
 * The figures come from `household_summary`, which is a read of one small file at the global root
 * and never of a dataset: one dataset is open at a time (AD-6), so the personal ledger cannot read
 * the household's balances — the swap out of household view caches them
 * (`household_cache_summary`) and this answers that cache.
 *
 * `enabled` only for a MEMBER in personal view: a non-member's Today must cost no extra IPC call,
 * and in household view the real figures are on the surface itself. `retry: false` plus a
 * rejection degrading to "nothing cached" for the same reason `useHouseholdStatus` does it — a
 * card on the first surface of the app may not have an error state.
 */
export function useHouseholdSummary(): HouseholdSummaryModel {
  const statusQuery = useHouseholdStatus();
  const status = statusQuery.data ?? null;
  const member = isHouseholdMember(status);
  const { inHousehold } = useInHouseholdView();
  const enabled = member && !inHousehold;

  const query = useQuery({
    queryKey: queryKeys.household.summary,
    queryFn: () => invoke<HouseholdSummaryAnswer | null>("household_summary"),
    enabled,
    retry: false,
  });

  return {
    visible: enabled,
    householdName: status?.household_name ?? "",
    summary: query.data ?? null,
    // The membership cache names the partner with no network call. The cached figures carry the
    // name they were taken with as well; that one wins, because the line is about the moment the
    // figures are from.
    partnerName:
      query.data?.partner_name ?? status?.partner?.display_name ?? null,
    isLoading: enabled && query.isPending,
  };
}

import { useQuery } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/lib/constants";
import { useInHouseholdView } from "@/hooks/useHousehold";

/** `db::household::HouseholdFeedEntry`, snake_case off the wire. */
export interface HouseholdFeedEntry {
  kind: "expense" | "account" | "asset" | "project_contribution";
  row_id: number;
  member_sub: string;
  action: "added" | "updated";
  entity: string;
  /** An expense's budget category; `null` for every other kind. */
  detail: string | null;
  amount_cents: number | null;
  /** Story 39.1/39.2: whose personal card paid an assigned expense. */
  from_member_sub: string | null;
  changed_at: string;
}

/** `commands::household_ledger::HouseholdTodayFeed`. */
interface HouseholdTodayFeedAnswer {
  /** When this computer last LEFT household view; `null` on a first visit. */
  since: string | null;
  my_sub: string | null;
  entries: HouseholdFeedEntry[];
}

export interface HouseholdFeedModel {
  entries: HouseholdFeedEntry[];
  since: string | null;
  /**
   * The member THIS computer is, from the open household dataset's own registry entry — `null`
   * outside household view. Carried here rather than taken from `useHouseholdContributions` so a
   * feed line can read "You added…" (UX-DR4/13) without waiting on the contributions read, which
   * only runs once there is a shared item to label.
   */
  mySub: string | null;
  isLoading: boolean;
}

/**
 * FR-14 / UX-DR13: the changes another member's computer made to the shared ledger since this one
 * last left household view.
 *
 * `enabled` only in household view — the feed is a read of the HOUSEHOLD dataset's own sync
 * bookkeeping, so there is nothing to read anywhere else and a personal Today costs no extra IPC
 * call. One query, no event subscription: the question is "what changed while I was away", whose
 * answer is fixed for the length of the visit, and a feed that reshuffled under the cursor as
 * cycles landed would be a different (and worse) surface.
 */
export function useHouseholdFeed(): HouseholdFeedModel {
  const { inHousehold } = useInHouseholdView();

  const feed = useQuery({
    queryKey: queryKeys.household.todayFeed,
    queryFn: () => invoke<HouseholdTodayFeedAnswer>("household_today_feed"),
    enabled: inHousehold,
    retry: false,
  });

  return {
    entries: feed.data?.entries ?? [],
    since: feed.data?.since ?? null,
    mySub: feed.data?.my_sub ?? null,
    isLoading: inHousehold && feed.isPending,
  };
}

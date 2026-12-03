import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { queryKeys } from "@/lib/constants";
import {
  isHouseholdMember,
  useHouseholdStatus,
  useInHouseholdView,
} from "@/hooks/useHousehold";
import { useHouseholdMe } from "@/hooks/useHouseholdAdmin";
import {
  groupContributions,
  type ContributionGroup,
  type HouseholdContribution,
} from "@/lib/householdContributions";

/** The sync actor's "a cycle applied something" event, which is also when a projection may have moved. */
const SYNC_APPLIED_EVENT = "sync:applied";

/** `commands::household_ledger::HouseholdContributions`, snake_case off the wire. */
interface ContributionsAnswer {
  /** The member this computer is signed in as, or `null` outside household view. */
  member_sub: string | null;
  items: HouseholdContribution[];
}

export interface HouseholdContributionsModel {
  /**
   * The member THIS computer is, from the open dataset's own registry entry (38.3) — `null`
   * outside household view.
   *
   * Exposed alongside the groups because a member who shares nothing has no `mine` group, and
   * "which of these figures is mine" still has an answer then (Story 38.4's section cards).
   */
  mySub: string | null;
  /** This member's own shared items, read back from their OWN published projection. */
  mine: ContributionGroup | null;
  /** Every other member's, in cache order. */
  others: ContributionGroup[];
  /** The display name of one member, or `null` when the roster cannot name them. */
  nameOf: (memberSub: string) => string | null;
  isLoading: boolean;
}

/**
 * FR-18 / FR-36: the members' shared items in household view, fetched on open and after each
 * household sync cycle, read from the local cache in between.
 *
 * The QUERY calls the refreshing command, deliberately: `household_contributions_refresh` fetches
 * every member's projection and then answers the cache, and it never fails because of the network
 * — an unreachable store answers the cache untouched, which is the offline criterion rather than
 * an error state. So one call covers "opened the household" and "offline with yesterday's
 * numbers", and there is no arrangement where the surface shows nothing because a fetch failed.
 *
 * `enabled` only in household view: the personal ledger holds no household cache (it is a table in
 * the household dataset's file) and FR-36 keeps the household's own sync to that view.
 *
 * `sync:applied` is the per-cycle trigger. The household ledger only syncs while this view is open
 * (FR-36), so the cycle and the surface have the same lifetime and the refresh belongs here rather
 * than inside the sync actor, whose cycle has no business brokering a second kind of request.
 */
export function useHouseholdContributions(): HouseholdContributionsModel {
  const queryClient = useQueryClient();
  const { inHousehold } = useInHouseholdView();
  const status = useHouseholdStatus().data ?? null;
  const member = isHouseholdMember(status);

  const contributions = useQuery({
    queryKey: queryKeys.household.contributions,
    queryFn: () =>
      invoke<ContributionsAnswer>("household_contributions_refresh"),
    enabled: inHousehold,
    retry: false,
  });

  useEffect(() => {
    if (!inHousehold) return;

    let cleaned = false;
    let unlisten: UnlistenFn | undefined;

    const setup = async () => {
      const stop = await listen<unknown>(SYNC_APPLIED_EVENT, () => {
        void queryClient.invalidateQueries({
          queryKey: queryKeys.household.contributions,
        });
      });
      // StrictMode mounts this effect twice; without the flag the first listener outlives its
      // cleanup and one cycle refreshes twice.
      if (cleaned) stop();
      else unlisten = stop;
    };

    setup().catch(() => {
      // No event plugin in this webview: the surface still renders what it read on mount.
    });

    return () => {
      cleaned = true;
      unlisten?.();
    };
  }, [inHousehold, queryClient]);

  // The roster is the only source of a member's NAME and it costs a round trip, so it is asked for
  // only once there is a contribution to label. Which group is MINE does not wait for it: the
  // command already said which member this computer is, so "Shared by you" is right offline.
  const me = useHouseholdMe({
    enabled: inHousehold && member && (contributions.data?.items.length ?? 0) > 0,
  });
  const membership = me.data?.membership ?? null;

  const { mine, others } = groupContributions(
    contributions.data?.items ?? [],
    contributions.data?.member_sub ?? null
  );

  return {
    mySub: contributions.data?.member_sub ?? null,
    mine,
    others,
    nameOf: (memberSub: string) =>
      membership?.members.find(
        (candidate) => candidate.member_sub === memberSub
      )?.display_name ?? null,
    isLoading: contributions.isLoading,
  };
}

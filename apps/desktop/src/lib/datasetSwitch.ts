import type { QueryClient } from "@tanstack/react-query";
import { queryKeys } from "@/lib/constants";

// Profile-scoped `localStorage` keys. Every entry here describes one profile's
// data or its onboarding progress, so it must not survive a switch.
export const IMPORT_DRAFT_STORAGE_KEY = "nixus:import-draft.v1";
export const FINANCE_ONBOARDING_DISMISSED_KEY = "finance.onboarding.dismissed";
export const CAR_ONBOARDING_DISMISSED_KEY = "car.onboarding.dismissed";
export const INSIGHTS_MOVED_NOTICE_DISMISSED_KEY = "insights.movedNotice.dismissed";

export const PROFILE_SCOPED_STORAGE_KEYS = [
  IMPORT_DRAFT_STORAGE_KEY,
  FINANCE_ONBOARDING_DISMISSED_KEY,
  CAR_ONBOARDING_DISMISSED_KEY,
  INSIGHTS_MOVED_NOTICE_DISMISSED_KEY,
] as const;

/**
 * The query families that describe this COMPUTER rather than the dataset that is open: which
 * datasets exist, which one is open, and what household this person is in. Every one of them is
 * read by always-mounted chrome, and none of them is a reading of a ledger — so they are the ones
 * an IN-PLACE switch keeps (see `clearProfileScopedState`'s note on orphaned observers).
 */
export const DATASET_INDEPENDENT_QUERY_KEY_ROOTS = [
  queryKeys.datasets[0],
  queryKeys.activeDatasetId[0],
  queryKeys.household.all[0],
] as const;

// Deliberately an explicit removal list, never `localStorage.clear()`: global
// preferences (theme, `i18nextLng`, `rail-collapsed`, `values-hidden`,
// `nixus:last_used_agent_id`) belong to the person, not to the profile, and
// resetting them on every switch would read as the app losing its settings.
//
// `keepQueryKeyRoots` exists for the ONE caller that stays mounted across the switch — the
// household switcher, which swaps ledgers in place instead of navigating to a fresh surface. A
// removed query whose observers are still mounted is ORPHANED by react-query (`QueryCache.remove`
// destroys the query and deletes it from the map, while the mounted observer keeps the destroyed
// one until something re-renders it), so an in-place sweep of a key the shell is subscribed to
// would freeze that component on the previous dataset's answer forever. The roots handed in are
// facts about the COMPUTER rather than readings of a dataset — which datasets exist, which one is
// open, what household this person is in — so keeping them leaks nothing, and the notification
// they then carry is what re-renders the shell and makes every other orphaned observer rebuild.
//
// The picker passes nothing and keeps the full `clear()`: it navigates to a freshly mounted
// surface, where there is no observer left to orphan.
export function clearProfileScopedState(
  queryClient: QueryClient,
  keepQueryKeyRoots: readonly string[] = []
): void {
  // Cache first: a storage failure must not be able to leave the previous
  // profile's rows rendered.
  if (keepQueryKeyRoots.length === 0) {
    queryClient.clear();
  } else {
    // `removeQueries`, never `invalidateQueries`: an invalidated entry keeps being SERVED while it
    // refetches, which is a cross-dataset leak rather than a stale render.
    queryClient.removeQueries({
      predicate: (query) => !keepQueryKeyRoots.includes(String(query.queryKey[0])),
    });
  }

  for (const key of PROFILE_SCOPED_STORAGE_KEYS) {
    try {
      localStorage.removeItem(key);
    } catch {
      // Storage unavailable for this key; keep sweeping the rest.
    }
  }
}

/**
 * The same sweep for a switch the user watches happen, with no navigation afterwards.
 *
 * Two differences from the picker's, both forced by the shell staying mounted: the
 * dataset-independent families are kept rather than removed (a removed query orphans its mounted
 * observers, which would freeze the rail, the header and the nav on the previous dataset's
 * answer), and they are then INVALIDATED, because a different dataset being open is exactly what
 * makes them answer differently. Invalidation is safe here and only here: these entries say what
 * exists on this computer, so serving one for the moment it takes to refetch leaks nothing from
 * either ledger.
 */
export function clearProfileScopedStateInPlace(queryClient: QueryClient): void {
  clearProfileScopedState(queryClient, DATASET_INDEPENDENT_QUERY_KEY_ROOTS);

  for (const root of DATASET_INDEPENDENT_QUERY_KEY_ROOTS) {
    queryClient.invalidateQueries({ queryKey: [root] });
  }
}

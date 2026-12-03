import { useCallback, useEffect } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { queryKeys } from "@/lib/constants";
import {
  householdSyncActive,
  personalDatasetIdOf,
} from "@/lib/householdScope";
import {
  fetchDatasets,
  selectDatasetMutationOptions,
} from "@/hooks/useDatasets";
import { clearProfileScopedStateInPlace } from "@/lib/datasetSwitch";
import { useSyncStatusValue } from "@/hooks/useSync";

/** The `household:status` event every household mutation emits (`commands/household.rs`). */
export const HOUSEHOLD_STATUS_EVENT = "household:status";

/**
 * HD-10's private copy, once a departure has left one behind (37.2's `household-departure.json`).
 *
 * Read from the marker rather than from an event, because a conversion can finish at launch
 * before any surface has mounted: the notice has to survive that and be readable afterwards.
 */
export interface HouseholdDepartureNotice {
  copy_dataset_id: string;
  household_name: string;
  copy_label: string;
}

/**
 * `commands::household::HouseholdStatus`, snake_case off the wire.
 *
 * Answered from this computer's own files with no network call (NFR-8), which is what lets the
 * always-mounted switcher ask it on load.
 */
export interface HouseholdStatus {
  household_id: string | null;
  household_name: string | null;
  /** `active`, `grace` or `removed`; `null` when this computer knows of no household. */
  member_status: string | null;
  dataset_id: string | null;
  read_only: boolean;
  eligible: boolean;
  sync_ready: boolean;
  /** `null` both when nothing was converted and while a conversion is still owed. */
  departure: HouseholdDepartureNotice | null;
}

/** Which side of the switcher the app is on. */
export type HouseholdContext = "me" | "household";

/**
 * FR-35: the switcher is for a member, and a member is anyone whose membership is not `removed`.
 *
 * `grace` IS a member — FR-41 keeps their ledger readable — and a `removed` one is not: HD-10 gives
 * them a local copy (Story 37.2) rather than a way back into a household they have left.
 */
export function isHouseholdMember(status: HouseholdStatus | null): boolean {
  if (!status || !status.household_id || !status.dataset_id) return false;
  return status.member_status === "active" || status.member_status === "grace";
}

/**
 * What this computer knows about its household.
 *
 * `staleTime: Infinity` plus the one event subscription below is the same no-polling arrangement
 * `useSyncStatus` documents: `household_status` is a disk read, and every command that can change
 * the answer emits `household:status`.
 *
 * `retry: false` and no error surface anywhere above it: a rejection here means the webview has no
 * IPC (every Playwright spec that mocks nothing is in exactly that state), and an always-mounted
 * header control must degrade to "no household" rather than to a broken state.
 */
export function useHouseholdStatus() {
  return useQuery({
    queryKey: queryKeys.household.status,
    queryFn: () => invoke<HouseholdStatus>("household_status"),
    staleTime: Infinity,
    retry: false,
  });
}

/**
 * The ONE `household:status` subscription, for the same reason `useSyncStatus` holds the only
 * `sync:status` one: a second listener would re-read the status for every transition twice.
 *
 * Mounted by `HouseholdSwitcher`, which is the always-mounted reader.
 */
export function useHouseholdStatusEvents() {
  const queryClient = useQueryClient();

  useEffect(() => {
    let cleaned = false;
    let unlisten: UnlistenFn | undefined;

    const setup = async () => {
      const stop = await listen<unknown>(HOUSEHOLD_STATUS_EVENT, () => {
        queryClient.invalidateQueries({ queryKey: queryKeys.household.all });
      });
      // StrictMode mounts this effect twice; without the flag the first listener outlives its
      // cleanup and one event re-reads the status twice.
      if (cleaned) stop();
      else unlisten = stop;
    };

    setup().catch(() => {
      // A webview with no event plugin still renders the status it read; an always-mounted
      // component must not throw and take the shell with it.
    });

    return () => {
      cleaned = true;
      unlisten?.();
    };
  }, [queryClient]);
}

/**
 * The hot-swap between the two ledgers, which is the picker's own path and not a second one.
 *
 * AD-6 allows exactly one way to activate a dataset, so the IPC is
 * `selectDatasetMutationOptions`': `select_dataset`, then `mark_picker_passed`. The SWEEP differs
 * in one deliberate way, and the reason is that this control stays mounted while the picker
 * navigates away: every household-sensitive entry is REMOVED (never invalidated — an invalidated
 * entry keeps being served while it refetches, so the household's balances would render for a
 * frame inside the personal view), but the three facts about this COMPUTER are kept.
 *
 * Those three (`DATASET_INDEPENDENT_QUERY_KEY_ROOTS`) are not readings of the dataset that just
 * closed: which datasets exist, which one is open, and what household this person is in. Keeping
 * them leaks nothing and buys two things a swept cache cannot — the switcher does not blink out
 * mid-interaction, and `activeDatasetId`'s notification is what re-renders every scope-aware
 * surface (nav, eyebrow, search field, settings) so their own orphaned observers rebuild and
 * re-read the ledger that is now open. `dataset:switched` runs the identical sweep for a swap this
 * control did not start, so the two paths cannot disagree.
 */
export function useSwitchContext() {
  const queryClient = useQueryClient();
  const base = selectDatasetMutationOptions(queryClient);

  return useMutation({
    mutationFn: base.mutationFn,
    onSuccess: (_data: void, datasetId: string) => {
      clearProfileScopedStateInPlace(queryClient);
      // The backend has just confirmed which dataset is open, so re-asking would spend an IPC
      // round-trip on an answer that cannot have changed.
      queryClient.setQueryData(queryKeys.activeDatasetId, datasetId);
    },
  });
}

export interface HouseholdSwitcherModel {
  /** FR-35: a non-member sees no switcher at all, never a disabled one. */
  visible: boolean;
  context: HouseholdContext;
  householdName: string;
  /** Whether the household ledger's sync is running (the green dot). */
  syncActive: boolean;
  /** False while the personal dataset cannot be resolved — Me is then unselectable. */
  canSwitchToMe: boolean;
  pending: boolean;
  status: HouseholdStatus | null;
  /**
   * Opens the other ledger. Error REPORTING stays with the caller, matching
   * `useSelectDataset`'s convention: the toast belongs on the surface the user is looking at.
   */
  select: (context: HouseholdContext, onError?: () => void) => void;
}

/**
 * Everything the header control needs, in one hook, so the component holds no derivation of its
 * own and the whole model is assertable without rendering anything.
 *
 * `list_datasets` is fetched only for a member: a household is the only reason this hook needs the
 * registry, so a shell with no household costs exactly ONE invoke (`household_status`).
 *
 * The context is read from which dataset is OPEN, never from a local "we switched" flag: the
 * household dataset can be the open one at launch, after an accept, or after a switch the user
 * made in another window, and a flag would disagree with the ledger on screen in all three cases.
 */
export function useHouseholdSwitcher(): HouseholdSwitcherModel {
  useHouseholdStatusEvents();

  const statusQuery = useHouseholdStatus();
  const status = statusQuery.data ?? null;
  const member = isHouseholdMember(status);

  const datasets = useQuery({
    queryKey: queryKeys.datasets,
    queryFn: fetchDatasets,
    enabled: member,
  });

  const activeDatasetId = useQuery({
    queryKey: queryKeys.activeDatasetId,
    queryFn: () => invoke<string | null>("get_active_dataset_id"),
    enabled: member,
  });

  const syncStatus = useSyncStatusValue();
  const switchContext = useSwitchContext();

  const householdDatasetId = status?.dataset_id ?? null;
  const personalDatasetId = personalDatasetIdOf(
    datasets.data ?? [],
    householdDatasetId
  );
  const context: HouseholdContext =
    member && activeDatasetId.data === householdDatasetId
      ? "household"
      : "me";

  const select = useCallback(
    (next: HouseholdContext, onError?: () => void) => {
      if (!member || next === context || switchContext.isPending) return;
      const target =
        next === "household" ? householdDatasetId : personalDatasetId;
      if (!target) return;
      switchContext.mutate(target, { onError: () => onError?.() });
    },
    [
      context,
      householdDatasetId,
      member,
      personalDatasetId,
      switchContext,
    ]
  );

  return {
    visible: member,
    context,
    householdName: status?.household_name ?? "",
    syncActive:
      context === "household" &&
      householdSyncActive(syncStatus.data, householdDatasetId),
    canSwitchToMe: personalDatasetId !== null,
    pending: switchContext.isPending,
    status,
    select,
  };
}

/**
 * The read-only question every other household surface asks: is the shared ledger the open one?
 *
 * Shares `useHouseholdSwitcher`'s cache entries but registers no event listener and starts no
 * fetch the switcher has not already started, so the nav, the eyebrow and the settings page can
 * each ask it without adding IPC.
 */
export function useInHouseholdView(): {
  inHousehold: boolean;
  householdName: string;
} {
  const status = useHouseholdStatus().data ?? null;
  const member = isHouseholdMember(status);
  const activeDatasetId = useQuery({
    queryKey: queryKeys.activeDatasetId,
    queryFn: () => invoke<string | null>("get_active_dataset_id"),
    enabled: member,
  });

  return {
    inHousehold: member && activeDatasetId.data === status?.dataset_id,
    householdName: status?.household_name ?? "",
  };
}

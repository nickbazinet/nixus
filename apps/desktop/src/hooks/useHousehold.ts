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
 * The other member's standing, as the last `GET /me` stated it (`household::state`).
 *
 * It carries no reason, deliberately: mockup `18-grace-partner`'s banner says the plan ended and
 * never why, because a cancellation and a failed card are that member's billing information.
 */
export interface HouseholdPartnerStanding {
  display_name: string;
  /** `active`, `grace` or `removed`. */
  status: string;
  /** RFC 3339, only for a `grace` member. */
  grace_ends_at: string | null;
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
  /** `read_write` / `read_only`, from the last brokered session; `null` before the first one. */
  access: string | null;
  /** FR-41: the day this member's read-only week ends, while they are in `grace`. */
  grace_ends_at: string | null;
  partner: HouseholdPartnerStanding | null;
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
export function useHouseholdStatus({
  refetchOnMount = true,
}: { refetchOnMount?: boolean | "always" } = {}) {
  return useQuery({
    queryKey: queryKeys.household.status,
    queryFn: () => invoke<HouseholdStatus>("household_status"),
    staleTime: Infinity,
    refetchOnMount,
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
    // FR-37: the household's figures are taken BEFORE the swap, while the shared ledger is still
    // the open one — one dataset is open at a time (AD-6), so after the switch there is nothing
    // left to read them from. The command is a no-op unless the household dataset is the active
    // one, so this stays one unconditional call rather than a direction this hook has to know.
    // Its failure is swallowed on purpose: a glance that could not be cached must never stop a
    // member from leaving the household view.
    mutationFn: async (datasetId: string) => {
      await invoke("household_cache_summary").catch(() => undefined);
      // FR-33 / Story 39.5, the same trick in the other direction: the candidate list of PERSONAL
      // accounts a moved-in household account could duplicate has to be taken while the personal
      // ledger is open, because the household view cannot read it. Both commands are no-ops in the
      // direction they do not apply to, so this hook stays two unconditional calls.
      await invoke("household_cache_personal_accounts").catch(() => undefined);
      return base.mutationFn(datasetId);
    },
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

/**
 * HD-9 on the screen: is the open household ledger refusing writes right now?
 *
 * ONE question asked in ONE place, because the alternative is every surface deciding for itself
 * what "read-only" means — and the two facts that have to agree are not obvious: the dataset's
 * mode (`read_only`, recorded from the brokered session) AND whether that dataset is the one on
 * screen. A member in grace looking at their PERSONAL ledger may edit it freely; FR-41 takes
 * nothing away from their own profile.
 *
 * It never decides anything about permission: the write is refused by `db::ActiveDataset::write`
 * (36.7's guard) whatever this hook answers, so a stale `false` costs an honest refusal and never
 * an unauthorized write.
 */
export function useHouseholdViewOnly(): boolean {
  const status = useHouseholdStatus().data ?? null;
  const { inHousehold } = useInHouseholdView();

  return inHousehold && status?.read_only === true;
}

/** Which grace banner a surface owes the member, if any (mockups `17-grace-lapsed`, `18-grace-partner`). */
export type HouseholdGraceAudience = "none" | "lapsed" | "partner";

export interface HouseholdGraceModel {
  audience: HouseholdGraceAudience;
  householdName: string;
  /** RFC 3339, the day the read-only week ends. Empty when the service stated none. */
  graceEndsAt: string;
  /** The partner's display name, for their banner only. */
  partnerName: string;
}

/**
 * FR-41's two banners, derived from the cached status alone.
 *
 * The lapsed banner is driven by `read_only` — the SAME fact the locks are — and deliberately not
 * by `member_status`: `/credentials` is the only authority on access (HD-9), and a renewal is
 * visible there first, while the member row stays `grace` until the lifecycle sweep moves it back.
 * A banner reading "you can't change this" beside controls that work again would be worse than
 * either state on its own.
 *
 * `lapsed` wins over `partner` when both are somehow true (a service that put BOTH members in
 * grace): the member's own read-only week is the one they can act on, and two banners on one
 * surface would bury it.
 *
 * Both are gated on being in the household VIEW: neither sentence is about the personal ledger,
 * and a banner about a shared ledger that is not on screen is an interruption, not information.
 */
export function useHouseholdGrace(): HouseholdGraceModel {
  const status = useHouseholdStatus().data ?? null;
  const { inHousehold, householdName } = useInHouseholdView();

  const lapsed = inHousehold && status?.read_only === true;
  const partner =
    inHousehold && !lapsed && status?.partner?.status === "grace";

  return {
    audience: lapsed ? "lapsed" : partner ? "partner" : "none",
    householdName,
    graceEndsAt:
      (lapsed ? status?.grace_ends_at : status?.partner?.grace_ends_at) ?? "",
    partnerName: status?.partner?.display_name ?? "",
  };
}

/** How often the read-only ledger re-asks the broker whether the plan is back (ms). */
export const GRACE_RECHECK_INTERVAL_MS = 120_000;

/**
 * FR-41's AC 3: a renewal lifts the read-only mode with no restart.
 *
 * The engine records the brokered access level on every connect, but a session is reused for 80 %
 * of its own lifetime (36.6's margin), so a member who has just paid could keep the view-only
 * ledger for twelve more minutes. This re-asks the broker — on window focus, which is exactly
 * when somebody comes back from paying in a browser, and on a slow interval for a window they
 * never left.
 *
 * `enabled` is the caller's and is FALSE unless the dataset is actually read-only, which is what
 * keeps this off every other surface in the app: no household, no household view or a writable
 * one spends no IPC and no request at all.
 */
export function useGraceAccessRecheck(enabled: boolean) {
  const queryClient = useQueryClient();

  useEffect(() => {
    if (!enabled) return;

    let cancelled = false;
    const recheck = () => {
      void invoke<HouseholdStatus>("household_recheck_access")
        .then((status) => {
          // Written straight into the cache rather than invalidated: the command answers the same
          // status `household_status` would, so re-reading it would be a second IPC for an answer
          // already in hand.
          if (!cancelled) {
            queryClient.setQueryData(queryKeys.household.status, status);
          }
        })
        .catch(() => {
          // No IPC, no service or a refusal: the status already on screen stays, per NFR-8.
        });
    };

    recheck();
    const timer = window.setInterval(recheck, GRACE_RECHECK_INTERVAL_MS);
    window.addEventListener("focus", recheck);

    return () => {
      cancelled = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", recheck);
    };
  }, [enabled, queryClient]);
}

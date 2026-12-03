import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { queryKeys } from "@/lib/constants";
import { useHouseholdStatus, useInHouseholdView } from "@/hooks/useHousehold";

/** The item kinds a move accepts, as Rust names them. */
export type MovableKind = "account" | "asset";

/** One row of the review dialog's `Categories` table. */
export interface CategoryMapping {
  personal_name: string;
  household_name: string;
  household_identity: string | null;
  creates_category: boolean;
  transactions: number;
}

export interface MoveCounts {
  transactions: number;
  income_entries: number;
  recurring_items: number;
  holdings: number;
}

export interface TransferPartner {
  account_name: string;
  transfers: number;
}

/** Everything mockup `15-move-review` shows (FR-29, FR-30). */
export interface MoveReview {
  kind: MovableKind;
  item_id: number;
  name: string;
  institution: string | null;
  item_type: string;
  currency: string;
  amount_cents: number;
  counts: MoveCounts;
  categories: CategoryMapping[];
  transfer_partners: TransferPartner[];
  blocked_by_projects: string[];
  already_moving: boolean;
}

/** One personal item whose bundle is in flight. */
export interface MovingItem {
  item_kind: MovableKind;
  item_id: number;
  name: string;
  /**
   * Non-empty => the household HAS the item, but the personal copy cannot be removed while it
   * holds money set aside for these projects (31-5's `ON DELETE RESTRICT`). A visible, resolvable
   * state: deleting the contributions finishes the move on the publisher's next cycle.
   */
  blocked_by_projects: string[];
}

/** A move whose personal originals have just been deleted. */
export interface CompletedMove {
  name: string;
  source_kind: string;
}

/**
 * FR-29: may this surface offer "Move to household…" at all?
 *
 * The same answer as 39.2's assignment, and for the same reasons: an ACTIVE member in their
 * PERSONAL view. `grace` is excluded (HD-9's read-only session could never publish the bundle) and
 * the household view has nothing to move. The backend refuses regardless, so a stale `true` costs
 * an honest refusal and never a wrong write.
 */
export function useCanMoveToHousehold(): boolean {
  const status = useHouseholdStatus().data ?? null;
  const { inHousehold } = useInHouseholdView();

  return (
    !inHousehold &&
    status?.member_status === "active" &&
    status?.household_id != null
  );
}

/** The items of this ledger that show the `Moving…` chip. */
export function useMovingItems() {
  const enabled = useCanMoveToHousehold();

  return useQuery({
    queryKey: queryKeys.household.movingItems,
    queryFn: () => invoke<MovingItem[]>("household_moving_items"),
    enabled,
    retry: false,
  });
}

/**
 * The in-flight state of one row, for the chip and the disabled menu item: `null` when it is not
 * moving, otherwise the row's own entry (whose `blocked_by_projects` says whether it is parked).
 */
export function useMoveState(
  kind: MovableKind,
  itemId: number
): MovingItem | null {
  const moving = useMovingItems().data ?? [];

  return (
    moving.find(
      (item) => item.item_kind === kind && item.item_id === itemId
    ) ?? null
  );
}

/** Whether one row is in flight, for the callers that only need the boolean. */
export function useIsMoving(kind: MovableKind, itemId: number): boolean {
  return useMoveState(kind, itemId) !== null;
}

/**
 * The review, loaded only while the dialog is open: it reads the whole history of the item to
 * count it, which is not work a row that is merely drawn should do.
 */
export function useMoveReview(
  kind: MovableKind,
  itemId: number,
  open: boolean
) {
  const enabled = useCanMoveToHousehold() && open;

  return useQuery({
    queryKey: queryKeys.household.moveReview(kind, itemId),
    queryFn: () =>
      invoke<MoveReview>("household_move_review", {
        item_kind: kind,
        item_id: itemId,
      }),
    enabled,
    retry: false,
  });
}

/**
 * Confirmation: the bundle is queued and the row starts showing `Moving…`. NOTHING personal is
 * deleted here — that happens once the household has acknowledged every chunk (HD-8).
 */
export function useMoveToHousehold() {
  const client = useQueryClient();

  return useMutation({
    mutationFn: ({ kind, itemId }: { kind: MovableKind; itemId: number }) =>
      invoke<number>("household_move_item", {
        item_kind: kind,
        item_id: itemId,
      }),
    onSuccess: () => {
      void client.invalidateQueries({
        queryKey: queryKeys.household.movingItems,
      });
    },
  });
}

/**
 * AC 4's toast: "<Item> is now in <household>", shown when the sender has observed the ack and
 * deleted the originals.
 *
 * Polled on the same cadence as the publisher's own cycle, and DRAINING: the backend hands each
 * completed move over once, so mounting this hook twice cannot toast twice. The accounts, assets
 * and net-worth queries are invalidated with it, because rows have just left the ledger.
 */
export function useCompletedMoveToasts(): void {
  const { t } = useTranslation();
  const client = useQueryClient();
  const enabled = useCanMoveToHousehold();
  const household = useHouseholdStatus().data ?? null;

  const { data } = useQuery({
    queryKey: queryKeys.household.completedMoves,
    queryFn: () => invoke<CompletedMove[]>("household_completed_moves"),
    enabled,
    refetchInterval: 5_000,
    retry: false,
  });

  useEffect(() => {
    if (!data || data.length === 0) return;
    for (const move of data) {
      toast.success(
        t("household.moveToast", {
          item: move.name,
          household: household?.household_name ?? t("household.theHousehold"),
        })
      );
    }
    void client.invalidateQueries({ queryKey: queryKeys.household.movingItems });
    void client.invalidateQueries({ queryKey: queryKeys.accounts });
    void client.invalidateQueries({ queryKey: queryKeys.assets });
  }, [data, client, t, household?.household_name]);
}

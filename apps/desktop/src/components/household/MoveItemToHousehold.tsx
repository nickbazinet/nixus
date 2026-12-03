import { useTranslation } from "react-i18next";
import { House } from "lucide-react";
import { Badge, DropdownMenuItem } from "@nixus/shared";
import { useHouseholdStatus } from "@/hooks/useHousehold";
import {
  useCanMoveToHousehold,
  useMoveState,
  type MovableKind,
} from "@/hooks/useHouseholdMove";
import { MoveToHouseholdDialog } from "@/components/household/MoveToHouseholdDialog";

interface MoveToHouseholdMenuItemProps {
  kind: MovableKind;
  itemId: number;
  /**
   * The projects this account still funds, when the row already knows them. Non-empty disables the
   * action and the reason is shown — 31-5's delete block, mirrored (AC 2). `undefined` means the
   * row has not asked, and the review dialog answers the same question before the member can
   * confirm.
   */
  fundedProjects?: string[];
  testId?: string;
  /** Asks the ROW to open the review. The dialog may not be a child of this menu — see below. */
  onOpen: () => void;
}

/**
 * "Move to household…" in a personal row's overflow menu (FR-29, UX-DR21).
 *
 * The membership check lives HERE, like 38.1's share toggles, so no later surface can forget it: a
 * non-member or a household-view row renders NOTHING rather than a disabled control, because a
 * person with no household should not be shown a household feature at all.
 *
 * The item only RAISES the request: the review dialog is rendered by the row, beside its delete
 * dialog, because a dialog mounted inside the menu's subtree is unmounted the instant the menu
 * closes — the member saw the review appear and vanish within a second.
 */
export function MoveToHouseholdMenuItem({
  kind,
  itemId,
  fundedProjects,
  testId,
  onOpen,
}: MoveToHouseholdMenuItemProps) {
  const { t } = useTranslation();
  const canMove = useCanMoveToHousehold();
  const moving = useMoveState(kind, itemId) !== null;

  if (!canMove) return null;

  const blocked = (fundedProjects ?? []).length > 0;
  const reason = blocked
    ? t("household.moveBlockedProjects", {
        projects: (fundedProjects ?? []).join(", "),
      })
    : moving
      ? t("household.movingChipTooltip")
      : // One short line, as a tooltip rather than a second line of copy inside the menu: the
        // only thing a member wonders before clicking is whether the history follows the item.
        t("household.moveActionHelper");

  return (
    <DropdownMenuItem
      disabled={blocked || moving}
      title={reason}
      onClick={onOpen}
      className="whitespace-nowrap"
      data-testid={testId ?? "move-to-household-button"}
    >
      <House aria-hidden="true" />
      {t("household.moveAction")}
    </DropdownMenuItem>
  );
}

/**
 * The review dialog, mounted by the ROW rather than by the menu item above (see its note).
 *
 * The membership gate is repeated here so the pair cannot drift: a row that kept the state but lost
 * its menu item — a member removed while the menu was open — must not be able to open a review of a
 * household it is no longer in.
 */
export function MoveToHouseholdRowDialog({
  kind,
  itemId,
  itemName,
  open,
  onOpenChange,
}: {
  kind: MovableKind;
  itemId: number;
  itemName: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const canMove = useCanMoveToHousehold();
  const householdName = useHouseholdStatus().data?.household_name ?? "";

  if (!canMove || !open) return null;

  return (
    <MoveToHouseholdDialog
      kind={kind}
      itemId={itemId}
      itemName={itemName}
      householdName={householdName}
      open={open}
      onOpenChange={onOpenChange}
    />
  );
}

/**
 * The `Moving…` chip (AC 3, AC 4): this item's bundle is queued or in flight, and the personal
 * copy is still the member's until the household confirms it has everything.
 *
 * The tooltip carries the one thing the member cannot see otherwise: an edit made now will not
 * reach the household, because the bundle holds what the confirmation produced.
 */
export function MovingToHouseholdChip({
  kind,
  itemId,
}: {
  kind: MovableKind;
  itemId: number;
}) {
  const { t } = useTranslation();
  const moving = useMoveState(kind, itemId);

  if (!moving) return null;

  // The household already has it and the removal is the only step left — but a project earmark
  // added after the bundle was built blocks that removal (31-5). Saying so is the whole point:
  // the alternative is a `Moving…` chip that never resolves and never explains itself. Deleting
  // the contributions finishes the move by itself on the next cycle.
  const blocked = moving.blocked_by_projects.length > 0;

  return (
    <Badge
      variant={blocked ? "caution" : "brand"}
      title={
        blocked
          ? t("household.moveBlockedChipTooltip", {
              projects: moving.blocked_by_projects.join(", "),
            })
          : t("household.movingChipTooltip")
      }
      data-testid={
        blocked ? "move-blocked-chip" : "moving-to-household-chip"
      }
    >
      <House aria-hidden="true" />
      {blocked
        ? t("household.moveBlockedChip")
        : t("household.movingChip")}
    </Badge>
  );
}

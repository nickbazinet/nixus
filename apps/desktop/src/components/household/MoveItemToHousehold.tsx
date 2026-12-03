import { useState } from "react";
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
  itemName: string;
  /**
   * The projects this account still funds, when the row already knows them. Non-empty disables the
   * action and the reason is shown — 31-5's delete block, mirrored (AC 2). `undefined` means the
   * row has not asked, and the review dialog answers the same question before the member can
   * confirm.
   */
  fundedProjects?: string[];
  testId?: string;
}

/**
 * "Move to household…" in a personal row's overflow menu (FR-29, UX-DR21).
 *
 * The membership check lives HERE, like 38.1's share toggles, so no later surface can forget it: a
 * non-member or a household-view row renders NOTHING rather than a disabled control, because a
 * person with no household should not be shown a household feature at all.
 */
export function MoveToHouseholdMenuItem({
  kind,
  itemId,
  itemName,
  fundedProjects,
  testId,
}: MoveToHouseholdMenuItemProps) {
  const { t } = useTranslation();
  const canMove = useCanMoveToHousehold();
  const householdName = useHouseholdStatus().data?.household_name ?? "";
  const moving = useMoveState(kind, itemId) !== null;
  const [open, setOpen] = useState(false);

  if (!canMove) return null;

  const blocked = (fundedProjects ?? []).length > 0;
  const reason = blocked
    ? t("household.moveBlockedProjects", {
        projects: (fundedProjects ?? []).join(", "),
      })
    : moving
      ? t("household.movingChipTooltip")
      : undefined;

  return (
    <>
      <DropdownMenuItem
        disabled={blocked || moving}
        title={reason}
        onClick={() => setOpen(true)}
        data-testid={testId ?? "move-to-household-button"}
      >
        <House aria-hidden="true" />
        {t("household.moveAction")}
      </DropdownMenuItem>
      {open && (
        <MoveToHouseholdDialog
          kind={kind}
          itemId={itemId}
          itemName={itemName}
          householdName={householdName}
          open={open}
          onOpenChange={setOpen}
        />
      )}
    </>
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

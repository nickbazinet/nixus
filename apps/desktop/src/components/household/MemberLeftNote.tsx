import { useState } from "react";
import { useTranslation } from "react-i18next";
import { UserMinus } from "lucide-react";
import { Alert, AlertDescription, focusRing } from "@nixus/shared";
import { formatHouseholdDate } from "@/lib/householdFormat";
import { cn } from "@/lib/utils";

/**
 * The remaining member's one-time note: "<Name> left <household> on <date>." (FR-39).
 *
 * Derived from the roster's own `removed` tombstone (37.1 keeps `MEMBER#` for ever and stamps
 * `removed_at`) rather than from an event: a departure the other member initiated happens while
 * this computer may be asleep, so there is no moment to catch — only a fact to notice.
 *
 * ONE TIME is the dismissal, kept in `localStorage` keyed by the household, the member and the
 * instant they left. It is a fact about this screen on this computer, so it belongs here and not
 * in `household-state.json`, which is written only from what the service said; and because the
 * tombstone is durable the note can always be re-derived, so losing the key costs a second read
 * of the same sentence rather than the information itself. Keying on `removed_at` too means a
 * second departure of a re-invited member is a NEW note rather than one already dismissed.
 */
const STORAGE_PREFIX = "nixus:household-departure-note.v1";

export function departureNoteKey(
  householdId: string,
  memberSub: string,
  removedAt: string
): string {
  return `${STORAGE_PREFIX}:${householdId}:${memberSub}:${removedAt}`;
}

export function MemberLeftNote({
  householdId,
  householdName,
  memberName,
  memberSub,
  removedAt,
}: {
  readonly householdId: string;
  readonly householdName: string;
  readonly memberName: string;
  readonly memberSub: string;
  /** RFC 3339 UTC, from the tombstone. */
  readonly removedAt: string;
}) {
  const { t, i18n } = useTranslation();
  const storageKey = departureNoteKey(householdId, memberSub, removedAt);
  const [dismissed, setDismissed] = useState(() => {
    try {
      return localStorage.getItem(storageKey) === "true";
    } catch {
      return false;
    }
  });

  if (dismissed) return null;

  const handleDismiss = () => {
    try {
      localStorage.setItem(storageKey, "true");
    } catch {
      // No storage: the note reappears on the next visit, which is the safe direction — it is
      // information the remaining member is owed, not an interruption worth suppressing blindly.
    }
    setDismissed(true);
  };

  return (
    <Alert
      variant="info"
      icon={<UserMinus />}
      role="status"
      data-testid="household-member-left-note"
    >
      <AlertDescription>
        {t("household.memberLeftNote", {
          name: memberName,
          household: householdName,
          date: formatHouseholdDate(removedAt, i18n.language),
        })}
      </AlertDescription>
      <button
        type="button"
        onClick={handleDismiss}
        className={cn(
          "mt-2 min-h-target-min text-caption text-ink-dim hover:text-ink",
          focusRing
        )}
        data-testid="household-member-left-dismiss"
      >
        {t("household.memberLeftDismiss")}
      </button>
    </Alert>
  );
}

import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Users } from "lucide-react";
import { Switch } from "@nixus/shared";

interface ShareWithHouseholdToggleProps {
  shared: boolean;
  onChange: (next: boolean) => void;
  /** The partner's display name, when this computer knows it. */
  partnerName: string | null;
  disabled?: boolean;
  /** Distinguishes the two mount points for a test and for the menu's own padding. */
  testId?: string;
}

/**
 * FR-17 / UX-DR5 / UX-DR7: "Share with household" with an inline toggle and the helper that says
 * exactly what the partner will see (mockup `08-p-accounts`).
 *
 * It is a plain row rather than a menu ITEM on purpose: a `DropdownMenuItem` closes the menu on
 * click, and a toggle that dismisses the surface it lives on makes "did that work?" unanswerable.
 * The switch keeps its own focus and the menu stays open, so a member can flip it and read the
 * result.
 *
 * The helper names the partner when the roster is known and falls back to wording that names
 * nobody otherwise — UX-DR7's claim is that the member is told what is disclosed ("the name and
 * the balance"), which is true either way; inventing a name would not be.
 */
export function ShareWithHouseholdToggle({
  shared,
  onChange,
  partnerName,
  disabled = false,
  testId = "share-with-household-toggle",
}: ShareWithHouseholdToggleProps) {
  const { t } = useTranslation();
  const labelId = useId();
  const helperId = useId();

  const helper = partnerName
    ? t("household.shareHelper", { partner: partnerName })
    : t("household.shareHelperGeneric");

  return (
    <div className="flex items-start gap-2.5 px-2 py-1.5" data-testid={testId}>
      <Users aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-ink-dim" />
      <div className="min-w-0 flex-1">
        <p id={labelId} className="text-label text-ink">
          {t("household.shareWithHousehold")}
        </p>
        <p id={helperId} className="text-caption text-ink-dim">
          {helper}
        </p>
      </div>
      <Switch
        checked={shared}
        onCheckedChange={onChange}
        disabled={disabled}
        aria-labelledby={labelId}
        aria-describedby={helperId}
        className="mt-0.5"
        data-testid={`${testId}-switch`}
      />
    </div>
  );
}

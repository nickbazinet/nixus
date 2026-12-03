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

  // Label and switch share ONE row and neither may wrap: the menu is anchored to an icon button,
  // so a column-shaped panel broke "Share with household" into one word per line and left the
  // switch floating beside the first of them. The helper sits under the label, indented past the
  // icon (`size-4` + `gap-2.5`), as a single caption line.
  return (
    <div className="min-w-64 px-1.5 py-1" data-testid={testId}>
      <div className="flex min-h-target-min items-center gap-2.5">
        <Users aria-hidden="true" className="size-4 shrink-0 text-ink-dim" />
        <p
          id={labelId}
          className="flex-1 text-label whitespace-nowrap text-ink"
        >
          {t("household.shareWithHousehold")}
        </p>
        <Switch
          checked={shared}
          onCheckedChange={onChange}
          disabled={disabled}
          aria-labelledby={labelId}
          aria-describedby={helperId}
          data-testid={`${testId}-switch`}
        />
      </div>
      <p
        id={helperId}
        className="pl-6.5 text-caption whitespace-nowrap text-ink-dim"
      >
        {helper}
      </p>
    </div>
  );
}

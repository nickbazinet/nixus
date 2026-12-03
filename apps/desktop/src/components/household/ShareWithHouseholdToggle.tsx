import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Users } from "lucide-react";
import { Switch } from "@nixus/shared";

interface ShareWithHouseholdToggleProps {
  shared: boolean;
  onChange: (next: boolean) => void;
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
 * There is no helper line under it: what a partner sees is told where the member reviews it
 * (Settings › Household, "What your partner can see"), not repeated on every row menu.
 */
export function ShareWithHouseholdToggle({
  shared,
  onChange,
  disabled = false,
  testId = "share-with-household-toggle",
}: ShareWithHouseholdToggleProps) {
  const { t } = useTranslation();
  const labelId = useId();

  // Label and switch share ONE row and neither may wrap: the menu is anchored to an icon button,
  // so a column-shaped panel broke "Share with household" into one word per line and left the
  // switch floating beside the first of them.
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
          data-testid={`${testId}-switch`}
        />
      </div>
    </div>
  );
}

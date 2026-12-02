import { useTranslation } from "react-i18next";
import { House } from "lucide-react";
import { Badge } from "@nixus/shared";

/**
 * FR-17 / UX-DR5: the cue that one of your own items is visible to your partner, sitting beside the
 * item's name (mockup `08-p-accounts`).
 *
 * `brand` is the token pair a household surface is drawn in throughout this feature, and it is
 * deliberately NOT a status colour: nothing is wrong with a shared account, so neither `caution`
 * nor `good` would be telling the truth. The house glyph repeats what the word says for a reader
 * scanning a long list, and the word is always there because the colour alone is not readable to
 * every user.
 */
export function SharedWithHouseholdChip() {
  const { t } = useTranslation();

  return (
    <Badge variant="brand" data-testid="shared-with-household-chip">
      <House aria-hidden="true" />
      {t("household.sharedChip")}
    </Badge>
  );
}

import { useTranslation } from "react-i18next";
import { Badge } from "@nixus/shared";
import { Home } from "lucide-react";

/**
 * Mockup `09-p-transactions`'s `In household budget` cue (FR-24).
 *
 * A badge and not a sentence: it sits inside a table cell beside the merchant, where the row
 * already carries a date, an amount, a category and an account. The household category is the
 * accessible name's second half, because "in the household budget" alone does not say WHERE.
 */
export function InHouseholdBudgetChip({ categoryName }: { categoryName?: string }) {
  const { t } = useTranslation();

  return (
    <Badge
      variant="brand"
      aria-label={
        categoryName
          ? t("household.inBudgetChipWithCategory", { category: categoryName })
          : t("household.inBudgetChip")
      }
      data-testid="in-household-budget-chip"
    >
      <Home aria-hidden="true" className="size-3" />
      {t("household.inBudgetChip")}
    </Badge>
  );
}

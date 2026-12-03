import { useTranslation } from "react-i18next";
import { Badge } from "@nixus/shared";
import type { PlanTier } from "@/lib/billing";

/**
 * One step up the ladder per tier, all from the existing palette: Free sits on the neutral wash,
 * Classic takes the brand blue, and Advance — the top of the ladder — takes the Nixus gradient with
 * a white label. None of them is a status colour: a plan is a durable fact about the account, not
 * something that went well or needs attention.
 */
const TIER_VARIANT = {
  free: "neutral",
  classic: "brand",
  advance: "advance",
} as const;

export function PlanTierBadge({ tier }: { readonly tier: PlanTier }) {
  const { t } = useTranslation();

  return (
    <Badge variant={TIER_VARIANT[tier]} data-tier={tier}>
      {t(`profile.tier.${tier}`)}
    </Badge>
  );
}

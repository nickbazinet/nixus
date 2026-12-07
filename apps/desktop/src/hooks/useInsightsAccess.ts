import { useCapabilityAccess } from "@/hooks/useCapabilityAccess";
import { INSIGHTS_CAPABILITY } from "@/lib/billing";
import type { InsightsAccess } from "@/lib/insightsAccess";

/** The one reader of the Insights capability. */
export const useInsightsAccess = (): InsightsAccess => useCapabilityAccess(INSIGHTS_CAPABILITY);

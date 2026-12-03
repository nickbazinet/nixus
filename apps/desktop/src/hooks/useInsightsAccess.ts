import { useBillingEntitlementStatus } from "@/hooks/useAuth";
import { useActiveProfile } from "@/hooks/useDatasets";
import { insightsAccessOf, type InsightsAccess } from "@/lib/insightsAccess";

/** The one reader of the Insights capability. Adds no IPC: both inputs are shared queries. */
export function useInsightsAccess(): InsightsAccess {
  const profile = useActiveProfile();
  const { entitlement, resolving, sessionLoggedIn } = useBillingEntitlementStatus();

  return insightsAccessOf({ profile: profile.data, resolving, sessionLoggedIn, entitlement });
}

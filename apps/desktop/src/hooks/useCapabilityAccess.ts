import { useBillingEntitlementStatus } from "@/hooks/useAuth";
import { useActiveProfile } from "@/hooks/useDatasets";
import type { BillingCapability } from "@nixus/shared";
import { capabilityAccessOf, type CapabilityAccess } from "@/lib/capabilityAccess";

/** The one reader of a capability. Adds no IPC: both inputs are shared queries. */
export function useCapabilityAccess(capability: BillingCapability): CapabilityAccess {
  const profile = useActiveProfile();
  const { entitlement, resolving, sessionLoggedIn } = useBillingEntitlementStatus();

  return capabilityAccessOf(capability, {
    profile: profile.data,
    resolving,
    sessionLoggedIn,
    entitlement,
  });
}

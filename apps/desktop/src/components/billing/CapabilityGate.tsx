import type { ReactNode } from "react";
import type { BillingCapability } from "@nixus/shared";
import { useCapabilityAccess } from "@/hooks/useCapabilityAccess";
import type { CapabilityAccess } from "@/lib/capabilityAccess";

export type CapabilityGateState = Exclude<CapabilityAccess, "resolving" | "granted">;

/**
 * Gates a section of a free page on a capability. It renders `fallback` INSTEAD of the children,
 * never on top of them, so a locked profile never mounts the section's data hooks. While the plan
 * resolves it renders `skeleton` (nothing by default), so no locked state ever flashes.
 */
export function CapabilityGate({
  capability,
  children,
  fallback,
  skeleton = null,
}: {
  capability: BillingCapability;
  children: ReactNode;
  fallback: (state: CapabilityGateState) => ReactNode;
  skeleton?: ReactNode;
}) {
  const access = useCapabilityAccess(capability);

  if (access === "resolving") return <>{skeleton}</>;
  if (access === "granted") return <>{children}</>;

  return <>{fallback(access)}</>;
}

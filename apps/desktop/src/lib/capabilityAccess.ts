import type { BillingCapability } from "@nixus/shared";
import { holdsCapability, lacksCapability, type BillingEntitlement } from "@/lib/billing";
import type { ActiveProfile } from "@/hooks/useDatasets";

/**
 * Which of six states a capability-gated surface is in for the open profile.
 *
 * Only `upgrade` may sell: it is the one state a purchase repairs. `unverified` is a plan that
 * could not be confirmed (offline past the statement window, a failed read), and selling to it
 * would offer Checkout to a user who may already own the capability (billing AD-9, AD-12).
 */
export type CapabilityAccess =
  | "resolving"
  | "granted"
  | "local_profile"
  | "signed_out"
  | "upgrade"
  | "unverified";

export function capabilityAccessOf(
  capability: BillingCapability,
  input: {
    profile: ActiveProfile | null | undefined;
    resolving: boolean;
    sessionLoggedIn: boolean;
    entitlement: BillingEntitlement;
  },
): CapabilityAccess {
  const { profile, resolving, sessionLoggedIn, entitlement } = input;

  if (resolving) return "resolving";
  if (holdsCapability(entitlement, capability)) return "granted";
  if (profile?.kind === "local") return "local_profile";
  if (profile !== undefined && profile !== null && (!profile.is_signed_in || !sessionLoggedIn)) return "signed_out";
  if (lacksCapability(entitlement, capability)) return "upgrade";
  return "unverified";
}

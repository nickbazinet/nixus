import {
  grantsCapability,
  toBillingCapabilities,
  type BillingCapability,
} from "@nixus/shared";

import { fail } from "./errors.ts";
import { getBillingEntitlementItem } from "./table.ts";

/*
 * HD-4's server-side gate, and the only place this service decides whether a
 * caller may form or join a household.
 *
 * It reads billing's `USER#<sub>/ENTITLEMENT` record through the canonical
 * server-side path (billing AD-4, api-bedrock's precedent) and nothing else.
 * There is no second shape, no fallback and NO CACHE of any kind: a capability
 * lost an hour ago has to be refused now, so a memo here - per container, per
 * request, anywhere - would quietly make this service its own stale authority.
 *
 * The declared departure from billing AD-10 is the reason it exists at all: a
 * device-side check is enough when a patched client could only reach its own
 * data, and a household is somebody else's data.
 */

/**
 * Typed against the shared contract's CLOSED capability union, so renaming or
 * removing the capability there fails compilation here rather than silently
 * denying every caller. No `tier` value is compared anywhere (billing AD-1).
 */
export const HOUSEHOLD_CAPABILITY: BillingCapability = "household_net_worth";

/**
 * Fail-closed. No record at all and a record granting something else are the
 * same answer: this account has never converged a subscription or an admin grant
 * that includes the household capability.
 *
 * An unreadable `capabilities` member normalises to "grants nothing" rather than
 * throwing, because an entitlement record this build cannot parse must deny
 * rather than 503 - the caller's remedy is the same either way, and a parse
 * error is not a household statement. A name this build has never heard of is
 * dropped by the contract's own normaliser (billing AD-6) instead of poisoning
 * the whole record.
 */
export function grantsHouseholdCapability(
  item: Record<string, unknown> | undefined,
): boolean {
  if (item === undefined) return false;
  const capabilities = Array.isArray(item.capabilities)
    ? toBillingCapabilities(item.capabilities)
    : [];
  return grantsCapability(capabilities, HOUSEHOLD_CAPABILITY);
}

/**
 * The refusal FR-2 and HD-4 name: HTTP 403 `premium_required`, and nothing is
 * written. Every caller of this awaits it BEFORE composing a transaction, so a
 * refused request has made no write at all.
 *
 * `premium_required` is named for the CAPABILITY, never a tier (billing AD-12):
 * the copy a surface shows must not tell a paying subscriber they are not
 * premium.
 */
export async function requireHouseholdCapability(sub: string): Promise<void> {
  if (!grantsHouseholdCapability(await getBillingEntitlementItem(sub))) {
    fail("premium_required");
  }
}

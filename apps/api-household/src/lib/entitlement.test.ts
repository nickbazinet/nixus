import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { BILLING_CAPABILITIES } from "@nixus/shared";

import { HouseholdFailureError } from "./errors.ts";
import {
  HOUSEHOLD_CAPABILITY,
  grantsHouseholdCapability,
  requireHouseholdCapability,
} from "./entitlement.ts";
import type { FakeDynamo } from "./testing/fake-dynamo.ts";
import { installHousehold, teardownHousehold } from "./testing/harness.ts";
import {
  SUB_A,
  TEST_BILLING_TABLE_NAME,
  entitlementRecord,
} from "./testing/fixtures.ts";

/*
 * HD-4's gate. Two things are asserted that nothing else can see: the read goes
 * to BILLING's table through the canonical path, and it is never cached.
 */

let dynamo: FakeDynamo;

beforeEach(() => {
  ({ dynamo } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

describe("the capability is named, never a tier", () => {
  /* billing AD-1: no code anywhere compares a tier. Typed against the closed
   * contract union, so a rename there fails compilation here. */
  it("gates on household_net_worth, which the contract declares", () => {
    expect(HOUSEHOLD_CAPABILITY).toBe("household_net_worth");
    expect(BILLING_CAPABILITIES).toContain(HOUSEHOLD_CAPABILITY);
  });
});

describe("the decision is fail-closed", () => {
  it.each([
    ["no record at all", undefined],
    ["a record with no capabilities member", {}],
    ["a record granting something else", { capabilities: ["hosted_ai"] }],
    ["a capabilities member that is not an array", { capabilities: "all" }],
    ["an empty grant", { capabilities: [] }],
    ["only names this build has never heard of", { capabilities: ["wat"] }],
  ])("denies %s", (_label, item) => {
    expect(grantsHouseholdCapability(item as never)).toBe(false);
  });

  it("grants a record that names the capability", () => {
    expect(
      grantsHouseholdCapability({
        capabilities: ["hosted_ai", "household_net_worth"],
      }),
    ).toBe(true);
  });

  /* A tier label is not a grant: a record naming "advance" and granting nothing
   * must deny (billing AD-1). */
  it("ignores a tier label entirely", () => {
    expect(
      grantsHouseholdCapability({ tier: "advance", capabilities: [] }),
    ).toBe(false);
  });
});

describe("the read is the canonical billing one", () => {
  it("reads USER#<sub>/ENTITLEMENT from the billing table, consistently", async () => {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));

    await requireHouseholdCapability(SUB_A);

    expect(dynamo.gets).toHaveLength(1);
    expect(dynamo.gets[0]!.input).toEqual({
      TableName: TEST_BILLING_TABLE_NAME,
      Key: { pk: `USER#${SUB_A}`, sk: "ENTITLEMENT" },
      ConsistentRead: true,
    });
  });

  /* billing AD-4: never cached, in any form. A memo here would make this service
   * its own stale authority, and a capability lost an hour ago would still let
   * someone form a household. */
  it("re-reads the authority on every call", async () => {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));

    await requireHouseholdCapability(SUB_A);
    await requireHouseholdCapability(SUB_A);
    await requireHouseholdCapability(SUB_A);

    expect(dynamo.gets).toHaveLength(3);
  });

  /* And the loss takes effect immediately, which is the point of not caching. */
  it("refuses as soon as the authority stops granting", async () => {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));
    await requireHouseholdCapability(SUB_A);

    dynamo.seed(entitlementRecord({ sub: SUB_A, capabilities: [] }));

    await expect(requireHouseholdCapability(SUB_A)).rejects.toBeInstanceOf(
      HouseholdFailureError,
    );
  });

  it("refuses with premium_required and never a 401", async () => {
    try {
      await requireHouseholdCapability(SUB_A);
    } catch (error) {
      expect((error as HouseholdFailureError).failure).toEqual({
        code: "premium_required",
      });
      return;
    }
    throw new Error("the call did not fail");
  });

  /* The household table is never consulted for eligibility: an entitlement
   * mirrored into this service's own table would be a second authority. */
  it("never reads the household table", async () => {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));
    await requireHouseholdCapability(SUB_A);

    for (const command of dynamo.sent) {
      expect(command.input.TableName).toBe(TEST_BILLING_TABLE_NAME);
    }
  });
});

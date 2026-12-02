import { describe, expect, it } from "vitest";

import { HouseholdFailureError, isStated } from "./errors.ts";
import {
  EXPIRES_AT_ATTRIBUTE,
  billingEntitlementKey,
  billingTableName,
  cancelledConditionIndexes,
  householdEventKey,
  householdInviteKey,
  householdMemberKey,
  householdMetaKey,
  inviteeInviteKey,
  inviteRateKey,
  isUuidShaped,
  membershipKey,
  tableName,
} from "./table.ts";
import {
  throttlingError,
  transactionCanceledError,
} from "./testing/fake-dynamo.ts";

/*
 * HD-5's key layout, which this module is the sole composer of. The layout is
 * also the only thing standing between two households' records in one table, so
 * every composer is asserted on its exact output rather than on "starts with".
 */

const HID = "0f0e0d0c-0b0a-4908-8706-050403020100";
const SUB = "11111111-2222-4333-8444-555555555555";
const INVITE = "22222222-3333-4444-8555-666666666666";
const HMAC = "a".repeat(64);

function failureOf(call: () => unknown): HouseholdFailureError {
  try {
    call();
  } catch (error) {
    expect(error).toBeInstanceOf(HouseholdFailureError);
    return error as HouseholdFailureError;
  }
  throw new Error("the call did not fail");
}

describe("the HD-5 keys are composed exactly as the spine states", () => {
  it("composes every record of a household under one partition", () => {
    expect(householdMetaKey(HID)).toEqual({
      pk: `HOUSEHOLD#${HID}`,
      sk: "META",
    });
    expect(householdMemberKey(HID, SUB)).toEqual({
      pk: `HOUSEHOLD#${HID}`,
      sk: `MEMBER#${SUB}`,
    });
    expect(householdInviteKey(HID, INVITE)).toEqual({
      pk: `HOUSEHOLD#${HID}`,
      sk: `INVITE#${INVITE}`,
    });
    expect(householdEventKey(HID, "2026-12-02T11:22:33.444Z", INVITE)).toEqual({
      pk: `HOUSEHOLD#${HID}`,
      sk: `EVENT#2026-12-02T11:22:33.444Z#${INVITE}`,
    });
  });

  /* The one-household-per-user record. Its own partition, so the
   * `attribute_not_exists` guard that makes "one household per user" true is a
   * single-item condition rather than a query. */
  it("composes the membership pointer under the user's own partition", () => {
    expect(membershipKey(SUB)).toEqual({
      pk: `USER#${SUB}`,
      sk: "MEMBERSHIP",
    });
  });

  /* An invitee's address is never stored - only `HMAC-SHA256(key, lower(trim(…)))`
   * - so the lookup partition is the hash and nothing else (HD-5, NFR-5). */
  it("composes the invitee lookup from the hash alone", () => {
    expect(inviteeInviteKey(HMAC, INVITE)).toEqual({
      pk: `INVITEE#${HMAC}`,
      sk: `INVITE#${INVITE}`,
    });
  });

  /* `MEMBER#` and `MEMBERSHIP` are different records in different partitions, and
   * `INVITE#`/`INVITEE#` differ by one character. A prefix collision would make
   * one record readable through the other's composer. */
  it("keeps the sort keys of the six record kinds distinct", () => {
    const keys = [
      householdMetaKey(HID),
      householdMemberKey(HID, SUB),
      householdInviteKey(HID, INVITE),
      householdEventKey(HID, "2026-12-02T11:22:33.444Z", INVITE),
      membershipKey(SUB),
      inviteeInviteKey(HMAC, INVITE),
    ].map((key) => `${key.pk}|${key.sk}`);

    expect(new Set(keys).size).toBe(6);
  });

  it("keeps the TTL attribute the invites expire by", () => {
    expect(EXPIRES_AT_ATTRIBUTE).toBe("expires_at");
  });
});

describe("a value that is not key-shaped never becomes a key", () => {
  /* An unusable identity is `unauthorized`, and the claim is never echoed: the
   * caller gets a status and no envelope, because the closed union has no code
   * for "your token is not a token" (HD-12). */
  it("refuses a sub that is not uuid-shaped, without echoing it", () => {
    const failure = failureOf(() => membershipKey("not-a-uuid"));

    expect(isStated(failure.failure)).toBe(false);
    expect(failure.message).not.toContain("not-a-uuid");
    expect(JSON.stringify(failure.failure)).toEqual('{"reason":"unauthorized"}');
  });

  /* A household id or an invite id of the wrong shape is OUR contradiction, not
   * the caller's: this service generates both. So it is `unavailable` rather than
   * a refusal that implies the caller asked for something wrong. */
  it("refuses a malformed household, member, invite, event or hmac as unavailable", () => {
    for (const call of [
      () => householdMetaKey("nope"),
      () => householdMemberKey(HID, "nope"),
      () => householdInviteKey(HID, "nope"),
      () => householdEventKey(HID, "2026-12-02", INVITE),
      () => householdEventKey(HID, "2026-12-02T11:22:33.444Z", "nope"),
      () => inviteeInviteKey("not-a-hash", INVITE),
      () => inviteeInviteKey("A".repeat(64), INVITE),
    ]) {
      expect(JSON.stringify(failureOf(call).failure)).toEqual(
        '{"reason":"unavailable"}',
      );
    }
  });

  /* The 8-4-4-4-12 hex SHAPE only. This pool issues subs whose variant nibble is
   * outside `[89ab]`, so a strict RFC 4122 check would refuse real users. */
  it("accepts a real pool sub whose variant nibble is not RFC 4122", () => {
    expect(isUuidShaped("5e8c9a4a-7055-4c26-b9d0-2f0e3c1a7b55")).toBe(true);
    expect(isUuidShaped("5e8c9a4a-7055-4c26-19d0-2f0e3c1a7b55")).toBe(true);
    expect(isUuidShaped("")).toBe(false);
    expect(isUuidShaped(`${SUB} `)).toBe(false);
    expect(isUuidShaped(`${SUB}/../other`)).toBe(false);
  });
});

describe("the new keys of Story 36.4", () => {
  /* The per-user, per-UTC-day invite counter. A DISTINCT namespace from `INVITE#`
   * so nothing that classifies household records can mistake one for the other. */
  it("composes the invite-rate counter under the user's own partition", () => {
    expect(inviteRateKey(SUB, "2026-12-02")).toEqual({
      pk: `USER#${SUB}`,
      sk: "RATE#INVITE#2026-12-02",
    });
    expect(inviteRateKey(SUB, "2026-12-02").sk.startsWith("INVITE#")).toBe(
      false,
    );
  });

  it("refuses a day that is not YYYY-MM-DD", () => {
    for (const day of ["2026-12", "02-12-2026", "2026-12-02T00:00:00Z", ""]) {
      expect(JSON.stringify(failureOf(() => inviteRateKey(SUB, day)).failure)).toBe(
        '{"reason":"unavailable"}',
      );
    }
  });

  /* billing AD-4's canonical read, composed HERE so there is still exactly one
   * key composer in this service (api-bedrock's precedent). */
  it("composes billing's entitlement key, which is not in this table", () => {
    expect(billingEntitlementKey(SUB)).toEqual({
      pk: `USER#${SUB}`,
      sk: "ENTITLEMENT",
    });
  });

  it("refuses an entitlement key for a claim that is not sub-shaped", () => {
    expect(
      JSON.stringify(failureOf(() => billingEntitlementKey("nope")).failure),
    ).toBe('{"reason":"unauthorized"}');
  });
});

describe("a cancelled transaction reports its reasons by position", () => {
  /* The property every membership transaction depends on: DynamoDB reports
   * `CancellationReasons` positionally against the submitted array, which is the
   * only way to tell "already in a household" from "that household filled up". */
  it("returns the indexes whose condition failed", () => {
    expect(
      cancelledConditionIndexes(
        transactionCanceledError([
          "None",
          "ConditionalCheckFailed",
          "None",
          "ConditionalCheckFailed",
        ]),
      ),
    ).toEqual([1, 3]);
  });

  it("returns an empty list for a cancellation with no reasons", () => {
    const error = new Error("cancelled");
    error.name = "TransactionCanceledException";
    expect(cancelledConditionIndexes(error)).toEqual([]);
  });

  /* `null`, not `[]`, for anything that is NOT a cancellation: a caller must not
   * read a throttle or a network failure as "your condition did not hold". */
  it("returns null for an error that is not a cancellation", () => {
    expect(cancelledConditionIndexes(throttlingError())).toBeNull();
    expect(cancelledConditionIndexes(new Error("boom"))).toBeNull();
    expect(cancelledConditionIndexes("not an error")).toBeNull();
  });
});

describe("the table names come from the environment", () => {
  it("refuses to compose a request with either name unset", () => {
    delete process.env.HOUSEHOLD_TABLE_NAME;
    delete process.env.BILLING_TABLE_NAME;

    expect(() => tableName()).toThrow("HOUSEHOLD_TABLE_NAME");
    expect(() => billingTableName()).toThrow("BILLING_TABLE_NAME");
  });
});

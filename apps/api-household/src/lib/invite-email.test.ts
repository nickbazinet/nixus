import { createHmac } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  hashInviteEmail,
  inviteEmailHashesMatch,
  normalizeInviteEmail,
  resetInviteEmailKeyForTesting,
} from "./invite-email.ts";
import type { FakeSsm } from "./testing/fake-aws.ts";
import { TEST_INVITE_EMAIL_HMAC_KEY } from "./testing/fake-aws.ts";
import { installHousehold, teardownHousehold } from "./testing/harness.ts";
import { TEST_HMAC_PARAMETER_NAME } from "./testing/fixtures.ts";

/*
 * HD-5's keyed hash, and the properties the whole invite privacy story rests on:
 * the key is read once per container and never leaves it, the normalisation is
 * exactly `lower(trim(email))`, and the digest is a real HMAC rather than a plain
 * hash anyone could match an email list against.
 */

let ssm: FakeSsm;
let logs: string[];

beforeEach(() => {
  ({ ssm, logs } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

describe("the key is read from a SecureString, once", () => {
  it("asks for the configured parameter WITH decryption", async () => {
    await hashInviteEmail("partner@example.com");

    expect(ssm.calls).toHaveLength(1);
    expect(ssm.calls[0]!.name).toBe("GetParameterCommand");
    expect(ssm.calls[0]!.input).toEqual({
      Name: TEST_HMAC_PARAMETER_NAME,
      WithDecryption: true,
    });
  });

  /* Memoised at module scope: the Parameter Store read happens once per execution
   * environment, not once per invite. */
  it("reads the parameter once for many hashes", async () => {
    await hashInviteEmail("one@example.com");
    await hashInviteEmail("two@example.com");
    await hashInviteEmail("three@example.com");

    expect(ssm.calls).toHaveLength(1);
  });

  /* Two concurrent first requests must make ONE read: the promise is cached, not
   * the resolved value. */
  it("makes one read for two concurrent first hashes", async () => {
    await Promise.all([
      hashInviteEmail("one@example.com"),
      hashInviteEmail("two@example.com"),
    ]);

    expect(ssm.calls).toHaveLength(1);
  });

  /* A REJECTED load is not cached: a transient Parameter Store failure must not
   * poison the container for the rest of its life. */
  it("retries after a failed read instead of caching the failure", async () => {
    ssm.failWith(new Error("ThrottlingException"));
    await expect(hashInviteEmail("partner@example.com")).rejects.toThrow();

    const { ssm: healthy } = installHousehold();
    await expect(
      hashInviteEmail("partner@example.com"),
    ).resolves.toMatch(/^[0-9a-f]{64}$/);
    expect(healthy.calls).toHaveLength(1);
  });

  it("refuses a parameter that holds no value, naming only the path", async () => {
    ssm.holdsNoValue();

    await expect(hashInviteEmail("partner@example.com")).rejects.toThrow(
      TEST_HMAC_PARAMETER_NAME,
    );
  });

  it("refuses to run with no parameter name configured", async () => {
    delete process.env.INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME;
    resetInviteEmailKeyForTesting();

    await expect(hashInviteEmail("partner@example.com")).rejects.toThrow(
      "INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME",
    );
  });

  /* NFR-5: the key never reaches a log line. Nothing here logs at all, which is
   * the strongest form of that. */
  it("logs nothing while reading or using the key", async () => {
    await hashInviteEmail("partner@example.com");
    expect(logs).toEqual([]);
  });
});

describe("the normalisation is exactly lower(trim(email))", () => {
  it.each([
    ["  partner@example.com  ", "partner@example.com"],
    ["PARTNER@EXAMPLE.COM", "partner@example.com"],
    ["\tPartner@Example.Com\n", "partner@example.com"],
  ])("normalises %j", (input, expected) => {
    expect(normalizeInviteEmail(input)).toBe(expected);
  });

  /* Deliberately NOT dot-folding or plus-tag stripping: each would make two
   * addresses the provider treats as different hash the same, which is an invite
   * delivered to the wrong person. */
  it.each([
    ["first.last@gmail.com", "firstlast@gmail.com"],
    ["partner+nixus@example.com", "partner@example.com"],
  ])("keeps %j distinct from %j", async (left, right) => {
    expect(await hashInviteEmail(left)).not.toBe(await hashInviteEmail(right));
  });
});

describe("the digest is a keyed HMAC of the normalised address", () => {
  it("matches HMAC-SHA256(key, lower(trim(email))) in lower-case hex", async () => {
    const expected = createHmac("sha256", TEST_INVITE_EMAIL_HMAC_KEY)
      .update("partner@example.com", "utf8")
      .digest("hex");

    expect(await hashInviteEmail("  Partner@Example.com ")).toBe(expected);
    expect(expected).toMatch(/^[0-9a-f]{64}$/);
  });

  /* The keyed part is what makes a stolen table dump unmatchable against an email
   * list: a plain SHA-256 of the address would be trivially reversed by guessing. */
  it("is not a plain digest of the address", async () => {
    const plain = createHmac("sha256", "")
      .update("partner@example.com", "utf8")
      .digest("hex");

    expect(await hashInviteEmail("partner@example.com")).not.toBe(plain);
  });

  it("is stable for the same address and different for another", async () => {
    const first = await hashInviteEmail("partner@example.com");

    expect(await hashInviteEmail("partner@example.com")).toBe(first);
    expect(await hashInviteEmail("other@example.com")).not.toBe(first);
  });
});

describe("hashes are compared without a plain equality", () => {
  it("matches equal hashes and rejects different ones", async () => {
    const hash = await hashInviteEmail("partner@example.com");
    const other = await hashInviteEmail("other@example.com");

    expect(inviteEmailHashesMatch(hash, hash)).toBe(true);
    expect(inviteEmailHashesMatch(hash, other)).toBe(false);
  });

  /* A length mismatch is a malformed record, and must not throw: `timingSafeEqual`
   * does, on unequal buffer lengths. */
  it("rejects a hash of the wrong length without throwing", async () => {
    const hash = await hashInviteEmail("partner@example.com");

    expect(inviteEmailHashesMatch(hash, "deadbeef")).toBe(false);
    expect(inviteEmailHashesMatch(hash, "")).toBe(false);
  });
});

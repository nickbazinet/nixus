import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { HOUSEHOLD_CREDENTIALS_DURATION_SECONDS } from "@nixus/shared";

import { HouseholdFailureError } from "../lib/errors.ts";
import type { FakeSts } from "../lib/testing/fake-aws.ts";
import { TEST_SESSION_CREDENTIALS } from "../lib/testing/fake-aws.ts";
import type { FakeDynamo } from "../lib/testing/fake-dynamo.ts";
import {
  installHousehold,
  teardownHousehold,
} from "../lib/testing/harness.ts";
import {
  HOUSEHOLD_ID,
  OTHER_HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  TEST_MEMBER_ROLE_ARN,
  TEST_NOW_MS,
  TEST_OBJECT_BUCKET,
  TEST_OBJECT_BUCKET_ARN,
  TEST_REGION,
  entitlementRecord,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";
import { handleCredentials } from "./credentials.ts";

/*
 * Story 36.5 - HD-3's brokered credentials, and the isolation gate.
 *
 * Every refusal is asserted against the STS call RECORDER rather than against a
 * mock's expectations: the acceptance criterion is that no STS call is made, and
 * a recorder makes that a property of the run instead of a promise about it.
 */

let dynamo: FakeDynamo;
let sts: FakeSts;

beforeEach(() => {
  ({ dynamo, sts } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

async function failureOf(call: () => Promise<unknown>) {
  try {
    await call();
  } catch (error) {
    expect(error).toBeInstanceOf(HouseholdFailureError);
    return (error as HouseholdFailureError).failure;
  }
  throw new Error("the call did not fail");
}

function credentials(sub = SUB_A) {
  return handleCredentials({ sub, requestId: "req-test" });
}

function seedMember(
  status: "active" | "grace" | "removed" = "active",
  options: { readonly capability?: boolean; readonly householdStatus?: string } = {},
): void {
  dynamo
    .seed(membershipRecord({ sub: SUB_A }))
    .seed(
      metaRecord(
        options.householdStatus === undefined
          ? {}
          : { status: options.householdStatus },
      ),
    )
    .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex", status }));

  if (options.capability !== false) {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));
  }
}

function policyOf(): {
  Statement: {
    Sid: string;
    Effect: string;
    Action: string[];
    Resource: string;
    Condition?: Record<string, Record<string, string[]>>;
  }[];
} {
  return JSON.parse(String(sts.assumeRoleInput.Policy));
}

describe("an active member gets a 900-second read-write session", () => {
  it("assumes the member role with both session tags and the duration", async () => {
    seedMember("active");

    const response = await credentials();

    expect(sts.calls).toHaveLength(1);
    expect(sts.assumeRoleInput.RoleArn).toBe(TEST_MEMBER_ROLE_ARN);
    expect(sts.assumeRoleInput.DurationSeconds).toBe(
      HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
    );
    expect(HOUSEHOLD_CREDENTIALS_DURATION_SECONDS).toBe(900);
    // HD-3's session tags, which the role's own policy conditions every
    // statement on. All three, or the role grants nothing at all: `access` is
    // the second bound on HD-9's read-only grace week, and the role's two write
    // statements require it to be `read_write`.
    expect(sts.assumeRoleInput.Tags).toEqual([
      { Key: "household_id", Value: HOUSEHOLD_ID },
      { Key: "member_sub", Value: SUB_A },
      { Key: "access", Value: "read_write" },
    ]);
    // Never the display name, never an address: a session name is not a log line
    // the allow-list serializer controls.
    expect(String(sts.assumeRoleInput.RoleSessionName)).toBe(
      `household-${HOUSEHOLD_ID}`,
    );
    expect(String(sts.assumeRoleInput.RoleSessionName).length).toBeLessThanOrEqual(64);

    expect(response.access).toBe("read_write");
    expect(response.access_key_id).toBe(TEST_SESSION_CREDENTIALS.AccessKeyId);
    expect(response.secret_access_key).toBe(
      TEST_SESSION_CREDENTIALS.SecretAccessKey,
    );
    expect(response.session_token).toBe(TEST_SESSION_CREDENTIALS.SessionToken);
    expect(response.bucket).toBe(TEST_OBJECT_BUCKET);
    expect(response.region).toBe(TEST_REGION);
    // Authoritative: the desktop builds every key under this, trailing slash
    // included, rather than composing `hh/<hid>/` itself.
    expect(response.prefix).toBe(`hh/${HOUSEHOLD_ID}/`);
    expect(response.expires_at).toBe(
      new Date(
        TEST_NOW_MS + HOUSEHOLD_CREDENTIALS_DURATION_SECONDS * 1000,
      ).toISOString(),
    );
  });

  /* The session policy is the INNER of the two bounds (the role's own policy is
   * the outer one). It names this household's prefix literally, so a session can
   * never be used against another household even if the role's conditions were
   * removed. */
  it("passes a session policy scoped to this household's prefix alone", async () => {
    seedMember("active");

    await credentials();
    const policy = policyOf();
    const objects = `${TEST_OBJECT_BUCKET_ARN}/hh/${HOUSEHOLD_ID}/*`;

    expect(policy.Statement.map((statement) => statement.Action)).toEqual([
      ["s3:GetObject"],
      ["s3:ListBucket"],
      ["s3:PutObject", "s3:DeleteObject"],
    ]);
    for (const statement of policy.Statement) {
      expect(statement.Effect).toBe("Allow");
      expect(statement.Resource).not.toContain(OTHER_HOUSEHOLD_ID);
      expect(statement.Resource).not.toContain("acct/");
    }
    expect(policy.Statement[0]!.Resource).toBe(objects);
    expect(policy.Statement[2]!.Resource).toBe(objects);

    // ListBucket takes the BUCKET; the bound is the prefix condition, and a
    // listing of the bucket root carries no prefix and therefore no match.
    const list = policy.Statement[1]!;
    expect(list.Resource).toBe(TEST_OBJECT_BUCKET_ARN);
    expect(list.Condition).toEqual({
      StringLike: {
        "s3:prefix": [`hh/${HOUSEHOLD_ID}/`, `hh/${HOUSEHOLD_ID}/*`],
      },
    });
    expect(JSON.stringify(list.Condition)).not.toContain("IfExists");
  });

  it("refuses an active member whose plan no longer grants the capability", async () => {
    seedMember("active", { capability: false });

    expect(await failureOf(() => credentials())).toEqual({
      code: "premium_required",
    });
    expect(sts.calls).toEqual([]);
  });
});

describe("a grace member gets read-only credentials (HD-9)", () => {
  it("drops the write statement and says read_only", async () => {
    // Seeded directly, as the story's AC prescribes: the lifecycle that sets
    // `grace` arrives in Epic 37.
    seedMember("grace");

    const response = await credentials();

    expect(response.access).toBe("read_only");
    expect(policyOf().Statement.map((statement) => statement.Action)).toEqual([
      ["s3:GetObject"],
      ["s3:ListBucket"],
    ]);
    expect(JSON.stringify(policyOf())).not.toContain("s3:PutObject");
    expect(JSON.stringify(policyOf())).not.toContain("s3:DeleteObject");
  });

  /* 36.5 review finding: the read-only grant must rest on TWO bounds, like every
   * other isolation claim here. The session policy drops its write statement AND
   * the session is tagged `access=read_only`, which the member role's two write
   * statements are conditioned on - so a bug in the builder alone cannot write. */
  it("tags the session read_only, which the role's write statements require", async () => {
    seedMember("grace");

    await credentials();

    expect(sts.assumeRoleInput.Tags).toEqual([
      { Key: "household_id", Value: HOUSEHOLD_ID },
      { Key: "member_sub", Value: SUB_A },
      { Key: "access", Value: "read_only" },
    ]);
  });

  /* 36.5 review finding: HD-9's window has an END, and nothing enforced it - a
   * `grace` member kept reading for as long as the sweep took to notice. Past
   * `grace_ends_at` they are refused `not_member`, which is the signal that makes
   * their device keep a local copy (HD-10) rather than wait for a week that is
   * already over. */
  it("refuses a grace member whose grace_ends_at has passed", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          status: "grace",
          graceEndsAt: new Date(TEST_NOW_MS - 1000).toISOString(),
        }),
      )
      .seed(entitlementRecord({ sub: SUB_A }));

    expect(await failureOf(() => credentials())).toEqual({
      code: "not_member",
    });
    expect(sts.calls).toHaveLength(0);
  });

  it("still serves a grace member whose window has not closed", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          status: "grace",
          graceEndsAt: new Date(TEST_NOW_MS + 1000).toISOString(),
        }),
      );

    expect((await credentials()).access).toBe("read_only");
  });

  /* A `grace` member has by definition LOST the capability - that is what put
   * them in grace (HD-9) - so reading the entitlement here would refuse the very
   * caller FR-41's read-only week exists to protect. */
  it("needs no entitlement, because grace IS the lapsed state", async () => {
    seedMember("grace", { capability: false });

    const response = await credentials();

    expect(response.access).toBe("read_only");
    expect(sts.calls).toHaveLength(1);
  });
});

describe("a caller with no claim on this household reaches no STS call", () => {
  it("refuses a user in no household with not_member", async () => {
    dynamo.seed(entitlementRecord({ sub: SUB_A }));

    expect(await failureOf(() => credentials())).toEqual({
      code: "not_member",
    });
    expect(sts.calls).toEqual([]);
  });

  /* The `removed` tombstone HD-9 keeps. `not_member` is also exactly the signal
   * HD-10 turns into a local copy, which is why it is decided BEFORE the
   * entitlement: a removed member whose plan also lapsed must not be told
   * `premium_required` and keep retrying a household they left. */
  it("refuses a removed member with not_member, before any capability read", async () => {
    seedMember("removed", { capability: false });

    expect(await failureOf(() => credentials())).toEqual({
      code: "not_member",
    });
    expect(sts.calls).toEqual([]);
  });

  it("refuses a member of an archived household with not_member", async () => {
    seedMember("active", { householdStatus: "archived" });

    expect(await failureOf(() => credentials())).toEqual({
      code: "not_member",
    });
    expect(sts.calls).toEqual([]);
  });

  /* The pointer is the authority on WHICH household (HD-5), so a caller can only
   * ever be brokered into the one it names - there is no household id on the
   * request to tamper with. */
  it("brokers only the household the membership pointer names", async () => {
    dynamo
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(membershipRecord({ sub: SUB_B, householdId: OTHER_HOUSEHOLD_ID }))
      .seed(metaRecord({}, OTHER_HOUSEHOLD_ID))
      .seed(
        memberRecord({
          memberSub: SUB_B,
          displayName: "Sam",
          householdId: OTHER_HOUSEHOLD_ID,
        }),
      );

    const response = await credentials(SUB_B);

    expect(response.prefix).toBe(`hh/${OTHER_HOUSEHOLD_ID}/`);
    expect(sts.assumeRoleInput.Tags).toEqual([
      { Key: "household_id", Value: OTHER_HOUSEHOLD_ID },
      { Key: "member_sub", Value: SUB_B },
      { Key: "access", Value: "read_write" },
    ]);
  });
});

describe("the broker never invents a session", () => {
  it("answers unavailable when STS returns no credentials", async () => {
    seedMember("active");
    sts.answeringWithoutCredentials();

    expect(await failureOf(() => credentials())).toEqual({
      reason: "unavailable",
    });
  });

  /* STS's own expiry is the truth about when the credentials stop working, so it
   * wins over the duration that was asked for. */
  it("reports the expiry STS gave it", async () => {
    seedMember("active");
    const expiration = new Date(TEST_NOW_MS + 870_000);
    sts.expiringAt(expiration);

    expect((await credentials()).expires_at).toBe(expiration.toISOString());
  });
});

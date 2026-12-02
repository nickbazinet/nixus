import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  HOUSEHOLD_NAME_MAX_LENGTH,
  MEMBER_DISPLAY_NAME_MAX_LENGTH,
  type HouseholdMe,
} from "@nixus/shared";

import { HouseholdFailureError } from "../lib/errors.ts";
import { householdOwnerPinContent } from "../lib/objects.ts";
import type { FakeS3 } from "../lib/testing/fake-aws.ts";
import type { FakeDynamo } from "../lib/testing/fake-dynamo.ts";
import {
  installHousehold,
  teardownHousehold,
} from "../lib/testing/harness.ts";
import {
  HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  TEST_NOW_ISO,
  entitlementRecord,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";
import { handleCreateHousehold, handleRenameHousehold } from "./household.ts";

/*
 * Story 36.4's first acceptance criterion, and the one that has to be atomic:
 * create writes four records in ONE transaction, refuses without the capability
 * having written nothing, and pins the household's object prefix.
 */

let dynamo: FakeDynamo;
let s3: FakeS3;

beforeEach(() => {
  ({ dynamo, s3 } = installHousehold());
});

afterEach(() => {
  teardownHousehold();
});

function eligible(sub = SUB_A): void {
  dynamo.seed(entitlementRecord({ sub }));
}

async function create(args: {
  readonly sub?: string;
  readonly body?: unknown;
} = {}): Promise<HouseholdMe> {
  return handleCreateHousehold({
    sub: args.sub ?? SUB_A,
    requestId: "req-test",
    body: JSON.stringify(
      args.body ?? { name: "Our home", display_name: "Alex" },
    ),
  });
}

async function failureOf(call: () => Promise<unknown>) {
  try {
    await call();
  } catch (error) {
    expect(error).toBeInstanceOf(HouseholdFailureError);
    return (error as HouseholdFailureError).failure;
  }
  throw new Error("the call did not fail");
}

function recordsOfKind(fragment: string): Record<string, unknown>[] {
  return dynamo
    .snapshot()
    .filter((item) => String(item.sk).startsWith(fragment));
}

describe("an eligible caller with no membership creates a household", () => {
  it("writes META, the member, the pointer and an event in ONE transaction", async () => {
    eligible();

    const me = await create();

    expect(dynamo.transactions).toHaveLength(1);
    const items = dynamo.transactions[0]!.input.TransactItems as unknown[];
    expect(items).toHaveLength(4);

    const householdId = me.membership!.household.household_id;
    expect(me.membership!.household).toEqual({
      household_id: householdId,
      name: "Our home",
      status: "active",
      max_members: HOUSEHOLD_DEFAULT_MAX_MEMBERS,
      version: 1,
      created_at: TEST_NOW_ISO,
    });
    expect(me.membership!.member_sub).toBe(SUB_A);
    expect(me.membership!.members).toEqual([
      {
        member_sub: SUB_A,
        display_name: "Alex",
        status: "active",
        joined_at: TEST_NOW_ISO,
        grace_ends_at: null,
        removed_at: null,
        removal_reason: null,
      },
    ]);
    expect(me.pending_invites).toEqual([]);
  });

  /* HD-5: the id is a server-generated UUIDv4. A client-supplied one could name
   * an existing household. */
  it("generates the household id and ignores anything the body says", async () => {
    eligible();

    const me = await create({
      body: {
        name: "Our home",
        display_name: "Alex",
        household_id: HOUSEHOLD_ID,
      },
    });

    expect(me.membership!.household.household_id).not.toBe(HOUSEHOLD_ID);
    expect(me.membership!.household.household_id).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
  });

  /* HD-3/HD-5: `hh/<hid>/owner` with If-None-Match: *, content
   * `household:<hid>` - the pin the sync engine's household scope checks. */
  it("pins the object prefix create-only, with the content sync checks", async () => {
    eligible();

    const me = await create();
    const householdId = me.membership!.household.household_id;

    expect(s3.putKeys).toEqual([`hh/${householdId}/owner`]);
    const put = s3.calls[0]!.input;
    expect(put.IfNoneMatch).toBe("*");
    expect(put.Body).toBe(householdOwnerPinContent(householdId));
    expect(put.Body).toBe(`household:${householdId}`);
  });

  /* Pin FIRST, transaction second: a failed pin must leave nothing in the table,
   * because a household whose prefix no device can use is worse than no
   * household at all. */
  it("writes nothing to the table when the pin cannot be written", async () => {
    eligible();
    s3.failWith(new Error("AccessDenied"));

    await expect(create()).rejects.toThrow();
    expect(dynamo.transactions).toHaveLength(0);
    expect(recordsOfKind("META")).toEqual([]);
  });

  /* A retried create whose pin already exists must still succeed: the only
   * content the pin can hold is derived from the id being pinned. */
  it("tolerates a pin that is already there", async () => {
    eligible();
    s3.seedObject("hh/anything/owner");

    const me = await create();
    expect(me.membership).not.toBeNull();
  });

  it("records the creation as an EVENT# carrying no personal data", async () => {
    eligible();

    await create();
    const events = recordsOfKind("EVENT#");

    expect(events).toHaveLength(1);
    expect(Object.keys(events[0]!).sort()).toEqual([
      "action",
      "actor_sub",
      "at",
      "event_id",
      "household_id",
      "pk",
      "sk",
    ]);
    expect(events[0]!.action).toBe("household_created");
    expect(events[0]!.actor_sub).toBe(SUB_A);
  });
});

describe("FR-2: nothing is written without the capability", () => {
  it("refuses with premium_required and writes nothing at all", async () => {
    // No entitlement record seeded: the authority has never heard of this caller.
    const failure = await failureOf(() => create());

    expect(failure).toEqual({ code: "premium_required" });
    expect(dynamo.transactions).toHaveLength(0);
    expect(s3.calls).toEqual([]);
  });

  it("refuses a record that grants some other capability", async () => {
    dynamo.seed(
      entitlementRecord({ sub: SUB_A, capabilities: ["hosted_ai"] }),
    );

    expect(await failureOf(() => create())).toEqual({
      code: "premium_required",
    });
    expect(dynamo.transactions).toHaveLength(0);
  });

  /* The gate is read through the canonical billing path on EVERY call (billing
   * AD-4): a cached grant would keep a lapsed caller creating households. */
  it("reads the entitlement authority on every call", async () => {
    eligible();
    await create();
    const first = dynamo.gets.length;

    dynamo.seed(entitlementRecord({ sub: SUB_B }));
    await create({ sub: SUB_B });

    const entitlementReads = dynamo.gets.filter((command) =>
      String((command.input.Key as { sk?: string }).sk).includes(
        "ENTITLEMENT",
      ),
    );
    expect(entitlementReads).toHaveLength(2);
    expect(dynamo.gets.length).toBeGreaterThan(first);
  });
});

describe("HD-5: one household per user", () => {
  it("refuses a caller who already has a membership pointer", async () => {
    eligible();
    dynamo.seed(membershipRecord({ sub: SUB_A }));

    expect(await failureOf(() => create())).toEqual({
      code: "already_in_household",
    });
    expect(dynamo.transactions).toHaveLength(0);
    expect(s3.calls).toEqual([]);
  });

  /* The condition, not the read, is the authority: a pointer written between the
   * read and the transaction cancels the whole thing. */
  it("refuses when the pointer appears between the read and the write", async () => {
    eligible();
    dynamo.interleaveBeforeTransact(() => {
      dynamo.seed(membershipRecord({ sub: SUB_A }));
    });

    expect(await failureOf(() => create())).toEqual({
      code: "already_in_household",
    });
    // Nothing of the cancelled transaction survived.
    expect(recordsOfKind("META")).toEqual([]);
    expect(recordsOfKind("EVENT#")).toEqual([]);
  });
});

describe("the body is validated before anything happens", () => {
  it.each([
    ["no body at all", null],
    ["an empty object", {}],
    ["a blank name", { name: "   ", display_name: "Alex" }],
    ["a missing display name", { name: "Our home" }],
    ["a non-string name", { name: 7, display_name: "Alex" }],
    [
      "an over-long name",
      { name: "x".repeat(HOUSEHOLD_NAME_MAX_LENGTH + 1), display_name: "Alex" },
    ],
    [
      "an over-long display name",
      {
        name: "Our home",
        display_name: "x".repeat(MEMBER_DISPLAY_NAME_MAX_LENGTH + 1),
      },
    ],
  ])("refuses %s as malformed, reading no storage", async (_label, body) => {
    eligible();

    const failure = await failureOf(() =>
      handleCreateHousehold({
        sub: SUB_A,
        requestId: "req-test",
        body: body === null ? null : JSON.stringify(body),
      }),
    );

    expect(failure).toEqual({ reason: "malformed_request" });
    expect(dynamo.sent).toEqual([]);
  });

  /* Trimmed before storage, so no two households differ only by whitespace a
   * user cannot see. */
  it("trims the stored name and display name", async () => {
    eligible();

    const me = await create({
      body: { name: "  Our home  ", display_name: "  Alex  " },
    });

    expect(me.membership!.household.name).toBe("Our home");
    expect(me.membership!.members[0]!.display_name).toBe("Alex");
  });
});

describe("PATCH /v1/household renames, member-only", () => {
  function seedHousehold(status = "active"): void {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex", status: status as never }));
  }

  async function rename(name = "The Smith-Joneses", sub = SUB_A) {
    return handleRenameHousehold({
      sub,
      requestId: "req-test",
      body: JSON.stringify({ name }),
    });
  }

  it("renames in one transaction and bumps the version", async () => {
    seedHousehold();

    const me = await rename();

    expect(dynamo.transactions).toHaveLength(1);
    expect(me.membership!.household.name).toBe("The Smith-Joneses");
    expect(me.membership!.household.version).toBe(2);
  });

  it("records the rename as an EVENT# and never the new name", async () => {
    seedHousehold();
    await rename("Zyxwvut Manor");

    const events = recordsOfKind("EVENT#");
    expect(events).toHaveLength(1);
    expect(events[0]!.action).toBe("household_renamed");
    expect(JSON.stringify(events[0]!)).not.toContain("Zyxwvut");
  });

  it("refuses a caller who is in no household", async () => {
    expect(await failureOf(() => rename())).toEqual({ code: "not_member" });
  });

  /* HD-9: a lapsed member's household access is read-only for the grace week, and
   * a rename is a write. */
  it("refuses a member in grace with household_read_only", async () => {
    seedHousehold("grace");

    expect(await failureOf(() => rename())).toEqual({
      code: "household_read_only",
    });
    expect(dynamo.transactions).toHaveLength(0);
  });

  /* The rename takes NO entitlement check (FR-2 names create, invite, accept and
   * data access), so a member with no entitlement record still renames. */
  it("needs no capability, because FR-2 does not name renaming", async () => {
    seedHousehold();
    const me = await rename();
    expect(me.membership!.household.name).toBe("The Smith-Joneses");
  });

  /* A concurrent membership change bumps the version the rename pinned. The loser
   * is told `rate_limited` - the contract's one recoverable code - rather than
   * something false about the household. */
  it("answers rate_limited when the household changed underneath it", async () => {
    seedHousehold();
    dynamo.interleaveBeforeTransact(() => {
      dynamo.seed(metaRecord({ version: 9 }));
    });

    expect(await failureOf(() => rename())).toEqual({ code: "rate_limited" });
  });

  it("refuses a blank or over-long name as malformed", async () => {
    seedHousehold();

    expect(
      await failureOf(() =>
        handleRenameHousehold({
          sub: SUB_A,
          requestId: "req-test",
          body: JSON.stringify({ name: "  " }),
        }),
      ),
    ).toEqual({ reason: "malformed_request" });
  });

  it("preserves the pinned s3 state: a rename writes no object", async () => {
    seedHousehold();
    await rename();
    expect(s3.calls).toEqual([]);
  });
});

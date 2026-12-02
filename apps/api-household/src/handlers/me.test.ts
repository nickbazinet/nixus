import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  householdMemberFor,
  type HouseholdMe,
} from "@nixus/shared";

import { HouseholdFailureError } from "../lib/errors.ts";
import { setDocumentClientForTesting } from "../lib/table.ts";
import { FakeDynamo, throttlingError } from "../lib/testing/fake-dynamo.ts";
import {
  HOUSEHOLD_ID,
  OTHER_HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  clearHouseholdEnvironment,
  installHouseholdEnvironment,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";
import { handleMe } from "./me.ts";

/*
 * HD-5's "who am I in a household". `USER#<sub>/MEMBERSHIP` is authoritative, and
 * the cases that matter are the ones where it and the household partition
 * disagree - because that is the difference between an honest answer and a
 * membership claim built on a broken record.
 */

let dynamo: FakeDynamo;

beforeEach(() => {
  installHouseholdEnvironment();
  dynamo = new FakeDynamo();
  setDocumentClientForTesting(dynamo.asDocumentClient());
  // The anomaly lines this handler emits are asserted in
  // src/lib/logging.test.ts; here they are only noise.
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  setDocumentClientForTesting(undefined);
  clearHouseholdEnvironment();
  vi.restoreAllMocks();
});

async function me(sub = SUB_A): Promise<HouseholdMe> {
  return handleMe({ sub, requestId: "req-test" });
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

describe("a user in no household", () => {
  /* Story 36.3's acceptance criterion, and the shape the contract fixes: not
   * belonging to a household is an ordinary state, never an error. */
  it("gets membership null and no pending invites", async () => {
    expect(await me()).toEqual({ membership: null, pending_invites: [] });
  });

  /* One read, and no query at all: without a membership pointer there is no
   * household partition to look in, and a query of one guessed from the sub would
   * be a scan of somebody else's records. */
  it("reads only its own membership pointer", async () => {
    await me();

    expect(dynamo.gets).toHaveLength(1);
    expect(dynamo.gets[0]?.input.Key).toEqual({
      pk: `USER#${SUB_A}`,
      sk: "MEMBERSHIP",
    });
    expect(dynamo.queries).toHaveLength(0);
  });

  /* A membership transaction that just committed and this read must not disagree:
   * the `version` a later conditional write depends on is in the record. */
  it("reads the pointer strongly consistent", async () => {
    await me();
    expect(dynamo.gets[0]?.input.ConsistentRead).toBe(true);
  });
});

describe("a member of a household", () => {
  beforeEach(() => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          joinedAt: "2026-12-01T10:00:00.000Z",
        }),
      )
      .seed(
        memberRecord({
          memberSub: SUB_B,
          displayName: "Sam",
          joinedAt: "2026-12-02T09:00:00.000Z",
        }),
      );
  });

  it("returns the household, the caller's index and every member", async () => {
    const result = await me();

    expect(result.pending_invites).toEqual([]);
    expect(result.membership?.household).toEqual({
      household_id: HOUSEHOLD_ID,
      name: "The Smiths",
      status: "active",
      max_members: HOUSEHOLD_DEFAULT_MAX_MEMBERS,
      version: 1,
      created_at: "2026-12-01T10:00:00.000Z",
    });
    expect(result.membership?.member_sub).toBe(SUB_A);
    expect(result.membership?.members.map((member) => member.member_sub)).toEqual(
      [SUB_A, SUB_B],
    );
  });

  /* `member_sub` INDEXES `members` rather than repeating the caller's row, so a
   * response cannot describe one member two ways (contract). */
  it("indexes the member list instead of duplicating the caller", async () => {
    const membership = (await me()).membership;

    expect(membership).not.toBeNull();
    expect(householdMemberFor(membership!)?.display_name).toBe("Alex");
    const subs = membership!.members.map((member) => member.member_sub);
    expect(new Set(subs).size).toBe(subs.length);
  });

  it("carries each member's lifecycle members verbatim", async () => {
    dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Sam",
        status: "grace",
        joinedAt: "2026-12-02T09:00:00.000Z",
        graceEndsAt: "2026-12-09T09:00:00.000Z",
      }),
    );

    const members = (await me()).membership?.members ?? [];
    expect(members[1]).toEqual({
      member_sub: SUB_B,
      display_name: "Sam",
      status: "grace",
      joined_at: "2026-12-02T09:00:00.000Z",
      grace_ends_at: "2026-12-09T09:00:00.000Z",
      removed_at: null,
      removal_reason: null,
    });
  });

  /* Ordered by `joined_at` ascending, as the contract states, and the order is
   * TOTAL: two members who joined in the same millisecond cannot swap places
   * between two reads, which would make attribution flicker. */
  it("orders members by joined_at and breaks a tie deterministically", async () => {
    dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Sam",
        joinedAt: "2026-12-01T10:00:00.000Z",
      }),
    );

    expect(
      (await me()).membership?.members.map((member) => member.member_sub),
    ).toEqual([SUB_A, SUB_B]);
  });

  /* A `removed` tombstone is kept so a departure is auditable and a returning
   * client can tell "removed" from "never a member" (contract). */
  it("keeps a removed partner's tombstone in the list", async () => {
    dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Sam",
        status: "removed",
        joinedAt: "2026-12-02T09:00:00.000Z",
        removedAt: "2026-12-05T09:00:00.000Z",
        removalReason: "left",
      }),
    );

    const members = (await me()).membership?.members ?? [];
    expect(members).toHaveLength(2);
    expect(members[1]?.status).toBe("removed");
    expect(members[1]?.removal_reason).toBe("left");
  });

  /* ONE query for the whole partition rather than a GetItem per record: META and
   * the member list have to belong to the same moment, and two reads can straddle
   * a membership transaction - which is how a client is told it is the only
   * member of a household someone just joined. */
  it("reads the whole household partition in one consistent query", async () => {
    await me();

    expect(dynamo.queries).toHaveLength(1);
    expect(dynamo.queries[0]?.input.KeyConditionExpression).toBe("pk = :pk");
    expect(dynamo.queries[0]?.input.ExpressionAttributeValues).toEqual({
      ":pk": `HOUSEHOLD#${HOUSEHOLD_ID}`,
    });
    expect(dynamo.queries[0]?.input.ConsistentRead).toBe(true);
  });

  /* A household partition also accumulates EVENT# audit records, so one page is
   * not a bound on a correct answer: a truncated page would silently drop a
   * member. */
  it("follows pagination rather than trusting one page", async () => {
    dynamo.paginateQueriesEvery(1);

    expect(
      (await me()).membership?.members.map((member) => member.member_sub),
    ).toEqual([SUB_A, SUB_B]);
    expect(dynamo.queries.length).toBeGreaterThan(1);
  });

  /* Records this build has no reader for - an invite, an audit event - are
   * ignored rather than guessed at, so Stories 36.4's records cannot change this
   * answer. */
  it("ignores invite and event records in the same partition", async () => {
    dynamo
      .seed({
        pk: `HOUSEHOLD#${HOUSEHOLD_ID}`,
        sk: "INVITE#22222222-3333-4444-8555-666666666666",
        household_id: HOUSEHOLD_ID,
      })
      .seed({
        pk: `HOUSEHOLD#${HOUSEHOLD_ID}`,
        sk: `EVENT#2026-12-02T09:00:00.000Z#22222222-3333-4444-8555-666666666666`,
        household_id: HOUSEHOLD_ID,
      });

    expect((await me()).membership?.members).toHaveLength(2);
  });
});

describe("the caller's own member row decides what they are told", () => {
  /* A removal transaction deletes the pointer, so a live pointer at a `removed`
   * row is a partially applied removal. `not_member` is the honest answer AND the
   * signal HD-10 turns into a local copy, which is what the user needs. */
  it("answers not_member when their own row is a removed tombstone", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          status: "removed",
          removedAt: "2026-12-05T09:00:00.000Z",
          removalReason: "lapsed",
        }),
      );

    expect(await failureOf(() => me())).toEqual({ code: "not_member" });
  });

  /* A grace member is read-only, not gone: the paying partner is protected and
   * the lapsed one still sees the household (HD-9). */
  it("still returns the membership for a grace member", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          status: "grace",
          graceEndsAt: "2026-12-09T09:00:00.000Z",
        }),
      );

    const membership = (await me()).membership;
    expect(householdMemberFor(membership!)?.status).toBe("grace");
  });
});

describe("a record this service cannot trust is never a membership answer", () => {
  /* The table has exactly one writer - this service (HD-5) - so a pointer at a
   * household with no META is OUR defect. Answering "you have no household" would
   * turn our bug into a claim the desktop acts on, and HD-10 would turn it into a
   * local copy and a deleted household dataset. */
  it("answers unavailable, not membership null, for a dangling pointer", async () => {
    dynamo.seed(membershipRecord({ sub: SUB_A }));

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });

  it("answers unavailable when the caller has no member row of their own", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Sam" }));

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });

  it("answers unavailable for a pointer carrying no household id", async () => {
    dynamo.seed(
      membershipRecord({ sub: SUB_A, overrides: { household_id: 42 } }),
    );

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });

  /* A META or MEMBER# record under one partition carrying another household's id
   * is the shape a cross-household leak would take. */
  it("refuses a record whose household_id contradicts its partition", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord({ household_id: OTHER_HOUSEHOLD_ID }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }));

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });

  it("refuses a member record with a status outside the contract's union", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          overrides: { status: "retired" },
        }),
      );

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });

  it("refuses a household record with a non-positive version", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord({ version: 0 }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Alex" }));

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });

  /* The caller's membership is decided by comparing `member_sub` with their own
   * verified claim, so a value that is not even sub-shaped is refused rather
   * than compared. */
  it("refuses a member record whose member_sub is not sub-shaped", async () => {
    dynamo
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(metaRecord())
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Alex",
          overrides: { member_sub: "alex" },
        }),
      );

    expect(await failureOf(() => me())).toEqual({ reason: "unavailable" });
  });
});

describe("storage failures are left for the dispatcher to classify", () => {
  /* The handler deliberately does NOT catch: `failureFromUnknown` in the
   * dispatcher is the one place a storage error becomes a wire answer, so there
   * is no second classification that could disagree with it. */
  it("lets a throttling error propagate unchanged", async () => {
    dynamo.queueError(throttlingError());

    await expect(me()).rejects.toThrowError(
      expect.objectContaining({
        name: "ProvisionedThroughputExceededException",
      }),
    );
  });
});

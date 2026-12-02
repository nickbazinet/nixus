import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { dispatch } from "../functions/api.ts";
import { HOUSEHOLD_ANOMALIES } from "../lib/logging.ts";
import { householdMemberObjectPrefixes } from "../lib/objects.ts";
import {
  OBJECTS_CLEANED_ATTRIBUTE,
  householdMemberKey,
  householdMetaKey,
  membershipKey,
} from "../lib/table.ts";
import type { CapturedCommand } from "../lib/testing/fake-dynamo.ts";
import {
  installHousehold,
  teardownHousehold,
  type HouseholdHarness,
} from "../lib/testing/harness.ts";
import {
  HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  SUB_C,
  TEST_NOW_ISO,
  apiEvent,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";

/*
 * Story 37.1 - leaving, removing, and the removal library both routes share.
 *
 * Driven through the DISPATCHER rather than the handlers, so a route that is not
 * wired, a path parameter read by the wrong name, or a refusal that does not
 * reach the right status fails here rather than in production.
 */

const LEAVE = { route: "/leave", method: "POST" } as const;
const MEMBER_ROUTE = "/members/{member_sub}";

let harness: HouseholdHarness;

function seedTwoMemberHousehold(options: {
  readonly aStatus?: "active" | "grace" | "removed";
  readonly bStatus?: "active" | "grace" | "removed";
} = {}): void {
  harness.dynamo
    .seed(metaRecord())
    .seed(membershipRecord({ sub: SUB_A }))
    .seed(membershipRecord({ sub: SUB_B }))
    .seed(
      memberRecord({
        memberSub: SUB_A,
        displayName: "Ada",
        status: options.aStatus ?? "active",
        graceEndsAt: options.aStatus === "grace" ? "2026-12-09T12:00:00.000Z" : null,
      }),
    )
    .seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Bo",
        status: options.bStatus ?? "active",
        joinedAt: "2026-12-01T11:00:00.000Z",
      }),
    );
}

function seedSoleMemberHousehold(): void {
  harness.dynamo
    .seed(metaRecord())
    .seed(membershipRecord({ sub: SUB_A }))
    .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }));
}

function seedMemberObjects(memberSub: string): string[] {
  const keys = [
    `hh/${HOUSEHOLD_ID}/members/${memberSub}/shared`,
    `hh/${HOUSEHOLD_ID}/inbox/${memberSub}/1`,
    `hh/${HOUSEHOLD_ID}/inbox/${memberSub}/2`,
  ];
  for (const key of keys) harness.s3.seedObject(key);
  return keys;
}

/** The household history that must survive every removal (FR-40). */
function seedSharedHistory(otherSub: string): string[] {
  const keys = [
    `hh/${HOUSEHOLD_ID}/owner`,
    `hh/${HOUSEHOLD_ID}/roster`,
    `hh/${HOUSEHOLD_ID}/log/000001`,
    `hh/${HOUSEHOLD_ID}/snap/2026-12-01`,
    `hh/${HOUSEHOLD_ID}/blob/abc`,
    `hh/${HOUSEHOLD_ID}/head/${otherSub}`,
    `hh/${HOUSEHOLD_ID}/acks/${otherSub}/1`,
    `hh/${HOUSEHOLD_ID}/members/${otherSub}/shared`,
    `hh/${HOUSEHOLD_ID}/inbox/${otherSub}/1`,
  ];
  for (const key of keys) harness.s3.seedObject(key);
  return keys;
}

function memberItem(memberSub: string): Record<string, unknown> | undefined {
  return harness.dynamo.itemAt(householdMemberKey(HOUSEHOLD_ID, memberSub));
}

function parse(body: string): Record<string, unknown> {
  return JSON.parse(body) as Record<string, unknown>;
}

/**
 * Every transaction but the one-item `objects_cleaned` marker write, which the
 * cleanup stamps on a tombstone AFTER it ran to completion (Story 37.1's review
 * finding - a removed member's brokered session can re-create those objects for
 * up to 900 s, so a cleanup is only proven by a marker Story 37.5's sweep reads).
 *
 * Filtered rather than counted, so "the whole MEMBERSHIP change is one
 * transaction" keeps asserting exactly that.
 */
function membershipTransactions(): CapturedCommand[] {
  return harness.dynamo.transactions.filter(
    (command) =>
      !JSON.stringify(command.input).includes(OBJECTS_CLEANED_ATTRIBUTE),
  );
}

beforeEach(() => {
  harness = installHousehold();
});

afterEach(() => {
  teardownHousehold();
});

describe("POST /leave", () => {
  /* The story's first acceptance criterion, whole: one transaction sets the
   * member `removed`, deletes the pointer, records the event - and only then are
   * the member's own objects deleted. */
  it("removes the member, deletes the pointer and records reason left", async () => {
    seedTwoMemberHousehold();
    seedMemberObjects(SUB_A);

    const response = await dispatch(
      apiEvent({ ...LEAVE, sub: SUB_A, body: {} }),
    );

    expect(response.statusCode).toBe(200);
    expect(parse(response.body).membership).toBeNull();

    const member = memberItem(SUB_A);
    expect(member?.status).toBe("removed");
    expect(member?.removal_reason).toBe("left");
    expect(member?.removed_at).toBe(TEST_NOW_ISO);
    // A tombstone advertises no grace deadline.
    expect(member?.grace_ends_at).toBeNull();

    expect(harness.dynamo.itemAt(membershipKey(SUB_A))).toBeUndefined();

    const event = harness.dynamo
      .snapshot()
      .find((item) => item.action === "member_removed");
    expect(event?.reason).toBe("left");
    expect(event?.actor_sub).toBe(SUB_A);
    expect(event?.subject_sub).toBe(SUB_A);
  });

  /* ONE TransactWriteItems, which is what makes a half-applied removal
   * impossible (HD-5). */
  it("makes the whole membership change in a single transaction", async () => {
    seedTwoMemberHousehold();

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    expect(membershipTransactions()).toHaveLength(1);
    expect(
      harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID))?.version,
    ).toBe(2);
  });

  it("deletes the member's projection and inbox, and nothing else", async () => {
    seedTwoMemberHousehold();
    const mine = seedMemberObjects(SUB_A);
    const history = seedSharedHistory(SUB_B);

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    for (const key of mine) {
      expect(harness.s3.keys, `${key} survived`).not.toContain(key);
    }
    // The household's log and snapshots are NEVER deleted (FR-40), and neither
    // is the remaining member's own projection or inbox.
    expect(harness.s3.keys.sort()).toEqual([...history].sort());
    expect(harness.s3.listedPrefixes).toEqual([
      ...householdMemberObjectPrefixes(HOUSEHOLD_ID, SUB_A),
    ]);
  });

  /* An inbox is one object per delivered message, so one listing page is not a
   * bound on the work. */
  it("pages through a long inbox rather than deleting the first page", async () => {
    seedTwoMemberHousehold();
    for (let at = 0; at < 7; at += 1) {
      harness.s3.seedObject(`hh/${HOUSEHOLD_ID}/inbox/${SUB_A}/${at}`);
    }
    harness.s3.paginateListingsEvery(2);

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    expect(harness.s3.keys).toEqual([]);
  });

  /* HD-9: a lapsed member is still a member for a week, and leaving is always
   * theirs to do. */
  it("lets a grace member leave", async () => {
    seedTwoMemberHousehold({ aStatus: "grace" });

    const response = await dispatch(
      apiEvent({ ...LEAVE, sub: SUB_A, body: {} }),
    );

    expect(response.statusCode).toBe(200);
    expect(memberItem(SUB_A)?.status).toBe("removed");
  });

  /* FR-2 names create, invite, accept and data access. Leaving is none of them:
   * a lapsed member must not be trapped in a household. */
  it("reads no entitlement at all", async () => {
    seedTwoMemberHousehold();

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    expect(
      harness.dynamo.gets.filter((get) =>
        String((get.input.Key as { sk: string }).sk).includes("ENTITLEMENT"),
      ),
    ).toHaveLength(0);
  });

  it("refuses a caller who is in no household", async () => {
    const response = await dispatch(
      apiEvent({ ...LEAVE, sub: SUB_C, body: {} }),
    );

    expect(response.statusCode).toBe(403);
    expect(parse(response.body).error).toMatchObject({ code: "not_member" });
    expect(harness.dynamo.transactions).toHaveLength(0);
  });

  it("refuses a member whose own row is already a tombstone", async () => {
    seedTwoMemberHousehold({ aStatus: "removed" });

    const response = await dispatch(
      apiEvent({ ...LEAVE, sub: SUB_A, body: {} }),
    );

    expect(response.statusCode).toBe(403);
    expect(parse(response.body).error).toMatchObject({ code: "not_member" });
  });
});

describe("the last member leaving archives the household (FR-40)", () => {
  it("sets META.status to archived in the same transaction", async () => {
    seedSoleMemberHousehold();

    const response = await dispatch(
      apiEvent({ ...LEAVE, sub: SUB_A, body: {} }),
    );

    expect(response.statusCode).toBe(200);
    const meta = harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID));
    expect(meta?.status).toBe("archived");
    expect(meta?.version).toBe(2);
    expect(membershipTransactions()).toHaveLength(1);
  });

  /* "No further credentials are ever issued for that household" - the broker's
   * own refusal, driven end to end so the archive and the refusal are proven
   * together rather than separately. */
  it("leaves the household issuing no further credentials", async () => {
    seedSoleMemberHousehold();
    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    // The pointer is gone, so the broker refuses on membership first.
    const refused = await dispatch(
      apiEvent({ route: "/credentials", method: "POST", sub: SUB_A, body: {} }),
    );
    expect(refused.statusCode).toBe(403);
    expect(parse(refused.body).error).toMatchObject({ code: "not_member" });
    expect(harness.sts.calls).toHaveLength(0);

    // And even a member whose pointer somehow survived gets nothing from an
    // archived household.
    harness.dynamo.seed(membershipRecord({ sub: SUB_A }));
    const stillRefused = await dispatch(
      apiEvent({ route: "/credentials", method: "POST", sub: SUB_A, body: {} }),
    );
    expect(stillRefused.statusCode).toBe(403);
    expect(parse(stillRefused.body).error).toMatchObject({
      code: "not_member",
    });
    expect(harness.sts.calls).toHaveLength(0);
  });

  it("does not archive while another member is still live", async () => {
    seedTwoMemberHousehold();

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    expect(harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID))?.status).toBe(
      "active",
    );
  });

  /* A `removed` tombstone holds no slot and keeps no household alive. */
  it("archives when the only other member is already a tombstone", async () => {
    seedTwoMemberHousehold({ bStatus: "removed" });

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    expect(harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID))?.status).toBe(
      "archived",
    );
  });
});

describe("DELETE /members/{member_sub}", () => {
  function removeEvent(target: string, sub: string) {
    return apiEvent({
      route: MEMBER_ROUTE,
      method: "DELETE",
      sub,
      pathParameters: { member_sub: target },
    });
  }

  it("removes the other member with reason removed_by_member", async () => {
    seedTwoMemberHousehold();
    const theirs = seedMemberObjects(SUB_B);
    const history = seedSharedHistory(SUB_A);

    const response = await dispatch(removeEvent(SUB_B, SUB_A));

    expect(response.statusCode).toBe(200);
    const member = memberItem(SUB_B);
    expect(member?.status).toBe("removed");
    expect(member?.removal_reason).toBe("removed_by_member");
    expect(harness.dynamo.itemAt(membershipKey(SUB_B))).toBeUndefined();

    const event = harness.dynamo
      .snapshot()
      .find((item) => item.action === "member_removed");
    expect(event?.actor_sub).toBe(SUB_A);
    expect(event?.subject_sub).toBe(SUB_B);
    expect(event?.reason).toBe("removed_by_member");

    for (const key of theirs) expect(harness.s3.keys).not.toContain(key);
    expect(harness.s3.keys.sort()).toEqual([...history].sort());
  });

  /* The remaining member keeps the household, and the response already shows the
   * tombstone Story 37.3 renders its one-time note from. */
  it("answers the actor's own membership, with the tombstone in the roster", async () => {
    seedTwoMemberHousehold();

    const response = await dispatch(removeEvent(SUB_B, SUB_A));
    const membership = parse(response.body).membership as {
      member_sub: string;
      members: { member_sub: string; status: string; removal_reason: string }[];
    };

    expect(membership.member_sub).toBe(SUB_A);
    expect(
      membership.members.find((member) => member.member_sub === SUB_B),
    ).toMatchObject({ status: "removed", removal_reason: "removed_by_member" });
  });

  /* The story's explicit refusal: `/leave` is that operation, and
   * `removed_by_member` must never record a departure the member chose. */
  it("refuses removing yourself, before reading any storage", async () => {
    seedTwoMemberHousehold();

    const response = await dispatch(removeEvent(SUB_A, SUB_A));

    expect(response.statusCode).toBe(400);
    // UNSTATED: no envelope, because the closed union cannot name it.
    expect(parse(response.body).error).toBeUndefined();
    expect(harness.dynamo.transactions).toHaveLength(0);
    expect(harness.dynamo.gets).toHaveLength(0);
    expect(memberItem(SUB_A)?.status).toBe("active");
  });

  it("refuses a target who is not a member of the caller's household", async () => {
    seedTwoMemberHousehold();

    const response = await dispatch(removeEvent(SUB_C, SUB_A));

    expect(response.statusCode).toBe(403);
    expect(parse(response.body).error).toMatchObject({ code: "not_member" });
    expect(harness.dynamo.transactions).toHaveLength(0);
  });

  /* HD-9's grace week protects the PAYING partner. A member whose own plan
   * lapsed must not be able to evict the member who is still paying. */
  it("refuses a grace member removing the other member", async () => {
    seedTwoMemberHousehold({ aStatus: "grace" });

    const response = await dispatch(removeEvent(SUB_B, SUB_A));

    expect(response.statusCode).toBe(403);
    expect(parse(response.body).error).toMatchObject({
      code: "household_read_only",
    });
    expect(memberItem(SUB_B)?.status).toBe("active");
  });

  it("refuses a malformed target id without composing a key", async () => {
    seedTwoMemberHousehold();

    const response = await dispatch(removeEvent("not-a-sub", SUB_A));

    expect(response.statusCode).toBe(400);
    expect(harness.dynamo.transactions).toHaveLength(0);
  });
});

describe("removal is idempotent and its cleanup is retry-safe", () => {
  /* The usual reason a removal is re-run is that the OBJECT CLEANUP did not
   * finish - so a re-run must not refuse, and must still delete. */
  it("re-running a removal deletes leftover objects and writes no second event", async () => {
    seedTwoMemberHousehold({ bStatus: "removed" });
    harness.dynamo.seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Bo",
        status: "removed",
        removedAt: "2026-12-01T12:00:00.000Z",
        removalReason: "removed_by_member",
      }),
    );
    const leftover = seedMemberObjects(SUB_B);

    const response = await dispatch(
      apiEvent({
        route: MEMBER_ROUTE,
        method: "DELETE",
        sub: SUB_A,
        pathParameters: { member_sub: SUB_B },
      }),
    );

    expect(response.statusCode).toBe(200);
    for (const key of leftover) expect(harness.s3.keys).not.toContain(key);
    // No second MEMBERSHIP transaction: the change had already committed, and a
    // second `removed_at` would rewrite history. The cleanup's own marker write
    // is the only thing this re-run adds.
    expect(membershipTransactions()).toHaveLength(0);
    expect(memberItem(SUB_B)?.removed_at).toBe("2026-12-01T12:00:00.000Z");
  });

  /* Two concurrent removals of the same member: the loser's transaction is
   * cancelled by the member row's own status guard, and it resolves to the
   * outcome the caller asked for rather than to an error. */
  it("resolves a concurrent removal of the same member as success", async () => {
    seedTwoMemberHousehold();
    seedMemberObjects(SUB_B);

    harness.dynamo.interleaveBeforeTransact(() => {
      harness.dynamo
        .seed(
          memberRecord({
            memberSub: SUB_B,
            displayName: "Bo",
            status: "removed",
            removedAt: "2026-12-02T11:59:00.000Z",
            removalReason: "lapsed",
          }),
        )
        .seed(metaRecord({ version: 2 }));
    });

    const response = await dispatch(
      apiEvent({
        route: MEMBER_ROUTE,
        method: "DELETE",
        sub: SUB_A,
        pathParameters: { member_sub: SUB_B },
      }),
    );

    expect(response.statusCode).toBe(200);
    // The first removal's record stands; this request did not overwrite it.
    expect(memberItem(SUB_B)?.removal_reason).toBe("lapsed");
    // And the cleanup still ran, which is the point of finishing rather than
    // failing.
    expect(harness.s3.keys).toEqual([]);
  });

  /* A failed cleanup must not tell somebody who HAS left that they have not
   * (HD-10: their device has to convert the dataset to a local copy now). */
  it("still reports the removal when object cleanup fails, and logs the anomaly", async () => {
    seedTwoMemberHousehold();
    seedMemberObjects(SUB_A);
    harness.s3.failDeleteWith(new Error("AccessDenied"));

    const response = await dispatch(
      apiEvent({ ...LEAVE, sub: SUB_A, body: {} }),
    );

    expect(response.statusCode).toBe(200);
    expect(parse(response.body).membership).toBeNull();
    expect(memberItem(SUB_A)?.status).toBe("removed");

    const anomaly = harness.logs.find((line) =>
      line.includes("member_objects_not_deleted"),
    );
    expect(anomaly).toBeDefined();
    expect(anomaly).toContain(HOUSEHOLD_ID);
    // NFR-5: no object key, no bucket, no S3 message in the log line.
    expect(anomaly).not.toContain("hh/");
    expect(anomaly).not.toContain("AccessDenied");
  });

  it("reports a partly failed delete batch as incomplete", async () => {
    seedTwoMemberHousehold();
    const keys = seedMemberObjects(SUB_A);
    harness.s3.refusingToDelete(keys[1]!);

    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    expect(harness.s3.keys).toEqual([keys[1]!]);
    expect(
      harness.logs.some((line) => line.includes("member_objects_not_deleted")),
    ).toBe(true);
  });

  it("declares the anomaly in the closed vocabulary", () => {
    expect(HOUSEHOLD_ANOMALIES).toContain("member_objects_not_deleted");
  });
});

describe("a removed member's own view (HD-10's trigger)", () => {
  /* The story's last acceptance criterion: `/credentials` is 403 `not_member`
   * and `/me` reports no membership. They agree because the ONE transaction
   * deletes the pointer, which is what both routes read first - so the
   * partially-applied case Story 36.3 answers `not_member` on cannot arise from
   * this path. */
  it("answers no membership on /me and not_member on /credentials", async () => {
    seedTwoMemberHousehold();
    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    const me = await dispatch(
      apiEvent({ route: "/me", method: "GET", sub: SUB_A }),
    );
    expect(me.statusCode).toBe(200);
    expect(parse(me.body)).toMatchObject({
      membership: null,
      pending_invites: [],
    });

    const credentials = await dispatch(
      apiEvent({ route: "/credentials", method: "POST", sub: SUB_A, body: {} }),
    );
    expect(credentials.statusCode).toBe(403);
    expect(parse(credentials.body).error).toMatchObject({
      code: "not_member",
    });
    expect(harness.sts.calls).toHaveLength(0);
  });

  /* The remaining member still sees the tombstone, which is how Story 37.3's
   * note and HD-8's cache purge know who left. */
  it("leaves the tombstone visible to the remaining member", async () => {
    seedTwoMemberHousehold();
    await dispatch(apiEvent({ ...LEAVE, sub: SUB_A, body: {} }));

    const me = await dispatch(
      apiEvent({ route: "/me", method: "GET", sub: SUB_B }),
    );
    const membership = parse(me.body).membership as {
      members: { member_sub: string; status: string }[];
    };

    expect(
      membership.members.find((member) => member.member_sub === SUB_A),
    ).toMatchObject({ status: "removed", removal_reason: "left" });
  });
});

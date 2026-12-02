import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { HOUSEHOLD_GRACE_DAYS } from "@nixus/shared";

import {
  BILLING_EVENT_DETAIL_TYPE,
  BILLING_EVENT_SOURCE,
  SCHEDULE_EVENT_DETAIL_TYPE,
  SCHEDULE_EVENT_SOURCE,
  dispatchLifecycle,
} from "./lifecycle.ts";
import { LIFECYCLE_ACTOR_SUB } from "../lib/membership.ts";
import {
  LIFECYCLE_STATUS_ATTRIBUTE,
  OBJECTS_CLEANED_ATTRIBUTE,
  householdMemberKey,
  householdMetaKey,
  membershipKey,
} from "../lib/table.ts";
import { throttlingError } from "../lib/testing/fake-dynamo.ts";
import {
  installHousehold,
  teardownHousehold,
  type HouseholdHarness,
} from "../lib/testing/harness.ts";
import {
  HOUSEHOLD_ID,
  OTHER_HOUSEHOLD_ID,
  SUB_A,
  SUB_B,
  TEST_NOW_ISO,
  TEST_NOW_MS,
  entitlementRecord,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "../lib/testing/fixtures.ts";

/*
 * Story 37.5 - HD-9's lapse state machine, driven through the LIFECYCLE LAMBDA's
 * own entry point rather than through the state machine underneath it.
 *
 * That is deliberate: an EventBridge rule whose pattern does not match what the
 * handler dispatches on, or a schedule that lands in the member path, fails
 * nowhere else - and "no client is involved" is only really asserted if the test
 * never calls one. Every case below starts from an event, and the API dispatcher
 * is never touched.
 */

const GRACE_ENDS_AT = new Date(
  TEST_NOW_MS + HOUSEHOLD_GRACE_DAYS * 24 * 60 * 60 * 1000,
).toISOString();

let harness: HouseholdHarness;

beforeEach(() => {
  harness = installHousehold();
});

afterEach(() => {
  teardownHousehold();
});

function entitlementChanged(sub: string, id = "evt-1"): unknown {
  return {
    id,
    source: BILLING_EVENT_SOURCE,
    "detail-type": BILLING_EVENT_DETAIL_TYPE,
    // `capabilities` and `version` are in the payload and the lifecycle reads
    // NEITHER: the event is a trigger and billing's own record is the authority.
    // Both are deliberately WRONG here, so a build that trusted the payload
    // would reach the opposite conclusion and fail these specs.
    detail: { sub, capabilities: ["household_net_worth"], version: 1 },
  };
}

function scheduled(id = "evt-sweep"): unknown {
  return {
    id,
    source: SCHEDULE_EVENT_SOURCE,
    "detail-type": SCHEDULE_EVENT_DETAIL_TYPE,
    detail: {},
  };
}

function memberItem(sub: string): Record<string, unknown> | undefined {
  return harness.dynamo.itemAt(householdMemberKey(HOUSEHOLD_ID, sub));
}

function events(): Record<string, unknown>[] {
  return harness.dynamo
    .snapshot()
    .filter((item) => typeof item.action === "string");
}

/**
 * A two-member household. `capabilities` is what the ENTITLEMENT authority says,
 * which is the only thing the lifecycle reads.
 */
function seedHousehold(options: {
  readonly aStatus?: "active" | "grace";
  readonly aGraceEndsAt?: string | null;
  readonly aEntitled?: boolean;
  readonly soleMember?: boolean;
} = {}): void {
  harness.dynamo
    .seed(metaRecord())
    .seed(membershipRecord({ sub: SUB_A }))
    .seed(
      memberRecord({
        memberSub: SUB_A,
        displayName: "Ada",
        status: options.aStatus ?? "active",
        graceEndsAt: options.aGraceEndsAt ?? null,
      }),
    )
    .seed(
      entitlementRecord({
        sub: SUB_A,
        capabilities: options.aEntitled === false ? [] : ["household_net_worth"],
      }),
    );

  if (options.soleMember === true) return;

  harness.dynamo
    .seed(membershipRecord({ sub: SUB_B }))
    .seed(
      memberRecord({
        memberSub: SUB_B,
        displayName: "Bo",
        joinedAt: "2026-12-01T11:00:00.000Z",
      }),
    )
    .seed(entitlementRecord({ sub: SUB_B }));
}

/* AC 1: an `entitlement.changed` event where an `active` member no longer has
 * the capability makes them `grace`, with a deadline 7 days out and an EVENT#. */
describe("an entitlement event that lost the capability starts grace", () => {
  it("moves the member to grace with a 7-day deadline and an EVENT#", async () => {
    seedHousehold({ aEntitled: false });

    await dispatchLifecycle(entitlementChanged(SUB_A));

    const member = memberItem(SUB_A);
    expect(member?.status).toBe("grace");
    expect(member?.grace_ends_at).toBe(GRACE_ENDS_AT);
    // FR-41's week, from the contract rather than from a number spelled here.
    expect(
      (Date.parse(String(member?.grace_ends_at)) - TEST_NOW_MS) /
        (24 * 60 * 60 * 1000),
    ).toBe(HOUSEHOLD_GRACE_DAYS);

    const event = events().find(
      (item) => item.action === "member_grace_started",
    );
    expect(event?.subject_sub).toBe(SUB_A);
    // Nobody performed this: recording the member as their own actor would say
    // they left.
    expect(event?.actor_sub).toBe(LIFECYCLE_ACTOR_SUB);
    expect(event).not.toHaveProperty("reason");

    // Still a member, and the partner is untouched (FR-41: the paying partner is
    // never punished for the other's billing).
    expect(harness.dynamo.itemAt(membershipKey(SUB_A))).toBeDefined();
    expect(memberItem(SUB_B)?.status).toBe("active");
  });

  it("leaves an entitled active member alone and writes nothing", async () => {
    seedHousehold();

    await dispatchLifecycle(entitlementChanged(SUB_A));

    expect(memberItem(SUB_A)?.status).toBe("active");
    expect(harness.dynamo.transactions).toHaveLength(0);
    expect(events()).toEqual([]);
  });
});

/* AC 2: a `grace` member who regains the capability inside the window returns to
 * `active`, with no data step. */
describe("regaining the capability within grace restores the member", () => {
  it("returns them to active, clears the deadline and records the event", async () => {
    seedHousehold({ aStatus: "grace", aGraceEndsAt: GRACE_ENDS_AT });

    await dispatchLifecycle(entitlementChanged(SUB_A));

    const member = memberItem(SUB_A);
    expect(member?.status).toBe("active");
    // A restored member advertises no deadline: 36.5's /credentials refuses once
    // one has elapsed, so a leftover value would lock them out a week later.
    expect(member?.grace_ends_at).toBeNull();
    expect(member?.[LIFECYCLE_STATUS_ATTRIBUTE]).toBe("active");
    expect(
      events().find((item) => item.action === "member_grace_ended")
        ?.subject_sub,
    ).toBe(SUB_A);

    // NO DATA STEP: nothing in the bucket was touched, and the household's own
    // records were not rewritten.
    expect(harness.s3.calls).toEqual([]);
    expect(memberItem(SUB_A)?.removed_at).toBeNull();
  });
});

/* AC 3a: a missed event is caught by the sweep - the same evaluation, found
 * through the discovery index instead of a delivery. */
describe("the daily sweep catches an event that never arrived", () => {
  it("starts grace for a member whose capability was lost silently", async () => {
    seedHousehold({ aEntitled: false });

    // No entitlement.changed event is ever delivered: this is the dropped
    // announcement Story 37.4 records as normal.
    await dispatchLifecycle(scheduled());

    expect(memberItem(SUB_A)?.status).toBe("grace");
    expect(memberItem(SUB_A)?.grace_ends_at).toBe(GRACE_ENDS_AT);
    expect(memberItem(SUB_B)?.status).toBe("active");

    const summary = harness.logs
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .find((line) => line.event === "household_lifecycle_sweep");
    expect(summary?.candidates).toBe(2);
    expect(summary?.grace_started).toBe(1);
    expect(summary?.failed).toBe(0);
  });

  it("finds candidates through the index and never scans the table", async () => {
    seedHousehold({ aEntitled: false });

    await dispatchLifecycle(scheduled());

    const indexQueries = harness.dynamo.queries.filter(
      (command) => command.input.IndexName === "member-lifecycle-index",
    );
    // One bounded query per index value, and no command that is not a Get, a
    // Query or a Transact ever reaches the fake - which is how "no Scan" is
    // asserted rather than assumed.
    expect(indexQueries).toHaveLength(3);
    expect(
      harness.dynamo.sent.filter((command) => command.kind === "Unknown"),
    ).toEqual([]);
  });

  /* Story 37.5's review finding: a sub appears in a SECOND household the moment
   * they are a tombstone in the one they left, so deduplicating candidates by
   * sub alone let that tombstone shadow their live row - and left a lapsed member
   * in place for ever. */
  it("evaluates a live row and another household's tombstone for the same sub", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(entitlementRecord({ sub: SUB_A, capabilities: [] }))
      // The household they left, where they are an unproven tombstone whose
      // index entry is read AFTER the live one (`removed` is queried last).
      .seed(metaRecord({}, OTHER_HOUSEHOLD_ID))
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Ada",
          householdId: OTHER_HOUSEHOLD_ID,
          status: "removed",
          removedAt: "2026-12-02T11:00:00.000Z",
          removalReason: "left",
        }),
      );

    await dispatchLifecycle(scheduled());

    // The live row was evaluated: the lapse was not shadowed.
    expect(memberItem(SUB_A)?.status).toBe("grace");
    expect(memberItem(SUB_A)?.grace_ends_at).toBe(GRACE_ENDS_AT);
    // And the other household's tombstone was re-cleaned in the same sweep.
    expect(
      harness.dynamo.itemAt(householdMemberKey(OTHER_HOUSEHOLD_ID, SUB_A))?.[
        OBJECTS_CLEANED_ATTRIBUTE
      ],
    ).toBe(TEST_NOW_ISO);

    const summary = harness.logs
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .find((line) => line.event === "household_lifecycle_sweep");
    expect(summary?.candidates).toBe(2);
    expect(summary?.grace_started).toBe(1);
    expect(summary?.objects_recleaned).toBe(1);
  });

  it("ignores a member row that has left the index for good", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }))
      .seed(entitlementRecord({ sub: SUB_B }))
      // A tombstone whose cleanup is PROVEN: nothing is ever owed again.
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Ada",
          status: "removed",
          removedAt: "2026-11-01T10:00:00.000Z",
          removalReason: "lapsed",
          objectsCleanedAt: "2026-11-01T10:05:00.000Z",
        }),
      );

    await dispatchLifecycle(scheduled());

    const summary = harness.logs
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .find((line) => line.event === "household_lifecycle_sweep");
    expect(summary?.candidates).toBe(1);
  });
});

/* AC 3b: the removal happens with NO CLIENT EVER CALLING - through the 37.1
 * removal path, with `reason: lapsed`. */
describe("the sweep removes a member past their grace deadline", () => {
  it("removes them with reason lapsed and deletes only their own objects", async () => {
    seedHousehold({
      aStatus: "grace",
      // Yesterday: the window has elapsed.
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: false,
    });
    harness.s3
      .seedObject(`hh/${HOUSEHOLD_ID}/members/${SUB_A}/shared`)
      .seedObject(`hh/${HOUSEHOLD_ID}/inbox/${SUB_A}/1`)
      .seedObject(`hh/${HOUSEHOLD_ID}/log/000001`)
      .seedObject(`hh/${HOUSEHOLD_ID}/snap/000001`);

    await dispatchLifecycle(scheduled());

    const member = memberItem(SUB_A);
    expect(member?.status).toBe("removed");
    expect(member?.removal_reason).toBe("lapsed");
    expect(member?.removed_at).toBe(TEST_NOW_ISO);
    expect(member?.grace_ends_at).toBeNull();
    // The one-household-per-user pointer is gone, which is what makes `GET /me`
    // answer "no membership" for them (HD-10's local-copy trigger).
    expect(harness.dynamo.itemAt(membershipKey(SUB_A))).toBeUndefined();

    const event = events().find((item) => item.action === "member_removed");
    expect(event?.reason).toBe("lapsed");
    expect(event?.actor_sub).toBe(LIFECYCLE_ACTOR_SUB);
    expect(event?.subject_sub).toBe(SUB_A);

    // FR-40: the shared history is never deleted. Only the departing member's
    // own two namespaces go.
    expect(harness.s3.keys).toEqual([
      `hh/${HOUSEHOLD_ID}/log/000001`,
      `hh/${HOUSEHOLD_ID}/snap/000001`,
    ]);
    // Their partner keeps everything, including an unchanged status.
    expect(memberItem(SUB_B)?.status).toBe("active");
  });

  /* Story 37.5's review finding: the cleanup a removal performs immediately runs
   * while the departed member's brokered session is still valid, so it is NOT
   * proof. The fresh tombstone therefore carries no marker and stays in the
   * discovery index - without which the re-clean below could never be reached. */
  it("leaves the fresh tombstone unproven and still in the index", async () => {
    seedHousehold({
      aStatus: "grace",
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: false,
    });
    harness.s3.seedObject(`hh/${HOUSEHOLD_ID}/members/${SUB_A}/shared`);

    await dispatchLifecycle(scheduled());

    const member = memberItem(SUB_A);
    expect(member?.status).toBe("removed");
    // The objects really were deleted; what is withheld is the PROOF.
    expect(harness.s3.keys).toEqual([]);
    expect(member).not.toHaveProperty(OBJECTS_CLEANED_ATTRIBUTE);
    expect(member?.[LIFECYCLE_STATUS_ATTRIBUTE]).toBe("removed");
  });

  /* A concurrent leave, rename or accept cancels the removal's META guard, which
   * the removal library answers with the contract's `rate_limited`. For the
   * sweep that is tomorrow's work - not a failed invocation that would eventually
   * put a routine race on the dead-letter queue. */
  it("reports a concurrent household change as contended, not as a failure", async () => {
    seedHousehold({
      aStatus: "grace",
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: false,
      soleMember: true,
    });
    // Somebody renames the household in the window between this run's read and
    // its transaction, so META's version guard fails.
    harness.dynamo.interleaveBeforeTransact(() => {
      harness.dynamo.seed(metaRecord({ version: 2, name: "The Joneses" }));
    });

    await expect(dispatchLifecycle(scheduled())).resolves.toBeUndefined();

    // Nothing was half-applied: still a member, and no audit record claiming
    // they were removed.
    expect(memberItem(SUB_A)?.status).toBe("grace");
    expect(events().filter((item) => item.action === "member_removed")).toEqual(
      [],
    );

    const summary = harness.logs
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .find((line) => line.event === "household_lifecycle_sweep");
    expect(summary?.contended).toBe(1);
    expect(summary?.failed).toBe(0);
  });

  /* The removal must not depend on the lapsed user ever opening the app, which
   * is HD-9's whole reason for existing. */
  it("involves no client: no API route, no brokered credential", async () => {
    seedHousehold({
      aStatus: "grace",
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: false,
    });

    await dispatchLifecycle(scheduled());

    expect(memberItem(SUB_A)?.status).toBe("removed");
    // The broker was never asked for anything: the lifecycle holds no sts: grant
    // at all, and this is how that is asserted in code rather than only in IAM.
    expect(harness.sts.calls).toEqual([]);
    expect(harness.cognito.calls).toEqual([]);
    expect(harness.ssm.calls).toEqual([]);
  });

  /* A member who PAID is never removed for a deadline that has passed: the lapse
   * is the reason (FR-42), not the date. */
  it("restores a member who renewed after their deadline passed", async () => {
    seedHousehold({
      aStatus: "grace",
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: true,
    });

    await dispatchLifecycle(scheduled());

    expect(memberItem(SUB_A)?.status).toBe("active");
    expect(memberItem(SUB_A)?.grace_ends_at).toBeNull();
  });
});

/* AC 3c / FR-40: the last live member removed archives the household. */
describe("the last member removed for a lapse archives the household", () => {
  it("sets META.status to archived in the removal's own transaction", async () => {
    seedHousehold({
      aStatus: "grace",
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: false,
      soleMember: true,
    });

    await dispatchLifecycle(scheduled());

    const meta = harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID));
    expect(meta?.status).toBe("archived");
    expect(memberItem(SUB_A)?.status).toBe("removed");
    // The tombstone survives (HD-9 keeps the audit), and so does the household's
    // META: nothing is deleted by a lapse.
    expect(meta).toBeDefined();
  });
});

/* AC 4: the same event delivered twice changes the member once. */
describe("re-delivery of the same event is idempotent", () => {
  it("writes one transition, one deadline and one EVENT#", async () => {
    seedHousehold({ aEntitled: false });

    await dispatchLifecycle(entitlementChanged(SUB_A));
    const afterFirst = memberItem(SUB_A);
    const versionAfterFirst =
      harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID))?.version;

    // EventBridge delivers at least once, so the SAME event arriving again is an
    // ordinary occurrence - not an error path.
    await dispatchLifecycle(entitlementChanged(SUB_A));

    expect(memberItem(SUB_A)).toEqual(afterFirst);
    expect(harness.dynamo.itemAt(householdMetaKey(HOUSEHOLD_ID))?.version).toBe(
      versionAfterFirst,
    );
    expect(
      events().filter((item) => item.action === "member_grace_started"),
    ).toHaveLength(1);
  });

  it("is idempotent for a removal too", async () => {
    seedHousehold({
      aStatus: "grace",
      aGraceEndsAt: "2026-12-01T12:00:00.000Z",
      aEntitled: false,
    });

    await dispatchLifecycle(scheduled("evt-sweep-1"));
    await dispatchLifecycle(scheduled("evt-sweep-2"));

    expect(memberItem(SUB_A)?.removed_at).toBe(TEST_NOW_ISO);
    expect(
      events().filter((item) => item.action === "member_removed"),
    ).toHaveLength(1);
  });
});

/* Story 37.1's review finding, closed here: a cleanup that completed is only
 * proof the namespaces were empty at that moment, because the removed member's
 * brokered session outlives it by up to 900 s and can re-PUT both. */
describe("the sweep re-cleans a tombstone whose session has since expired", () => {
  it("deletes objects re-created after the removal and marks the tombstone", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }))
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Ada",
          status: "removed",
          // An hour ago: well past the 900-second credential lifetime.
          removedAt: "2026-12-02T11:00:00.000Z",
          removalReason: "lapsed",
        }),
      );
    // What their dying session wrote after the first cleanup ran.
    harness.s3.seedObject(`hh/${HOUSEHOLD_ID}/members/${SUB_A}/shared`);

    await dispatchLifecycle(scheduled());

    expect(harness.s3.keys).toEqual([]);
    const member = memberItem(SUB_A);
    expect(member?.[OBJECTS_CLEANED_ATTRIBUTE]).toBe(TEST_NOW_ISO);
    // Marked, so the row leaves the index: nothing is ever owed again.
    expect(member).not.toHaveProperty(LIFECYCLE_STATUS_ATTRIBUTE);
    // And no second removal: the tombstone's own `removed_at` is untouched.
    expect(member?.removed_at).toBe("2026-12-02T11:00:00.000Z");
  });

  it("leaves a tombstone inside the credential window for the next sweep", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }))
      .seed(entitlementRecord({ sub: SUB_B }))
      .seed(
        memberRecord({
          memberSub: SUB_A,
          displayName: "Ada",
          status: "removed",
          // 60 seconds ago: their session can still write.
          removedAt: "2026-12-02T11:59:00.000Z",
          removalReason: "lapsed",
        }),
      );

    await dispatchLifecycle(scheduled());

    expect(memberItem(SUB_A)).not.toHaveProperty(OBJECTS_CLEANED_ATTRIBUTE);
    expect(memberItem(SUB_A)?.[LIFECYCLE_STATUS_ATTRIBUTE]).toBe("removed");
  });
});

describe("what the handler refuses to act on", () => {
  it("acknowledges an unrecognised event without retrying it", async () => {
    seedHousehold({ aEntitled: false });

    await expect(
      dispatchLifecycle({
        id: "evt-x",
        source: "nixus.something-else",
        "detail-type": "entitlement.changed",
        detail: { sub: SUB_A },
      }),
    ).resolves.toBeUndefined();

    expect(memberItem(SUB_A)?.status).toBe("active");
    expect(harness.logs.join("\n")).toContain("lifecycle_event_unrecognized");
  });

  it("acknowledges an event whose sub is not identifier-shaped", async () => {
    seedHousehold({ aEntitled: false });

    await dispatchLifecycle({
      id: "evt-y",
      source: BILLING_EVENT_SOURCE,
      "detail-type": BILLING_EVENT_DETAIL_TYPE,
      detail: { sub: "not-a-sub" },
    });

    expect(harness.dynamo.transactions).toHaveLength(0);
    expect(harness.logs.join("\n")).toContain("lifecycle_event_unrecognized");
  });

  it("does nothing for a sub that belongs to no household", async () => {
    harness.dynamo.seed(entitlementRecord({ sub: SUB_A, capabilities: [] }));

    await dispatchLifecycle(entitlementChanged(SUB_A));

    expect(harness.dynamo.transactions).toHaveLength(0);
  });

  /* The invocation FAILS on purpose: that is what makes EventBridge retry and
   * the dead-letter queue catch what never succeeds. */
  it("fails the invocation when a member cannot be evaluated", async () => {
    seedHousehold({ aEntitled: false });
    harness.dynamo.queueError(new Error("table unavailable"));

    await expect(dispatchLifecycle(entitlementChanged(SUB_A))).rejects.toThrow(
      "table unavailable",
    );
    // Only the error's CLASS name reaches the log (HD-12).
    expect(harness.logs.join("\n")).toContain("household_unhandled_error");
    expect(harness.logs.join("\n")).not.toContain("table unavailable");
  });

  /* A transition that failed for a reason that is NOT a cancellation - a
   * throttle, a network fault - is not a race, and must not be classified by
   * looking at the row afterwards: the status could match for an unrelated
   * reason, and `unchanged` would retire work this run never did. */
  it("fails the invocation on a throttled transition without re-reading", async () => {
    seedHousehold({ aEntitled: false });
    // The pointer read, the snapshot read and the entitlement read get through;
    // the TRANSACTION is throttled.
    harness.dynamo
      .queuePass()
      .queuePass()
      .queuePass()
      .queueError(throttlingError());

    await expect(dispatchLifecycle(entitlementChanged(SUB_A))).rejects.toThrow(
      "Throughput exceeded",
    );

    expect(memberItem(SUB_A)?.status).toBe("active");
    // ONE query - the snapshot this run decided from. The classifying re-read
    // never happened, because there was nothing to classify.
    expect(harness.dynamo.queries).toHaveLength(1);
  });

  it("fails a sweep that could not evaluate every candidate, after logging it", async () => {
    seedHousehold({ aEntitled: false });
    // Let the three index queries through, then fail the first member's read.
    harness.dynamo
      .queuePass()
      .queuePass()
      .queuePass()
      .queueError(new Error("partition unavailable"));

    await expect(dispatchLifecycle(scheduled())).rejects.toThrow(
      "could not be evaluated",
    );

    const summary = harness.logs
      .map((line) => JSON.parse(line) as Record<string, unknown>)
      .find((line) => line.event === "household_lifecycle_sweep");
    // The counts of the run that failed are logged FIRST: how much got through
    // is exactly what an operator needs.
    expect(summary?.failed).toBe(1);
    expect(summary?.candidates).toBe(2);
  });
});

describe("no personal data reaches the lifecycle's log lines (NFR-5)", () => {
  it("logs subs, outcomes and counts - never a name or a household id", async () => {
    seedHousehold({ aEntitled: false });

    await dispatchLifecycle(scheduled());

    const lines = harness.logs.map(
      (line) => JSON.parse(line) as Record<string, unknown>,
    );
    const transition = lines.find(
      (line) => line.event === "household_lifecycle",
    );
    expect(Object.keys(transition ?? {}).sort()).toEqual([
      "event",
      "outcome",
      "request_id",
      "sub",
    ]);
    expect(transition?.outcome).toBe("grace_started");
    // The delivery's own id correlates a line with the event that caused it.
    expect(transition?.request_id).toBe("evt-sweep");

    const raw = harness.logs.join("\n");
    expect(raw).not.toContain("Ada");
    expect(raw).not.toContain("The Smiths");
    expect(raw).not.toContain(HOUSEHOLD_ID);
    expect(raw).not.toContain("hh/");
  });
});

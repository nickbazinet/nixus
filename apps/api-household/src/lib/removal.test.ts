import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { HOUSEHOLD_CREDENTIALS_DURATION_SECONDS } from "@nixus/shared";

import { dispatch } from "../functions/api.ts";
import { requestInstant } from "./clock.ts";
import { readHouseholdSnapshot } from "./membership.ts";
import { deleteMemberObjects } from "./objects.ts";
import {
  MEMBER_OBJECT_RECLEAN_AFTER_SECONDS,
  removeMember,
} from "./removal.ts";
import {
  OBJECTS_CLEANED_ATTRIBUTE,
  householdInviteKey,
  householdMemberKey,
  inviteeInviteKey,
} from "./table.ts";
import { transactionCanceledError } from "./testing/fake-dynamo.ts";
import {
  installHousehold,
  teardownHousehold,
  type HouseholdHarness,
} from "./testing/harness.ts";
import {
  HOUSEHOLD_ID,
  INVITE_ID,
  SUB_A,
  SUB_B,
  TEST_NOW_ISO,
  apiEvent,
  inviteRecord,
  inviteePointerRecord,
  memberRecord,
  membershipRecord,
  metaRecord,
} from "./testing/fixtures.ts";

/*
 * Story 37.1's REVIEW findings, one spec each.
 *
 * They are gathered here rather than in handlers/members.test.ts because every
 * one of them is a property of the removal LIBRARY - the order of its two halves,
 * what it puts in its one transaction, what it does with a cancellation it cannot
 * explain, and what it leaves behind for Story 37.5's sweep to find.
 */

const EMAIL_HMAC = "a".repeat(64);

let harness: HouseholdHarness;

beforeEach(() => {
  harness = installHousehold();
});

afterEach(() => {
  teardownHousehold();
});

function context() {
  return { requestId: "req-test", sub: SUB_A, householdId: HOUSEHOLD_ID };
}

/* Finding 1: a completed cleanup is only proof that the namespaces were empty at
 * that moment - the departed member's brokered session outlives it by up to
 * HOUSEHOLD_CREDENTIALS_DURATION_SECONDS and can re-PUT both. The marker is what
 * lets Story 37.5's sweep tell "cleaned" from "cleaned once, then rewritten". */
describe("the tombstone records whether the cleanup is proven", () => {
  it("stamps objects_cleaned only after a cleanup that completed", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }));
    harness.s3.seedObject(`hh/${HOUSEHOLD_ID}/members/${SUB_B}/shared`);

    const outcome = await removeMember({
      context: context(),
      snapshot: await readHouseholdSnapshot(context(), requestInstant()),
      targetSub: SUB_B,
      reason: "removed_by_member",
      instant: requestInstant(),
    });

    expect(outcome.objectsDeleted).toBe(true);
    expect(
      harness.dynamo.itemAt(householdMemberKey(HOUSEHOLD_ID, SUB_B))?.[
        OBJECTS_CLEANED_ATTRIBUTE
      ],
    ).toBe(TEST_NOW_ISO);
    expect(outcome.snapshot.objectsCleanedAt.get(SUB_B)).toBe(TEST_NOW_ISO);
  });

  it("leaves the marker off when the cleanup did not finish", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }));
    const stranded = `hh/${HOUSEHOLD_ID}/inbox/${SUB_B}/7`;
    harness.s3.seedObject(stranded).refusingToDelete(stranded);

    const outcome = await removeMember({
      context: context(),
      snapshot: await readHouseholdSnapshot(context(), requestInstant()),
      targetSub: SUB_B,
      reason: "removed_by_member",
      instant: requestInstant(),
    });

    expect(outcome.objectsDeleted).toBe(false);
    expect(
      harness.dynamo.itemAt(householdMemberKey(HOUSEHOLD_ID, SUB_B)),
    ).not.toHaveProperty(OBJECTS_CLEANED_ATTRIBUTE);
    expect(harness.logs.join("\n")).toContain("member_objects_not_deleted");
  });

  /* The window IS the credential lifetime, not a number chosen here: the session
   * the broker minted before the transaction keeps working until it expires. */
  it("ties the re-clean window to the brokered credential lifetime", () => {
    expect(MEMBER_OBJECT_RECLEAN_AFTER_SECONDS).toBe(
      HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
    );
  });
});

/* Finding 2: the post-removal read is unconditional and can refuse with an
 * UNSTATED `unavailable` - which would answer "you could not leave" to somebody
 * whose removal has already COMMITTED, stalling HD-10's local copy. */
describe("a failed read-back never fails a removal that committed", () => {
  it("answers /leave 200 when the re-read refuses", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }));

    // Pass the membership read, pass the snapshot read, pass the transaction,
    // then fail the READ-BACK - the one call that happens after the commit.
    harness.dynamo
      .queuePass()
      .queuePass()
      .queuePass()
      .queueError(new Error("read-back unavailable"));

    const response = await dispatch(
      apiEvent({ route: "/leave", method: "POST", sub: SUB_A }),
    );

    expect(response.statusCode).toBe(200);
    expect(JSON.parse(response.body)).toEqual({
      membership: null,
      pending_invites: [],
    });
    // The transaction really did commit: the pointer is gone and the row is a
    // tombstone, so this is not a refusal that happened to look like success.
    expect(
      harness.dynamo.itemAt(householdMemberKey(HOUSEHOLD_ID, SUB_A))?.status,
    ).toBe("removed");
  });

  it("projects the committed transaction when the re-read refuses", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }));

    const snapshot = await readHouseholdSnapshot(context(), requestInstant());
    harness.dynamo.queuePass().queueError(new Error("read-back unavailable"));

    const outcome = await removeMember({
      context: context(),
      snapshot,
      targetSub: SUB_A,
      reason: "left",
      instant: requestInstant(),
    });

    // The fallback is the same arithmetic the transaction performed, not a guess.
    expect(outcome.archived).toBe(true);
    expect(outcome.snapshot.household.status).toBe("archived");
    expect(outcome.snapshot.household.version).toBe(
      snapshot.household.version + 1,
    );
    const member = outcome.snapshot.members.find(
      (entry) => entry.member_sub === SUB_A,
    );
    expect(member?.status).toBe("removed");
    expect(member?.removal_reason).toBe("left");
    expect(member?.grace_ends_at).toBeNull();
  });
});

/* Finding 3: an archived household refuses accepts and is never issued
 * credentials again, so a surviving invite can only ever be answered with a
 * refusal - while still being listed to its invitee as pending. */
describe("archiving cancels the household's pending invitations", () => {
  it("deletes both invite records in the archiving transaction", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(inviteRecord({ inviteeEmailHmac: EMAIL_HMAC }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: EMAIL_HMAC }));

    const outcome = await removeMember({
      context: context(),
      snapshot: await readHouseholdSnapshot(context(), requestInstant()),
      targetSub: SUB_A,
      reason: "left",
      instant: requestInstant(),
    });

    expect(outcome.archived).toBe(true);
    expect(
      harness.dynamo.itemAt(householdInviteKey(HOUSEHOLD_ID, INVITE_ID)),
    ).toBeUndefined();
    expect(
      harness.dynamo.itemAt(inviteeInviteKey(EMAIL_HMAC, INVITE_ID)),
    ).toBeUndefined();
    // ONE membership transaction, which is the whole point: there is no moment
    // in which the household is terminal and its invitations are not. (The
    // cleanup's `objects_cleaned` marker is a separate, later write.)
    expect(
      harness.dynamo.transactions.filter(
        (command) =>
          !JSON.stringify(command.input).includes(OBJECTS_CLEANED_ATTRIBUTE),
      ),
    ).toHaveLength(1);
  });

  it("leaves a surviving member's invitations alone", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }))
      .seed(inviteRecord({ inviteeEmailHmac: EMAIL_HMAC }))
      .seed(inviteePointerRecord({ inviteeEmailHmac: EMAIL_HMAC }));

    const outcome = await removeMember({
      context: context(),
      snapshot: await readHouseholdSnapshot(context(), requestInstant()),
      targetSub: SUB_B,
      reason: "removed_by_member",
      instant: requestInstant(),
    });

    expect(outcome.archived).toBe(false);
    expect(
      harness.dynamo.itemAt(householdInviteKey(HOUSEHOLD_ID, INVITE_ID)),
    ).toBeDefined();
  });
});

/* Finding 5: a cancellation whose failed conditions are NOT the two races this
 * module understands must not be reclassified. Answering "already removed" or
 * "try again" for an unexplained cancellation turns a bug into a membership
 * claim. */
describe("only the two known races are reclassified", () => {
  it("re-throws a cancellation with no failed condition at all", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }));

    const snapshot = await readHouseholdSnapshot(context(), requestInstant());
    harness.dynamo.queueError(
      transactionCanceledError(["None", "None", "None", "None"]),
    );

    await expect(
      removeMember({
        context: context(),
        snapshot,
        targetSub: SUB_B,
        reason: "removed_by_member",
        instant: requestInstant(),
      }),
    ).rejects.toThrow("Transaction cancelled");
  });

  it("re-throws when the EVENT# key, not a guard, failed", async () => {
    harness.dynamo
      .seed(metaRecord())
      .seed(membershipRecord({ sub: SUB_A }))
      .seed(membershipRecord({ sub: SUB_B }))
      .seed(memberRecord({ memberSub: SUB_A, displayName: "Ada" }))
      .seed(memberRecord({ memberSub: SUB_B, displayName: "Bo" }));

    const snapshot = await readHouseholdSnapshot(context(), requestInstant());
    // Index 3 is the audit record's `attribute_not_exists(pk)`: a repeated UUID,
    // never a concurrent removal.
    harness.dynamo.queueError(
      transactionCanceledError(["None", "None", "None", "ConditionalCheckFailed"]),
    );

    await expect(
      removeMember({
        context: context(),
        snapshot,
        targetSub: SUB_B,
        reason: "removed_by_member",
        instant: requestInstant(),
      }),
    ).rejects.toThrow("Transaction cancelled");
  });
});

/* Finding 4: S3 states that a truncated listing carries a continuation token. If
 * one ever does not, resuming is impossible - and reporting `complete` would
 * retire the cleanup, and stamp the marker, with objects still in the bucket. */
describe("an unresumable listing is never reported as complete", () => {
  it("stops and reports incomplete when a truncated page has no token", async () => {
    harness.s3
      .seedObject(`hh/${HOUSEHOLD_ID}/members/${SUB_B}/shared`)
      .truncateWithoutToken();

    const cleanup = await deleteMemberObjects({
      householdId: HOUSEHOLD_ID,
      memberSub: SUB_B,
    });

    expect(cleanup.complete).toBe(false);
    // One listing per prefix and no endless loop: it broke out rather than
    // re-listing the same unresumable page.
    expect(harness.s3.listedPrefixes).toEqual([
      `hh/${HOUSEHOLD_ID}/members/${SUB_B}/`,
      `hh/${HOUSEHOLD_ID}/inbox/${SUB_B}/`,
    ]);
  });
});

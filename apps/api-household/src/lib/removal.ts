import { randomUUID } from "node:crypto";
import type { MemberRemovalReason } from "@nixus/shared";

import type { RequestInstant } from "./clock.ts";
import { fail } from "./errors.ts";
import { logHouseholdAnomaly } from "./logging.ts";
import {
  callerMember,
  liveMemberCount,
  metaGuardAndBump,
  newEventRecord,
  readHouseholdSnapshot,
  removedMemberUpdate,
  type HouseholdSnapshot,
} from "./membership.ts";
import { deleteMemberObjects } from "./objects.ts";
import type { RecordContext } from "./records.ts";
import {
  cancelledConditionIndexes,
  householdMemberKey,
  membershipKey,
  tableName,
  transactWrite,
} from "./table.ts";

/*
 * Removal, as ONE function every caller shares (FR-38..FR-42, HD-5, HD-9).
 *
 * `POST /leave`, `DELETE /members/{member_sub}` and - from Story 37.5 - the
 * lapse sweep are the same operation with a different `reason`, and that is the
 * whole reason this module exists rather than a handler each: removal is the one
 * destructive path in the service, it has an ordering rule that is not obvious,
 * and three copies of that rule is three chances to get the order wrong.
 *
 * THE ORDER, and why it is this way round:
 *
 *   1. ONE `TransactWriteItems` makes the membership change - the member row
 *      becomes `removed`, `USER#<sub>/MEMBERSHIP` is deleted, `META.version` is
 *      bumped (and `status` becomes `archived` if nobody live is left), and an
 *      `EVENT#` records it. All of it or none of it: a removal that deleted the
 *      pointer but left the member row `active` would be a member the roster
 *      shows and the broker refuses, and the reverse would be a member the
 *      broker serves and the roster has lost.
 *   2. ONLY THEN are the departing member's own objects deleted
 *      (`members/<sub>/*` and `inbox/<sub>/*`). Storage is cleaned AFTER the
 *      authority says they are gone, never before: deleting first and failing
 *      the transaction would destroy a current member's published projection.
 *
 * The household's log, snapshots, blobs, head pointers, roster and acks are
 * NEVER touched (HD-9, FR-40). The shared history is what the remaining member
 * keeps and what the departing member's local copy is made from (HD-10); only the
 * departing member's own published projection and their undelivered inbox go,
 * which is the single exception billing AD-11 declares.
 *
 * IDEMPOTENT, on purpose and in both halves. A re-run against a member who is
 * already a `removed` tombstone skips the transaction and still runs the object
 * cleanup, because the usual reason for a re-run is that the cleanup is what did
 * not finish. Story 37.5's sweep therefore needs no "has this already been done"
 * bookkeeping of its own: it may call this for any member past `grace_ends_at`
 * as often as it likes.
 */

/**
 * A cancelled removal is reclassified by ONE re-read rather than by position: the
 * only two outcomes that matter are "the member is a tombstone now" (done, by
 * whoever) and "the household changed under the guard" (retryable), and both are
 * answered by looking.
 */
export interface RemovalOutcome {
  /** The household as it is AFTER the removal, read back strongly consistent. */
  readonly snapshot: HouseholdSnapshot;
  /** `true` when this removal archived the household (FR-40). */
  readonly archived: boolean;
  /** `true` when the member was already a tombstone, so this run was a retry. */
  readonly alreadyRemoved: boolean;
  /** `false` when object cleanup did not finish; an anomaly was logged. */
  readonly objectsDeleted: boolean;
}

export async function removeMember(args: {
  /** The ACTOR's request context - their request id, their sub, the household. */
  readonly context: RecordContext;
  /** The household as the caller read it; its `version` is what is pinned. */
  readonly snapshot: HouseholdSnapshot;
  readonly targetSub: string;
  readonly reason: MemberRemovalReason;
  readonly instant: RequestInstant;
}): Promise<RemovalOutcome> {
  const { context, snapshot, targetSub, reason, instant } = args;
  const target = callerMember(snapshot, targetSub);

  // Not a member of this household, and never was. `not_member` is the only code
  // in the closed union that states a membership absence, and it is true of the
  // person named rather than of the caller.
  if (target === undefined) fail("not_member");

  const alreadyRemoved = target.status === "removed";
  // The last LIVE member leaving archives the household (FR-40). `removed`
  // tombstones count for nothing, here as everywhere.
  const archived =
    !alreadyRemoved &&
    liveMemberCount(snapshot) === 1 &&
    snapshot.household.status === "active";

  if (!alreadyRemoved) {
    await commitRemoval({
      context,
      snapshot,
      targetSub,
      reason,
      instant,
      currentStatus: target.status,
      archive: archived,
    });
  }

  // AFTER the authority committed, and also after a no-op re-run: see the module
  // comment. A failure here is loud but not fatal - the membership change is
  // already true, and refusing the request would tell a member who HAS left that
  // they have not.
  const cleanup = await deleteMemberObjects({
    householdId: context.householdId,
    memberSub: targetSub,
  });
  if (!cleanup.complete) {
    logHouseholdAnomaly({
      request_id: context.requestId,
      anomaly: "member_objects_not_deleted",
      sub: targetSub,
      household_id: context.householdId,
    });
  }

  return {
    snapshot: await readHouseholdSnapshot(context, instant),
    archived,
    alreadyRemoved,
    objectsDeleted: cleanup.complete,
  };
}

async function commitRemoval(args: {
  readonly context: RecordContext;
  readonly snapshot: HouseholdSnapshot;
  readonly targetSub: string;
  readonly reason: MemberRemovalReason;
  readonly instant: RequestInstant;
  readonly currentStatus: "active" | "grace";
  readonly archive: boolean;
}): Promise<void> {
  const { context, snapshot, targetSub, reason, instant } = args;
  const householdId = context.householdId;

  try {
    await transactWrite([
      {
        Update: {
          TableName: tableName(),
          Key: householdMemberKey(householdId, targetSub),
          ...removedMemberUpdate({
            reason,
            instant,
            // The status this request READ. Pinning it is what makes two
            // concurrent removals of the same member resolve to one: the loser
            // is cancelled here rather than writing a second `removed_at`.
            expectedStatus: args.currentStatus,
            householdId,
          }),
        },
      },
      {
        // The authority on membership (HD-5). Deleted unconditionally: a removal
        // whose pointer is already gone must still finish, and DynamoDB treats
        // deleting an absent item as success.
        Delete: {
          TableName: tableName(),
          Key: membershipKey(targetSub),
        },
      },
      metaGuardAndBump({
        householdId,
        version: snapshot.household.version,
        maxMembers: snapshot.household.max_members,
        archive: args.archive,
      }),
      {
        Put: {
          TableName: tableName(),
          Item: newEventRecord({
            householdId,
            eventId: randomUUID(),
            action: "member_removed",
            actorSub: context.sub,
            subjectSub: targetSub,
            reason,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
    ]);
  } catch (error: unknown) {
    const cancelled = cancelledConditionIndexes(error);
    if (cancelled === null) throw error;

    // ONE re-read decides what the cancellation meant, rather than a guess. If
    // the member is now a tombstone, a concurrent removal did exactly what this
    // one wanted and the caller gets the outcome they asked for - which is the
    // other half of this module's idempotence. Anything else is a live race on
    // `META`, reported as the contract's one recoverable code.
    const current = await readHouseholdSnapshot(context, instant);
    const member = callerMember(current, targetSub);
    if (member?.status === "removed") return;

    fail("rate_limited");
  }
}

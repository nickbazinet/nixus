import { randomUUID } from "node:crypto";
import {
  HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
  type MemberRemovalReason,
} from "@nixus/shared";

import type { RequestInstant } from "./clock.ts";
import { fail } from "./errors.ts";
import { logHouseholdAnomaly } from "./logging.ts";
import {
  callerMember,
  cancelPendingInviteItems,
  liveMemberCount,
  memberObjectsCleanedUpdate,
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
  /**
   * Who the audit record names, when that is not the caller. Story 37.5's
   * lifecycle passes `LIFECYCLE_ACTOR_SUB`: a lapse removal is performed by the
   * schedule, and recording the departing member as their own actor would say
   * they left.
   */
  readonly actorSub?: string;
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
      actorSub: args.actorSub ?? context.sub,
      currentStatus: target.status,
      archive: archived,
    });
  }

  // AFTER the authority committed, and also after a no-op re-run: see the module
  // comment. A failure here is loud but not fatal - the membership change is
  // already true, and refusing the request would tell a member who HAS left that
  // they have not.
  const objectsDeleted = await cleanUpMemberObjects({
    context,
    targetSub,
    instant,
    // WHEN the tombstone this cleanup belongs to was written: now, for a removal
    // this run just committed, and the tombstone's own `removed_at` for a
    // re-run. It is what decides whether the cleanup can be stamped as proven -
    // see `cleanUpMemberObjects`.
    tombstonedAtEpochMs: alreadyRemoved
      ? tombstonedAt(target.removed_at)
      : instant.epochMs,
  });

  return {
    snapshot: await snapshotAfterRemoval({
      context,
      instant,
      before: snapshot,
      targetSub,
      reason,
      archived,
      committed: !alreadyRemoved,
    }),
    archived,
    alreadyRemoved,
    objectsDeleted,
  };
}

/**
 * Deletes the departed member's own namespaces and, when that cleanup can be
 * PROVEN final, stamps the tombstone so Story 37.5's sweep knows not to look
 * again.
 *
 * The marker is the point of this being a function (Story 37.1 review): a removed
 * member's brokered session lives up to
 * `HOUSEHOLD_CREDENTIALS_DURATION_SECONDS` longer, so their device can re-`PUT`
 * its projection and inbox objects AFTER this cleanup - and nothing else in the
 * service would ever look at those prefixes again. An unmarked tombstone is what
 * makes the sweep's re-clean possible.
 *
 * WHICH IS WHY THE MARKER IS WITHHELD INSIDE THAT WINDOW (Story 37.5 review
 * finding). The cleanup a removal performs immediately runs while the departing
 * session is still valid, so it is only proof the namespaces were empty at that
 * moment; stamping it there would retire the row from the discovery index and
 * make the sweep's re-clean unreachable - the one thing the marker exists to
 * enable. The immediate cleanup therefore leaves `lifecycle_status = "removed"`
 * and NO marker, and `lib/lifecycle.ts`'s `recleanIfOwed` - which waits the
 * window out before calling back in here - is what proves it and stamps it.
 *
 * Nothing here throws, including the marker write: by now the membership change
 * has committed, and an unwritten marker costs one extra idempotent cleanup
 * rather than a wrong answer.
 */
async function cleanUpMemberObjects(args: {
  readonly context: RecordContext;
  readonly targetSub: string;
  readonly instant: RequestInstant;
  /**
   * When the tombstone was written. `NaN` when it cannot be read, which
   * withholds the marker: an unprovable cleanup is one more sweep, not a claim.
   */
  readonly tombstonedAtEpochMs: number;
}): Promise<boolean> {
  const { context, targetSub, instant } = args;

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
    return false;
  }

  // Not proven yet: the departed member's session can still re-create what was
  // just deleted, so the row stays in the discovery index for the sweep. Written
  // as "proven" rather than "too soon" so an unreadable `removed_at` (`NaN`)
  // falls on the side that keeps looking.
  const proven =
    instant.epochMs - args.tombstonedAtEpochMs >=
    MEMBER_OBJECT_RECLEAN_AFTER_SECONDS * 1000;
  if (!proven) return true;

  try {
    await transactWrite([
      {
        Update: {
          TableName: tableName(),
          Key: householdMemberKey(context.householdId, targetSub),
          ...memberObjectsCleanedUpdate({
            instant,
            householdId: context.householdId,
          }),
        },
      },
    ]);
  } catch {
    // An unmarked tombstone is the SAFE side of this failure: the sweep will
    // re-list two prefixes that are already empty. The reason is not logged
    // because a DynamoDB error message can carry the composed key (HD-12); the
    // anomaly below says what an operator needs.
    logHouseholdAnomaly({
      request_id: context.requestId,
      anomaly: "member_objects_not_deleted",
      sub: targetSub,
      household_id: context.householdId,
    });
  }
  return true;
}

/** A tombstone's `removed_at` in epoch ms, or `NaN` when it cannot be read. */
function tombstonedAt(removedAt: string | null): number {
  return removedAt === null ? Number.NaN : Date.parse(removedAt);
}

/**
 * The household as it is after the removal, WITHOUT a read that can fail the
 * request (Story 37.1 review finding).
 *
 * The re-read is still preferred - it is the only thing that sees a concurrent
 * change - but `readHouseholdSnapshot` refuses with an UNSTATED `unavailable`
 * when `META` or the member list does not parse, and by this point the removal
 * has COMMITTED. Raising here would answer "you could not leave" to somebody who
 * has left, which is precisely the state HD-10's local copy must be reached from.
 *
 * So a failed re-read falls back to projecting the committed transaction onto the
 * snapshot the caller already read: the target becomes their tombstone, `version`
 * is bumped and the household is archived if this removal archived it. That is
 * the same arithmetic the transaction performed, so the fallback is not a guess.
 */
async function snapshotAfterRemoval(args: {
  readonly context: RecordContext;
  readonly instant: RequestInstant;
  readonly before: HouseholdSnapshot;
  readonly targetSub: string;
  readonly reason: MemberRemovalReason;
  readonly archived: boolean;
  /** `false` on an idempotent re-run, which committed no transaction at all. */
  readonly committed: boolean;
}): Promise<HouseholdSnapshot> {
  try {
    return await readHouseholdSnapshot(args.context, args.instant);
  } catch {
    const { before, targetSub, reason, instant, archived, committed } = args;
    if (!committed) return before;

    return {
      household: {
        ...before.household,
        status: archived ? "archived" : before.household.status,
        // Only when a transaction really ran: an idempotent re-run returns above,
        // because projecting a bump nothing performed would hand the caller a
        // version their next conditional write would be cancelled against.
        version: before.household.version + 1,
      },
      members: before.members.map((member) =>
        member.member_sub === targetSub
          ? {
              ...member,
              status: "removed",
              removed_at: instant.iso,
              removal_reason: reason,
              grace_ends_at: null,
            }
          : member,
      ),
      // Archiving cancels every pending invitation in the same transaction.
      pendingInvites: archived ? [] : before.pendingInvites,
      objectsCleanedAt: before.objectsCleanedAt,
    };
  }
}

/**
 * How long after a removal the departed member's own device can still write
 * their namespaces, and therefore how long a cleanup's result stays unproven.
 * It IS the brokered credential lifetime (HD-3): the session the broker minted
 * before the transaction keeps working until it expires.
 */
export const MEMBER_OBJECT_RECLEAN_AFTER_SECONDS =
  HOUSEHOLD_CREDENTIALS_DURATION_SECONDS;

async function commitRemoval(args: {
  readonly context: RecordContext;
  readonly snapshot: HouseholdSnapshot;
  readonly targetSub: string;
  readonly reason: MemberRemovalReason;
  readonly instant: RequestInstant;
  readonly actorSub: string;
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
            actorSub: args.actorSub,
            subjectSub: targetSub,
            reason,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      // Archiving the household cancels its pending invitations in the SAME
      // transaction (Story 37.1 review finding): an invite that outlived its
      // household can only ever be answered with a refusal, while still being
      // listed to the invitee as pending. Bounded by
      // HOUSEHOLD_MAX_PENDING_INVITES, and appended LAST so the positional
      // indexes the cancellation handling below is written against do not move.
      ...(args.archive
        ? cancelPendingInviteItems({
            householdId,
            invites: snapshot.pendingInvites,
          })
        : []),
    ]);
  } catch (error: unknown) {
    const cancelled = cancelledConditionIndexes(error);
    if (cancelled === null) throw error;
    // A cancellation this path can RECOVER from is one whose failed conditions
    // are all races it knows the meaning of: the member row's own status guard
    // (index 0) and `META`'s version guard (index 2). Every other reason is
    // something else entirely - a cancellation with no failed condition at all
    // (a transaction conflict, a throttle), or the `EVENT#` key colliding, which
    // would mean a repeated UUID rather than a concurrent removal. Re-reading
    // and answering "already removed" or "try again" for those would turn an
    // unexplained failure into a membership claim.
    if (
      cancelled.length === 0 ||
      cancelled.some((index) => !RECOVERABLE_CANCELLATIONS.has(index))
    ) {
      throw error;
    }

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

/**
 * The POSITIONS in the transaction above whose condition failing is a race this
 * module knows how to resolve: the member row's status guard and `META`'s version
 * guard. Reordering that array means revisiting these two numbers.
 */
const RECOVERABLE_CANCELLATIONS = new Set([0, 2]);

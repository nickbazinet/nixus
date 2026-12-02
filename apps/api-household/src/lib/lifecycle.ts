import { randomUUID } from "node:crypto";
import type { Member } from "@nixus/shared";

import type { RequestInstant } from "./clock.ts";
import { grantsHouseholdCapability } from "./entitlement.ts";
import { HouseholdFailureError, isStated } from "./errors.ts";
import { logHouseholdAnomaly, logLifecycleTransition } from "./logging.ts";
import {
  LIFECYCLE_ACTOR_SUB,
  callerMember,
  graceEndsAt,
  graceTransitionUpdate,
  metaGuardAndBump,
  newEventRecord,
  readHouseholdSnapshot,
  type HouseholdSnapshot,
} from "./membership.ts";
import {
  MEMBER_OBJECT_RECLEAN_AFTER_SECONDS,
  removeMember,
} from "./removal.ts";
import { householdIdFromMembershipRecord, type RecordContext } from "./records.ts";
import {
  LIFECYCLE_INDEX_STATUSES,
  getBillingEntitlementItem,
  getItem,
  householdMemberKey,
  membershipKey,
  readLifecycleCandidates,
  tableName,
  transactWrite,
  type LifecycleCandidate,
} from "./table.ts";

/*
 * HD-9's state machine: lapse, a 7-day grace window, and removal - decided by
 * the server, applied with NO CLIENT INVOLVED (FR-41, FR-42).
 *
 * THE ONE IDEA that makes this module small: an `entitlement.changed` event is a
 * TRIGGER, never data. All it supplies is WHOSE entitlement to look at; the
 * answer always comes from `lib/entitlement.ts`'s canonical, strongly-consistent
 * read of billing's own `ENTITLEMENT` record (billing AD-4, HD-4). Three things
 * follow from that, and all three are properties this story needs:
 *
 *   - EventBridge gives no ordering, so an older announcement overtaking a newer
 *     one would otherwise restore a member whose capability is gone. Here both
 *     deliveries ask the same authority the same question.
 *   - Story 37.4 records that emitting the event is BEST-EFFORT and a dropped
 *     one is normal. The daily sweep is therefore not a different code path, it
 *     is the same evaluation run over every member who owes one.
 *   - the event carries `capabilities` and a `version` this module never reads,
 *     so billing's payload shape is not a second contract to keep in step.
 *
 * The sweep and the event path are literally the same function: `evaluateMember`.
 * The sweep finds candidates through the discovery index (`lib/table.ts`), the
 * event path finds one through the membership pointer, and both then make every
 * decision from a strongly-consistent read of the household.
 */

/**
 * What one evaluation did. A closed vocabulary, for the reason the anomaly names
 * are closed: it is emitted into CloudWatch, where free text is how something
 * that must not be logged gets logged (NFR-5).
 */
export const LIFECYCLE_OUTCOMES = [
  /** No `USER#<sub>/MEMBERSHIP` pointer: this person is in no household. */
  "no_membership",
  /** Nothing was owed - the common outcome of every sweep. */
  "unchanged",
  /** The capability is gone: `grace`, with a deadline 7 days out (FR-41). */
  "grace_started",
  /** The capability is back within the window: `active`, and no data step. */
  "grace_ended",
  /** The window elapsed with the capability still gone (FR-42). */
  "removed",
  /** A tombstone's objects were re-deleted after the session that could rewrite
   * them expired (Story 37.1's review finding). */
  "objects_recleaned",
  /** A concurrent household change cancelled the transition; the next sweep
   * retries it. */
  "contended",
  /** The household or the member row could not be read. An anomaly was logged. */
  "unreadable",
] as const;
export type LifecycleOutcome = (typeof LIFECYCLE_OUTCOMES)[number];

export interface SweepReport {
  readonly candidates: number;
  readonly outcomes: Readonly<Record<LifecycleOutcome, number>>;
  /** Members whose evaluation threw. The sweep is re-driven rather than losing them. */
  readonly failed: number;
}

/**
 * The daily sweep (HD-9's missed-event safety net, FR-42).
 *
 * It re-reads the entitlement of every member who owes the lifecycle work -
 * `active`, `grace`, and the tombstones whose cleanup is not yet proven - and
 * applies exactly the same evaluation an event would have. That is what makes a
 * dropped `entitlement.changed` a latency problem rather than a correctness one.
 *
 * ONE FAILURE NEVER STOPS IT. A member whose evaluation throws is counted and
 * the sweep carries on, so one unreadable household cannot keep every other
 * lapsed member in their household. The handler then fails the invocation, which
 * is what re-drives the whole sweep through the schedule's retry and, if it keeps
 * failing, lands it on the dead-letter queue. Re-driving is safe because every
 * step of this module is idempotent.
 */
export async function sweepLifecycle(args: {
  readonly requestId: string;
  readonly instant: RequestInstant;
}): Promise<SweepReport> {
  const outcomes = Object.fromEntries(
    LIFECYCLE_OUTCOMES.map((outcome) => [outcome, 0]),
  ) as Record<LifecycleOutcome, number>;
  let failed = 0;

  // Deduplicated across the three index values, and keyed on the HOUSEHOLD AND
  // the member: a row that changed status between two queries can legitimately
  // appear under both, and evaluating it twice would be harmless but would make
  // the report lie about how much work there was. The member's sub alone is NOT
  // a key here - a sub appears in a second household as soon as they are a
  // tombstone in the one they left, and keying on it would let that tombstone
  // shadow their live row and leave a lapsed member in place for ever.
  const candidates = new Map<string, LifecycleCandidate>();
  for (const status of LIFECYCLE_INDEX_STATUSES) {
    for (const candidate of await readLifecycleCandidates(status)) {
      candidates.set(
        `${candidate.householdId}#${candidate.memberSub}`,
        candidate,
      );
    }
  }

  for (const { householdId, memberSub } of candidates.values()) {
    try {
      outcomes[
        await evaluateMember({
          sub: memberSub,
          householdId,
          requestId: args.requestId,
          instant: args.instant,
        })
      ] += 1;
    } catch {
      // The reason is deliberately not logged: an exception message can carry a
      // composed key or a household name (HD-12). `evaluateMember` has already
      // emitted the anomaly line for everything it could classify.
      failed += 1;
    }
  }

  return { candidates: candidates.size, outcomes, failed };
}

/**
 * ONE member, evaluated against the entitlement authority - the whole state
 * machine (HD-9).
 *
 * `householdId` comes from the discovery index on the sweep path and from the
 * membership pointer on the event path, and that difference is load-bearing: a
 * REMOVED member has no pointer, so only the sweep can reach a tombstone owing a
 * re-clean.
 */
export async function evaluateMember(args: {
  readonly sub: string;
  readonly householdId?: string;
  readonly requestId: string;
  readonly instant: RequestInstant;
}): Promise<LifecycleOutcome> {
  const { sub, requestId, instant } = args;

  const householdId = args.householdId ?? (await pointedHousehold(args));
  if (householdId === null) return report(requestId, sub, "no_membership");

  // The caller's own sub is the MEMBER's, not the actor's, so an anomaly line
  // names the person whose household could not be read. The audit record's actor
  // is passed separately (LIFECYCLE_ACTOR_SUB).
  const context: RecordContext = { requestId, sub, householdId };

  // STRONGLY CONSISTENT, and the authority for every decision below: the index
  // that produced this candidate is eventually consistent, and a status read
  // from it could start a grace window for somebody who renewed a second ago.
  const snapshot = await readHouseholdSnapshot(context, instant);
  const member = callerMember(snapshot, sub);
  if (member === undefined) {
    // The index named a member this household does not have: our own defect as
    // the table's single writer (HD-5), never a membership statement.
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "lifecycle_member_unreadable",
      sub,
      household_id: householdId,
    });
    return report(requestId, sub, "unreadable");
  }

  if (member.status === "removed") {
    return report(
      requestId,
      sub,
      await recleanIfOwed({ context, snapshot, member, instant }),
    );
  }

  // HD-4's canonical read, never cached, made fresh for this one member.
  const entitled = grantsHouseholdCapability(
    await getBillingEntitlementItem(sub),
  );

  if (entitled) {
    // Regained INSIDE or OUTSIDE the window, both of which end it. "Past
    // `grace_ends_at`" is not itself a reason to remove anybody - the LAPSE is
    // (FR-42) - and a sweep that removed a member who has just paid would be the
    // one failure this story cannot have. 36.5's `/credentials` refuses an
    // elapsed grace in the meantime, so the worst case is a member who is
    // read-only until this runs.
    if (member.status !== "grace") return report(requestId, sub, "unchanged");
    return report(
      requestId,
      sub,
      await transition({
        context,
        snapshot,
        member,
        instant,
        to: "active",
      }),
    );
  }

  if (member.status === "active") {
    return report(
      requestId,
      sub,
      await transition({ context, snapshot, member, instant, to: "grace" }),
    );
  }

  // A `grace` member with no deadline is a half-applied transition rather than
  // an expired one, and removing them would be the worst available reading of
  // it: the window is re-opened instead, which this run can prove is 7 days from
  // now.
  if (member.grace_ends_at === null) {
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "lifecycle_member_unreadable",
      sub,
      household_id: householdId,
    });
    return report(
      requestId,
      sub,
      await transition({ context, snapshot, member, instant, to: "grace" }),
    );
  }

  // Both are RFC 3339 UTC to the millisecond, which orders lexicographically
  // exactly as it orders chronologically.
  if (member.grace_ends_at > instant.iso) {
    return report(requestId, sub, "unchanged");
  }

  // FR-42, and the point of the whole module: the lapsed member is removed by
  // the server, with no client ever calling. `lib/removal.ts` is the SAME
  // removal `/leave` and `DELETE /members/{sub}` make - one transaction, then
  // the object cleanup, archive if nobody live is left - with `reason: lapsed`.
  return report(
    requestId,
    sub,
    await removeLapsed({ context, snapshot, targetSub: sub, instant }),
  );
}

/**
 * FR-42's removal, with a concurrent household change reported as `contended`
 * rather than thrown (Story 37.5 review finding).
 *
 * `lib/removal.ts` resolves the cancellations it understands by re-reading, and
 * answers the API contract's one recoverable code - `rate_limited` - when the
 * household moved under `META`'s version guard: a leave, a rename or an accept
 * landing in the same moment. For an HTTP caller that is "try again"; for the
 * sweep it is simply tomorrow's work, and letting it out of here would count the
 * member as `failed`, fail the whole invocation, and eventually put a routine
 * race on the dead-letter queue.
 *
 * ONLY those two. Anything else - an unexplained cancellation reclassified by
 * nobody, a table that cannot be read, our own defect - is rethrown, because the
 * retry and the DLQ are exactly the right destination for a failure nothing here
 * can classify.
 */
async function removeLapsed(args: {
  readonly context: RecordContext;
  readonly snapshot: HouseholdSnapshot;
  readonly targetSub: string;
  readonly instant: RequestInstant;
}): Promise<LifecycleOutcome> {
  try {
    await removeMember({
      context: args.context,
      snapshot: args.snapshot,
      targetSub: args.targetSub,
      reason: "lapsed",
      instant: args.instant,
      actorSub: LIFECYCLE_ACTOR_SUB,
    });
    return "removed";
  } catch (error: unknown) {
    if (isRateLimited(error) || isTransactionCancellation(error)) {
      return "contended";
    }
    throw error;
  }
}

/** The household the membership pointer names, or `null` for no membership. */
async function pointedHousehold(args: {
  readonly sub: string;
  readonly requestId: string;
}): Promise<string | null> {
  const pointer = await getItem(membershipKey(args.sub));
  if (pointer === undefined) return null;

  const householdId = householdIdFromMembershipRecord(pointer);
  if (householdId === null) {
    logHouseholdAnomaly({
      request_id: args.requestId,
      anomaly: "dangling_membership",
      sub: args.sub,
    });
  }
  return householdId;
}

/**
 * Re-deletes a tombstoned member's own objects once the session that could have
 * re-created them is certainly dead (Story 37.1's review finding).
 *
 * The removal transaction tombstones the member, but their brokered session
 * lives up to `MEMBER_OBJECT_RECLEAN_AFTER_SECONDS` longer (HD-3's revocation
 * lag), and within that window their device can `PUT` its projection and inbox
 * objects back. Nothing else in the service would ever look at those prefixes
 * again, so this is where the household stops holding a departed member's
 * published copy of their own data for good.
 *
 * `removeMember` is reused rather than reimplemented: for an existing tombstone
 * it skips the transaction entirely, runs the cleanup, and stamps the marker
 * that takes the row out of the discovery index.
 */
async function recleanIfOwed(args: {
  readonly context: RecordContext;
  readonly snapshot: HouseholdSnapshot;
  readonly member: Member;
  readonly instant: RequestInstant;
}): Promise<LifecycleOutcome> {
  const { context, snapshot, member, instant } = args;

  if (snapshot.objectsCleanedAt.get(member.member_sub) !== null) {
    return "unchanged";
  }
  const removedAt =
    member.removed_at === null ? Number.NaN : Date.parse(member.removed_at);
  if (!Number.isFinite(removedAt)) return "unchanged";
  if (
    instant.epochMs - removedAt <
    MEMBER_OBJECT_RECLEAN_AFTER_SECONDS * 1000
  ) {
    // Still inside the window: cleaning now would prove nothing, and the next
    // sweep is the right time.
    return "unchanged";
  }

  const outcome = await removeMember({
    context,
    snapshot,
    targetSub: member.member_sub,
    // The tombstone already says why they are gone; this run changes nothing
    // about that, because an existing tombstone commits no transaction.
    reason: member.removal_reason ?? "lapsed",
    instant,
    actorSub: LIFECYCLE_ACTOR_SUB,
  });
  return outcome.objectsDeleted ? "objects_recleaned" : "unchanged";
}

/**
 * The grace transition, as ONE `TransactWriteItems` (HD-5): the member row, the
 * `META` guard-and-bump every household change carries, and the `EVENT#` the
 * story's first acceptance criterion names.
 *
 * IDEMPOTENT ON RE-DELIVERY, and this is where that is decided. The member row's
 * update pins the status this run read, so the second delivery of the same event
 * finds the member already transitioned and is cancelled - and the re-read that
 * follows reports `unchanged` rather than writing a second `EVENT#` or a second
 * deadline. A cancellation that is NOT already-done is a concurrent household
 * change, reported as `contended` for tomorrow's sweep rather than retried here:
 * a retry loop would amplify exactly the contention it is reacting to.
 */
async function transition(args: {
  readonly context: RecordContext;
  readonly snapshot: HouseholdSnapshot;
  readonly member: Member;
  readonly instant: RequestInstant;
  readonly to: "grace" | "active";
}): Promise<LifecycleOutcome> {
  const { context, snapshot, member, instant, to } = args;
  const householdId = context.householdId;
  const applied: LifecycleOutcome =
    to === "grace" ? "grace_started" : "grace_ended";

  try {
    await transactWrite([
      {
        Update: {
          TableName: tableName(),
          Key: householdMemberKey(householdId, member.member_sub),
          ...graceTransitionUpdate({
            to,
            instant,
            graceEndsAt: to === "grace" ? graceEndsAt(instant) : null,
            expectedStatus: member.status,
            householdId,
          }),
        },
      },
      metaGuardAndBump({
        householdId,
        version: snapshot.household.version,
        maxMembers: snapshot.household.max_members,
      }),
      {
        Put: {
          TableName: tableName(),
          Item: newEventRecord({
            householdId,
            eventId: randomUUID(),
            action: to === "grace" ? "member_grace_started" : "member_grace_ended",
            // Nobody performed this. See LIFECYCLE_ACTOR_SUB.
            actorSub: LIFECYCLE_ACTOR_SUB,
            subjectSub: member.member_sub,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
    ]);
    return applied;
  } catch (error: unknown) {
    // A failure that is NOT a cancellation - a throttle, a network fault - is
    // not a race and must not be classified by looking at the row: the member
    // could already be in the target status for an unrelated reason, and
    // reporting `unchanged` would retire work this run never did. Checked BEFORE
    // the re-read, which is itself a call that can fail (Story 37.5 review).
    if (!isTransactionCancellation(error)) throw error;

    const current = await readHouseholdSnapshot(context, instant);
    const now = callerMember(current, member.member_sub);
    // Somebody - the other delivery of this event, or a concurrent sweep - did
    // exactly what this run wanted. That IS the success this story's
    // idempotence criterion asks for, with no second event written.
    if (now?.status === to) return "unchanged";
    // A member removed under us is also nothing this run still owes.
    if (now?.status === "removed") return "unchanged";
    return "contended";
  }
}

function isTransactionCancellation(error: unknown): boolean {
  return (
    error instanceof Error && error.name === "TransactionCanceledException"
  );
}

/**
 * The contract's one recoverable refusal, as `lib/removal.ts` raises it when the
 * household moved under its guard. Recognised through the error vocabulary
 * rather than by message, because the message is fixed support copy.
 */
function isRateLimited(error: unknown): boolean {
  return (
    error instanceof HouseholdFailureError &&
    isStated(error.failure) &&
    error.failure.code === "rate_limited"
  );
}

/** One log line per evaluation that CHANGED something, or that an operator has
 * to be able to find (HD-12). `unchanged` is the outcome of nearly every member
 * on nearly every sweep, so logging it would bury the transitions in noise - the
 * sweep's own summary line carries those counts instead. */
function report(
  requestId: string,
  sub: string,
  outcome: LifecycleOutcome,
): LifecycleOutcome {
  if (outcome !== "unchanged" && outcome !== "no_membership") {
    logLifecycleTransition({ request_id: requestId, sub, outcome });
  }
  return outcome;
}

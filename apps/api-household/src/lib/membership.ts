import {
  HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  HOUSEHOLD_GRACE_DAYS,
  HOUSEHOLD_INVITE_TTL_DAYS,
  HOUSEHOLD_MAX_PENDING_INVITES,
  type Household,
  type HouseholdMembership,
  type Member,
  type MemberRemovalReason,
  type MemberStatus,
} from "@nixus/shared";

import {
  epochSecondsAfterDays,
  type RequestInstant,
} from "./clock.ts";
import { fail, failUnstated } from "./errors.ts";
import { logHouseholdAnomaly } from "./logging.ts";
import {
  INVITE_PENDING_STATUS,
  householdFromRecord,
  householdIdFromMembershipRecord,
  memberFromRecord,
  objectsCleanedFromRecord,
  storedInviteFromRecord,
  type RecordContext,
  type StoredInvite,
} from "./records.ts";
import {
  EXPIRES_AT_ATTRIBUTE,
  LIFECYCLE_STATUS_ATTRIBUTE,
  OBJECTS_CLEANED_ATTRIBUTE,
  VERSION_ATTRIBUTE,
  getItem,
  householdEventKey,
  householdInviteKey,
  householdMemberKey,
  householdMetaKey,
  inviteeInviteKey,
  membershipKey,
  readHouseholdRecords,
  tableName,
  type TransactItem,
} from "./table.ts";

/*
 * What a household IS, as this service reads and writes it (HD-5).
 *
 * Two things live here and nowhere else:
 *
 *   1. the ONE strongly-consistent read of a household - `META`, every member and
 *      every pending invite, from a single query, so the cap arithmetic and the
 *      `version` a transaction conditions on are from the same moment; and
 *   2. every RECORD this service writes, as a builder. A handler composes a
 *      transaction out of these and never spells an attribute name, so the
 *      reader in `lib/records.ts` and the writer here cannot drift apart.
 *
 * Keys still come only from `lib/table.ts`: a builder spreads a composer's
 * result rather than making one.
 */

/* ------------------------------------------------------------------------- *
 * Reading
 * ------------------------------------------------------------------------- */

export interface HouseholdSnapshot {
  readonly household: Household;
  /** Every member, `removed` tombstones included, ordered by `joined_at`. */
  readonly members: readonly Member[];
  /** Pending invites that have NOT expired, by this request's own instant. */
  readonly pendingInvites: readonly StoredInvite[];
  /**
   * `member_sub` -> the instant that member's own objects were confirmed gone,
   * or `null` while they have not been (Story 37.1's review finding).
   *
   * NOT part of the contract's `Member`, and deliberately not on the wire: it is
   * an operational marker about STORAGE, not about membership, and no surface has
   * anything to render from it. It is here rather than read separately because
   * Story 37.5's sweep decides "does this tombstone still need cleaning" from the
   * same strongly-consistent read it decides everything else from.
   */
  readonly objectsCleanedAt: ReadonlyMap<string, string | null>;
}

/**
 * The whole household, in one request.
 *
 * Strict about `META` and members and LENIENT about invites, for the reason
 * `lib/records.ts` records: this service is the table's single writer, so a
 * member record that does not parse is our defect and must not become a
 * membership claim - while an invite record that is half-reclaimed by TTL is an
 * ordinary state.
 */
export async function readHouseholdSnapshot(
  context: RecordContext,
  instant: RequestInstant,
): Promise<HouseholdSnapshot> {
  const { sub, requestId, householdId } = context;
  const records = await readHouseholdRecords(householdId);

  const metaRecord = records.find((record) => record.kind === "meta");
  const memberRecords = records.filter((record) => record.kind === "member");

  if (metaRecord === undefined || memberRecords.length === 0) {
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "dangling_membership",
      sub,
      household_id: householdId,
    });
    failUnstated("unavailable");
  }

  // Ordered by `joined_at` ascending, as the contract states. The sort is on the
  // RFC 3339 UTC string, which orders lexicographically exactly as it orders
  // chronologically; the `member_sub` tie-break keeps the order total, so two
  // members who joined in the same millisecond cannot swap places between reads.
  const members = memberRecords
    .map((record) => memberFromRecord(record.item, context))
    .sort(
      (left, right) =>
        left.joined_at.localeCompare(right.joined_at) ||
        left.member_sub.localeCompare(right.member_sub),
    );

  const nowSeconds = Math.floor(instant.epochMs / 1000);
  const pendingInvites = records
    .filter((record) => record.kind === "invite")
    .map((record) => storedInviteFromRecord(record.item))
    .filter((invite): invite is StoredInvite => invite !== null)
    // DynamoDB deletes an expired item "within a few days", so the TTL reclaims
    // storage and this comparison - never the TTL - is the expiry CHECK.
    .filter((invite) => invite.expiresAtEpochSeconds > nowSeconds);

  return {
    household: householdFromRecord(metaRecord.item, context),
    members,
    pendingInvites,
    objectsCleanedAt: new Map(
      memberRecords.map((record) => [
        memberFromRecord(record.item, context).member_sub,
        objectsCleanedFromRecord(record.item),
      ]),
    ),
  };
}

/** The contract's `HouseholdMembership`, with the caller's own sub as the index. */
export function membershipWire(
  snapshot: HouseholdSnapshot,
  sub: string,
): HouseholdMembership {
  return {
    household: snapshot.household,
    // The caller's own sub INDEXES `members` rather than repeating their row, so
    // the response has no way to describe one member two ways (contract).
    member_sub: sub,
    members: snapshot.members,
  };
}

/**
 * The caller's membership, or the refusal their own member row states.
 *
 * `removed` is `not_member` (403), which is also exactly the signal HD-10 turns
 * into a local copy. A caller the pointer named but the member list does not
 * contain is a dangling pointer: our own defect, so an UNSTATED `unavailable`
 * plus an anomaly line, never "you have no household".
 */
export async function readMembership(
  context: RecordContext,
  instant: RequestInstant,
): Promise<HouseholdMembership> {
  const snapshot = await readHouseholdSnapshot(context, instant);
  const caller = callerMember(snapshot, context.sub);

  if (caller === undefined) {
    logHouseholdAnomaly({
      request_id: context.requestId,
      anomaly: "dangling_membership",
      sub: context.sub,
      household_id: context.householdId,
    });
    failUnstated("unavailable");
  }
  if (caller.status === "removed") {
    fail("not_member");
  }

  return membershipWire(snapshot, context.sub);
}

export function callerMember(
  snapshot: HouseholdSnapshot,
  sub: string,
): Member | undefined {
  return snapshot.members.find((member) => member.member_sub === sub);
}

/**
 * The caller must be able to CHANGE this household.
 *
 * `grace` is refused with `household_read_only` rather than `not_member`: a
 * lapsed member is still a member for a week (HD-9), and their household access
 * is read-only in exactly the same way the brokered credentials are. An
 * `archived` household is read-only for everyone - there is nobody left to
 * invite into it.
 */
export function requireWritableMembership(
  snapshot: HouseholdSnapshot,
  context: RecordContext,
): Member {
  const caller = requireMembership(snapshot, context);

  if (caller.status === "grace" || snapshot.household.status !== "active") {
    fail("household_read_only");
  }
  return caller;
}

export function requireMembership(
  snapshot: HouseholdSnapshot,
  context: RecordContext,
): Member {
  const caller = callerMember(snapshot, context.sub);

  if (caller === undefined) {
    logHouseholdAnomaly({
      request_id: context.requestId,
      anomaly: "dangling_membership",
      sub: context.sub,
      household_id: context.householdId,
    });
    failUnstated("unavailable");
  }
  if (caller.status === "removed") {
    fail("not_member");
  }
  return caller;
}

/**
 * How much of `max_members` is taken: live members PLUS pending invites.
 *
 * FR-8's rule, and the reason it is one number rather than two checks: a
 * household at its cap through one member and one pending invite has no slot for
 * a second invite, even though it has only one member. `removed` tombstones are
 * kept for audit (HD-9) and occupy nothing.
 *
 * `excludingInviteId` exists for the ACCEPT path. The invite being accepted
 * occupies the very slot the acceptor is about to fill, so counting it would
 * make every accept into a full-looking household - which is exactly the wrong
 * answer to give the one person entitled to that slot.
 */
export function occupiedSlots(
  snapshot: HouseholdSnapshot,
  options: { readonly excludingInviteId?: string } = {},
): number {
  const pending = snapshot.pendingInvites.filter(
    (invite) => invite.inviteId !== options.excludingInviteId,
  ).length;
  return liveMemberCount(snapshot) + pending;
}

/**
 * Members who hold a slot: everyone but the `removed` tombstones HD-9 keeps for
 * audit.
 *
 * This - NOT `occupiedSlots` - is what an ACCEPT is refused against. A pending
 * invite reserves a slot against the creation of ANOTHER invite (FR-8), but it
 * cannot stand in the way of somebody accepting one: counting it would let a
 * second outstanding invitation block the first invitee for ever, and the
 * household would be permanently unjoinable by anyone.
 */
export function liveMemberCount(snapshot: HouseholdSnapshot): number {
  return snapshot.members.filter((member) => member.status !== "removed")
    .length;
}

/* ------------------------------------------------------------------------- *
 * Writing - the records, and only these
 * ------------------------------------------------------------------------- */

/**
 * The CLOSED membership-audit vocabulary (HD-5's `EVENT#`). Closed for the same
 * reason the anomaly names are: an action string a handler invented would be a
 * free-text channel into a record an operator reads, and free text is how an
 * email address ends up in storage that promises not to hold one.
 */
export const HOUSEHOLD_EVENT_ACTIONS = [
  "household_created",
  "household_renamed",
  "invite_created",
  "invite_revoked",
  "invite_declined",
  "member_joined",
  /**
   * Leaving, being removed by the other member and being removed for a lapse are
   * ONE action with a `reason` from the contract's `MEMBER_REMOVAL_REASONS`
   * (`left`, `removed_by_member`, `lapsed`), not three actions. The reason is
   * also the member row's own `removal_reason`, so the audit entry and the
   * tombstone cannot disagree about why somebody is gone.
   */
  "member_removed",
  /**
   * Story 37.5, HD-9. The lifecycle moved a member into or out of the 7-day
   * read-only grace window, with no client involved. They carry the member as
   * `subject_sub` and `LIFECYCLE_ACTOR_SUB` as the actor, and no `reason`: the
   * only thing that starts or ends grace is the entitlement authority's answer,
   * so a reason member could only ever hold one value.
   */
  "member_grace_started",
  "member_grace_ended",
] as const;
export type HouseholdEventAction = (typeof HOUSEHOLD_EVENT_ACTIONS)[number];

/**
 * The actor recorded on an `EVENT#` nobody performed (Story 37.5).
 *
 * Deliberately NOT sub-shaped: grace and lapse-removal are decided by the
 * entitlement authority and applied by a scheduled Lambda, so putting a member's
 * own sub in the actor position would record the lapsed member as having removed
 * themselves - which is `left`, a different fact with a different meaning for
 * FR-39's one-time note. `isUuidShaped` refuses this value everywhere a sub is
 * used as half of a key, so it cannot become one by accident.
 */
export const LIFECYCLE_ACTOR_SUB = "system:lifecycle";

export function newMetaRecord(args: {
  readonly householdId: string;
  readonly name: string;
  readonly instant: RequestInstant;
}): Record<string, unknown> {
  return {
    ...householdMetaKey(args.householdId),
    household_id: args.householdId,
    name: args.name,
    status: "active",
    // From the contract, not restated here: raising the cap for N > 2 is a
    // server-side change to this attribute and no client release (36.2).
    max_members: HOUSEHOLD_DEFAULT_MAX_MEMBERS,
    [VERSION_ATTRIBUTE]: 1,
    created_at: args.instant.iso,
  };
}

export function newMemberRecord(args: {
  readonly householdId: string;
  readonly memberSub: string;
  readonly displayName: string;
  readonly instant: RequestInstant;
}): Record<string, unknown> {
  return {
    ...householdMemberKey(args.householdId, args.memberSub),
    household_id: args.householdId,
    member_sub: args.memberSub,
    display_name: args.displayName,
    status: "active",
    joined_at: args.instant.iso,
    // Puts the row in the lifecycle's discovery index from the moment it exists
    // (Story 37.5): a member whose entitlement is never re-read is a member whose
    // lapse nobody notices.
    [LIFECYCLE_STATUS_ATTRIBUTE]: "active",
    // Written as explicit nulls rather than omitted: the reader treats absent and
    // null alike, and a stored null says "this member has no grace window" out
    // loud in a record an operator reads during a lapse incident.
    grace_ends_at: null,
    removed_at: null,
    removal_reason: null,
  };
}

export function newMembershipPointerRecord(args: {
  readonly sub: string;
  readonly householdId: string;
  readonly instant: RequestInstant;
}): Record<string, unknown> {
  return {
    ...membershipKey(args.sub),
    household_id: args.householdId,
    member_sub: args.sub,
    joined_at: args.instant.iso,
  };
}

/** No PII, ever (HD-5): subs, a closed action name and a timestamp. */
export function newEventRecord(args: {
  readonly householdId: string;
  readonly eventId: string;
  readonly action: HouseholdEventAction;
  readonly actorSub: string;
  /** Who the action was done TO, when that is not the actor (a removal). */
  readonly subjectSub?: string;
  /** Closed vocabulary (contract), present on a removal only. */
  readonly reason?: MemberRemovalReason;
  readonly instant: RequestInstant;
}): Record<string, unknown> {
  return {
    ...householdEventKey(args.householdId, args.instant.iso, args.eventId),
    household_id: args.householdId,
    event_id: args.eventId,
    action: args.action,
    actor_sub: args.actorSub,
    // OMITTED, not null, when there is no distinct subject or reason: an event
    // about the actor alone should read as the record it was before removal
    // existed, rather than carrying two empty members for an operator to
    // wonder about.
    ...(args.subjectSub === undefined ? {} : { subject_sub: args.subjectSub }),
    ...(args.reason === undefined ? {} : { reason: args.reason }),
    at: args.instant.iso,
  };
}

/**
 * The member row's transition to `removed` (FR-38..FR-42, HD-9).
 *
 * Built here, beside the record builders, rather than in `lib/removal.ts`: the
 * tombstone's attributes are the same ones `newMemberRecord` writes as nulls, and
 * the reader in `lib/records.ts` is held to both - so one module owning the
 * shape is what keeps the three in step.
 *
 * `grace_ends_at` is CLEARED. A removed member has no grace window left to run:
 * the `removal_reason` already says `lapsed` when that is why they are gone, and
 * a tombstone still advertising a deadline is what a surface would render as "in
 * grace until…" for somebody who is no longer a member at all.
 *
 * The condition pins the status this request READ, so a second concurrent
 * removal of the same member is cancelled rather than overwriting the first one's
 * `removed_at`, and pins `household_id` for the reason every other guard does: a
 * write that commits against another household's partition is the shape a
 * cross-household mutation would take.
 */
export function removedMemberUpdate(args: {
  readonly reason: MemberRemovalReason;
  readonly instant: RequestInstant;
  readonly expectedStatus: MemberStatus;
  readonly householdId: string;
}): {
  readonly UpdateExpression: string;
  readonly ConditionExpression: string;
  readonly ExpressionAttributeNames: Record<string, string>;
  readonly ExpressionAttributeValues: Record<string, unknown>;
} {
  return {
    UpdateExpression:
      "SET #status = :removed, removed_at = :at, removal_reason = :reason, grace_ends_at = :none, " +
      `${LIFECYCLE_STATUS_ATTRIBUTE} = :removed`,
    ConditionExpression: "#status = :expected AND household_id = :household_id",
    ExpressionAttributeNames: { "#status": "status" },
    ExpressionAttributeValues: {
      ":removed": "removed",
      ":at": args.instant.iso,
      ":reason": args.reason,
      ":none": null,
      ":expected": args.expectedStatus,
      ":household_id": args.householdId,
    },
  };
}

/**
 * The 7-day grace window opening or closing (FR-41, FR-42, HD-9).
 *
 * One builder for both directions, because they are the same write with the
 * deadline set or cleared, and because the two have to stay exact mirrors: a
 * member restored to `active` while still carrying a `grace_ends_at` is somebody
 * every surface renders as "in grace until…" and whom 36.5's `/credentials`
 * refuses outright once that date passes.
 *
 * It also moves `lifecycle_status`, which is what keeps the discovery index and
 * the member's real status from drifting - they are set by the same expression,
 * in the same conditional write, or neither is.
 *
 * The condition pins the status this run READ plus the household, exactly as the
 * tombstone's does. That is the whole of this story's idempotence: a re-delivered
 * `entitlement.changed` event finds the member already in the target status, the
 * condition fails, and the re-read that follows says the transition is done - so
 * no second `EVENT#` and no second deadline are written.
 */
export function graceTransitionUpdate(args: {
  readonly to: "grace" | "active";
  readonly instant: RequestInstant;
  readonly graceEndsAt: string | null;
  readonly expectedStatus: MemberStatus;
  readonly householdId: string;
}): {
  readonly UpdateExpression: string;
  readonly ConditionExpression: string;
  readonly ExpressionAttributeNames: Record<string, string>;
  readonly ExpressionAttributeValues: Record<string, unknown>;
} {
  return {
    UpdateExpression:
      `SET #status = :to, grace_ends_at = :ends, ${LIFECYCLE_STATUS_ATTRIBUTE} = :to`,
    ConditionExpression: "#status = :expected AND household_id = :household_id",
    ExpressionAttributeNames: { "#status": "status" },
    ExpressionAttributeValues: {
      ":to": args.to,
      // `null` when grace ENDS: a restored member has no deadline at all.
      ":ends": args.graceEndsAt,
      ":expected": args.expectedStatus,
      ":household_id": args.householdId,
    },
  };
}

/** FR-41's 7 days, from the contract, as the deadline a grace window carries. */
export function graceEndsAt(instant: RequestInstant): string {
  return new Date(
    instant.epochMs + HOUSEHOLD_GRACE_DAYS * 24 * 60 * 60 * 1000,
  ).toISOString();
}

/**
 * The tombstone's "their objects really are gone" marker (Story 37.1 review).
 *
 * A removed member's brokered session lives for up to
 * `HOUSEHOLD_CREDENTIALS_DURATION_SECONDS` after the transaction tombstoned them
 * (HD-3's revocation lag), and within that window their device can still `PUT`
 * its own `members/<sub>/shared` and `inbox/<sub>/<seq>` objects - re-creating
 * exactly what the cleanup just deleted. So a cleanup that completed is not
 * proof that the namespaces are empty; it is only proof that they were empty at
 * that moment.
 *
 * This marker is therefore written ONLY after a cleanup that ran to completion,
 * and Story 37.5's sweep re-cleans any tombstone that is older than the
 * credential lifetime and still carries no marker. Writing it unconditionally
 * would turn the marker into "we tried once".
 *
 * Conditioned on the row being a `removed` tombstone of this household: a marker
 * on a LIVE member's row would claim their published projection had been
 * deleted, which is the one thing it must never say.
 *
 * It also REMOVES `lifecycle_status`, which takes the row out of the lifecycle's
 * discovery index for good (Story 37.5): a proven cleanup is the one state in
 * which nothing is ever owed again.
 */
export function memberObjectsCleanedUpdate(args: {
  readonly instant: RequestInstant;
  readonly householdId: string;
}): {
  readonly UpdateExpression: string;
  readonly ConditionExpression: string;
  readonly ExpressionAttributeNames: Record<string, string>;
  readonly ExpressionAttributeValues: Record<string, unknown>;
} {
  return {
    UpdateExpression: `SET ${OBJECTS_CLEANED_ATTRIBUTE} = :at REMOVE ${LIFECYCLE_STATUS_ATTRIBUTE}`,
    ConditionExpression: "#status = :removed AND household_id = :household_id",
    ExpressionAttributeNames: { "#status": "status" },
    ExpressionAttributeValues: {
      ":at": args.instant.iso,
      ":removed": "removed",
      ":household_id": args.householdId,
    },
  };
}

/**
 * The deletes that cancel every pending invitation of a household being archived
 * (Story 37.1 review finding).
 *
 * An archived household refuses accepts (36.4) and is never issued credentials
 * again (36.5), so a surviving `INVITEE#<hmac>/INVITE#<iid>` record is an
 * invitation that can only ever be answered with a refusal - while still being
 * listed by `GET /me` as a pending invite to a household that no longer exists.
 * They go in the SAME transaction as the removal that archives, so there is no
 * moment in which the household is terminal and the invitations are not.
 *
 * Unconditional deletes, in both namespaces: an invite reclaimed by TTL between
 * the read and the commit is an ordinary state, and DynamoDB treats deleting an
 * absent item as success. Bounded by `HOUSEHOLD_MAX_PENDING_INVITES`, so the
 * transaction stays well inside DynamoDB's item limit.
 */
export function cancelPendingInviteItems(args: {
  readonly householdId: string;
  readonly invites: readonly StoredInvite[];
}): TransactItem[] {
  return args.invites.flatMap((invite) => [
    {
      Delete: {
        TableName: tableName(),
        Key: householdInviteKey(args.householdId, invite.inviteId),
      },
    },
    {
      Delete: {
        TableName: tableName(),
        Key: inviteeInviteKey(invite.inviteeEmailHmac, invite.inviteId),
      },
    },
  ]);
}

export function newInviteRecord(args: {
  readonly householdId: string;
  readonly inviteId: string;
  readonly inviteeEmailHmac: string;
  readonly inviterSub: string;
  readonly instant: RequestInstant;
}): Record<string, unknown> {
  return {
    ...householdInviteKey(args.householdId, args.inviteId),
    household_id: args.householdId,
    invite_id: args.inviteId,
    // The address itself is NOT here, and is stored nowhere: NFR-5 permits
    // "invite email as a keyed hash" and that is all this is.
    invitee_email_hmac: args.inviteeEmailHmac,
    inviter_sub: args.inviterSub,
    status: INVITE_PENDING_STATUS,
    created_at: args.instant.iso,
    [EXPIRES_AT_ATTRIBUTE]: inviteExpiry(args.instant),
  };
}

/** The invitee-side index. The authoritative record is the household-side one. */
export function newInviteePointerRecord(args: {
  readonly inviteeEmailHmac: string;
  readonly inviteId: string;
  readonly householdId: string;
  readonly instant: RequestInstant;
}): Record<string, unknown> {
  return {
    ...inviteeInviteKey(args.inviteeEmailHmac, args.inviteId),
    household_id: args.householdId,
    invite_id: args.inviteId,
    [EXPIRES_AT_ATTRIBUTE]: inviteExpiry(args.instant),
  };
}

/** FR-8's 7 days, from the contract, as epoch seconds (the TTL's only form). */
export function inviteExpiry(instant: RequestInstant): number {
  return epochSecondsAfterDays(instant, HOUSEHOLD_INVITE_TTL_DAYS);
}

/**
 * The caller's household, from the AUTHORITATIVE pointer (HD-5).
 *
 * Absent is `not_member`: a caller who belongs to no household is not a member
 * of the one they are trying to change. A pointer that does not parse is OUR
 * defect as the table's single writer, so it is an anomaly line plus an UNSTATED
 * `unavailable` - never "you have no household", which the desktop would turn
 * into a local copy and a deleted household dataset (HD-10).
 */
export async function requireMembershipContext(args: {
  readonly sub: string;
  readonly requestId: string;
}): Promise<RecordContext> {
  const { sub, requestId } = args;
  const pointer = await getItem(membershipKey(sub));

  if (pointer === undefined) fail("not_member");

  const householdId = householdIdFromMembershipRecord(pointer);
  if (householdId === null) {
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "dangling_membership",
      sub,
    });
    failUnstated("unavailable");
  }
  return { requestId, sub, householdId };
}

/* ------------------------------------------------------------------------- *
 * The transaction's optimistic guard, and how a loser is told the truth
 * ------------------------------------------------------------------------- */

/**
 * `META`'s update, which EVERY household-changing transaction carries (HD-5).
 *
 * It is one item doing two jobs. The condition pins the `version` the caller's
 * cap arithmetic was computed from, so a transaction can only commit against the
 * household it actually read; the update bumps that version, so two concurrent
 * transactions cannot BOTH commit against it. That pair is the whole
 * concurrency-control story of this service: with one free slot and two accepts
 * in flight, exactly one wins and the other is cancelled here.
 *
 * `max_members`, `status` and `household_id` are pinned as well. The version
 * alone would miss an operator raising the cap by hand, and a transaction that
 * commits against a different household's `META` is the shape a cross-household
 * write would take.
 *
 * `archive` is the ONE transition this update may make to `status` (FR-40): the
 * last live member has been removed, so the household becomes terminal in the
 * same transaction that removed them. It still CONDITIONS on `active`, so a
 * household cannot be archived twice and cannot be archived by a request that
 * read it before somebody else archived it.
 */
export function metaGuardAndBump(args: {
  readonly householdId: string;
  readonly version: number;
  readonly maxMembers: number;
  readonly name?: string;
  readonly archive?: boolean;
}): TransactItem {
  const renaming = args.name !== undefined;
  const archiving = args.archive === true;

  const assignments = [
    "#version = #version + :one",
    ...(renaming ? ["#name = :name"] : []),
    ...(archiving ? ["#status = :archived"] : []),
  ];

  return {
    Update: {
      TableName: tableName(),
      Key: householdMetaKey(args.householdId),
      UpdateExpression: `SET ${assignments.join(", ")}`,
      ConditionExpression:
        "#version = :version AND max_members = :max_members AND #status = :active AND household_id = :household_id",
      ExpressionAttributeNames: {
        "#version": VERSION_ATTRIBUTE,
        "#status": "status",
        ...(renaming ? { "#name": "name" } : {}),
      },
      ExpressionAttributeValues: {
        ":one": 1,
        ":version": args.version,
        ":max_members": args.maxMembers,
        ":active": "active",
        ":household_id": args.householdId,
        ...(renaming ? { ":name": args.name } : {}),
        ...(archiving ? { ":archived": "archived" } : {}),
      },
    },
  };
}

/**
 * What a cancelled `META` guard MEANS, decided by re-reading rather than guessed.
 *
 * The guard fires for any concurrent household change, so the cancellation alone
 * does not say which. Answering `household_full` unconditionally would tell
 * someone their household is full when a partner merely renamed it, and
 * answering `rate_limited` unconditionally would offer a retry that can never
 * succeed. One extra strongly-consistent read buys an answer that is true.
 *
 * ONE re-read and no retry loop, deliberately: a retry would double the write
 * amplification of exactly the contended case this exists for, and
 * `rate_limited` is the contract's one recoverable code - the client already
 * knows it may try again.
 */
export async function failFromHouseholdConflict(args: {
  readonly context: RecordContext;
  readonly instant: RequestInstant;
  readonly intent: "accept" | "invite" | "rename";
  /** The invite being accepted, whose slot the acceptor is about to fill. */
  readonly acceptingInviteId?: string;
}): Promise<never> {
  const snapshot = await readHouseholdSnapshot(args.context, args.instant);

  if (args.intent === "accept") {
    const caller = callerMember(snapshot, args.context.sub);
    // A `removed` tombstone is NOT a membership: it is kept for audit (HD-9) and
    // the rejoin path overwrites it, so reporting it as `already_in_household`
    // would tell a returning invitee something false.
    if (caller !== undefined && caller.status !== "removed") {
      fail("already_in_household");
    }
    const taken = occupiedSlots(snapshot, {
      excludingInviteId: args.acceptingInviteId,
    });
    if (taken >= snapshot.household.max_members) {
      fail("household_full");
    }
  }
  if (args.intent === "invite" && !hasRoomForAnotherInvite(snapshot)) {
    fail("household_full");
  }

  fail("rate_limited");
}

/**
 * FR-8's two capacity rules, together: the household cap counts members plus
 * pending invites, and at most `HOUSEHOLD_MAX_PENDING_INVITES` may be pending
 * whatever the cap is.
 *
 * Both refuse with `household_full`, which is the only code in the closed union
 * that states a capacity refusal - `rate_limited` is the per-user daily limit and
 * would send a client into a retry that is not the problem.
 */
export function hasRoomForAnotherInvite(snapshot: HouseholdSnapshot): boolean {
  if (snapshot.pendingInvites.length >= HOUSEHOLD_MAX_PENDING_INVITES) {
    return false;
  }
  return occupiedSlots(snapshot) < snapshot.household.max_members;
}

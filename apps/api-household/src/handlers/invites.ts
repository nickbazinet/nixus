import { randomUUID } from "node:crypto";
import {
  HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
  type HouseholdMe,
  type Invite,
} from "@nixus/shared";

import { parseAcceptInviteBody, parseCreateInviteBody } from "../lib/body.ts";
import {
  epochSecondsAfterDays,
  requestInstant,
  type RequestInstant,
} from "../lib/clock.ts";
import { verifiedEmailForSub } from "../lib/cognito.ts";
import { requireHouseholdCapability } from "../lib/entitlement.ts";
import { fail, failUnstated } from "../lib/errors.ts";
import { hashInviteEmail, inviteEmailHashesMatch } from "../lib/invite-email.ts";
import {
  failFromHouseholdConflict,
  hasRoomForAnotherInvite,
  liveMemberCount,
  membershipWire,
  metaGuardAndBump,
  newEventRecord,
  newInviteRecord,
  newInviteePointerRecord,
  newMemberRecord,
  newMembershipPointerRecord,
  readHouseholdSnapshot,
  requireMembership,
  requireMembershipContext,
  requireWritableMembership,
  type HouseholdEventAction,
} from "../lib/membership.ts";
import {
  inviteWire,
  inviteePointerFromRecord,
  storedInviteFromRecord,
  type RecordContext,
  type StoredInvite,
} from "../lib/records.ts";
import {
  EXPIRES_AT_ATTRIBUTE,
  cancelledConditionIndexes,
  getItem,
  householdInviteKey,
  inviteRateKey,
  inviteeInviteKey,
  isUuidShaped,
  membershipKey,
  tableName,
  transactWrite,
} from "../lib/table.ts";
import { handleMe } from "./me.ts";

/*
 * Invitations: create, accept, decline, revoke (FR-6..FR-9, HD-5).
 *
 * The two rules that shape every function here:
 *
 *   1. **An invite is never an account-existence oracle (FR-7).** Creating one
 *      makes no attempt to discover whether the address has an account: the
 *      address is normalised, hashed and stored, and the response body and
 *      status are byte-identical either way. Nothing in the create path reads
 *      Cognito at all, so there is not even a latency difference to measure.
 *   2. **The invitee side is reachable only through the HMAC of a VERIFIED
 *      claim.** There is no index from an invite id to a household (HD-5 declares
 *      no GSI), so `INVITEE#<hmac>/INVITE#<iid>` is the only door, and holding
 *      an invite id buys nothing without the address it was written for.
 */

/** `/invites/{invite_id}` - the one path parameter this service declares. */
export const INVITE_ID_PATH_PARAMETER = "invite_id";

// POSITIONAL indexes into the accept transaction below. The `MEMBER#` item is
// index 0 and is deliberately NOT named here: its cancellation carries no
// meaning a caller can act on (see the catch block).
const ACCEPT_MEMBERSHIP_ITEM_INDEX = 1;
const INVITE_RATE_ITEM_INDEX = 2;

/**
 * How long the per-user daily invite counter survives.
 *
 * Deliberately NOT the invite's own 7-day expiry: the counter's window is ONE
 * UTC day, so after that day it decides nothing. Two days rather than one gives
 * the row a full day of slack for clock skew and for DynamoDB's "within a few
 * days" TTL sweep, while keeping a per-user-per-day row from outliving its
 * meaning by a week.
 */
const INVITE_RATE_COUNTER_TTL_DAYS = 2;

/**
 * `POST /v1/household/invites`.
 *
 * ONE transaction carries all four of FR-8's rules, so none of them can be
 * satisfied by a check that was true a moment ago:
 *
 *   - the invite record and its invitee-side index are written together, because
 *     an invite reachable from only one side is either invisible or unrevokable;
 *   - the per-user daily counter is incremented with its own condition, so the
 *     limit is enforced by storage and not by a read;
 *   - `META`'s version is pinned and bumped, so the members-plus-pending
 *     arithmetic this request did cannot be invalidated between the read and the
 *     write.
 */
export async function handleCreateInvite(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly body: string | null;
}): Promise<Invite> {
  const { sub, requestId } = args;
  const { email } = parseCreateInviteBody(args.body);
  const instant = requestInstant();

  await requireHouseholdCapability(sub);

  const context = await requireMembershipContext({ sub, requestId });
  const snapshot = await readHouseholdSnapshot(context, instant);
  const inviter = requireWritableMembership(snapshot, context);

  if (!hasRoomForAnotherInvite(snapshot)) {
    fail("household_full");
  }

  const inviteeEmailHmac = await hashInviteEmail(email);
  const inviteId = randomUUID();
  const householdId = context.householdId;

  const invite = newInviteRecord({
    householdId,
    inviteId,
    inviteeEmailHmac,
    inviterSub: sub,
    instant,
  });

  try {
    await transactWrite([
      {
        Put: {
          TableName: tableName(),
          Item: invite,
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      {
        Put: {
          TableName: tableName(),
          Item: newInviteePointerRecord({
            inviteeEmailHmac,
            inviteId,
            householdId,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      inviteRateLimitItem({ sub, instant }),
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
            action: "invite_created",
            actorSub: sub,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
    ]);
  } catch (error: unknown) {
    const cancelled = cancelledConditionIndexes(error);
    if (cancelled === null) throw error;

    // POSITIONAL, against the array above.
    if (cancelled.includes(INVITE_RATE_ITEM_INDEX)) fail("rate_limited");
    await failFromHouseholdConflict({ context, instant, intent: "invite" });
  }

  const stored = storedInviteFromRecord(invite);
  if (stored === null) failUnstated("unavailable");

  return inviteWire({
    invite: stored,
    householdName: snapshot.household.name,
    inviterDisplayName: inviter.display_name,
  });
}

/**
 * The per-user, per-UTC-day invite counter (FR-7's 10/day, from the contract).
 *
 * An `ADD` with a condition, inside the same transaction as the invite: a
 * read-then-write limit is not a limit at all under concurrency, and a counter
 * incremented outside the transaction would charge a caller for an invite that
 * was never created.
 *
 * It carries the table's TTL so the record disappears a day after it stops
 * mattering - a limit that leaves one row per user per day forever is a storage
 * leak with a 10-a-day fill rate.
 */
function inviteRateLimitItem(args: {
  readonly sub: string;
  readonly instant: RequestInstant;
}) {
  return {
    Update: {
      TableName: tableName(),
      Key: inviteRateKey(args.sub, args.instant.utcDay),
      UpdateExpression:
        "SET #expires_at = :expires_at ADD invite_count :one",
      // `attribute_not_exists` is the FIRST creation of the day's counter; the
      // comparison is every later one. Written as one expression so there is no
      // "create it then increment it" path that could be interleaved.
      ConditionExpression:
        "attribute_not_exists(invite_count) OR invite_count < :limit",
      ExpressionAttributeNames: { "#expires_at": EXPIRES_AT_ATTRIBUTE },
      ExpressionAttributeValues: {
        ":one": 1,
        ":limit": HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY,
        ":expires_at": epochSecondsAfterDays(
          args.instant,
          INVITE_RATE_COUNTER_TTL_DAYS,
        ),
      },
    },
  };
}

/**
 * `POST /v1/household/invites/{invite_id}/accept`.
 *
 * ONE transaction: the new `MEMBER#`, the `USER#<sub>/MEMBERSHIP` pointer, the
 * deletion of BOTH invite records, the `META` guard that enforces `max_members`,
 * and the `EVENT#`. Two concurrent accepts into a household with one free slot
 * therefore both pin the same `META.version`, and exactly one commits.
 */
export async function handleAcceptInvite(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly inviteId: string | undefined;
  readonly body: string | null;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  // The path parameter and the body are validated BEFORE any storage read, so a
  // request that could not be read costs nothing and reaches no key composer.
  const inviteId = requireInviteId(args.inviteId);
  const { displayName } = parseAcceptInviteBody(args.body);
  const instant = requestInstant();

  await requireHouseholdCapability(sub);

  // FR-9: in no OTHER household - and the pointer is the authority on that
  // (HD-5). Checked before the invite is even resolved, so a caller who is
  // already in a household is told so rather than being told their invite is
  // gone.
  if ((await getItem(membershipKey(sub))) !== undefined) {
    fail("already_in_household");
  }

  const { invite, inviteeEmailHmac } = await resolveInviteForInvitee({
    sub,
    inviteId,
    instant,
  });

  const householdId = invite.householdId;
  const context: RecordContext = { requestId, sub, householdId };
  const snapshot = await readHouseholdSnapshot(context, instant);

  // Read BEFORE the transaction to produce an honest refusal; the transaction's
  // own `META` guard is what makes the decision atomic, by cancelling if the
  // household changed between this read and the write.
  if (snapshot.household.status !== "active") fail("household_read_only");

  // FR-8's cap, checked against the very snapshot whose `version` the
  // transaction below pins. The `META` guard alone does NOT enforce it: it
  // pins `max_members` against change, not the member count against the cap -
  // so without this an invite that outlived its household's filling up would be
  // accepted and the household would end up over its cap with no transaction
  // ever cancelled. LIVE MEMBERS, not `occupiedSlots`: see `liveMemberCount`.
  if (liveMemberCount(snapshot) >= snapshot.household.max_members) {
    fail("household_full");
  }

  try {
    await transactWrite([
      {
        Put: {
          TableName: tableName(),
          Item: newMemberRecord({
            householdId,
            memberSub: sub,
            displayName,
            instant,
          }),
          // A `removed` tombstone is kept for audit (HD-9) and must not make a
          // household unrejoinable: `attribute_not_exists` alone would cancel
          // here for anyone who ever left, and the cancellation would be
          // reported as `already_in_household` - which is false, since the
          // pointer that statement describes was deleted on removal. Overwriting
          // the tombstone is the rejoin.
          ConditionExpression:
            "attribute_not_exists(pk) OR #status = :removed",
          ExpressionAttributeNames: { "#status": "status" },
          ExpressionAttributeValues: { ":removed": "removed" },
        },
      },
      {
        Put: {
          TableName: tableName(),
          Item: newMembershipPointerRecord({ sub, householdId, instant }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      {
        // Deleted, not marked: an accepted invite must stop being acceptable by
        // anyone, including a second request carrying the same id.
        Delete: {
          TableName: tableName(),
          Key: householdInviteKey(householdId, invite.inviteId),
          ConditionExpression: "attribute_exists(pk)",
        },
      },
      {
        Delete: {
          TableName: tableName(),
          Key: inviteeInviteKey(inviteeEmailHmac, invite.inviteId),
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
            action: "member_joined",
            actorSub: sub,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
    ]);
  } catch (error: unknown) {
    const cancelled = cancelledConditionIndexes(error);
    if (cancelled === null) throw error;

    // POSITIONAL, against the array above. ONLY the `USER#<sub>/MEMBERSHIP`
    // pointer means this account already belongs to a household: it is deleted
    // on removal, so its presence is a live membership. The `MEMBER#` item
    // cannot report that - its condition now admits a `removed` tombstone, so a
    // cancellation there is a genuine race, not a membership.
    if (cancelled.includes(ACCEPT_MEMBERSHIP_ITEM_INDEX)) {
      fail("already_in_household");
    }
    // Everything else - the invite vanishing, or the household changing under
    // the guard - is reclassified by re-reading, so the loser of a race for the
    // last slot is told `household_full` and nobody is told something false.
    await failFromHouseholdConflict({
      context,
      instant,
      intent: "accept",
      acceptingInviteId: invite.inviteId,
    });
  }

  return {
    membership: membershipWire(
      await readHouseholdSnapshot(context, instant),
      sub,
    ),
    pending_invites: [],
  };
}

/**
 * `POST /v1/household/invites/{invite_id}/decline` - the invitee refuses.
 *
 * No entitlement check: refusing an invitation must not require a plan, or a
 * lapsed user would be unable to clear an invite they never wanted.
 */
export async function handleDeclineInvite(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly inviteId: string | undefined;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  const instant = requestInstant();
  const inviteId = requireInviteId(args.inviteId);

  const { invite, inviteeEmailHmac } = await resolveInviteForInvitee({
    sub,
    inviteId,
    instant,
  });

  await removeInvite({
    invite,
    inviteeEmailHmac,
    actorSub: sub,
    action: "invite_declined",
    instant,
  });

  // The decliner's own view: they are still in no household, and their pending
  // list is now one shorter. Resolved freshly rather than assumed, because they
  // may have been invited by two households.
  return handleMe({ sub, requestId });
}

/**
 * `DELETE /v1/household/invites/{invite_id}` - any member revokes (FR-8).
 *
 * "Any member", including one in `grace`: revoking is privacy-protective
 * cleanup, and refusing it would leave a lapsed household unable to withdraw an
 * invitation it no longer wants outstanding. No entitlement check either, for
 * the same reason.
 */
export async function handleRevokeInvite(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly inviteId: string | undefined;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  const instant = requestInstant();
  const inviteId = requireInviteId(args.inviteId);

  const context = await requireMembershipContext({ sub, requestId });
  const snapshot = await readHouseholdSnapshot(context, instant);
  // `requireMembership`, not `requireWritableMembership`: see above.
  requireMembership(snapshot, context);

  const record = await getItem(householdInviteKey(context.householdId, inviteId));
  const invite = record === undefined ? null : storedInviteFromRecord(record);
  // An expired invite is revoked rather than refused: the caller's intent is
  // "this must not be acceptable", and it already is not.
  if (invite === null) fail("invite_not_found");

  await removeInvite({
    invite,
    inviteeEmailHmac: invite.inviteeEmailHmac,
    actorSub: sub,
    action: "invite_revoked",
    instant,
  });

  return {
    membership: membershipWire(
      await readHouseholdSnapshot(context, instant),
      sub,
    ),
    pending_invites: [],
  };
}

/**
 * Both invite records and the audit entry, in ONE transaction (FR-8). Removing
 * one record and failing on the other would leave an invite that is either
 * unrevokable or invisible, which is the state the single transaction exists to
 * make impossible.
 *
 * Neither delete is conditional: by the time this runs the invite has been read,
 * and a concurrent decline-and-revoke of the same invite should leave it gone
 * rather than fail the second caller with a contradiction.
 */
async function removeInvite(args: {
  readonly invite: StoredInvite;
  readonly inviteeEmailHmac: string;
  readonly actorSub: string;
  readonly action: HouseholdEventAction;
  readonly instant: RequestInstant;
}): Promise<void> {
  const { invite, instant } = args;

  await transactWrite([
    {
      Delete: {
        TableName: tableName(),
        Key: householdInviteKey(invite.householdId, invite.inviteId),
      },
    },
    {
      Delete: {
        TableName: tableName(),
        Key: inviteeInviteKey(args.inviteeEmailHmac, invite.inviteId),
      },
    },
    {
      Put: {
        TableName: tableName(),
        Item: newEventRecord({
          householdId: invite.householdId,
          eventId: randomUUID(),
          action: args.action,
          actorSub: args.actorSub,
          instant,
        }),
        ConditionExpression: "attribute_not_exists(pk)",
      },
    },
  ]);
}

/**
 * An invite id the INVITEE may act on, resolved the only way HD-5 allows.
 *
 * The lookup key is `HMAC(verified email)`, so this one function enforces the
 * email match: an id that is not under the caller's own hash is simply not
 * found. The refusals, and why each is the code it is:
 *
 *   - no VERIFIED address at all -> `invite_email_mismatch`. The caller has no
 *     address this service may match an invite to, which is the same situation as
 *     being sent one at another address, and is the refusal that tells them what
 *     to do (verify, or sign in as the invited account). `invite_not_found` would
 *     send them looking for a missing invitation instead;
 *   - the id is not under their hash -> `invite_not_found`. Distinguishing "no
 *     such invite" from "someone else's invite" would need an index from id to
 *     household, which HD-5 declares none of - and publishing one would make an
 *     invite id enumerable;
 *   - the authoritative record is gone while the index is not -> also
 *     `invite_not_found`: the two records carry INDEPENDENT TTLs, so this is an
 *     ordinary half-reclaimed pair rather than a defect;
 *   - expired -> `invite_expired` (410, not 404): the invitation existed, which
 *     is what lets a surface say so.
 */
async function resolveInviteForInvitee(args: {
  readonly sub: string;
  readonly inviteId: string;
  readonly instant: RequestInstant;
}): Promise<{
  readonly invite: StoredInvite;
  readonly inviteeEmailHmac: string;
}> {
  const { inviteId } = args;

  const email = await verifiedEmailForSub(args.sub);
  if (email === null) fail("invite_email_mismatch");

  const inviteeEmailHmac = await hashInviteEmail(email);
  const pointerRecord = await getItem(
    inviteeInviteKey(inviteeEmailHmac, inviteId),
  );
  const pointer =
    pointerRecord === undefined ? null : inviteePointerFromRecord(pointerRecord);
  if (pointer === null) fail("invite_not_found");

  const record = await getItem(
    householdInviteKey(pointer.householdId, pointer.inviteId),
  );
  const invite = record === undefined ? null : storedInviteFromRecord(record);
  if (invite === null) fail("invite_not_found");

  // The authoritative record's own statement about whose address it was written
  // for. Compared in constant time, and a disagreement means the index points at
  // an invite that is not this caller's.
  if (!inviteEmailHashesMatch(invite.inviteeEmailHmac, inviteeEmailHmac)) {
    fail("invite_email_mismatch");
  }
  if (invite.expiresAtEpochSeconds <= Math.floor(args.instant.epochMs / 1000)) {
    fail("invite_expired");
  }

  return { invite, inviteeEmailHmac };
}

/**
 * The id must be UUID-shaped BEFORE it becomes half of a key. A malformed one is
 * an UNSTATED `malformed_request` rather than `invite_not_found`: the request
 * could not be read, and saying "no such invitation" about a value that is not
 * an invitation id would be a claim about storage this service never made.
 */
function requireInviteId(inviteId: string | undefined): string {
  if (inviteId === undefined || !isUuidShaped(inviteId)) {
    failUnstated("malformed_request");
  }
  return inviteId;
}

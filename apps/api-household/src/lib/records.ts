import {
  HOUSEHOLD_STATUSES,
  MEMBER_REMOVAL_REASONS,
  MEMBER_STATUSES,
  type Household,
  type HouseholdStatus,
  type Invite,
  type Member,
  type MemberRemovalReason,
  type MemberStatus,
} from "@nixus/shared";

import { isoFromEpochSeconds } from "./clock.ts";
import { failUnstated } from "./errors.ts";
import { logHouseholdAnomaly } from "./logging.ts";
import {
  EXPIRES_AT_ATTRIBUTE,
  OBJECTS_CLEANED_ATTRIBUTE,
  VERSION_ATTRIBUTE,
  isUuidShaped,
} from "./table.ts";

/*
 * Stored record -> wire shape, and the only place that knows the two agree.
 *
 * Every reader here is strict and every failure is an UNSTATED `unavailable`
 * rather than a household answer: the single writer of this table is this
 * service (HD-5), so a record that does not parse is a defect of ours, and
 * answering "you have no household" or "you are not a member" would turn our bug
 * into a claim about the user's membership. It is logged as an anomaly so the
 * 503 is not the only trace (HD-12 allows the `sub` and the `hid`, nothing else).
 */

export interface RecordContext {
  readonly requestId: string;
  readonly sub: string;
  readonly householdId: string;
}

function reject(context: RecordContext): never {
  logHouseholdAnomaly({
    request_id: context.requestId,
    anomaly: "malformed_record",
    sub: context.sub,
    household_id: context.householdId,
  });
  failUnstated("unavailable");
}

function readString(
  item: Record<string, unknown>,
  name: string,
  context: RecordContext,
): string {
  const value = item[name];
  if (typeof value !== "string" || value.length === 0) reject(context);
  return value;
}

/** Absent and stored-`null` are the same thing: the member is unset (contract: `null`). */
function readNullableString(
  item: Record<string, unknown>,
  name: string,
  context: RecordContext,
): string | null {
  const value = item[name];
  if (value === undefined || value === null) return null;
  if (typeof value !== "string" || value.length === 0) reject(context);
  return value;
}

function readPositiveInteger(
  item: Record<string, unknown>,
  name: string,
  context: RecordContext,
): number {
  const value = item[name];
  if (typeof value !== "number" || !Number.isInteger(value) || value <= 0) {
    reject(context);
  }
  return value;
}

function readMember<T extends string>(
  value: string | null,
  allowed: readonly T[],
  context: RecordContext,
): T {
  if (value === null || !(allowed as readonly string[]).includes(value)) {
    reject(context);
  }
  return value as T;
}

export function householdFromRecord(
  item: Record<string, unknown>,
  context: RecordContext,
): Household {
  const householdId = readString(item, "household_id", context);
  // The record has to be the one that was asked for. A META under one partition
  // carrying another household's id is the shape a cross-household leak would
  // take, so it is refused rather than returned.
  if (householdId !== context.householdId) reject(context);

  return {
    household_id: householdId,
    name: readString(item, "name", context),
    status: readMember<HouseholdStatus>(
      readNullableString(item, "status", context),
      HOUSEHOLD_STATUSES,
      context,
    ),
    max_members: readPositiveInteger(item, "max_members", context),
    version: readPositiveInteger(item, VERSION_ATTRIBUTE, context),
    created_at: readString(item, "created_at", context),
  };
}

export function memberFromRecord(
  item: Record<string, unknown>,
  context: RecordContext,
): Member {
  if (readString(item, "household_id", context) !== context.householdId) {
    reject(context);
  }

  const status = readMember<MemberStatus>(
    readNullableString(item, "status", context),
    MEMBER_STATUSES,
    context,
  );
  const removalReason = readNullableString(item, "removal_reason", context);
  // The caller's membership is decided by comparing this value with their own
  // verified claim, so a record whose `member_sub` is not even sub-shaped is
  // refused rather than compared.
  const memberSub = readString(item, "member_sub", context);
  if (!isUuidShaped(memberSub)) reject(context);

  return {
    member_sub: memberSub,
    display_name: readString(item, "display_name", context),
    status,
    joined_at: readString(item, "joined_at", context),
    grace_ends_at: readNullableString(item, "grace_ends_at", context),
    removed_at: readNullableString(item, "removed_at", context),
    removal_reason:
      removalReason === null
        ? null
        : readMember<MemberRemovalReason>(
            removalReason,
            MEMBER_REMOVAL_REASONS,
            context,
          ),
  };
}

/**
 * The `objects_cleaned` marker of a `removed` tombstone, or `null` when it is not
 * there (Story 37.1 review finding).
 *
 * LENIENT like the invite reader and unlike every membership reader: this is an
 * operational marker about storage, not a membership claim, so a value this build
 * cannot read means "treat the cleanup as unproven" - which costs one extra
 * idempotent cleanup - rather than refusing the request.
 */
export function objectsCleanedFromRecord(
  item: Record<string, unknown>,
): string | null {
  const value = item[OBJECTS_CLEANED_ATTRIBUTE];
  return typeof value === "string" && value.length > 0 ? value : null;
}

/**
 * The `household_id` a `USER#<sub>/MEMBERSHIP` record points at.
 *
 * `null` for a record that does not parse, so the caller can log the pointer as
 * DANGLING - a different anomaly from a malformed household record, and the one
 * that says the membership transaction left a user pointing at nothing.
 */
export function householdIdFromMembershipRecord(
  item: Record<string, unknown>,
): string | null {
  const value = item.household_id;
  return typeof value === "string" && value.length > 0 ? value : null;
}

/* ------------------------------------------------------------------------- *
 * Invites
 * ------------------------------------------------------------------------- */

/**
 * An invite as it is STORED. Deliberately a different shape from the contract's
 * `Invite`:
 *
 *   - it carries `inviter_sub` and the invitee's email HMAC, neither of which
 *     ever crosses the wire;
 *   - it carries NO address, because none is stored. NFR-5 permits "invite email
 *     as a keyed hash" and HD-5 says stored and looked up only as an HMAC, so
 *     the contract's nullable `Invite.email` is always `null` from this service;
 *   - `expires_at` is epoch SECONDS, the form DynamoDB's TTL honours, and
 *     becomes RFC 3339 only when the wire shape is built.
 *
 * It carries no household NAME and no inviter DISPLAY NAME either: both are read
 * from the household's own records at read time rather than copied in at write
 * time, so a renamed household or a renamed member cannot leave a stale name in
 * a pending invite.
 */
export interface StoredInvite {
  readonly inviteId: string;
  readonly householdId: string;
  readonly inviteeEmailHmac: string;
  readonly inviterSub: string;
  readonly createdAt: string;
  readonly expiresAtEpochSeconds: number;
}

/** The pending invite status, and the only one this build writes or accepts. */
export const INVITE_PENDING_STATUS = "pending";

/**
 * LENIENT, unlike every reader above, and returns `null` instead of refusing the
 * request.
 *
 * An invite is one entry in a list the caller did not ask for by id - the pending
 * list of `GET /me` - and the two records backing it have INDEPENDENT TTLs, so a
 * half-expired pair is an ordinary state rather than a defect. Answering 503 for
 * a user whose real question was "am I in a household" would turn a reclaimed
 * invite into an outage.
 */
export function storedInviteFromRecord(
  item: Record<string, unknown>,
): StoredInvite | null {
  const text = (name: string): string | null => {
    const value = item[name];
    return typeof value === "string" && value.length > 0 ? value : null;
  };

  const inviteId = text("invite_id");
  const householdId = text("household_id");
  const inviteeEmailHmac = text("invitee_email_hmac");
  const inviterSub = text("inviter_sub");
  const createdAt = text("created_at");
  const expiresAt = item[EXPIRES_AT_ATTRIBUTE];

  if (text("status") !== INVITE_PENDING_STATUS) return null;
  if (inviteId === null || !isUuidShaped(inviteId)) return null;
  if (householdId === null || !isUuidShaped(householdId)) return null;
  if (inviterSub === null || !isUuidShaped(inviterSub)) return null;
  if (inviteeEmailHmac === null || createdAt === null) return null;
  if (typeof expiresAt !== "number" || !Number.isFinite(expiresAt)) return null;

  return {
    inviteId,
    householdId,
    inviteeEmailHmac,
    inviterSub,
    createdAt,
    expiresAtEpochSeconds: expiresAt,
  };
}

/**
 * The `INVITEE#<hmac>/INVITE#<iid>` index record: which household's invite a
 * hashed address has. It holds no more than that on purpose - the authoritative
 * record is the one in the household partition, and a second copy of the
 * invite's own fields would be a second thing to keep true.
 */
export function inviteePointerFromRecord(
  item: Record<string, unknown>,
): { readonly householdId: string; readonly inviteId: string } | null {
  const householdId = item.household_id;
  const inviteId = item.invite_id;

  if (typeof householdId !== "string" || !isUuidShaped(householdId)) return null;
  if (typeof inviteId !== "string" || !isUuidShaped(inviteId)) return null;
  return { householdId, inviteId };
}

/**
 * The wire shape (contract: `Invite`). `email` is `null` for every caller,
 * including a member of the inviting household: no address is stored, so there
 * is none to return. The inviter's own surface shows the address it just typed
 * from its own state.
 */
export function inviteWire(args: {
  readonly invite: StoredInvite;
  readonly householdName: string;
  readonly inviterDisplayName: string;
}): Invite {
  return {
    invite_id: args.invite.inviteId,
    household_id: args.invite.householdId,
    household_name: args.householdName,
    inviter_display_name: args.inviterDisplayName,
    email: null,
    created_at: args.invite.createdAt,
    expires_at: isoFromEpochSeconds(args.invite.expiresAtEpochSeconds),
  };
}

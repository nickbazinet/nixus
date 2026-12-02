import type { Invite } from "@nixus/shared";

import { type RequestInstant } from "./clock.ts";
import { verifiedEmailForSub } from "./cognito.ts";
import { hashInviteEmail } from "./invite-email.ts";
import { logHouseholdAnomaly } from "./logging.ts";
import {
  inviteWire,
  inviteePointerFromRecord,
  storedInviteFromRecord,
  type StoredInvite,
} from "./records.ts";
import { readHouseholdRecords, readInviteeInviteRecords } from "./table.ts";

/*
 * `HouseholdMe.pending_invites` - "which households have invited ME" (FR-6).
 *
 * The chain is: verified email from `AdminGetUser(sub)` -> HMAC -> the
 * `INVITEE#<hmac>` partition -> each invite's own household. Nothing in it is
 * client-supplied, so an invite can only ever be shown to an account Cognito
 * says owns the address it was written for.
 *
 * Two properties of this module are deliberate and worth stating:
 *
 *   1. It is BEST-EFFORT. A Cognito or Parameter Store failure answers "no
 *      pending invites" plus an anomaly line, never a 503. `GET /me`'s real
 *      question is "am I in a household" - the answer the desktop decides whether
 *      to make a local copy on (HD-10) - and letting an invite lookup fail that
 *      would turn a Cognito blip into a household outage (NFR-8). The cost is
 *      that an invitee may briefly see no invitation, which the anomaly line
 *      makes visible to an operator.
 *   2. The household NAME and the inviter's DISPLAY NAME are read from the
 *      household's own records, never copied into the invite at write time. A
 *      household renamed after inviting therefore shows its current name, and a
 *      pending invite can never display a name that is no longer true.
 */

/**
 * Resolved for a caller in NO household only.
 *
 * A member cannot accept an invitation - `already_in_household` refuses it - so
 * resolving one for them would mean an `AdminGetUser` and a Parameter Store read
 * on every member's app load, for a list no surface can act on.
 */
export async function resolvePendingInvites(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly instant: RequestInstant;
}): Promise<readonly Invite[]> {
  try {
    return await readPendingInvites(args);
  } catch {
    // Nothing about the error is recorded beyond the anomaly NAME: an exception
    // message from Cognito or Parameter Store can carry an email address or a
    // parameter path (NFR-5).
    logHouseholdAnomaly({
      request_id: args.requestId,
      anomaly: "invite_lookup_unavailable",
      sub: args.sub,
    });
    return [];
  }
}

async function readPendingInvites(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly instant: RequestInstant;
}): Promise<readonly Invite[]> {
  const email = await verifiedEmailForSub(args.sub);
  // No verified address is not a failure: it is an account that cannot be the
  // target of an invitation yet.
  if (email === null) return [];

  const records = await readInviteeInviteRecords(await hashInviteEmail(email));
  const pointers = records
    .map((record) => inviteePointerFromRecord(record))
    .filter(
      (pointer): pointer is { householdId: string; inviteId: string } =>
        pointer !== null,
    );

  const nowSeconds = Math.floor(args.instant.epochMs / 1000);
  const invites: Invite[] = [];

  // One query per DISTINCT household rather than three `GetItem`s per invite: the
  // household name, the inviter's row and the invite itself all come from the
  // same partition, and reading them together means a pending invite cannot
  // describe a household at two different moments.
  for (const householdId of new Set(pointers.map((p) => p.householdId))) {
    const wanted = new Set(
      pointers
        .filter((pointer) => pointer.householdId === householdId)
        .map((pointer) => pointer.inviteId),
    );
    invites.push(
      ...(await invitesOfHousehold({ householdId, wanted, nowSeconds })),
    );
  }

  // Soonest to expire first, so a surface showing one shows the urgent one. The
  // invite id breaks a tie, keeping the order total between reads.
  return invites.sort(
    (left, right) =>
      left.expires_at.localeCompare(right.expires_at) ||
      left.invite_id.localeCompare(right.invite_id),
  );
}

async function invitesOfHousehold(args: {
  readonly householdId: string;
  readonly wanted: ReadonlySet<string>;
  readonly nowSeconds: number;
}): Promise<Invite[]> {
  const records = await readHouseholdRecords(args.householdId);

  const meta = records.find((record) => record.kind === "meta")?.item;
  const householdName = meta?.name;
  const householdStatus = meta?.status;
  // An archived household issues no further membership (HD-9), and a `META` this
  // build cannot read is not a household an invitee should be offered. Dropped
  // from the LIST rather than refused: one unreadable entry must not cost the
  // caller the answer they asked for.
  if (typeof householdName !== "string" || householdStatus !== "active") {
    return [];
  }

  const invites: StoredInvite[] = records
    .filter((record) => record.kind === "invite")
    .map((record) => storedInviteFromRecord(record.item))
    .filter((invite): invite is StoredInvite => invite !== null)
    .filter((invite) => args.wanted.has(invite.inviteId))
    // The TTL reclaims storage "within a few days"; this comparison is the expiry
    // check, so a reclaimable invite is never offered.
    .filter((invite) => invite.expiresAtEpochSeconds > args.nowSeconds);

  return invites.flatMap((invite) => {
    const inviter = records.find(
      (record) =>
        record.kind === "member" &&
        record.item.member_sub === invite.inviterSub,
    )?.item;
    const inviterDisplayName = inviter?.display_name;
    // An invite whose inviter has left shows no name rather than an empty one.
    if (typeof inviterDisplayName !== "string") return [];

    return [inviteWire({ invite, householdName, inviterDisplayName })];
  });
}

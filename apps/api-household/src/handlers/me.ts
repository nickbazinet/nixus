import type { HouseholdMe, HouseholdMembership, Member } from "@nixus/shared";

import { fail, failUnstated } from "../lib/errors.ts";
import { logHouseholdAnomaly } from "../lib/logging.ts";
import {
  householdFromRecord,
  householdIdFromMembershipRecord,
  memberFromRecord,
  type RecordContext,
} from "../lib/records.ts";
import {
  getItem,
  membershipKey,
  readHouseholdRecords,
} from "../lib/table.ts";

/*
 * `GET /v1/household/me` - HD-5's "who am I in a household", and the one question
 * the desktop asks on load.
 *
 * `USER#<sub>/MEMBERSHIP` is AUTHORITATIVE. It is created with
 * `attribute_not_exists` by the create/accept transaction and deleted by the
 * leave/removal transaction (HD-5, HD-9), so its presence is the membership
 * fact and nothing else is consulted to establish it:
 *
 *   - absent            -> `{ membership: null, pending_invites: [] }`, HTTP 200.
 *                          Belonging to no household is an ordinary state, never
 *                          an error (contract: HouseholdMe).
 *   - present, active or grace member -> the membership.
 *   - present, own MEMBER# row `removed` -> `not_member` (403). The removal
 *                          transaction should have deleted the pointer, so this
 *                          is a partially applied removal; answering
 *                          `not_member` is also exactly the signal HD-10 turns
 *                          into a local copy, which is what the user needs.
 *   - present, META or own MEMBER# row missing -> a dangling pointer, which is a
 *                          defect of this service as the table's single writer.
 *                          It is an UNSTATED `unavailable` plus an anomaly line,
 *                          never "you have no household": a membership claim
 *                          built on our own broken record would be a lie the
 *                          desktop acts on.
 *
 * `pending_invites` is always empty in this story. Resolving it needs the
 * invitee's verified address from `cognito-idp:AdminGetUser` and the invite HMAC
 * key (HD-5), both of which are Story 36.4's acceptance criteria - so the Lambda
 * deliberately holds neither grant yet, rather than being granted ahead of use.
 */

export async function handleMe(args: {
  readonly sub: string;
  readonly requestId: string;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;

  const pointer = await getItem(membershipKey(sub));
  if (pointer === undefined) {
    return { membership: null, pending_invites: [] };
  }

  const householdId = householdIdFromMembershipRecord(pointer);
  if (householdId === null) {
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "dangling_membership",
      sub,
    });
    failUnstated("unavailable");
  }

  return {
    membership: await readMembership({ sub, requestId, householdId }),
    pending_invites: [],
  };
}

async function readMembership(
  context: RecordContext,
): Promise<HouseholdMembership> {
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

  const household = householdFromRecord(metaRecord.item, context);
  // Ordered by `joined_at` ascending, as the contract states. The sort is on the
  // RFC 3339 UTC string, which orders lexicographically exactly as it orders
  // chronologically; the `member_sub` tie-break keeps the order total, so two
  // members who joined in the same millisecond cannot swap places between reads.
  const members: Member[] = memberRecords
    .map((record) => memberFromRecord(record.item, context))
    .sort(
      (left, right) =>
        left.joined_at.localeCompare(right.joined_at) ||
        left.member_sub.localeCompare(right.member_sub),
    );

  const caller = members.find((member) => member.member_sub === sub);
  if (caller === undefined) {
    logHouseholdAnomaly({
      request_id: requestId,
      anomaly: "dangling_membership",
      sub,
      household_id: householdId,
    });
    failUnstated("unavailable");
  }
  if (caller.status === "removed") {
    fail("not_member");
  }

  return {
    household,
    // The caller's own sub INDEXES `members` rather than repeating their row, so
    // the response has no way to describe one member two ways (contract).
    member_sub: sub,
    members,
  };
}

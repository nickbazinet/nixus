import type { HouseholdMe } from "@nixus/shared";

import { requestInstant } from "../lib/clock.ts";
import { failUnstated } from "../lib/errors.ts";
import {
  membershipWire,
  readHouseholdSnapshot,
  requireMembership,
  requireMembershipContext,
  requireWritableMembership,
} from "../lib/membership.ts";
import { removeMember } from "../lib/removal.ts";
import { isUuidShaped } from "../lib/table.ts";

/*
 * `POST /v1/household/leave` and `DELETE /v1/household/members/{member_sub}`
 * (FR-38, FR-39, FR-40).
 *
 * Both are the SAME operation - `lib/removal.ts` - with a different `reason` and
 * a different person in the target position. Everything that makes removal
 * correct (one transaction, then object cleanup, idempotent on re-run, archive
 * when nobody live is left) lives there; these two functions decide only WHO may
 * remove WHOM, which is the part that differs:
 *
 *   - leaving is always yours to do. An `active` member and a `grace` member may
 *     both leave, and no entitlement is read: a plan is required to JOIN a
 *     household (FR-2), and making one required to get out would trap a lapsed
 *     member in a household they are trying to leave.
 *   - removing the OTHER member needs a writable membership. A `grace` member is
 *     refused `household_read_only`, because the alternative is that somebody
 *     whose own plan lapsed can evict the member who is still paying - and HD-9's
 *     grace week exists to protect the paying partner, not to arm the lapsed one.
 *   - removing YOURSELF through the DELETE route is refused outright. `/leave` is
 *     that operation, and one path per outcome is what keeps the audit trail
 *     honest: `removed_by_member` must never record a departure the member chose.
 */

/** `/members/{member_sub}` - the second path parameter this service declares. */
export const MEMBER_SUB_PATH_PARAMETER = "member_sub";

/**
 * `POST /v1/household/leave`.
 *
 * Answers `{ membership: null }`, which is the same body `GET /me` answers for
 * someone in no household - so the desktop needs no second shape, and the
 * response IS the `not_member` state HD-10 converts into a local copy.
 */
export async function handleLeaveHousehold(args: {
  readonly sub: string;
  readonly requestId: string;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  const instant = requestInstant();

  const context = await requireMembershipContext({ sub, requestId });
  const snapshot = await readHouseholdSnapshot(context, instant);
  // `requireMembership`, NOT `requireWritableMembership`: a `grace` member is
  // explicitly allowed to leave (the story's first acceptance criterion), and an
  // `archived` household is one nobody should be left pointing at.
  requireMembership(snapshot, context);

  await removeMember({
    context,
    snapshot,
    targetSub: sub,
    reason: "left",
    instant,
  });

  return {
    // No membership, because there is none: the pointer was deleted by the
    // transaction that just committed.
    membership: null,
    // Deliberately NOT resolved here, unlike `GET /me` for a non-member. The
    // departing device's next action is HD-10's local copy, not accepting an
    // invitation, and resolving the list would mean an AdminGetUser plus a
    // Parameter Store read on the one request that must not fail for an
    // unrelated reason. The next `GET /me` answers it.
    pending_invites: [],
  };
}

/**
 * `DELETE /v1/household/members/{member_sub}` - the other member is removed
 * (FR-38, `reason: removed_by_member`).
 *
 * Answers the ACTOR's own `HouseholdMe`: they are still a member, and the roster
 * they get back already shows the departed member's tombstone, which is what
 * Story 37.3's one-time note is rendered from.
 */
export async function handleRemoveMember(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly memberSub: string | undefined;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  const memberSub = requireMemberSub(args.memberSub);
  const instant = requestInstant();

  // Refused BEFORE any storage is read: this route does not remove the caller
  // under any circumstances, so the request is not one it can answer. UNSTATED
  // `malformed_request` rather than a stated code, because the closed union
  // (HD-12) has no member for "use the other route" - and `not_member` would be
  // false about a caller who is one, while `household_unsupported_operation` is
  // client-only and cannot reach the wire.
  if (memberSub === sub) failUnstated("malformed_request");

  const context = await requireMembershipContext({ sub, requestId });
  const snapshot = await readHouseholdSnapshot(context, instant);
  // The actor must be able to CHANGE this household: `grace` is refused
  // `household_read_only` and an `archived` household refuses everyone.
  requireWritableMembership(snapshot, context);

  const outcome = await removeMember({
    context,
    snapshot,
    targetSub: memberSub,
    reason: "removed_by_member",
    instant,
  });

  return {
    membership: membershipWire(outcome.snapshot, sub),
    pending_invites: [],
  };
}

/**
 * The target must be sub-shaped BEFORE it becomes half of a key. UNSTATED
 * `malformed_request`, for the reason the invite id is: saying `not_member` about
 * a value that is not an identity would be a claim about membership this service
 * never looked up.
 */
function requireMemberSub(memberSub: string | undefined): string {
  if (memberSub === undefined || !isUuidShaped(memberSub)) {
    failUnstated("malformed_request");
  }
  return memberSub;
}

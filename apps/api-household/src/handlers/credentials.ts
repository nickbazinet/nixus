import type { CredentialsResponse, HouseholdAccess } from "@nixus/shared";

import { requestInstant } from "../lib/clock.ts";
import { requireHouseholdCapability } from "../lib/entitlement.ts";
import { fail } from "../lib/errors.ts";
import {
  readHouseholdSnapshot,
  requireMembership,
  requireMembershipContext,
} from "../lib/membership.ts";
import {
  householdObjectBucket,
  householdPrefix,
} from "../lib/objects.ts";
import { assumeHouseholdMemberRole } from "../lib/sts.ts";

/*
 * `POST /v1/household/credentials` - HD-3's broker, and the only route of this
 * service that hands back a secret.
 *
 * The ORDER of the three decisions below is the whole correctness argument, and
 * it is not the order the other handlers use:
 *
 *   1. MEMBERSHIP first. A caller with no membership pointer, or whose own
 *      `MEMBER#` row is a `removed` tombstone, is refused `not_member` - which is
 *      exactly the signal HD-10 turns into "copy the household dataset locally
 *      and delete it". If the entitlement were read first, a member who was
 *      removed AND whose plan lapsed would be told `premium_required`, and their
 *      device would keep retrying a household it no longer belongs to instead of
 *      making the local copy. The order is therefore a data-preservation rule,
 *      not a preference.
 *   2. The member's STATUS decides the access level. `grace` is read-only
 *      (HD-9) and the response says so, so the desktop can block writes at
 *      `ActiveDataset::write` rather than capturing changes into a log that can
 *      never be published.
 *   3. The ENTITLEMENT gate (HD-4) applies to an `active` member only. A `grace`
 *      member has by definition lost the capability - that is what put them in
 *      grace - so reading it here would refuse the very caller FR-41's read-only
 *      week exists to protect. For an `active` member the canonical billing read
 *      is still required and still fail-closed (`premium_required`).
 *
 * Nothing reaches STS until all three have passed: the acceptance criterion is
 * "no STS call is made", and `credentials.test.ts` asserts it against the
 * client's own call recorder.
 */

export async function handleCredentials(args: {
  readonly sub: string;
  readonly requestId: string;
}): Promise<CredentialsResponse> {
  const { sub, requestId } = args;
  const instant = requestInstant();

  const context = await requireMembershipContext({ sub, requestId });
  const snapshot = await readHouseholdSnapshot(context, instant);
  const member = requireMembership(snapshot, context);

  // `archived` is terminal (contract): the last member was removed, no further
  // credentials are ever issued for it, and the household's log and snapshots
  // are kept rather than deleted. `not_member` rather than
  // `household_read_only`, for the reason the ordering above gives: the caller's
  // device must make its local copy, and a read-only grant on a household
  // nobody belongs to would leave it syncing against a dead prefix for ever.
  if (snapshot.household.status !== "active") fail("not_member");

  // HD-9's grace window has an END, and until now nothing enforced it (36.5
  // review finding). A `grace` member whose `grace_ends_at` has passed is a
  // member the lifecycle should already have removed - a missed EventBridge
  // event or a sweep that has not run yet - and keeping their read access alive
  // in the meantime means the window is only as long as the sweep's latency.
  // `not_member`, not `household_read_only`: the member is past the point of
  // return, and `not_member` is the signal that makes their device keep a local
  // copy (HD-10) instead of waiting for a week that is already over.
  if (
    member.status === "grace" &&
    member.grace_ends_at !== null &&
    Date.parse(member.grace_ends_at) <= instant.epochMs
  ) {
    fail("not_member");
  }

  // ACTIVE is the only status that gets write access, stated positively rather
  // than as "not grace" (36.5 review finding): a status added to the contract
  // later would otherwise inherit `read_write` by default, which is the wrong
  // direction for a fail-closed boundary. `removed` never reaches here.
  const access: HouseholdAccess =
    member.status === "active" ? "read_write" : "read_only";

  if (access === "read_write") {
    await requireHouseholdCapability(sub);
  }

  const session = await assumeHouseholdMemberRole({
    householdId: context.householdId,
    memberSub: sub,
    access,
    instant,
  });

  return {
    access,
    access_key_id: session.accessKeyId,
    secret_access_key: session.secretAccessKey,
    session_token: session.sessionToken,
    expires_at: session.expiresAt,
    bucket: householdObjectBucket(),
    region: objectRegion(),
    // AUTHORITATIVE (contract): the desktop builds every object key under this
    // string instead of composing `hh/<hid>/` itself, so one server-side change
    // of layout cannot leave a client writing outside what the session policy
    // allows.
    prefix: householdPrefix(context.householdId),
  };
}

/**
 * The bucket's Region, from the execution environment the Lambda runs in rather
 * than from a template parameter.
 *
 * The bucket belongs to `nixus-sync` in this same Region (HD-3: one bucket), and
 * `AWS_REGION` is set by the Lambda runtime itself - so there is no second place
 * for it to be wrong, and no deploy that can tell a device to address the bucket
 * in a Region the brokered session was not signed for.
 */
function objectRegion(): string {
  const region = process.env.AWS_REGION ?? process.env.AWS_DEFAULT_REGION;
  if (!region) {
    throw new Error("AWS_REGION is not configured");
  }
  return region;
}

import { randomUUID } from "node:crypto";
import type { HouseholdMe } from "@nixus/shared";

import {
  parseCreateHouseholdBody,
  parseRenameHouseholdBody,
} from "../lib/body.ts";
import { requestInstant } from "../lib/clock.ts";
import { requireHouseholdCapability } from "../lib/entitlement.ts";
import { fail, failUnstated } from "../lib/errors.ts";
import {
  failFromHouseholdConflict,
  membershipWire,
  metaGuardAndBump,
  newEventRecord,
  newMemberRecord,
  newMembershipPointerRecord,
  newMetaRecord,
  readHouseholdSnapshot,
  requireMembershipContext,
  requireWritableMembership,
} from "../lib/membership.ts";
import { putHouseholdOwnerPin } from "../lib/objects.ts";
import {
  householdFromRecord,
  memberFromRecord,
  type RecordContext,
} from "../lib/records.ts";
import {
  cancelledConditionIndexes,
  getItem,
  membershipKey,
  tableName,
  transactWrite,
} from "../lib/table.ts";

/*
 * `POST /v1/household` and `PATCH /v1/household` - forming a household, and
 * renaming one (FR-5, FR-2, HD-5).
 *
 * Both answer the contract's `HouseholdMe`, which is also what `GET /me`
 * answers: the desktop then has ONE response shape to parse for every household
 * call, and no route invents a body of its own.
 */

const CREATE_MEMBERSHIP_ITEM_INDEX = 2;

/**
 * Create.
 *
 * The order is deliberate and is the whole correctness argument:
 *
 *   1. the entitlement is read through the canonical billing path. A caller
 *      without the capability is refused with NOTHING written anywhere (FR-2);
 *   2. the owner pin is written to object storage, create-only. If it fails, the
 *      table is still untouched - no household exists that cannot sync. The
 *      reverse order would leave a household whose prefix no device can use;
 *   3. ONE `TransactWriteItems` writes `META`, the caller's `MEMBER#`, the
 *      `USER#<sub>/MEMBERSHIP` pointer and an `EVENT#`. All four or none.
 *
 * An orphan pin - written, then a cancelled transaction - is inert: its key is a
 * freshly generated UUIDv4 that no client has ever been told, and the pin's only
 * content is derived from that id.
 */
export async function handleCreateHousehold(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly body: string | null;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  const { name, displayName } = parseCreateHouseholdBody(args.body);

  await requireHouseholdCapability(sub);

  // Refused BEFORE the pin is written: a caller who already belongs to a
  // household would otherwise leave an object behind on every attempt. The
  // transaction's `attribute_not_exists` below remains the authority - this is
  // the cheap, non-authoritative read that keeps the common case clean.
  if ((await getItem(membershipKey(sub))) !== undefined) {
    fail("already_in_household");
  }

  // Server-generated, never client-supplied (HD-5): a client-chosen id could
  // name an existing household, and the pin below is what would then be fought
  // over.
  const householdId = randomUUID();
  const instant = requestInstant();

  await putHouseholdOwnerPin(householdId);

  const meta = newMetaRecord({ householdId, name, instant });
  const member = newMemberRecord({
    householdId,
    memberSub: sub,
    displayName,
    instant,
  });

  try {
    await transactWrite([
      {
        Put: {
          TableName: tableName(),
          Item: meta,
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      {
        Put: {
          TableName: tableName(),
          Item: member,
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      {
        // HD-5's one-household-per-user rule, as a storage condition rather than
        // a check: two creates racing from the same account cannot both commit.
        Put: {
          TableName: tableName(),
          Item: newMembershipPointerRecord({ sub, householdId, instant }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
      {
        Put: {
          TableName: tableName(),
          Item: newEventRecord({
            householdId,
            eventId: randomUUID(),
            action: "household_created",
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

    // POSITIONAL, against the array above. The membership pointer is the only
    // cancellation a caller can cause; the other three name a freshly generated
    // id that cannot already exist, so they are a server-side contradiction
    // rather than something the caller can fix.
    if (cancelled.includes(CREATE_MEMBERSHIP_ITEM_INDEX)) {
      fail("already_in_household");
    }
    failUnstated("unavailable");
  }

  const context: RecordContext = { requestId, sub, householdId };
  return {
    // Built from the records just written rather than re-read: they are the whole
    // household, a second read could only show a state a concurrent request
    // created, and the readers are the same ones `GET /me` uses - so a record
    // this service writes but could not read back fails here, loudly.
    membership: {
      household: householdFromRecord(meta, context),
      member_sub: sub,
      members: [memberFromRecord(member, context)],
    },
    // A brand-new household's creator has no invite to act on: they are in a
    // household, and invites are resolved for non-members only.
    pending_invites: [],
  };
}

/**
 * Rename, member-only. Story 36.10 needs it; it is implemented here because the
 * transaction and its `META` guard already exist, and a second implementation of
 * that guard is exactly what this module exists to prevent.
 *
 * No entitlement check, on purpose: FR-2 names creating, inviting, accepting and
 * obtaining data access. A member whose plan lapsed is read-only through
 * `grace`, which `requireWritableMembership` already refuses - adding a
 * capability read would refuse the same caller with a different, wronger reason.
 */
export async function handleRenameHousehold(args: {
  readonly sub: string;
  readonly requestId: string;
  readonly body: string | null;
}): Promise<HouseholdMe> {
  const { sub, requestId } = args;
  const { name } = parseRenameHouseholdBody(args.body);
  const instant = requestInstant();

  const context = await requireMembershipContext({ sub, requestId });
  const snapshot = await readHouseholdSnapshot(context, instant);
  requireWritableMembership(snapshot, context);

  try {
    await transactWrite([
      metaGuardAndBump({
        householdId: context.householdId,
        version: snapshot.household.version,
        maxMembers: snapshot.household.max_members,
        name,
      }),
      {
        Put: {
          TableName: tableName(),
          Item: newEventRecord({
            householdId: context.householdId,
            eventId: randomUUID(),
            action: "household_renamed",
            actorSub: sub,
            instant,
          }),
          ConditionExpression: "attribute_not_exists(pk)",
        },
      },
    ]);
  } catch (error: unknown) {
    if (cancelledConditionIndexes(error) === null) throw error;
    await failFromHouseholdConflict({ context, instant, intent: "rename" });
  }

  return {
    membership: membershipWire(
      await readHouseholdSnapshot(context, instant),
      sub,
    ),
    pending_invites: [],
  };
}

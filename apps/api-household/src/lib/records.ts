import {
  HOUSEHOLD_STATUSES,
  MEMBER_REMOVAL_REASONS,
  MEMBER_STATUSES,
  type Household,
  type HouseholdStatus,
  type Member,
  type MemberRemovalReason,
  type MemberStatus,
} from "@nixus/shared";

import { failUnstated } from "./errors.ts";
import { logHouseholdAnomaly } from "./logging.ts";
import { VERSION_ATTRIBUTE, isUuidShaped } from "./table.ts";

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

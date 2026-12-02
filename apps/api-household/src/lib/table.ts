import { DynamoDBClient } from "@aws-sdk/client-dynamodb";
import {
  DynamoDBDocumentClient,
  GetCommand,
  QueryCommand,
} from "@aws-sdk/lib-dynamodb";

import { failUnstated } from "./errors.ts";

/*
 * THE storage boundary for the household table (HD-5). Key composition lives here
 * and nowhere else: no handler spells `HOUSEHOLD#`, `MEMBER#`, `INVITE#`,
 * `EVENT#`, `USER#`, `INVITEE#`, `META` or `MEMBERSHIP` itself, and
 * src/iam-isolation.test.ts asserts that this is the only runtime module that
 * does. A caller never sees a raw sort key either: `readHouseholdRecords`
 * classifies every item it returns, so "which kind of record is this" is also
 * answered here.
 *
 * The HD-5 layout, which is this table's whole schema:
 *
 *   HOUSEHOLD#<hid> / META               name, max_members, status, version
 *   HOUSEHOLD#<hid> / MEMBER#<sub>       display name, joined_at, status, grace
 *   HOUSEHOLD#<hid> / INVITE#<iid>       inviter, expiry (TTL), status   (36.4)
 *   HOUSEHOLD#<hid> / EVENT#<ts>#<id>    membership audit, no PII        (36.4)
 *   USER#<sub>      / MEMBERSHIP         household_id; one household per user
 *   INVITEE#<hmac>  / INVITE#<iid>       invite lookup by hashed email   (36.4)
 *
 * Every record also carries `household_id`, and every member-scoped record
 * `member_sub`, as ATTRIBUTES. That is deliberate rather than redundant: a reader
 * then needs no key parsing at all, so a key prefix cannot leak out of this
 * module into a handler that re-derives it slightly differently.
 */

export const HOUSEHOLD_PARTITION_KEY_PREFIX = "HOUSEHOLD#";
export const USER_PARTITION_KEY_PREFIX = "USER#";
export const INVITEE_PARTITION_KEY_PREFIX = "INVITEE#";

export const META_SORT_KEY = "META";
export const MEMBERSHIP_SORT_KEY = "MEMBERSHIP";
export const MEMBER_SORT_KEY_PREFIX = "MEMBER#";
export const INVITE_SORT_KEY_PREFIX = "INVITE#";
export const EVENT_SORT_KEY_PREFIX = "EVENT#";

/** `META.version`, the condition every membership transaction carries (HD-5). */
export const VERSION_ATTRIBUTE = "version";
/** The table's TTL attribute, carried by the INVITE# records only (HD-5). */
export const EXPIRES_AT_ATTRIBUTE = "expires_at";

/**
 * The claim must look like a Cognito `sub`, and a household id like the
 * server-generated UUIDv4 it is, BEFORE either becomes half of a key.
 *
 * The 8-4-4-4-12 hex SHAPE only, deliberately not RFC 4122 version/variant bits:
 * this pool issues subs such as `…-7055-4c26-…`, whose variant nibble is outside
 * `[89ab]`, so a stricter pattern refuses every real user. Copied verbatim from
 * apps/api-account/src/lib/table.ts and apps/api-billing/src/lib/table.ts, which
 * authorize against the same pool.
 */
export const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function isUuidShaped(value: string): boolean {
  return UUID_PATTERN.test(value);
}

/** `HMAC-SHA256(key, lower(trim(email)))`, lower-case hex (HD-5). */
const EMAIL_HMAC_PATTERN = /^[0-9a-f]{64}$/;

/** RFC 3339 UTC to the millisecond, which is what an `EVENT#` sort key sorts on. */
const TIMESTAMP_PATTERN = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;

export interface TableKey {
  readonly pk: string;
  readonly sk: string;
}

export function householdPartitionKey(householdId: string): string {
  if (!isUuidShaped(householdId)) {
    // A household id that is not a UUID is not a household this service has
    // storage for, so no key is composed from it at all. It is a server-side
    // contradiction rather than something a caller can fix, and the value is
    // never echoed (HD-12).
    failUnstated("unavailable");
  }
  return `${HOUSEHOLD_PARTITION_KEY_PREFIX}${householdId}`;
}

export function userPartitionKey(sub: string): string {
  if (!isUuidShaped(sub)) {
    // Not a validation error: the identity itself is unusable, and the claim is
    // never echoed (NFR-5).
    failUnstated("unauthorized");
  }
  return `${USER_PARTITION_KEY_PREFIX}${sub}`;
}

export function inviteePartitionKey(emailHmac: string): string {
  if (!EMAIL_HMAC_PATTERN.test(emailHmac)) {
    failUnstated("unavailable");
  }
  return `${INVITEE_PARTITION_KEY_PREFIX}${emailHmac}`;
}

export function memberSortKey(memberSub: string): string {
  if (!isUuidShaped(memberSub)) {
    failUnstated("unavailable");
  }
  return `${MEMBER_SORT_KEY_PREFIX}${memberSub}`;
}

export function inviteSortKey(inviteId: string): string {
  if (!isUuidShaped(inviteId)) {
    failUnstated("unavailable");
  }
  return `${INVITE_SORT_KEY_PREFIX}${inviteId}`;
}

/**
 * `EVENT#<ts>#<id>`: the timestamp sorts the audit trail and the id breaks a tie
 * between two events written in the same millisecond, so neither half is
 * optional.
 */
export function eventSortKey(at: string, eventId: string): string {
  if (!TIMESTAMP_PATTERN.test(at) || !isUuidShaped(eventId)) {
    failUnstated("unavailable");
  }
  return `${EVENT_SORT_KEY_PREFIX}${at}#${eventId}`;
}

export function householdMetaKey(householdId: string): TableKey {
  return { pk: householdPartitionKey(householdId), sk: META_SORT_KEY };
}

export function householdMemberKey(
  householdId: string,
  memberSub: string,
): TableKey {
  return {
    pk: householdPartitionKey(householdId),
    sk: memberSortKey(memberSub),
  };
}

export function householdInviteKey(
  householdId: string,
  inviteId: string,
): TableKey {
  return {
    pk: householdPartitionKey(householdId),
    sk: inviteSortKey(inviteId),
  };
}

export function householdEventKey(
  householdId: string,
  at: string,
  eventId: string,
): TableKey {
  return {
    pk: householdPartitionKey(householdId),
    sk: eventSortKey(at, eventId),
  };
}

/** The one-household-per-user record. Created with `attribute_not_exists` (HD-5). */
export function membershipKey(sub: string): TableKey {
  return { pk: userPartitionKey(sub), sk: MEMBERSHIP_SORT_KEY };
}

export function inviteeInviteKey(
  emailHmac: string,
  inviteId: string,
): TableKey {
  return {
    pk: inviteePartitionKey(emailHmac),
    sk: inviteSortKey(inviteId),
  };
}

export function tableName(): string {
  const name = process.env.HOUSEHOLD_TABLE_NAME;
  if (!name) {
    throw new Error("HOUSEHOLD_TABLE_NAME is not configured");
  }
  return name;
}

let documentClient: DynamoDBDocumentClient | undefined;

export function getDocumentClient(): DynamoDBDocumentClient {
  if (!documentClient) {
    documentClient = DynamoDBDocumentClient.from(new DynamoDBClient({}), {
      marshallOptions: { removeUndefinedValues: true },
    });
  }
  return documentClient;
}

/** Test seam: lets a spec inject a stubbed document client without a network stack. */
export function setDocumentClientForTesting(
  client: DynamoDBDocumentClient | undefined,
): void {
  documentClient = client;
}

export async function getItem(
  key: TableKey,
): Promise<Record<string, unknown> | undefined> {
  const result = await getDocumentClient().send(
    new GetCommand({
      TableName: tableName(),
      Key: key,
      // A membership transaction that just committed and a read path that
      // immediately re-reads must not see the pre-write state: the `version` the
      // record carries is what the next conditional write depends on (HD-5).
      ConsistentRead: true,
    }),
  );
  return result.Item;
}

/**
 * What kind of record a sort key names. The classification happens here so that
 * no caller ever inspects a sort key: `unknown` is a record written by a future
 * story that this build has no reader for, and is ignored rather than guessed at.
 */
export type HouseholdRecordKind =
  | "meta"
  | "member"
  | "invite"
  | "event"
  | "unknown";

export interface ClassifiedRecord {
  readonly kind: HouseholdRecordKind;
  readonly item: Record<string, unknown>;
}

function classify(sortKey: unknown): HouseholdRecordKind {
  if (typeof sortKey !== "string") return "unknown";
  if (sortKey === META_SORT_KEY) return "meta";
  if (sortKey.startsWith(MEMBER_SORT_KEY_PREFIX)) return "member";
  if (sortKey.startsWith(INVITE_SORT_KEY_PREFIX)) return "invite";
  if (sortKey.startsWith(EVENT_SORT_KEY_PREFIX)) return "event";
  return "unknown";
}

/**
 * Every record of one household, in one request.
 *
 * ONE query rather than a `GetItem` for `META` plus a second for each member:
 * "who am I in a household" has to answer with a `META` and a member list that
 * belong to the same moment, and two reads can straddle a membership transaction
 * - which is how a client is told it is the only member of a household someone
 * just joined.
 *
 * Paginated, because a household partition also accumulates `EVENT#` audit
 * records: a single page is not a bound on a correct answer, and a silently
 * truncated page would drop a member.
 */
export async function readHouseholdRecords(
  householdId: string,
): Promise<ClassifiedRecord[]> {
  const partition = householdPartitionKey(householdId);
  const records: ClassifiedRecord[] = [];
  let startKey: Record<string, unknown> | undefined;

  do {
    const page = await getDocumentClient().send(
      new QueryCommand({
        TableName: tableName(),
        KeyConditionExpression: "pk = :pk",
        ExpressionAttributeValues: { ":pk": partition },
        ConsistentRead: true,
        ExclusiveStartKey: startKey,
      }),
    );

    for (const item of page.Items ?? []) {
      records.push({ kind: classify(item.sk), item });
    }
    startKey = page.LastEvaluatedKey;
  } while (startKey !== undefined);

  return records;
}

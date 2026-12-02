import { DynamoDBClient } from "@aws-sdk/client-dynamodb";
import {
  DynamoDBDocumentClient,
  GetCommand,
  QueryCommand,
  TransactWriteCommand,
  type TransactWriteCommandInput,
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
 *   HOUSEHOLD#<hid> / INVITE#<iid>       inviter, expiry (TTL), status
 *   HOUSEHOLD#<hid> / EVENT#<ts>#<id>    membership audit, no PII
 *   USER#<sub>      / MEMBERSHIP         household_id; one household per user
 *   USER#<sub>      / RATE#INVITE#<day>  invite creations that day (TTL)
 *   INVITEE#<hmac>  / INVITE#<iid>       invite lookup by hashed email
 *
 * Every record also carries `household_id`, and every member-scoped record
 * `member_sub`, as ATTRIBUTES. That is deliberate rather than redundant: a reader
 * then needs no key parsing at all, so a key prefix cannot leak out of this
 * module into a handler that re-derives it slightly differently.
 *
 * It is ALSO the read-only boundary onto the BILLING table's
 * `USER#<sub>/ENTITLEMENT` record - billing AD-2's sole entitlement authority and
 * billing AD-4's canonical server-side read, which HD-4 makes the household
 * gate. api-bedrock's `lib/table.ts` is the precedent: the foreign key lives
 * beside the local ones so there is still exactly ONE key composer, and
 * `lib/entitlement.ts` makes the decision without ever naming a key. This
 * service holds `dynamodb:GetItem` on that table and no write action of any kind.
 */

export const HOUSEHOLD_PARTITION_KEY_PREFIX = "HOUSEHOLD#";
export const USER_PARTITION_KEY_PREFIX = "USER#";
export const INVITEE_PARTITION_KEY_PREFIX = "INVITEE#";

export const META_SORT_KEY = "META";
export const MEMBERSHIP_SORT_KEY = "MEMBERSHIP";
export const MEMBER_SORT_KEY_PREFIX = "MEMBER#";
export const INVITE_SORT_KEY_PREFIX = "INVITE#";
export const EVENT_SORT_KEY_PREFIX = "EVENT#";
/**
 * The per-user, per-UTC-day invite-creation counter (FR-7's rate limit). It lives
 * under `USER#<sub>`, which the IAM condition already bounds, and carries the
 * table's TTL attribute so a counter cleans itself up rather than accumulating
 * one record per user per day forever.
 *
 * A distinct namespace from `INVITE#` on purpose: it is not an invite, it is not
 * in a household partition, and nothing that classifies household records should
 * ever mistake one for the other.
 */
export const INVITE_RATE_SORT_KEY_PREFIX = "RATE#INVITE#";

/** The billing table's entitlement sort key (billing AD-4). */
export const BILLING_ENTITLEMENT_SORT_KEY = "ENTITLEMENT";

/** `META.version`, the condition every membership transaction carries (HD-5). */
export const VERSION_ATTRIBUTE = "version";
/**
 * The table's TTL attribute, carried by the `INVITE#`, `INVITEE#` and
 * `RATE#INVITE#` records.
 *
 * It holds EPOCH SECONDS, never an RFC 3339 string: DynamoDB silently ignores a
 * TTL attribute that is not a number, so a string here would mean invites that
 * never expire from storage at all. The contract's RFC 3339 `expires_at` is
 * DERIVED from this number when an invite is read, so the stored truth and the
 * wire value cannot disagree.
 */
export const EXPIRES_AT_ATTRIBUTE = "expires_at";

/**
 * The tombstone-only marker saying a removed member's own objects were confirmed
 * deleted (Story 37.1 review; Story 37.5's sweep re-cleans a tombstone without
 * it). Absent on every LIVE member row on purpose: a `null` there would read as
 * a claim about a current member's published projection.
 */
export const OBJECTS_CLEANED_ATTRIBUTE = "objects_cleaned";

/* ------------------------------------------------------------------------- *
 * The lifecycle's discovery index (Story 37.5, HD-9)
 * ------------------------------------------------------------------------- */

/**
 * The attribute that puts a `MEMBER#` row into the lifecycle index, and the
 * whole of what that index means: **this member row still owes the lifecycle
 * work**.
 *
 * It is NOT a copy of the member's status. It is present while there is
 * something for `functions/lifecycle.ts` to do, and ABSENT the moment there is
 * not:
 *
 *   `active`   - re-read their entitlement; a lost capability starts grace.
 *   `grace`    - re-read it; a regained capability ends grace, an elapsed
 *                `grace_ends_at` removes them.
 *   `removed`  - their objects were not provably deleted yet (Story 37.1's
 *                review finding: a removed member's brokered session can
 *                re-create them for up to 900 s), so a re-clean is owed.
 *   (absent)   - a tombstone whose cleanup is proven. Nothing is ever owed
 *                again, so the row leaves the index for good.
 *
 * Maintained on the member row itself rather than in a separate index item, and
 * that is the point: a marker item can disagree with the row it describes - a
 * live member with no item is a member the sweep never looks at - while an
 * attribute of the row cannot.
 */
export const LIFECYCLE_STATUS_ATTRIBUTE = "lifecycle_status";

/** The index this service queries to FIND work, never to decide anything. */
export const LIFECYCLE_INDEX_NAME = "member-lifecycle-index";

/**
 * Every value the index is queried for. A partition key takes one value, so the
 * sweep runs one query per entry - three bounded queries rather than a Scan,
 * which is the access pattern this index exists to avoid.
 */
export const LIFECYCLE_INDEX_STATUSES = ["active", "grace", "removed"] as const;
export type LifecycleIndexStatus = (typeof LIFECYCLE_INDEX_STATUSES)[number];

/** One member row the lifecycle owes work on, as the index projects it. */
export interface LifecycleCandidate {
  readonly householdId: string;
  readonly memberSub: string;
}

/**
 * The member rows owing the lifecycle work, for one index value.
 *
 * EVENTUALLY CONSISTENT, and that is safe only because of how the caller uses
 * it: this is DISCOVERY. Every decision the lifecycle makes is taken from a
 * strongly-consistent `readHouseholdSnapshot` of the household the candidate
 * names, so a stale index entry costs one wasted read and a missing one is
 * picked up by the next day's sweep. It is never an authorization input and
 * never the source of a status.
 *
 * The projection is `household_id` and `member_sub` and nothing else - no
 * display name, no household name, no grace deadline (NFR-5): an index is a
 * second copy of whatever it projects, and the two identifiers are all that is
 * needed to go and read the authority.
 *
 * Paginated, for the reason every read here is: a page is not a bound on a
 * correct answer, and a silently truncated one would leave a lapsed member in a
 * household for ever.
 */
export async function readLifecycleCandidates(
  status: LifecycleIndexStatus,
): Promise<LifecycleCandidate[]> {
  const candidates: LifecycleCandidate[] = [];
  let startKey: Record<string, unknown> | undefined;

  do {
    const page = await getDocumentClient().send(
      new QueryCommand({
        TableName: tableName(),
        IndexName: LIFECYCLE_INDEX_NAME,
        KeyConditionExpression: "#lifecycle_status = :status",
        ExpressionAttributeNames: {
          "#lifecycle_status": LIFECYCLE_STATUS_ATTRIBUTE,
        },
        ExpressionAttributeValues: { ":status": status },
        // Deliberately absent: a global secondary index cannot be read
        // consistently at all, which is why the caller re-reads the table.
        ExclusiveStartKey: startKey,
      }),
    );

    for (const item of page.Items ?? []) {
      const householdId = item.household_id;
      const memberSub = item.member_sub;
      // A projected identifier that is not identifier-shaped is our own defect
      // as the table's single writer, and composing a key from it is exactly
      // what must not happen. Skipped rather than thrown on: one unreadable
      // index entry must not stop the sweep from reaching every other member.
      if (typeof householdId !== "string" || !isUuidShaped(householdId)) continue;
      if (typeof memberSub !== "string" || !isUuidShaped(memberSub)) continue;
      candidates.push({ householdId, memberSub });
    }
    startKey = page.LastEvaluatedKey;
  } while (startKey !== undefined);

  return candidates;
}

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

/** `YYYY-MM-DD`, UTC, the window the invite-creation counter is bucketed by. */
const UTC_DAY_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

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

/** The per-user invite-creation counter for one UTC day (FR-7's rate limit). */
export function inviteRateKey(sub: string, utcDay: string): TableKey {
  if (!UTC_DAY_PATTERN.test(utcDay)) {
    failUnstated("unavailable");
  }
  return {
    pk: userPartitionKey(sub),
    sk: `${INVITE_RATE_SORT_KEY_PREFIX}${utcDay}`,
  };
}

/**
 * The BILLING table's entitlement record (billing AD-4). Composed here because
 * `lib/table.ts` is the one key composer in this service; the capability decision
 * is made in `lib/entitlement.ts`, which never names a key.
 */
export function billingEntitlementKey(sub: string): TableKey {
  return {
    pk: userPartitionKey(sub),
    sk: BILLING_ENTITLEMENT_SORT_KEY,
  };
}

export function tableName(): string {
  const name = process.env.HOUSEHOLD_TABLE_NAME;
  if (!name) {
    throw new Error("HOUSEHOLD_TABLE_NAME is not configured");
  }
  return name;
}

/**
 * The billing stack's retained table, supplied as a DEPLOY-TIME parameter rather
 * than a CloudFormation import (billing AD-17): an export/import would make two
 * stacks' lifecycles mutually blocking.
 */
export function billingTableName(): string {
  const name = process.env.BILLING_TABLE_NAME;
  if (!name) {
    throw new Error("BILLING_TABLE_NAME is not configured");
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
 * ONE `GetItem` against the BILLING table, strongly consistent for the same
 * reason every read here is: an entitlement that just converged must not be read
 * back as absent and deny a caller who has only now paid.
 *
 * Never cached, in any form (billing AD-4): the whole point of a canonical read
 * is that a capability lost minutes ago is refused minutes ago, so a memo here
 * would silently become this service's own stale copy of the authority.
 */
export async function getBillingEntitlementItem(
  sub: string,
): Promise<Record<string, unknown> | undefined> {
  const result = await getDocumentClient().send(
    new GetCommand({
      TableName: billingTableName(),
      Key: billingEntitlementKey(sub),
      ConsistentRead: true,
    }),
  );
  return result.Item;
}

/* ------------------------------------------------------------------------- *
 * The write boundary: one TransactWriteItems, or nothing
 * ------------------------------------------------------------------------- */

export type TransactItem = NonNullable<
  TransactWriteCommandInput["TransactItems"]
>[number];

/**
 * EVERY membership change goes through here, as ONE `TransactWriteItems` (HD-5).
 * There is deliberately no `PutItem`, `UpdateItem` or `DeleteItem` wrapper in
 * this module, and the execution role is granted none of those actions: a
 * membership change that is two writes has a moment in which the table
 * contradicts itself, and that moment is how a user ends up in two households or
 * a household ends up over its cap.
 */
export async function transactWrite(
  items: readonly TransactItem[],
): Promise<void> {
  await getDocumentClient().send(
    new TransactWriteCommand({ TransactItems: [...items] }),
  );
}

/**
 * Which items of a cancelled transaction failed their condition, BY POSITION.
 *
 * DynamoDB reports `CancellationReasons` positionally against the submitted
 * array, which is the only way to tell "you are already in a household" from
 * "that household filled up while you were accepting". `null` means the error
 * was not a cancellation at all, so the caller must not interpret it as one.
 */
export function cancelledConditionIndexes(error: unknown): number[] | null {
  if (!(error instanceof Error) || error.name !== "TransactionCanceledException") {
    return null;
  }
  const reasons = (
    error as unknown as {
      CancellationReasons?: { Code?: string }[];
    }
  ).CancellationReasons;
  if (!Array.isArray(reasons)) return [];

  return reasons.flatMap((reason, index) =>
    reason?.Code === "ConditionalCheckFailed" ? [index] : [],
  );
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
  const items = await queryPartition(householdPartitionKey(householdId));
  return items.map((item) => ({ kind: classify(item.sk), item }));
}

/**
 * Every invite addressed to one hashed email address (HD-5's invitee lookup).
 *
 * This partition is the ONLY way into an invite from the invitee's side, and it
 * is keyed by `HMAC-SHA256(server_key, lower(trim(email)))` - so a caller can
 * only ever reach invites written for an address they hold a VERIFIED claim to,
 * and a stolen table dump cannot be matched against an email list.
 *
 * Paginated for the same reason the household read is: a page is not a bound on
 * a correct answer.
 */
export async function readInviteeInviteRecords(
  emailHmac: string,
): Promise<Record<string, unknown>[]> {
  return queryPartition(inviteePartitionKey(emailHmac));
}

async function queryPartition(
  partition: string,
): Promise<Record<string, unknown>[]> {
  const items: Record<string, unknown>[] = [];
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

    items.push(...(page.Items ?? []));
    startKey = page.LastEvaluatedKey;
  } while (startKey !== undefined);

  return items;
}

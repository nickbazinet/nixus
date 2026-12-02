import type { APIGatewayProxyEvent } from "aws-lambda";
import {
  HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  HOUSEHOLD_INVITE_TTL_DAYS,
  type BillingCapability,
  type MemberRemovalReason,
  type MemberStatus,
} from "@nixus/shared";

import {
  LIFECYCLE_STATUS_ATTRIBUTE,
  OBJECTS_CLEANED_ATTRIBUTE,
  billingEntitlementKey,
  householdInviteKey,
  householdMemberKey,
  householdMetaKey,
  inviteRateKey,
  inviteeInviteKey,
  membershipKey,
} from "../table.ts";

/*
 * Request and record builders shared by the specs.
 *
 * Every record is built through the key composers in src/lib/table.ts rather than
 * by spelling a prefix here: a fixture that composed its own keys would be a
 * second composer, and the first place a key layout change would silently stop
 * being tested.
 */

export const SUB_A = "11111111-2222-4333-8444-555555555555";
export const SUB_B = "99999999-8888-4777-8666-555555555555";
export const SUB_C = "33333333-4444-4555-8666-777777777777";
export const HOUSEHOLD_ID = "0f0e0d0c-0b0a-4908-8706-050403020100";
export const OTHER_HOUSEHOLD_ID = "1f1e1d1c-1b1a-4918-8716-151413121110";
export const INVITE_ID = "2f2e2d2c-2b2a-4928-8726-252423222120";
export const OTHER_INVITE_ID = "3f3e3d3c-3b3a-4938-8736-353433323130";

export const TEST_TABLE_NAME = "nixus-household-household";
export const TEST_BILLING_TABLE_NAME = "nixus-billing-billing";
export const TEST_USER_POOL_ID = "us-east-1_TESTPOOL";
export const TEST_OBJECT_BUCKET = "nixus-sync-objects-test";
export const TEST_OBJECT_BUCKET_ARN = `arn:aws:s3:::${TEST_OBJECT_BUCKET}`;
export const TEST_MEMBER_ROLE_ARN =
  "arn:aws:iam::123456789012:role/nixus-household-HouseholdMemberRole-TESTONLY";
export const TEST_REGION = "us-east-1";
export const TEST_HMAC_PARAMETER_NAME = "/nixus-household/invite-email-hmac-key";

/** The one instant every spec pins, so stored values are exact. */
export const TEST_NOW_ISO = "2026-12-02T12:00:00.000Z";
export const TEST_NOW_MS = Date.parse(TEST_NOW_ISO);
export const TEST_INVITE_EXPIRES_AT =
  Math.floor(TEST_NOW_MS / 1000) + HOUSEHOLD_INVITE_TTL_DAYS * 24 * 60 * 60;

export function apiEvent(args: {
  readonly route: string;
  readonly method: string;
  /** Absent produces an event with NO authorizer, which no household route accepts. */
  readonly sub?: string;
  readonly body?: unknown;
  readonly rawBody?: string;
  readonly isBase64Encoded?: boolean;
  readonly headers?: Readonly<Record<string, string>>;
  readonly requestId?: string;
  readonly pathParameters?: Readonly<Record<string, string>>;
}): APIGatewayProxyEvent {
  const body =
    args.rawBody ??
    (args.body === undefined ? null : JSON.stringify(args.body));

  return {
    resource: args.route,
    path: args.route,
    httpMethod: args.method,
    body,
    isBase64Encoded: args.isBase64Encoded ?? false,
    headers: args.headers ?? {},
    multiValueHeaders: {},
    queryStringParameters: null,
    multiValueQueryStringParameters: null,
    pathParameters: args.pathParameters ?? null,
    stageVariables: null,
    requestContext: {
      requestId: args.requestId ?? "req-test",
      authorizer:
        args.sub === undefined ? null : { claims: { sub: args.sub } },
    },
  } as unknown as APIGatewayProxyEvent;
}

export function metaRecord(
  overrides: Record<string, unknown> = {},
  householdId: string = HOUSEHOLD_ID,
): Record<string, unknown> {
  return {
    ...householdMetaKey(householdId),
    household_id: householdId,
    name: "The Smiths",
    status: "active",
    max_members: HOUSEHOLD_DEFAULT_MAX_MEMBERS,
    version: 1,
    created_at: "2026-12-01T10:00:00.000Z",
    ...overrides,
  };
}

export function memberRecord(args: {
  readonly memberSub: string;
  readonly displayName: string;
  readonly householdId?: string;
  readonly status?: MemberStatus;
  readonly joinedAt?: string;
  readonly graceEndsAt?: string | null;
  readonly removedAt?: string | null;
  readonly removalReason?: MemberRemovalReason | null;
  /** A tombstone whose object cleanup is PROVEN leaves the lifecycle index. */
  readonly objectsCleanedAt?: string | null;
  readonly overrides?: Record<string, unknown>;
}): Record<string, unknown> {
  const householdId = args.householdId ?? HOUSEHOLD_ID;
  const status = args.status ?? "active";
  const objectsCleanedAt = args.objectsCleanedAt ?? null;

  return {
    ...householdMemberKey(householdId, args.memberSub),
    household_id: householdId,
    member_sub: args.memberSub,
    display_name: args.displayName,
    status,
    joined_at: args.joinedAt ?? "2026-12-01T10:00:00.000Z",
    grace_ends_at: args.graceEndsAt ?? null,
    removed_at: args.removedAt ?? null,
    removal_reason: args.removalReason ?? null,
    /* The lifecycle's discovery index (Story 37.5) is maintained BY THE WRITERS
     * in src/lib/membership.ts, so a fixture that set it independently would be
     * a second writer and the first place the index could stop matching the row.
     * It is derived here from the same rule those writers apply: present while
     * the row owes the lifecycle work, absent once a tombstone's cleanup is
     * proven. */
    ...(status === "removed" && objectsCleanedAt !== null
      ? { [OBJECTS_CLEANED_ATTRIBUTE]: objectsCleanedAt }
      : { [LIFECYCLE_STATUS_ATTRIBUTE]: status }),
    ...(args.overrides ?? {}),
  };
}

export function membershipRecord(args: {
  readonly sub: string;
  readonly householdId?: string;
  readonly overrides?: Record<string, unknown>;
}): Record<string, unknown> {
  const householdId = args.householdId ?? HOUSEHOLD_ID;

  return {
    ...membershipKey(args.sub),
    household_id: householdId,
    member_sub: args.sub,
    joined_at: "2026-12-01T10:00:00.000Z",
    ...(args.overrides ?? {}),
  };
}

/**
 * The household-side invite record. `expires_at` is epoch SECONDS, as the TTL
 * attribute and the stored truth; no address is stored, only its HMAC.
 */
export function inviteRecord(args: {
  readonly inviteeEmailHmac: string;
  readonly inviteId?: string;
  readonly householdId?: string;
  readonly inviterSub?: string;
  readonly expiresAt?: number;
  readonly overrides?: Record<string, unknown>;
}): Record<string, unknown> {
  const householdId = args.householdId ?? HOUSEHOLD_ID;
  const inviteId = args.inviteId ?? INVITE_ID;

  return {
    ...householdInviteKey(householdId, inviteId),
    household_id: householdId,
    invite_id: inviteId,
    invitee_email_hmac: args.inviteeEmailHmac,
    inviter_sub: args.inviterSub ?? SUB_A,
    status: "pending",
    created_at: "2026-12-02T09:00:00.000Z",
    expires_at: args.expiresAt ?? TEST_INVITE_EXPIRES_AT,
    ...(args.overrides ?? {}),
  };
}

/** The invitee-side index. Holds only which household's invite this is. */
export function inviteePointerRecord(args: {
  readonly inviteeEmailHmac: string;
  readonly inviteId?: string;
  readonly householdId?: string;
  readonly expiresAt?: number;
}): Record<string, unknown> {
  const inviteId = args.inviteId ?? INVITE_ID;

  return {
    ...inviteeInviteKey(args.inviteeEmailHmac, inviteId),
    household_id: args.householdId ?? HOUSEHOLD_ID,
    invite_id: inviteId,
    expires_at: args.expiresAt ?? TEST_INVITE_EXPIRES_AT,
  };
}

export function inviteRateRecord(args: {
  readonly sub: string;
  readonly utcDay?: string;
  readonly count: number;
}): Record<string, unknown> {
  return {
    ...inviteRateKey(args.sub, args.utcDay ?? TEST_NOW_ISO.slice(0, 10)),
    invite_count: args.count,
    expires_at: TEST_INVITE_EXPIRES_AT,
  };
}

/**
 * Billing's `USER#<sub>/ENTITLEMENT`, the authority HD-4's gate reads. Grants the
 * household capability by default, because a spec that is not ABOUT the gate
 * should not have to restate it.
 */
export function entitlementRecord(args: {
  readonly sub: string;
  readonly capabilities?: readonly BillingCapability[];
  readonly overrides?: Record<string, unknown>;
}): Record<string, unknown> {
  return {
    ...billingEntitlementKey(args.sub),
    capabilities: args.capabilities ?? ["household_net_worth"],
    status: "active",
    version: 3,
    ...(args.overrides ?? {}),
  };
}

export const HOUSEHOLD_ENVIRONMENT_NAMES: readonly string[] = [
  "HOUSEHOLD_TABLE_NAME",
  "BILLING_TABLE_NAME",
  "INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME",
  "COGNITO_USER_POOL_ID",
  "HOUSEHOLD_OBJECT_BUCKET",
  "HOUSEHOLD_OBJECT_BUCKET_ARN",
  "HOUSEHOLD_MEMBER_ROLE_ARN",
  "AWS_REGION",
];

export function installHouseholdEnvironment(
  overrides: Readonly<Record<string, string>> = {},
): void {
  const values: Record<string, string> = {
    HOUSEHOLD_TABLE_NAME: TEST_TABLE_NAME,
    BILLING_TABLE_NAME: TEST_BILLING_TABLE_NAME,
    INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME: TEST_HMAC_PARAMETER_NAME,
    COGNITO_USER_POOL_ID: TEST_USER_POOL_ID,
    HOUSEHOLD_OBJECT_BUCKET: TEST_OBJECT_BUCKET,
    HOUSEHOLD_OBJECT_BUCKET_ARN: TEST_OBJECT_BUCKET_ARN,
    HOUSEHOLD_MEMBER_ROLE_ARN: TEST_MEMBER_ROLE_ARN,
    AWS_REGION: TEST_REGION,
    ...overrides,
  };

  for (const [name, value] of Object.entries(values)) {
    process.env[name] = value;
  }
}

export function clearHouseholdEnvironment(): void {
  for (const name of HOUSEHOLD_ENVIRONMENT_NAMES) {
    delete process.env[name];
  }
}

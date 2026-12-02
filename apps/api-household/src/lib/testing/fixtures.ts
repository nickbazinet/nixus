import type { APIGatewayProxyEvent } from "aws-lambda";
import {
  HOUSEHOLD_DEFAULT_MAX_MEMBERS,
  type MemberRemovalReason,
  type MemberStatus,
} from "@nixus/shared";

import {
  householdMemberKey,
  householdMetaKey,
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
export const HOUSEHOLD_ID = "0f0e0d0c-0b0a-4908-8706-050403020100";
export const OTHER_HOUSEHOLD_ID = "1f1e1d1c-1b1a-4918-8716-151413121110";

export const TEST_TABLE_NAME = "nixus-household-household";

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
    pathParameters: null,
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
): Record<string, unknown> {
  return {
    ...householdMetaKey(HOUSEHOLD_ID),
    household_id: HOUSEHOLD_ID,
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
  readonly overrides?: Record<string, unknown>;
}): Record<string, unknown> {
  const householdId = args.householdId ?? HOUSEHOLD_ID;

  return {
    ...householdMemberKey(householdId, args.memberSub),
    household_id: householdId,
    member_sub: args.memberSub,
    display_name: args.displayName,
    status: args.status ?? "active",
    joined_at: args.joinedAt ?? "2026-12-01T10:00:00.000Z",
    grace_ends_at: args.graceEndsAt ?? null,
    removed_at: args.removedAt ?? null,
    removal_reason: args.removalReason ?? null,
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

export const HOUSEHOLD_ENVIRONMENT_NAMES: readonly string[] = [
  "HOUSEHOLD_TABLE_NAME",
];

export function installHouseholdEnvironment(
  overrides: Readonly<Record<string, string>> = {},
): void {
  const values: Record<string, string> = {
    HOUSEHOLD_TABLE_NAME: TEST_TABLE_NAME,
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

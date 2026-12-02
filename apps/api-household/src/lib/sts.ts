import { AssumeRoleCommand, STSClient } from "@aws-sdk/client-sts";
import {
  HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
  type HouseholdAccess,
} from "@nixus/shared";

import { isoFromEpochSeconds, type RequestInstant } from "./clock.ts";
import { failUnstated } from "./errors.ts";
import { householdObjectBucketArn, householdPrefix } from "./objects.ts";

/*
 * HD-3's broker: the ONE place this service mints anything, and the only place a
 * secret exists at all.
 *
 * The session policy built here is the INNER of two independent bounds. The
 * outer one is `HouseholdMemberRole`'s own permission policy, which conditions
 * every statement on `hh/${aws:PrincipalTag/household_id}/` and restricts
 * `members/<x>/` and `inbox/<x>/` to `<x> = ${aws:PrincipalTag/member_sub}`. The
 * effective permissions of a session are the INTERSECTION of the two, which is
 * why both exist: a bug in the builder below cannot widen access past the role,
 * and a mistake in the role cannot be papered over by the builder.
 *
 * The builder is PURE - a household id, an access level and a bucket ARN in, a
 * policy document out - so the exact JSON that will be sent to STS is assertable
 * offline, without a credential and without a network. `grace` is not a special
 * case bolted on: the read-only document is simply the document without its
 * write statement (HD-9).
 *
 * 900 seconds is STS's own minimum `DurationSeconds` and therefore the session
 * length (HD-3). It is the upper bound on how long a removed member keeps
 * reading, which is why the live isolation matrix tests removal AFTER expiry
 * rather than immediately.
 */

/** The IAM policy shape, narrow enough that a malformed statement fails to type. */
export interface SessionPolicyStatement {
  readonly Sid: string;
  readonly Effect: "Allow";
  readonly Action: readonly string[];
  readonly Resource: string;
  readonly Condition?: Readonly<
    Record<string, Readonly<Record<string, readonly string[]>>>
  >;
}

export interface SessionPolicy {
  readonly Version: "2012-10-17";
  readonly Statement: readonly SessionPolicyStatement[];
}

/** The session tag names HD-3 fixes. The role's own policy reads all three. */
export const HOUSEHOLD_ID_SESSION_TAG = "household_id";
export const MEMBER_SUB_SESSION_TAG = "member_sub";
/**
 * The ACCESS LEVEL, as a session tag (36.5 review finding).
 *
 * Without it, "a `grace` member cannot write" rested on ONE bound - the session
 * policy below simply omitting its write statement - while every other isolation
 * claim in this service rests on two independent ones. `HouseholdMemberRole`'s
 * own write statements are now conditioned on `aws:PrincipalTag/access =
 * read_write`, so a broker bug that passed the read-write document to a `grace`
 * member still cannot write: the tag the broker set from the member's STATUS and
 * the policy it passed would have to be wrong in the same direction at once.
 */
export const ACCESS_SESSION_TAG = "access";

/**
 * The session policy for one member of one household.
 *
 * `read_write` gets Get/Put/Delete under the household's prefix; `read_only`
 * gets Get alone (HD-9's grace week, which the desktop maps to
 * `household_read_only`). Both get `s3:ListBucket` on the BUCKET - the only
 * resource that action takes - bounded by an `s3:prefix` condition, so a listing
 * of the bucket root or of `acct/` carries no matching prefix and stays denied.
 *
 * Two prefix patterns, not one: `hh/<hid>/` is the bare listing of the household
 * root and `hh/<hid>/*` is every listing below it, including the full-key probe
 * the S3 adapter uses to tell a missing object from a forbidden one (the sync
 * stack's `ListOwnPrefixOnly` records that reasoning). A `StringLike` rather
 * than a `StringLikeIfExists`, deliberately: the `IfExists` form would let a
 * prefix-less whole-bucket listing through.
 */
export function householdSessionPolicy(args: {
  readonly bucketArn: string;
  readonly householdId: string;
  readonly access: HouseholdAccess;
}): SessionPolicy {
  const prefix = householdPrefix(args.householdId);
  const objects = `${args.bucketArn}/${prefix}*`;

  const statements: SessionPolicyStatement[] = [
    {
      Sid: "ReadThisHouseholdsObjects",
      Effect: "Allow",
      Action: ["s3:GetObject"],
      Resource: objects,
    },
    {
      Sid: "ListThisHouseholdsPrefixOnly",
      Effect: "Allow",
      Action: ["s3:ListBucket"],
      Resource: args.bucketArn,
      Condition: { StringLike: { "s3:prefix": [prefix, `${prefix}*`] } },
    },
  ];

  if (args.access === "read_write") {
    statements.push({
      Sid: "WriteThisHouseholdsObjects",
      Effect: "Allow",
      Action: ["s3:PutObject", "s3:DeleteObject"],
      Resource: objects,
    });
  }

  return { Version: "2012-10-17", Statement: statements };
}

/** What the broker hands back, with the secret members the contract requires. */
export interface BrokeredSession {
  readonly accessKeyId: string;
  readonly secretAccessKey: string;
  readonly sessionToken: string;
  /** RFC 3339 UTC. */
  readonly expiresAt: string;
}

let client: STSClient | undefined;

function getClient(): STSClient {
  if (!client) {
    client = new STSClient({});
  }
  return client;
}

/** Test seam: lets a spec assert the exact AssumeRole input with no network. */
export function setStsClientForTesting(stub: STSClient | undefined): void {
  client = stub;
}

function memberRoleArn(): string {
  const arn = process.env.HOUSEHOLD_MEMBER_ROLE_ARN;
  if (!arn) {
    throw new Error("HOUSEHOLD_MEMBER_ROLE_ARN is not configured");
  }
  return arn;
}

/**
 * The session name, which is what an operator sees in CloudTrail.
 *
 * The household id alone: a session name is limited to 64 characters and two
 * UUIDs do not fit, and the member is already on the session TAG, which
 * CloudTrail records next to it. No display name and no address, ever - a
 * session name is not a log line the allow-list serializer controls.
 */
export function sessionNameFor(householdId: string): string {
  return `household-${householdId}`;
}

/**
 * Mints the credentials. Called ONLY after membership, member status and (for an
 * `active` member) the entitlement have been decided: a refused caller must
 * reach STS not at all, which `src/handlers/credentials.test.ts` asserts against
 * the call recorder rather than against a mock's expectations.
 */
export async function assumeHouseholdMemberRole(args: {
  readonly householdId: string;
  readonly memberSub: string;
  readonly access: HouseholdAccess;
  readonly instant: RequestInstant;
}): Promise<BrokeredSession> {
  const response = await getClient().send(
    new AssumeRoleCommand({
      RoleArn: memberRoleArn(),
      RoleSessionName: sessionNameFor(args.householdId),
      DurationSeconds: HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
      // The INNER bound (see the module comment).
      Policy: JSON.stringify(
        householdSessionPolicy({
          bucketArn: householdObjectBucketArn(),
          householdId: args.householdId,
          access: args.access,
        }),
      ),
      // What the role's own policy conditions every statement on. Tagging the
      // session requires `sts:TagSession` in the trust policy, which is why the
      // trust names both actions.
      Tags: [
        { Key: HOUSEHOLD_ID_SESSION_TAG, Value: args.householdId },
        { Key: MEMBER_SUB_SESSION_TAG, Value: args.memberSub },
        // The second bound on HD-9's read-only grace week: the role's write
        // statements are conditioned on this value, so the access level the
        // broker DECIDED and the access level the role ENFORCES are the same
        // string.
        { Key: ACCESS_SESSION_TAG, Value: args.access },
      ],
    }),
  );

  const credentials = response.Credentials;
  if (
    credentials?.AccessKeyId === undefined ||
    credentials.SecretAccessKey === undefined ||
    credentials.SessionToken === undefined
  ) {
    // An UNSTATED failure: the closed union cannot name "STS answered without
    // credentials", and no household fact of the caller's is wrong.
    failUnstated("unavailable");
  }

  return {
    accessKeyId: credentials.AccessKeyId,
    secretAccessKey: credentials.SecretAccessKey,
    sessionToken: credentials.SessionToken,
    // STS's own expiry when it gave one - it is the truth about when these
    // credentials stop working - and otherwise the duration asked for, from the
    // request's single instant.
    expiresAt:
      credentials.Expiration?.toISOString() ??
      isoFromEpochSeconds(
        Math.floor(args.instant.epochMs / 1000) +
          HOUSEHOLD_CREDENTIALS_DURATION_SECONDS,
      ),
  };
}

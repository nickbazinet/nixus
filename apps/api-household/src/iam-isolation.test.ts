import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import {
  actionsOf,
  getAtt,
  loadTemplate,
  ref,
  resourcesOfType,
  statementsOf,
} from "./lib/testing/cfn.ts";

/*
 * Isolation, in both directions, as a CI guard.
 *
 * HD-5's rule is that the household table has exactly ONE writer - this stack's
 * API Lambda - and HD-3's is that this stack is never in the data path. Neither
 * is visible from a unit test, and both are a one-line template change away from
 * being wrong:
 *
 *   - the function role reaches its own table, billing's entitlement record
 *     READ-ONLY, the invite HMAC parameter, `AdminGetUser` on the one pool, the
 *     single `owner` object key, and its own log group - and nothing else;
 *   - it writes membership only inside a transaction, and holds no primitive
 *     that could reach another service's records;
 *   - every IAM role carries the logical-id prefix the bootstrap's grant reaches;
 *   - and the HD-5 keys are composed in src/lib/table.ts alone.
 */

const TEMPLATE = loadTemplate("apps/api-household/template.yaml");

const FUNCTION_ROLE = "HouseholdApiFunctionRole";
const MEMBER_ROLE = "HouseholdMemberRole";
const LIFECYCLE_ROLE = "HouseholdLifecycleFunctionRole";
const HOUSEHOLD_TABLE = "HouseholdTable";
/** Story 37.5's discovery index, named once here and once in the template. */
const LIFECYCLE_INDEX_NAME = "member-lifecycle-index";

const SRC_ROOT = fileURLToPath(new URL("./", import.meta.url));

function sourceFiles(dir: string, found: string[] = []): string[] {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(path, found);
    else if (entry.name.endsWith(".ts")) found.push(path);
  }
  return found;
}

/* Comments are stripped before every literal scan: this service deliberately
 * NAMES the keys and the tables it refuses to touch, and a raw-text scan would
 * match that rationale. */
function stripComments(text: string): string {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
}

const SOURCES = sourceFiles(SRC_ROOT).map((path) => {
  const text = readFileSync(path, "utf8");
  return {
    path: path.slice(SRC_ROOT.length),
    text,
    code: stripComments(text),
  };
});

const RUNTIME_SOURCES = SOURCES.filter(
  (file) => !file.path.endsWith(".test.ts") && !file.path.includes("testing/"),
);

describe("the function role reaches nothing but what it has a caller for", () => {
  it("exists, so this guard is not vacuous", () => {
    expect(TEMPLATE.resources).toHaveProperty(FUNCTION_ROLE);
  });

  /* The ONE foreign table is billing's, named by a deploy-time parameter and read
   * with GetItem only (billing AD-4). The profile, session and hosted-AI tables
   * must not appear in any form. */
  it("names its own table, billing's by parameter, and no other storage", () => {
    const all = JSON.stringify(statementsOf(TEMPLATE, FUNCTION_ROLE));
    // The STORAGE statements only: `sts:TagSession` is a broker action, not a
    // session table, and scanning the whole role for /Session/i would match it.
    const statements = JSON.stringify(
      statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
        JSON.stringify(statement.Action).includes("dynamodb:"),
      ),
    );

    expect(statements).toContain(`${HOUSEHOLD_TABLE}.Arn`);
    expect(statements).toContain("BillingTableName");
    expect(all).not.toContain("BillingTableArn");
    expect(statements).not.toMatch(/Profile/i);
    expect(statements).not.toMatch(/Session/i);
    expect(statements).not.toMatch(/HostedAi/i);

  });

  it("declares exactly one table, which is that one", () => {
    expect(
      resourcesOfType(TEMPLATE, "AWS::DynamoDB::Table").map(([name]) => name),
    ).toEqual([HOUSEHOLD_TABLE]);
  });

  /* HD-3: the data path is device -> S3 with brokered credentials, and the
   * broker is a SEPARATE role with a session policy. The S3 grant here is the ONE
   * exception the spine names - the owner pin - and the only `sts:` grant is onto
   * `HouseholdMemberRole`, so this role can vend nothing else. */
  it("holds permissions on exactly the services it has a caller for", () => {
    const services = actionsOf(TEMPLATE, FUNCTION_ROLE).map(
      (action) => action.split(":")[0],
    );

    expect([...new Set(services)].sort()).toEqual([
      "cognito-idp",
      "dynamodb",
      "kms",
      "logs",
      "s3",
      "ssm",
      "sts",
    ]);
  });

  /* Every write is one TransactWriteItems (HD-5). The item-level actions are
   * present because DynamoDB authorizes a transaction against the action each
   * ITEM performs - but Scan and DeleteTable are absent, and so is every
   * read/write action on anything but this table and billing's one record. */
  it("holds the transaction actions and never Scan or DeleteTable", () => {
    const dynamo = actionsOf(TEMPLATE, FUNCTION_ROLE)
      .filter((action) => action.startsWith("dynamodb:"))
      .sort();

    expect(dynamo).toContain("dynamodb:TransactWriteItems");
    expect(dynamo).toContain("dynamodb:GetItem");
    expect(dynamo).toContain("dynamodb:Query");
    for (const forbidden of [
      "dynamodb:Scan",
      "dynamodb:DeleteTable",
      "dynamodb:BatchWriteItem",
      "dynamodb:UpdateTable",
      "dynamodb:ExportTableToPointInTime",
    ]) {
      expect(dynamo, `must not grant ${forbidden}`).not.toContain(forbidden);
    }
  });

  /* The billing statement is READ-ONLY, and is the whole of what this service may
   * do to the entitlement authority (billing AD-2's two writers are both in the
   * billing stack). */
  it("holds GetItem alone on the billing entitlement table", () => {
    const billing = statementsOf(TEMPLATE, FUNCTION_ROLE).find((statement) =>
      JSON.stringify(statement.Resource).includes("BillingTableName"),
    );

    expect(billing?.Sid).toBe("ReadTheBillingEntitlementAuthority");
    expect(billing?.Action).toEqual(["dynamodb:GetItem"]);
  });

  /* The key that makes every stored invite hash irreversible (HD-5). One
   * parameter by exact ARN, read-only, and the KMS grant exists only because
   * `WithDecryption` calls kms:Decrypt - bounded by ViaService, because the
   * AWS-managed key's id is unknowable at template time. */
  it("reads the one invite HMAC parameter and decrypts only through it", () => {
    const ssm = statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("ssm:"),
    );
    expect(ssm).toHaveLength(1);
    expect(ssm[0]?.Action).toEqual(["ssm:GetParameter"]);
    expect(JSON.stringify(ssm[0]?.Resource)).toContain(
      "InviteEmailHmacKeyParameterName",
    );
    expect(JSON.stringify(ssm[0]?.Action)).not.toContain("ssm:PutParameter");

    const kms = statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("kms:"),
    );
    expect(kms).toHaveLength(1);
    expect(kms[0]?.Action).toEqual(["kms:Decrypt"]);
    expect(
      kms[0]?.Condition?.StringEquals?.["kms:ViaService"],
    ).toEqual({ __cfn: "Sub", value: "ssm.${AWS::Region}.amazonaws.com" });
  });

  /* HD-5: the invitee's address comes from the verified claim, never a request.
   * ONE read-only Cognito action, on the pool this stack authorizes against. */
  it("holds AdminGetUser alone on the one user pool", () => {
    const cognito = statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("cognito-idp:"),
    );

    expect(cognito).toHaveLength(1);
    expect(cognito[0]?.Action).toEqual(["cognito-idp:AdminGetUser"]);
    expect(cognito[0]?.Resource).toEqual(ref("CognitoUserPoolArn"));
  });

  /* The S3 grants, which are the declared exceptions to "never in the data path"
   * (HD-3, HD-9): the owner pin of a household this service just created, and -
   * from Story 37.1 - the deletion of a REMOVED member's own projection and
   * inbox. The three statements between them reach `owner`, `members/` and
   * `inbox/` and nothing else: no log, snapshot, blob, head pointer, roster or
   * ack object is reachable from this Lambda, in any household. */
  it("may write the owner pin and delete only per-member namespaces", () => {
    const s3 = statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("s3:"),
    );

    expect(s3.map((statement) => statement.Sid)).toEqual([
      "WriteTheOwnerPinOfANewHouseholdOnly",
      "DeleteARemovedMembersOwnProjectionAndInboxOnly",
      "ListOnlyThePerMemberNamespacesBeingCleanedUp",
    ]);

    const pin = s3[0];
    expect(pin?.Action).toEqual(["s3:PutObject"]);
    expect(JSON.stringify(pin?.Resource)).toContain("/hh/*/owner");
    expect(JSON.stringify(pin?.Resource)).toContain("bucket-arn");

    /* The delete is the ONE destructive grant in the stack. Its resources must
     * end in the two per-member namespaces: `hh/*` alone would reach the shared
     * history FR-40 says is never deleted. */
    const remove = s3[1];
    expect(remove?.Action).toEqual(["s3:DeleteObject"]);
    const resources = JSON.stringify(remove?.Resource);
    expect(resources).toContain("/hh/*/members/*");
    expect(resources).toContain("/hh/*/inbox/*");
    for (const forbidden of [
      "/log/",
      "/snap/",
      "/blob/",
      "/head/",
      "/acks/",
      "/roster",
      "/owner",
    ]) {
      expect(resources, `delete reaches ${forbidden}`).not.toContain(forbidden);
    }
    // And no broader pattern that would reach all of them.
    for (const pattern of JSON.parse(resources) as unknown[]) {
      expect(JSON.stringify(pattern)).toMatch(/\/(members|inbox)\/\*/);
    }

    /* The listing is how the cleanup discovers what to delete. It takes the
     * bucket, so the bound is the prefix condition - and it must admit ONLY the
     * per-member namespaces, or this grant becomes a way to enumerate household
     * data. */
    const list = s3[2];
    expect(list?.Action).toEqual(["s3:ListBucket"]);
    expect(list?.Condition?.StringLike?.["s3:prefix"]).toEqual([
      "hh/*/members/*",
      "hh/*/inbox/*",
    ]);
    expect(JSON.stringify(list?.Condition)).not.toContain("IfExists");

    /* The Lambda still READS nothing in the bucket: the data path is device ->
     * S3 with brokered credentials, and a GetObject here would put this stack
     * back in it. */
    const actions = actionsOf(TEMPLATE, FUNCTION_ROLE);
    for (const forbidden of [
      "s3:GetObject",
      "s3:DeleteObjectVersion",
      "s3:PutObjectAcl",
    ]) {
      expect(actions, `must not grant ${forbidden}`).not.toContain(forbidden);
    }
  });

  /* HD-3's broker, and the ONLY sts: grant in the stack. It names the member
   * role and nothing else, and it carries TagSession because the session tags
   * are what the member role's own policy conditions every statement on - a
   * session that could not be tagged would be a session with no household. */
  it("may assume the member role, and no other role", () => {
    const sts = statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("sts:"),
    );

    expect(sts).toHaveLength(1);
    expect(sts[0]?.Action).toEqual(["sts:AssumeRole", "sts:TagSession"]);
    expect(sts[0]?.Sid).toBe("AssumeTheHouseholdMemberRoleOnly");
    // A DERIVED name pattern, because `!GetAtt HouseholdMemberRole.Arn` here and
    // this role's ARN in that role's trust policy would be a dependency cycle.
    // The pattern must still name THIS stack and THAT logical id, so a renamed
    // role fails here rather than as an AccessDenied after a deploy.
    expect(sts[0]?.Resource).toEqual({
      __cfn: "Sub",
      value:
        "arn:${AWS::Partition}:iam::${AWS::AccountId}:role/${AWS::StackName}-HouseholdMemberRole-*",
    });
    expect(TEMPLATE.resources).toHaveProperty(MEMBER_ROLE);
  });

  /* dynamodb:LeadingKeys bounds the PARTITION key on every statement against this
   * stack's own table. `INVITEE#` is here now: the invitee lookup is Story 36.4's
   * and reaches that namespace. */
  it("bounds the partition key to the three namespaces this service uses", () => {
    const bounded = statementsOf(TEMPLATE, FUNCTION_ROLE).filter(
      (statement) =>
        JSON.stringify(statement.Resource).includes(`${HOUSEHOLD_TABLE}.Arn`),
    );

    expect(bounded.length).toBeGreaterThan(1);
    for (const statement of bounded) {
      expect(
        statement.Condition?.["ForAllValues:StringLike"]?.[
          "dynamodb:LeadingKeys"
        ],
        statement.Sid,
      ).toEqual(["HOUSEHOLD#*", "USER#*", "INVITEE#*"]);
    }
  });

  /* AWSLambdaBasicExecutionRole would grant logs:* on an implicit group, which
   * HD-12's logging boundary forbids: the retention of that group is then set by
   * nothing, and a log line can outlive its 14 days. */
  it("attaches no AWS-managed policy and writes to the one explicit group", () => {
    expect(
      TEMPLATE.resources[FUNCTION_ROLE].Properties.ManagedPolicyArns,
    ).toBeUndefined();

    const logs = actionsOf(TEMPLATE, FUNCTION_ROLE)
      .filter((action) => action.startsWith("logs:"))
      .sort();
    expect(logs).toEqual(["logs:CreateLogStream", "logs:PutLogEvents"]);
    expect(
      JSON.stringify(statementsOf(TEMPLATE, FUNCTION_ROLE)),
    ).toContain("HouseholdLogGroup.Arn");
  });

  it("gives every statement a Sid and no wildcard action", () => {
    for (const statement of statementsOf(TEMPLATE, FUNCTION_ROLE)) {
      expect(statement.Sid, JSON.stringify(statement.Action)).toBeDefined();
      for (const action of Array.isArray(statement.Action)
        ? statement.Action
        : [statement.Action]) {
        expect(action, `grants ${action}`).not.toMatch(/\*/);
      }
    }
  });

  /* A `Resource: '*'` is permitted ONLY where the action carries no ARN to scope
   * to, and then only with a condition that bounds it. kms:Decrypt against the
   * AWS-managed `aws/ssm` key is the one such action here. */
  it("conditions every statement whose resource is unscoped", () => {
    for (const statement of statementsOf(TEMPLATE, FUNCTION_ROLE)) {
      if (statement.Resource !== "*") continue;
      expect(statement.Condition, statement.Sid).toBeDefined();
    }
  });
});

describe("no role in the stack falls outside the bootstrap's grant", () => {
  /* CloudFormation derives a role name from the stack name and the logical id,
   * and infra/bootstrap/household-oidc-deploy.yaml grants IAM actions only on
   * `nixus-household-Household*`. A rename outside that prefix fails the deploy
   * on authorization, which reads as a broken pipeline rather than as a renamed
   * role. */
  it("prefixes every role's logical id with Household", () => {
    const roles = resourcesOfType(TEMPLATE, "AWS::IAM::Role");

    expect(roles.length).toBeGreaterThan(0);
    for (const [name] of roles) {
      expect(name, `${name} falls outside the bootstrap's grant`).toMatch(
        /^Household/,
      );
    }
  });

  /* The execution role is assumed by the Lambda service and by nothing else. */
  it("lets only the Lambda service assume the execution role", () => {
    const trust =
      TEMPLATE.resources[FUNCTION_ROLE].Properties.AssumeRolePolicyDocument
        .Statement;

    expect(trust).toHaveLength(1);
    expect(trust[0].Principal).toEqual({ Service: "lambda.amazonaws.com" });
    expect(trust[0].Action).toBe("sts:AssumeRole");
  });

  /* HD-3's outer bound. The role never names a household: every statement is
   * conditioned on `${aws:PrincipalTag/household_id}`, which only the broker can
   * set, so a session policy bug alone cannot widen access past this document. */
  it("declares exactly the three roles this stack has a principal for", () => {
    expect(
      resourcesOfType(TEMPLATE, "AWS::IAM::Role")
        .map(([name]) => name)
        .sort(),
    ).toEqual([FUNCTION_ROLE, LIFECYCLE_ROLE, MEMBER_ROLE].sort());
  });
});

/*
 * The lapse lifecycle's role (Story 37.5, HD-9).
 *
 * It is a SEPARATE role from the API function's, and the point of asserting it
 * separately is that it must be SMALLER. The lifecycle has no caller to
 * authenticate, no invitee to resolve and no credential to mint, so every grant
 * that exists for those is absent here - and the one thing it holds that the API
 * role does not is a query on the discovery index.
 */
describe("the lifecycle role is smaller than the API role (HD-9)", () => {
  it("exists, so this guard is not vacuous", () => {
    expect(TEMPLATE.resources).toHaveProperty(LIFECYCLE_ROLE);
    expect(TEMPLATE.resources).toHaveProperty("HouseholdLifecycleFunction");
  });

  /* No sts:, so it can mint no session and reach no household object as a
   * member; no cognito-idp:, so it can read no address; no ssm:/kms:, so it
   * cannot read the invite HMAC key. The lifecycle needs none of them, and a
   * scheduled function that holds them is a scheduled function that can be
   * turned into the broker. */
  it("holds permissions on exactly the services the sweep has a caller for", () => {
    const services = actionsOf(TEMPLATE, LIFECYCLE_ROLE).map(
      (action) => action.split(":")[0],
    );

    expect([...new Set(services)].sort()).toEqual([
      "dynamodb",
      "logs",
      "s3",
      "sqs",
    ]);
    for (const forbidden of [
      "sts:AssumeRole",
      "sts:TagSession",
      "cognito-idp:AdminGetUser",
      "ssm:GetParameter",
      "kms:Decrypt",
      // The owner pin is the API function's single write. The lifecycle writes
      // NO object at all - it only deletes a removed member's own two
      // namespaces.
      "s3:PutObject",
      "s3:GetObject",
    ]) {
      expect(
        actionsOf(TEMPLATE, LIFECYCLE_ROLE),
        `must not grant ${forbidden}`,
      ).not.toContain(forbidden);
    }
  });

  /* The index EXISTS so that no enumeration primitive is needed: a Scan over the
   * table is the alternative access pattern for "every member who owes work",
   * and it is granted nowhere, on the table or on the index. */
  it("queries the discovery index and never scans anything", () => {
    const dynamo = actionsOf(TEMPLATE, LIFECYCLE_ROLE)
      .filter((action) => action.startsWith("dynamodb:"))
      .sort();

    expect(dynamo).toContain("dynamodb:Query");
    expect(dynamo).toContain("dynamodb:TransactWriteItems");
    for (const forbidden of [
      "dynamodb:Scan",
      "dynamodb:DeleteTable",
      "dynamodb:BatchWriteItem",
      "dynamodb:UpdateTable",
    ]) {
      expect(dynamo, `must not grant ${forbidden}`).not.toContain(forbidden);
    }

    const index = statementsOf(TEMPLATE, LIFECYCLE_ROLE).find(
      (statement) => statement.Sid === "QueryTheLifecycleDiscoveryIndexOnly",
    );
    expect(index?.Action).toEqual(["dynamodb:Query"]);
    expect(index?.Resource).toEqual({
      __cfn: "Sub",
      value: `\${${HOUSEHOLD_TABLE}.Arn}/index/${LIFECYCLE_INDEX_NAME}`,
    });
    // The index resource is ONE index, and it is the one the table declares.
    expect(
      TEMPLATE.resources[HOUSEHOLD_TABLE].Properties.GlobalSecondaryIndexes,
    ).toHaveLength(1);
  });

  /* The lifecycle reads no invite, so the namespace that indexes invites by
   * hashed email is not in its bound at all - unlike the API role's. */
  it("bounds the partition key to the two namespaces, never INVITEE#", () => {
    const bounded = statementsOf(TEMPLATE, LIFECYCLE_ROLE).filter(
      (statement) =>
        JSON.stringify(statement.Resource) === `"${HOUSEHOLD_TABLE}.Arn"` ||
        JSON.stringify(statement.Resource).includes(
          `{"__cfn":"GetAtt","value":"${HOUSEHOLD_TABLE}.Arn"}`,
        ),
    );

    expect(bounded.length).toBeGreaterThan(1);
    for (const statement of bounded) {
      expect(
        statement.Condition?.["ForAllValues:StringLike"]?.[
          "dynamodb:LeadingKeys"
        ],
        statement.Sid,
      ).toEqual(["HOUSEHOLD#*", "USER#*"]);
    }
  });

  /* The same destructive grant as the API role's, with the same two patterns:
   * a lapse removal deletes the departing member's own projection and inbox and
   * nothing else, so FR-40's shared history is unreachable from here too. */
  it("deletes only a removed member's own two namespaces", () => {
    const s3 = statementsOf(TEMPLATE, LIFECYCLE_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("s3:"),
    );

    expect(s3.map((statement) => statement.Sid)).toEqual([
      "DeleteARemovedMembersOwnProjectionAndInboxOnly",
      "ListOnlyThePerMemberNamespacesBeingCleanedUp",
    ]);
    expect(s3[0]?.Action).toEqual(["s3:DeleteObject"]);

    const resources = JSON.stringify(s3[0]?.Resource);
    for (const forbidden of [
      "/log/",
      "/snap/",
      "/blob/",
      "/head/",
      "/acks/",
      "/roster",
      "/owner",
    ]) {
      expect(resources, `delete reaches ${forbidden}`).not.toContain(forbidden);
    }
    for (const pattern of JSON.parse(resources) as unknown[]) {
      expect(JSON.stringify(pattern)).toMatch(/\/(members|inbox)\/\*/);
    }
    expect(s3[1]?.Condition?.StringLike?.["s3:prefix"]).toEqual([
      "hh/*/members/*",
      "hh/*/inbox/*",
    ]);
    expect(JSON.stringify(s3[1]?.Condition)).not.toContain("IfExists");
  });

  /* The DLQ is written BY THIS ROLE when a delivery exhausts its retries, so
   * the grant lives here - on one queue, with one action. */
  it("sends only to its own dead-letter queue", () => {
    const sqs = statementsOf(TEMPLATE, LIFECYCLE_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("sqs:"),
    );

    expect(sqs).toHaveLength(1);
    expect(sqs[0]?.Action).toEqual(["sqs:SendMessage"]);
    expect(sqs[0]?.Resource).toEqual(
      getAtt("HouseholdLifecycleDeadLetterQueue.Arn"),
    );
  });

  it("writes to its own log group and attaches no managed policy", () => {
    expect(
      TEMPLATE.resources[LIFECYCLE_ROLE].Properties.ManagedPolicyArns,
    ).toBeUndefined();

    const logs = actionsOf(TEMPLATE, LIFECYCLE_ROLE)
      .filter((action) => action.startsWith("logs:"))
      .sort();
    expect(logs).toEqual(["logs:CreateLogStream", "logs:PutLogEvents"]);
    expect(JSON.stringify(statementsOf(TEMPLATE, LIFECYCLE_ROLE))).toContain(
      "HouseholdLifecycleLogGroup.Arn",
    );
  });

  it("gives every statement a Sid, a scoped resource and no wildcard action", () => {
    for (const statement of statementsOf(TEMPLATE, LIFECYCLE_ROLE)) {
      expect(statement.Sid, JSON.stringify(statement.Action)).toBeDefined();
      expect(statement.Resource, statement.Sid).not.toBe("*");
      for (const action of Array.isArray(statement.Action)
        ? statement.Action
        : [statement.Action]) {
        expect(action, `grants ${action}`).not.toMatch(/\*/);
      }
    }
  });

  it("lets only the Lambda service assume it", () => {
    const trust =
      TEMPLATE.resources[LIFECYCLE_ROLE].Properties.AssumeRolePolicyDocument
        .Statement;

    expect(trust).toHaveLength(1);
    expect(trust[0].Principal).toEqual({ Service: "lambda.amazonaws.com" });
    expect(trust[0].Action).toBe("sts:AssumeRole");
  });

  /* The member role trusts the API function's role ALONE. A second Lambda in the
   * stack is exactly the way that could quietly become two principals. */
  it("is not a principal of the member role", () => {
    expect(
      JSON.stringify(
        TEMPLATE.resources[MEMBER_ROLE].Properties.AssumeRolePolicyDocument,
      ),
    ).not.toContain(LIFECYCLE_ROLE);
  });
});

describe("the member role is the outer bound on household objects (HD-3)", () => {
  const statements = statementsOf(TEMPLATE, MEMBER_ROLE);
  const text = JSON.stringify(statements);

  /* THE trust boundary: the broker Lambda's execution role and nothing else. No
   * service principal, no account root, no federated identity, no Cognito - a
   * device has no credential that could assume this role, which is what makes
   * membership and the entitlement an unavoidable gate rather than a courtesy. */
  it("trusts the broker Lambda's role alone, with TagSession", () => {
    const trust =
      TEMPLATE.resources[MEMBER_ROLE].Properties.AssumeRolePolicyDocument
        .Statement;

    expect(trust).toHaveLength(1);
    expect(trust[0].Principal).toEqual({
      AWS: getAtt(`${FUNCTION_ROLE}.Arn`),
    });
    expect(trust[0].Action).toEqual(["sts:AssumeRole", "sts:TagSession"]);
    expect(trust[0].Effect).toBe("Allow");
    // Nothing else may ever be a principal here.
    expect(JSON.stringify(trust)).not.toContain("Service");
    expect(JSON.stringify(trust)).not.toContain("Federated");
    expect(JSON.stringify(trust)).not.toContain("cognito");
    expect(JSON.stringify(trust)).not.toContain("root");
    expect(trust[0].Condition).toBeUndefined();
  });

  /* The story's acceptance criterion, in the direction that matters most: the
   * household role must never name `acct/` - the personal prefix is the identity
   * pool's and is unreachable from a household session by construction. */
  it("never names the personal acct/ prefix, in any statement", () => {
    expect(text).not.toContain("acct/");
    expect(text).not.toContain("cognito-identity");
  });

  /* Every statement is conditioned on the household tag - as a resource path,
   * which is how an S3 object action is bounded, since IAM has no condition key
   * for an object key. */
  it("conditions every statement on the household_id session tag", () => {
    expect(statements.length).toBeGreaterThan(3);
    for (const statement of statements) {
      expect(
        JSON.stringify(statement),
        `${statement.Sid} does not name the household tag`,
      ).toContain("${aws:PrincipalTag/household_id}");
      expect(statement.Effect, statement.Sid).toBe("Allow");
      for (const action of Array.isArray(statement.Action)
        ? statement.Action
        : [statement.Action]) {
        expect(action, `grants ${action}`).not.toMatch(/\*/);
      }
    }
  });

  /* HD-8's single-writer rule as IAM: the projection and the inbox of a member
   * are writable by that member alone, compared against the session tag the
   * broker set from the VERIFIED sub. */
  it("restricts members/ and inbox/ writes to the tagged member", () => {
    const writes = statements.filter((statement) =>
      JSON.stringify(statement.Action).includes("s3:PutObject"),
    );
    const own = writes.find(
      (statement) => statement.Sid === "WriteOnlyThisMembersProjectionAndInbox",
    );

    expect(JSON.stringify(own?.Resource)).toContain(
      "/hh/${aws:PrincipalTag/household_id}/members/${aws:PrincipalTag/member_sub}/*",
    );
    expect(JSON.stringify(own?.Resource)).toContain(
      "/hh/${aws:PrincipalTag/household_id}/inbox/${aws:PrincipalTag/member_sub}/*",
    );

    // NO write statement may reach another member's two namespaces. Any
    // `members/` or `inbox/` resource must carry the member tag.
    for (const statement of writes) {
      for (const resource of JSON.stringify(statement.Resource).split('"')) {
        if (!resource.includes("/members/") && !resource.includes("/inbox/")) {
          continue;
        }
        expect(resource, statement.Sid).toContain(
          "${aws:PrincipalTag/member_sub}",
        );
      }
    }
  });

  /* 36.5 review finding, and the second bound on HD-9's read-only grace week:
   * both write statements require `access=read_write` on the session tag. The
   * broker drops the write statement from a `grace` member's session policy AND
   * tags the session `read_only`, so a bug in the policy builder alone cannot
   * hand a lapsed member a write - the effective permissions are the
   * intersection of two documents that would both have to be wrong. */
  it("requires the read_write access tag on every write statement", () => {
    const writes = statements.filter((statement) =>
      JSON.stringify(statement.Action).includes("s3:PutObject"),
    );

    expect(writes).toHaveLength(2);
    for (const statement of writes) {
      expect(
        statement.Condition?.StringEquals?.["aws:PrincipalTag/access"],
        statement.Sid,
      ).toBe("read_write");
      // Never the IfExists form: a session with no `access` tag would then be
      // allowed to write, which is the one case this condition exists for.
      expect(JSON.stringify(statement.Condition), statement.Sid).not.toContain(
        "IfExists",
      );
    }

    // And the read side is NOT conditioned on it: a `grace` member's whole point
    // is that they can still read (FR-41).
    const reads = statements.filter(
      (statement) => !JSON.stringify(statement.Action).includes("s3:PutObject"),
    );
    expect(reads.length).toBeGreaterThan(0);
    for (const statement of reads) {
      expect(
        JSON.stringify(statement.Condition ?? {}),
        statement.Sid,
      ).not.toContain("PrincipalTag/access");
    }
  });

  /* ListBucket takes the bucket, so the bound is the s3:prefix condition -
   * StringLike, never StringLikeIfExists, because the IfExists form would let a
   * prefix-less whole-bucket listing through. */
  it("lists only the tagged household's prefix", () => {
    const list = statements.find((statement) =>
      JSON.stringify(statement.Action).includes("s3:ListBucket"),
    );

    expect(list?.Action).toEqual(["s3:ListBucket"]);
    expect(list?.Condition?.StringLike?.["s3:prefix"]).toEqual([
      "hh/${aws:PrincipalTag/household_id}/",
      "hh/${aws:PrincipalTag/household_id}/*",
    ]);
    expect(JSON.stringify(list?.Condition)).not.toContain("IfExists");
  });

  /* The owner pin is the broker's single write (HD-3). A device must not be able
   * to overwrite the object the sync engine's pin check reads. */
  it("grants no write on the owner pin and no action beyond S3", () => {
    const services = actionsOf(TEMPLATE, MEMBER_ROLE).map(
      (action) => action.split(":")[0],
    );
    expect([...new Set(services)]).toEqual(["s3"]);

    for (const statement of statements) {
      if (!JSON.stringify(statement.Action).includes("s3:PutObject")) continue;
      expect(JSON.stringify(statement.Resource), statement.Sid).not.toContain(
        "/owner",
      );
    }
    for (const forbidden of [
      "s3:PutBucketPolicy",
      "s3:GetObjectVersion",
      "s3:DeleteBucket",
      "sts:AssumeRole",
    ]) {
      expect(
        actionsOf(TEMPLATE, MEMBER_ROLE),
        `must not grant ${forbidden}`,
      ).not.toContain(forbidden);
    }
    expect(
      TEMPLATE.resources[MEMBER_ROLE].Properties.ManagedPolicyArns,
    ).toBeUndefined();
  });

  /* `${aws:PrincipalTag/...}` is an IAM policy variable resolved at REQUEST
   * time. Inside an `Fn::Sub` CloudFormation would try to resolve it at deploy
   * time and fail the template, so every resource here is built with Fn::Join. */
  it("never puts a policy variable inside an Fn::Sub", () => {
    for (const statement of statements) {
      // Every `{"__cfn":"Sub","value":"..."}` in the statement, including the
      // one inside Fn::ImportValue (which is legitimate: it resolves the export
      // NAME). None of them may carry an IAM policy variable, because Fn::Sub
      // would try to resolve it at deploy time and fail the template.
      const subs = JSON.stringify(statement).matchAll(
        /"__cfn":"Sub","value":"((?:[^"\\]|\\.)*)"/g,
      );
      for (const [, value] of subs) {
        expect(value, statement.Sid).not.toContain("aws:PrincipalTag");
      }
      // A resource carrying a policy variable is therefore built with Fn::Join.
      // The ListBucket statement's resource is the bare import, which needs
      // neither.
      const resource = JSON.stringify(statement.Resource);
      if (resource.includes("aws:PrincipalTag")) {
        expect(resource, statement.Sid).toContain('"Join"');
      }
    }
  });

  /* The bucket is nixus-sync's, reached through the one export (HD-3: one
   * bucket, one lifecycle policy, one budget). */
  it("reaches only the imported sync bucket", () => {
    expect(text).toContain("bucket-arn");
    expect(text).not.toContain("AWS::S3::Bucket");
    expect(resourcesOfType(TEMPLATE, "AWS::S3::Bucket")).toEqual([]);
  });
});

describe("the HD-5 keys are composed in the storage boundary alone", () => {
  /* Story 36.3's acceptance criterion, as a mechanism: a second composer is how
   * two readers end up disagreeing about where a record lives, and how one of
   * them reaches a partition the IAM condition does not bound.
   *
   * `lib/table.ts` is also the boundary onto billing's ENTITLEMENT record for the
   * same reason (api-bedrock's precedent): the foreign key lives beside the local
   * ones so there is still exactly one composer. */
  it("spells every partition and sort key prefix in lib/table.ts only", () => {
    for (const literal of [
      "HOUSEHOLD#",
      "USER#",
      "INVITEE#",
      "MEMBER#",
      "INVITE#",
      "EVENT#",
      "RATE#",
    ]) {
      const declaring = RUNTIME_SOURCES.filter((file) =>
        file.code.includes(literal),
      ).map((file) => file.path);

      expect(declaring, `${literal} is composed outside lib/table.ts`).toEqual([
        "lib/table.ts",
      ]);
    }
  });

  it("spells the three fixed sort keys in lib/table.ts only", () => {
    const declaring = RUNTIME_SOURCES.filter((file) =>
      /"(META|MEMBERSHIP|ENTITLEMENT)"/.test(file.code),
    ).map((file) => file.path);

    expect(declaring).toEqual(["lib/table.ts"]);
  });

  /* The reverse half, as a NARROW allow-map rather than a relaxed scan: each
   * forbidden literal names the file that is allowed to spell it, and every other
   * file naming it fails. The permitted ones are the two boundaries HD-3 and HD-4
   * declare - the entitlement read and the owner pin - plus `lib/logging.ts`,
   * which NAMES the forbidden log members, which is what makes them unloggable.
   *
   * A household Lambda has no notion of a Stripe customer, a profile, an avatar
   * or a session, and the only object key it may know is the owner pin. */
  const ALLOWED_LITERALS: Readonly<Record<string, readonly string[]>> = {
    // HD-4's canonical billing read, composed in the one key composer.
    ENTITLEMENT: ["lib/table.ts"],
    BILLING_CUSTOMER: [],
    PROFILE: [],
    AVATAR: [],
    "SESSION#": [],
    stripe: [],
    // HD-3's single declared exception: the owner pin of a new household - and,
    // from Story 36.5, the prefix root a brokered session is scoped to. ONE
    // module spells `hh/`, so the IAM grant, the session policy and the `prefix`
    // the desktop builds keys under cannot drift apart.
    "hh/": ["lib/objects.ts"],
    // Story 37.1's removal cleanup. The literal is the object-key COMPOSITION
    // (`${root}members/`), not the word: `functions/api.ts` names the route path
    // `/members/{member_sub}`, which is a URL and not a key. `lib/objects.ts`
    // composing these is what keeps the IAM resource patterns, the prefix
    // condition and the listing actually issued the same three strings.
    "}members/": ["lib/objects.ts"],
    "}inbox/": ["lib/objects.ts"],
    // HD-3's broker: the session policy is the one place an S3 action is named,
    // and it is a pure builder with no client of its own.
    "s3:": ["lib/sts.ts"],
    AssumeRole: ["lib/sts.ts"],
    // The contract members that carry the secret. `lib/logging.ts` NAMES them to
    // make them unloggable; the handler is the one place they reach a response.
    secret_access_key: ["lib/logging.ts", "handlers/credentials.ts"],
    session_token: ["lib/logging.ts", "handlers/credentials.ts"],
  };

  it("lets only the declared boundary name each forbidden literal", () => {
    for (const [literal, allowed] of Object.entries(ALLOWED_LITERALS)) {
      const naming = RUNTIME_SOURCES.filter((file) =>
        file.code.includes(literal),
      ).map((file) => file.path);

      expect(naming.sort(), `${literal} is named outside its boundary`).toEqual(
        [...allowed].sort(),
      );
    }
  });

  /* The allow-map is only a guard if every entry in it is reachable: an entry for
   * a file that does not exist, or for a literal nothing spells, would silently
   * stop checking anything. */
  it("keeps every allow-map entry honest", () => {
    for (const [literal, allowed] of Object.entries(ALLOWED_LITERALS)) {
      for (const path of allowed) {
        const file = RUNTIME_SOURCES.find((entry) => entry.path === path);
        expect(file, `${path} is not a runtime source`).toBeDefined();
        expect(file?.code, `${path} no longer names ${literal}`).toContain(
          literal,
        );
      }
    }
  });
});

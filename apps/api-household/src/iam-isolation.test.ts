import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import {
  actionsOf,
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
const HOUSEHOLD_TABLE = "HouseholdTable";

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
    const statements = JSON.stringify(statementsOf(TEMPLATE, FUNCTION_ROLE));

    expect(statements).toContain(`${HOUSEHOLD_TABLE}.Arn`);
    expect(statements).toContain("BillingTableName");
    expect(statements).not.toMatch(/Profile/i);
    expect(statements).not.toMatch(/Session/i);
    expect(statements).not.toMatch(/HostedAi/i);
    // The billing table is reached by NAME, never by that stack's own ARN output
    // or a CloudFormation import of it (billing AD-17).
    expect(statements).not.toContain("BillingTableArn");
  });

  it("declares exactly one table, which is that one", () => {
    expect(
      resourcesOfType(TEMPLATE, "AWS::DynamoDB::Table").map(([name]) => name),
    ).toEqual([HOUSEHOLD_TABLE]);
  });

  /* HD-3: the data path is device -> S3 with brokered credentials, and 36.5's
   * broker is a SEPARATE role with a session policy. The S3 grant here is the ONE
   * exception the spine names - the owner pin - and `sts:` is still absent, so
   * this role cannot vend anything. */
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

  /* The single declared exception to "never in the data path" (HD-3): the owner
   * pin of a household this service just created. PutObject only, and the
   * resource names the `owner` key itself - no projection, inbox, ack or log
   * object is reachable, in any household. */
  it("may write the owner pin and no other object", () => {
    const s3 = statementsOf(TEMPLATE, FUNCTION_ROLE).filter((statement) =>
      JSON.stringify(statement.Action).includes("s3:"),
    );

    expect(s3).toHaveLength(1);
    expect(s3[0]?.Action).toEqual(["s3:PutObject"]);
    expect(JSON.stringify(s3[0]?.Resource)).toContain("/hh/*/owner");
    expect(JSON.stringify(s3[0]?.Resource)).toContain("bucket-arn");

    const actions = actionsOf(TEMPLATE, FUNCTION_ROLE);
    for (const forbidden of [
      "s3:GetObject",
      "s3:DeleteObject",
      "s3:ListBucket",
      "sts:AssumeRole",
      "sts:TagSession",
    ]) {
      expect(actions, `must not grant ${forbidden}`).not.toContain(forbidden);
    }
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

  /* 36.5's assumable HouseholdMemberRole is not here yet, and nothing in this
   * build assumes anything: a role this stack could assume today would be a
   * credential path with no caller. The one `sts:AssumeRole` in the template is
   * the Lambda service's own trust statement, which is not a grant to anyone. */
  it("declares no assumable member role and no sts grant yet", () => {
    expect(
      resourcesOfType(TEMPLATE, "AWS::IAM::Role").map(([name]) => name),
    ).toEqual([FUNCTION_ROLE]);
    expect(actionsOf(TEMPLATE, FUNCTION_ROLE)).not.toContain("sts:AssumeRole");
    expect(actionsOf(TEMPLATE, FUNCTION_ROLE)).not.toContain("sts:TagSession");
    expect(TEMPLATE.text).not.toContain("sts:TagSession");

    const trust =
      TEMPLATE.resources[FUNCTION_ROLE].Properties.AssumeRolePolicyDocument
        .Statement;
    expect(trust).toHaveLength(1);
    expect(trust[0].Principal).toEqual({ Service: "lambda.amazonaws.com" });
    expect(trust[0].Action).toBe("sts:AssumeRole");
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
    // HD-3's single declared exception: the owner pin of a new household.
    "hh/": ["lib/objects.ts"],
    "s3:": [],
    secret_access_key: ["lib/logging.ts"],
    session_token: ["lib/logging.ts"],
    AssumeRole: [],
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

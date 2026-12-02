import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import {
  actionsOf,
  loadTemplate,
  resourcesOfType,
  statementsOf,
} from "./lib/testing/cfn.ts";

/*
 * Isolation, in both directions, as a CI guard.
 *
 * HD-5's rule is that the household table has exactly ONE writer - this stack's
 * API Lambda - and HD-3's is that this stack never sits in the data path. Neither
 * is visible from a unit test, and both are a one-line template change away from
 * being wrong:
 *
 *   - the function role reaches its own table and its own log group, and nothing
 *     else: no billing table, no profile table, no session table, no bucket;
 *   - it holds only the two READS this build makes, so a `GET /me`-only service
 *     cannot write membership;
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

describe("the function role reaches nothing but its own table and log group", () => {
  it("exists, so this guard is not vacuous", () => {
    expect(TEMPLATE.resources).toHaveProperty(FUNCTION_ROLE);
  });

  it("names the household table and no other storage resource", () => {
    const statements = JSON.stringify(statementsOf(TEMPLATE, FUNCTION_ROLE));

    expect(statements).toContain(`${HOUSEHOLD_TABLE}.Arn`);
    // The three tables of the stacks this one shares a user pool with.
    expect(statements).not.toMatch(/Billing/i);
    expect(statements).not.toMatch(/Profile/i);
    expect(statements).not.toMatch(/Session/i);
    expect(statements).not.toMatch(/HostedAi/i);
  });

  it("declares exactly one table, which is that one", () => {
    expect(
      resourcesOfType(TEMPLATE, "AWS::DynamoDB::Table").map(([name]) => name),
    ).toEqual([HOUSEHOLD_TABLE]);
  });

  /* HD-3: the data path is device -> S3. A grant on the object bucket, on STS, or
   * on Cognito would put this stack in a path it has no business in - and 36.5's
   * broker is a SEPARATE role with a session policy, not this one. */
  it("holds permissions on DynamoDB and logs alone", () => {
    const services = actionsOf(TEMPLATE, FUNCTION_ROLE).map(
      (action) => action.split(":")[0],
    );

    expect([...new Set(services)].sort()).toEqual(["dynamodb", "logs"]);
  });

  /* The whole of what this build does: a GetItem of the membership pointer and a
   * Query of one household partition. A write action here would make a read-only
   * service able to change membership, which HD-5's single-writer rule allows
   * only for the transactions Story 36.4 adds. */
  it("holds the two reads and no write, no delete and no scan", () => {
    const dynamo = actionsOf(TEMPLATE, FUNCTION_ROLE)
      .filter((action) => action.startsWith("dynamodb:"))
      .sort();

    expect(dynamo).toEqual(["dynamodb:GetItem", "dynamodb:Query"]);
    for (const forbidden of [
      "dynamodb:PutItem",
      "dynamodb:UpdateItem",
      "dynamodb:DeleteItem",
      "dynamodb:TransactWriteItems",
      "dynamodb:Scan",
      "dynamodb:DeleteTable",
    ]) {
      expect(dynamo, `must not grant ${forbidden}`).not.toContain(forbidden);
    }
  });

  /* dynamodb:LeadingKeys bounds the PARTITION key. `INVITEE#` is deliberately
   * absent: this build reads no invite, so the namespace it would be looked up in
   * is not reachable either. */
  it("bounds the partition key to the two namespaces this build reads", () => {
    const statement = statementsOf(TEMPLATE, FUNCTION_ROLE).find((entry) =>
      JSON.stringify(entry.Action).includes("dynamodb:"),
    );

    expect(
      statement?.Condition?.["ForAllValues:StringLike"]?.[
        "dynamodb:LeadingKeys"
      ],
    ).toEqual(["HOUSEHOLD#*", "USER#*"]);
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
   * them reaches a partition the IAM condition does not bound. */
  it("spells every partition and sort key prefix in lib/table.ts only", () => {
    for (const literal of [
      "HOUSEHOLD#",
      "USER#",
      "INVITEE#",
      "MEMBER#",
      "INVITE#",
      "EVENT#",
    ]) {
      const declaring = RUNTIME_SOURCES.filter((file) =>
        file.code.includes(literal),
      ).map((file) => file.path);

      expect(declaring, `${literal} is composed outside lib/table.ts`).toEqual([
        "lib/table.ts",
      ]);
    }
  });

  it("spells the two fixed sort keys in lib/table.ts only", () => {
    const declaring = RUNTIME_SOURCES.filter((file) =>
      /"(META|MEMBERSHIP)"/.test(file.code),
    ).map((file) => file.path);

    expect(declaring).toEqual(["lib/table.ts"]);
  });

  /* The reverse half: the household Lambda has no notion of an entitlement
   * record, a Stripe customer or a profile, and must not name one - it reads
   * eligibility through the canonical billing path (HD-4), which Story 36.4
   * adds as an HTTPS/IAM read and never as a sort key in this table. */
  it("names no other service's records anywhere", () => {
    for (const file of RUNTIME_SOURCES) {
      for (const forbidden of [
        "ENTITLEMENT",
        "BILLING_CUSTOMER",
        "PROFILE",
        "AVATAR",
        "SESSION#",
        "stripe",
      ]) {
        expect(file.code, `${file.path} names ${forbidden}`).not.toContain(
          forbidden,
        );
      }
    }
  });

  /* HD-3: credentials live only in memory on the device, and this story brokers
   * none at all. A key, a bucket or an object prefix named in the runtime code
   * today would be a data path nobody asked for. */
  it("names no bucket, object key or brokered credential", () => {
    for (const file of RUNTIME_SOURCES) {
      for (const forbidden of [
        "hh/",
        "s3:",
        "secret_access_key",
        "session_token",
        "AssumeRole",
      ]) {
        // lib/logging.ts NAMES the forbidden log members, which is what makes
        // them unloggable; that is the one legitimate mention.
        if (file.path === "lib/logging.ts") continue;
        expect(file.code, `${file.path} names ${forbidden}`).not.toContain(
          forbidden,
        );
      }
    }
  });
});

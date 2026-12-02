import { describe, expect, it } from "vitest";

import {
  HOUSEHOLD_ANOMALIES,
  type HouseholdAnomaly,
} from "./lib/logging.ts";
import { loadTemplate, readRepoFile, resourcesOfType } from "./lib/testing/cfn.ts";

/*
 * The runbook is a TESTED artifact, following apps/api-billing's
 * src/billing-runbook.test.ts. The reason is specific rather than tidiness: an
 * operator follows §6 and §7 during an incident, when nobody is going to
 * cross-check an alarm name or a log event against the template - so a renamed
 * alarm, a renamed environment variable or a dropped anomaly name has to fail
 * here, on the change that caused it.
 *
 * docs/runbooks/household-operations.md is in household-ci.yml's trigger paths
 * for the same reason billing's is: a tested file outside them means a
 * runbook-only edit runs no CI and can land red unnoticed.
 */

const RUNBOOK = readRepoFile("docs/runbooks/household-operations.md");
const TEMPLATE = loadTemplate("apps/api-household/template.yaml");
const WORKFLOW = readRepoFile(".github/workflows/household-ci.yml");

describe("the runbook names what the template actually declares", () => {
  /* Every alarm an operator can be paged by, by its deployed name. */
  it("documents every alarm in the stack, under its deployed name", () => {
    const alarms = resourcesOfType(TEMPLATE, "AWS::CloudWatch::Alarm").map(
      ([, alarm]) =>
        String(alarm.Properties.AlarmName.value).replace(
          "${AWS::StackName}",
          "nixus-household",
        ),
    );

    expect(alarms.length).toBe(4);
    for (const name of alarms) {
      expect(RUNBOOK, `${name} is undocumented`).toContain(name);
    }
  });

  it("names the log group, its retention and the three event names", () => {
    expect(RUNBOOK).toContain("/aws/lambda/nixus-household-api");
    expect(RUNBOOK).toContain("14-day retention");
    expect(TEMPLATE.resources.HouseholdLogGroup.Properties.RetentionInDays).toBe(
      14,
    );

    for (const event of [
      "household_request",
      "household_unhandled_error",
      "household_anomaly",
    ]) {
      expect(RUNBOOK, `${event} is undocumented`).toContain(event);
    }
  });

  /* An anomaly name is what an operator greps for; a name added without a line in
   * §6 is a log event nobody knows how to act on. */
  it("documents every anomaly name the serializer can emit", () => {
    for (const anomaly of HOUSEHOLD_ANOMALIES as readonly HouseholdAnomaly[]) {
      expect(RUNBOOK, `${anomaly} is undocumented`).toContain(anomaly);
    }
  });

  it("names the table, the stack and the reservation the pipeline asserts", () => {
    expect(RUNBOOK).toContain("nixus-household");
    expect(RUNBOOK).toContain("HouseholdFunctionReservedConcurrency");
    expect(RUNBOOK).toContain(
      String(
        TEMPLATE.parameters.HouseholdFunctionReservedConcurrency.Default,
      ),
    );
  });
});

describe("§2 names the exact secrets and variables the workflow reads", () => {
  it("documents each one by the name the workflow uses", () => {
    for (const name of [
      "AWS_HOUSEHOLD_DEPLOY_ROLE_ARN",
      "HOUSEHOLD_SAM_ARTIFACT_BUCKET",
      "HOUSEHOLD_DEPLOY_ENABLED",
      "API_DOMAIN_NAME",
      "COGNITO_USER_POOL_ARN",
      "COGNITO_USER_POOL_ID",
      "ALERT_EMAIL",
    ]) {
      expect(RUNBOOK, `${name} is undocumented`).toContain(name);
      expect(WORKFLOW, `${name} is not read by the workflow`).toContain(name);
    }
  });

  /* Absent the variable the deploy job is skipped entirely, which is the control
   * that keeps the stack dark until a desktop release ships - so the runbook has
   * to say so rather than reading as "set these three and you are done". */
  it("records that the stack deploys nothing until the variable is set", () => {
    expect(RUNBOOK).toContain("skipped entirely");
    expect(WORKFLOW).toContain("vars.HOUSEHOLD_DEPLOY_ENABLED == 'true'");
  });
});

describe("§3 tells the operator not to deploy by hand", () => {
  /* Story 36.3's acceptance criterion: local deploy is impossible. The runbook is
   * where an operator would otherwise reach for `sam deploy`. */
  it("states that the operator never runs sam deploy", () => {
    expect(RUNBOOK).toContain("You never run `sam deploy` yourself");
    expect(RUNBOOK).not.toMatch(/^\s*sam deploy/m);
  });

  it("lists the offline gates that do run locally", () => {
    for (const command of [
      "pnpm --filter @nixus/api-household lint",
      "pnpm --filter @nixus/api-household typecheck",
      "pnpm --filter @nixus/api-household test",
      "pnpm --filter @nixus/api-household sam:validate",
      "pnpm --filter @nixus/api-household sam:build",
    ]) {
      expect(RUNBOOK, `${command} is undocumented`).toContain(command);
    }
  });

  /* The export name is the one value shared by three places: the sync template,
   * the pipeline's pre-deploy assertion, and this runbook's failure entry. */
  it("names the sync export the deploy asserts on", () => {
    expect(RUNBOOK).toContain("nixus-sync-bucket-arn");
    expect(WORKFLOW).toContain("nixus-sync-bucket-arn");
  });

  it("records the unauthenticated shape of the one smoke-testable route", () => {
    expect(RUNBOOK).toContain("/v1/household/me");
    expect(RUNBOOK).toContain('{"membership":null,"pending_invites":[]}');
  });
});

describe("every runbook command is safe to paste", () => {
  const blocks = [...RUNBOOK.matchAll(/```bash\n([\s\S]*?)```/g)].map(
    (match) => match[1] as string,
  );

  it("has bash blocks at all, so this guard is not vacuous", () => {
    expect(blocks.length).toBeGreaterThan(5);
  });

  it("sets a strict shell in every block", () => {
    for (const block of blocks) {
      expect(block.trimStart().startsWith("set -euo pipefail"), block).toBe(
        true,
      );
    }
  });

  /* NFR-5 and HD-5: no procedure may read the invite HMAC key's value, and none
   * may dump membership. `describe-parameters` returns metadata only, which is
   * the call §1.2 already uses. */
  it("reads no secret value and no membership record", () => {
    for (const forbidden of [
      "ssm get-parameter",
      "--with-decryption",
      "dynamodb scan",
      "dynamodb get-item",
      "dynamodb query",
      "get-secret-value",
      "dynamodb delete-table",
    ]) {
      expect(RUNBOOK, `the runbook uses ${forbidden}`).not.toContain(forbidden);
    }
  });

  /* Every AWS call in this runbook is single-region, and a missing --region is how
   * an operator runs a procedure against the wrong one. */
  it("pins the region on every aws call", () => {
    for (const block of blocks) {
      if (!block.includes("aws ")) continue;
      expect(block, block).toContain("--region us-east-1");
    }
  });
});

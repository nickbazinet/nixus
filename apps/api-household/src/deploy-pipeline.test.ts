import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

import { REPO_ROOT, readRepoFile } from "./lib/testing/cfn.ts";

/*
 * Delivery-pipeline contract. A static AWS key, a missing environment gate, a
 * pre-deploy assertion that silently stopped running, or a step that could read
 * the invite-email HMAC key is a security or availability regression rather than a
 * bug, and none of it is reachable from a unit test.
 *
 * Story 36.3's acceptance criterion "local deploy is impossible (no long-lived keys
 * referenced; only sam:validate/sam:build scripts)" is half asserted here and half
 * in src/template-scaffold.test.ts, which checks the package's script list.
 */

const WORKFLOW_TEXT = readRepoFile(".github/workflows/household-ci.yml");
const SAMCONFIG_TEXT = readFileSync(
  fileURLToPath(new URL("../samconfig.toml", import.meta.url)),
  "utf8",
);

/* Comments are stripped before credential scanning: the workflow deliberately
 * NAMES the calls it refuses to make - `get-parameter`, `--with-decryption` - and
 * a raw text scan would match that rationale. */
const WORKFLOW_DIRECTIVES = WORKFLOW_TEXT.split("\n")
  .filter((line) => !line.trimStart().startsWith("#"))
  .join("\n");

/* A GitHub Actions workflow is an untyped document; this test is its boundary. */
/* eslint-disable @typescript-eslint/no-explicit-any */
const WORKFLOW = parse(WORKFLOW_TEXT) as any;

const TRIGGERS = WORKFLOW.on ?? WORKFLOW[true as never];
const VERIFY = WORKFLOW.jobs.verify;
const DEPLOY = WORKFLOW.jobs.deploy;

function runCommands(job: { steps: { run?: string }[] }): string {
  return job.steps.map((step) => step.run ?? "").join("\n");
}

function matchesStep(entry: any, fragment: string): boolean {
  return `${entry.name ?? ""}\n${entry.uses ?? ""}`.includes(fragment);
}

/** Fails naming the step rather than throwing a bare TypeError on a renamed step. */
function step(job: { steps: any[] }, fragment: string): any {
  const found = job.steps.find((entry) => matchesStep(entry, fragment));
  expect(found, `no step matching "${fragment}"`).toBeDefined();
  return found;
}

function stepIndex(job: { steps: any[] }, fragment: string): number {
  const index = job.steps.findIndex((entry) => matchesStep(entry, fragment));
  expect(index, `no step matching "${fragment}"`).toBeGreaterThan(-1);
  return index;
}
/* eslint-enable @typescript-eslint/no-explicit-any */

describe("no long-lived AWS credentials", () => {
  it("never references a static AWS access key pair anywhere", () => {
    for (const forbidden of [
      "AWS_ACCESS_KEY_ID",
      "AWS_SECRET_ACCESS_KEY",
      "AWS_SESSION_TOKEN",
      "aws-access-key-id",
      "aws-secret-access-key",
      "aws configure",
      "AWS_PROFILE",
      "~/.aws",
      "sam deploy --guided",
    ]) {
      expect(
        WORKFLOW_DIRECTIVES.toLowerCase(),
        `${forbidden} must be absent`,
      ).not.toContain(forbidden.toLowerCase());
    }

    // The only credential acquisition in the whole workflow.
    expect(
      WORKFLOW_DIRECTIVES.match(/configure-aws-credentials/g),
    ).toHaveLength(1);
  });

  it("assumes the household-specific deploy role through OIDC", () => {
    const credentials = step(DEPLOY, "aws-actions/configure-aws-credentials");

    expect(credentials.uses).toBe("aws-actions/configure-aws-credentials@v6");
    expect(credentials.with["role-to-assume"]).toContain(
      "AWS_HOUSEHOLD_DEPLOY_ROLE_ARN",
    );
    expect(credentials.with["aws-region"]).toBe("us-east-1");

    // Never another service's role: each bootstrap scopes every permission to its
    // own stack, so neither can deploy this one.
    for (const other of [
      "AWS_BEDROCK_DEPLOY_ROLE_ARN",
      "AWS_ACCOUNT_DEPLOY_ROLE_ARN",
      "AWS_BILLING_DEPLOY_ROLE_ARN",
      "AWS_SYNC_DEPLOY_ROLE_ARN",
    ]) {
      expect(WORKFLOW_DIRECTIVES).not.toContain(other);
    }
  });

  it("requests id-token only for the deploy job and keeps the default read-only", () => {
    expect(WORKFLOW.permissions).toEqual({ contents: "read" });
    expect(DEPLOY.permissions).toEqual({
      "id-token": "write",
      contents: "read",
    });
    expect(VERIFY.permissions).toBeUndefined();
  });

  it("gives the verify job no AWS credentials at all", () => {
    const usesCredentials = VERIFY.steps.some((entry: { uses?: string }) =>
      entry.uses?.startsWith("aws-actions/configure-aws-credentials"),
    );
    expect(usesCredentials).toBe(false);
  });

  it("commits no account-specific literal", () => {
    expect(WORKFLOW_DIRECTIVES).not.toContain("us-east-1_");
    expect(WORKFLOW_DIRECTIVES).not.toMatch(/\barn:aws:/);
    expect(WORKFLOW_DIRECTIVES).not.toMatch(/\b\d{12}\b/);
  });
});

describe("protected default-branch deployment", () => {
  it("gates deployment behind the protected production environment", () => {
    expect(DEPLOY.environment).toBe("production");
    expect(DEPLOY.needs).toBe("verify");
  });

  /* Absent the variable this job is skipped entirely, which is what keeps the
   * stack dark until a desktop release ships. */
  it("skips the deploy job entirely unless the repository opts in", () => {
    expect(DEPLOY.if).toContain("vars.HOUSEHOLD_DEPLOY_ENABLED == 'true'");
  });

  it("permits a default-branch push or a dispatch, and never a pull request", () => {
    expect(Object.keys(TRIGGERS)).toContain("workflow_dispatch");
    expect(TRIGGERS.push.branches).toEqual(["master", "main"]);

    // The branch check sits outside the trigger check, so it constrains BOTH
    // paths - a dispatch from a feature branch is refused like a push would be.
    expect(DEPLOY.if).toContain("github.ref == 'refs/heads/master'");
    expect(DEPLOY.if).toContain("github.event_name == 'push'");
    expect(DEPLOY.if).toContain("github.event_name == 'workflow_dispatch'");
    expect(DEPLOY.if).not.toContain("pull_request");
  });

  /* Cancelling `sam deploy` mid-flight abandons the stack in UPDATE_IN_PROGRESS,
   * which blocks every later deployment until an operator intervenes. */
  it("never cancels an in-flight deployment, while verification stays cancellable", () => {
    expect(WORKFLOW.concurrency["cancel-in-progress"]).toBe(true);
    expect(DEPLOY.concurrency).toEqual({
      group: "household-deploy-production",
      "cancel-in-progress": false,
    });
    expect(DEPLOY.concurrency.group).not.toContain("github.ref");
  });

  it("triggers on this service, the shared contract, the runbook and the lockfile", () => {
    for (const path of [
      "apps/api-household/**",
      "packages/shared/**",
      ".github/workflows/household-ci.yml",
      "docs/runbooks/household-operations.md",
      "pnpm-lock.yaml",
    ]) {
      expect(TRIGGERS.pull_request.paths, path).toContain(path);
      expect(TRIGGERS.push.paths, path).toContain(path);
    }
  });

  /* Deliberately ASYMMETRIC, and the asymmetry is the control. The bootstrap stack
   * grants the deploy role the permissions the pre-deploy assertions need and is
   * applied by hand, so merging a bootstrap change must not trigger a deploy
   * against a role that does not hold the grant yet. The sync template is out of
   * the push trigger for a sibling reason: `infra/sync/**` is sync-infra.yml's to
   * deploy. */
  it("verifies both infra templates on a PR but deploys on neither's merge", () => {
    expect(TRIGGERS.pull_request.paths).toContain(
      "infra/bootstrap/household-oidc-deploy.yaml",
    );
    expect(TRIGGERS.pull_request.paths).toContain("infra/sync/template.yaml");

    // Neither TEMPLATE path is in the push trigger. `infra/household/**` - the
    // live isolation matrix - deliberately IS: a change to the release gate must
    // re-run the gate, and the deploy it re-runs first is a no-op change set
    // when nothing else moved.
    for (const path of TRIGGERS.push.paths as string[]) {
      if (!path.startsWith("infra")) continue;
      expect(path, `${path} must not deploy on merge`).toBe("infra/household/**");
    }
    expect(WORKFLOW_TEXT).toContain("Deliberately NOT symmetric");
    expect(WORKFLOW_TEXT).toContain("failing closed on authorization");
  });
});

describe("verify job runs every prescribed check", () => {
  it("installs with a frozen lockfile and runs lint, typecheck, test, validate, build", () => {
    const commands = runCommands(VERIFY);

    expect(commands).toContain("pnpm install --frozen-lockfile");
    expect(commands).toContain("pnpm --filter @nixus/api-household lint");
    expect(commands).toContain("pnpm --filter @nixus/api-household typecheck");
    expect(commands).toContain("pnpm --filter @nixus/api-household test");
    expect(commands).toContain(
      "pnpm --filter @nixus/api-household sam:validate",
    );
    expect(commands).toContain("pnpm --filter @nixus/api-household sam:build");
  });

  it("also verifies the shared contract this service consumes", () => {
    const commands = runCommands(VERIFY);
    expect(commands).toContain("pnpm --filter @nixus/shared typecheck");
    expect(commands).toContain("pnpm --filter @nixus/shared test");
  });

  /* The bootstrap is plain CloudFormation, so `sam validate` never sees it.
   * cfn-lint is pinned to a minor series, as infra/sync/sync-infra.yml does: a new
   * release adding a rule must not turn an unrelated push red, and one dropping a
   * rule must not silently stop checking this template. */
  it("lints the bootstrap template with a pinned cfn-lint", () => {
    const commands = runCommands(VERIFY);

    expect(commands).toContain(
      "cfn-lint infra/bootstrap/household-oidc-deploy.yaml",
    );
    expect(commands).toContain('pip install "cfn-lint==1.57.*"');
    expect(
      existsSync(
        fileURLToPath(
          new URL("infra/bootstrap/household-oidc-deploy.yaml", REPO_ROOT),
        ),
      ),
    ).toBe(true);
  });

  it("provisions the SAM CLI and a Node version the Lambda's runtime supports", () => {
    expect(
      VERIFY.steps.some((entry: { name?: string }) =>
        entry.name?.includes("Setup AWS SAM CLI"),
      ),
    ).toBe(true);
    expect(step(VERIFY, "actions/setup-node").with["node-version"]).toBe(24);
    expect(step(DEPLOY, "actions/setup-node").with["node-version"]).toBe(24);
  });
});

describe("pre-deploy assertions all run, in order, before the deploy", () => {
  const ORDERED = [
    "aws-actions/configure-aws-credentials",
    "Assert the shared domain still accepts API mappings",
    "Assert the nixus-api resource server holds all four scopes",
    "Assert the invite-email HMAC SecureString exists",
    "Assert nixus-sync still exports the object bucket ARN",
    "Assert the Bedrock stack that owns the domain exists",
    "Deploy stack",
  ];

  it("orders them after the credential step and before `sam deploy`", () => {
    const indices = ORDERED.map((fragment) => stepIndex(DEPLOY, fragment));
    expect(indices).toEqual([...indices].sort((a, b) => a - b));
  });

  /* An API mapping is only honoured in an API-mapping routing mode; in
   * ROUTING_RULE_ONLY it is created and silently never matches. */
  it("refuses a routing mode that would ignore the mapping", () => {
    const script = step(DEPLOY, "still accepts API mappings").run as string;

    expect(script).toContain("apigatewayv2 get-domain-name");
    expect(script).toContain("API_MAPPING_ONLY");
    expect(script).toContain("ROUTING_RULE_THEN_API_MAPPING");
    expect(script).toContain("exit 1");
    expect(script).toContain("set -euo pipefail");
  });

  /* The `household` scope must exist before any client requests it - Cognito
   * refuses an authorize request naming a scope the resource server does not have
   * - and UpdateResourceServer is a FULL REPLACE, so a list submitted without one
   * of the other three takes that service down. All four are asserted together. */
  it("asserts all FOUR resource-server scopes", () => {
    const script = step(DEPLOY, "holds all four scopes").run as string;

    expect(script).toContain("cognito-idp describe-resource-server");
    expect(script).toContain("--identifier");
    expect(script).toContain("grep -Fxq");
    expect(script).toContain("exit 1");

    expect(DEPLOY.env.REQUIRED_COGNITO_SCOPES).toBe(
      "ai.invoke billing household profile",
    );
    expect(DEPLOY.env.COGNITO_RESOURCE_SERVER_IDENTIFIER).toBe("nixus-api");
  });

  /* HD-3: the object bucket belongs to nixus-sync and is consumed through its
   * export. Asserted BEFORE the deploy, because a change set importing a missing
   * export fails mid-change-set and leaves the stack in a rollback. */
  it("asserts the sync bucket-ARN export exists and the sync stack is steady", () => {
    const script = step(DEPLOY, "still exports the object bucket ARN")
      .run as string;

    expect(script).toContain("cloudformation list-exports");
    expect(script).toContain("${SYNC_BUCKET_ARN_EXPORT_NAME}");
    expect(script).toContain("CREATE_COMPLETE");
    expect(script).toContain("exit 1");
    expect(DEPLOY.env.SYNC_STACK_NAME).toBe("nixus-sync");
    expect(DEPLOY.env.SYNC_BUCKET_ARN_EXPORT_NAME).toBe("nixus-sync-bucket-arn");
  });

  it("asserts the stack that owns the domain is deployed and steady", () => {
    const script = step(DEPLOY, "Bedrock stack that owns the domain")
      .run as string;

    expect(script).toContain("cloudformation describe-stacks");
    expect(script).toContain("CREATE_COMPLETE");
    expect(script).toContain("UPDATE_COMPLETE");
    expect(script).toContain("exit 1");
    expect(DEPLOY.env.BEDROCK_STACK_NAME).toBe("nixus-bedrock-api");
  });
});

describe("no step can read the invite-email HMAC key", () => {
  /* The load-bearing assertion of this file. `describe-parameters` returns
   * metadata and has no way to return a value; `get-parameter` would put the key
   * that makes every stored invite hash irreversible into a workflow run's reach
   * (HD-5), and `--with-decryption` is the flag that makes it plaintext. */
  it("uses describe-parameters only, and never a value read", () => {
    expect(WORKFLOW_DIRECTIVES).toContain("ssm describe-parameters");

    for (const forbidden of [
      "get-parameter",
      "get-parameters",
      "--with-decryption",
      "WithDecryption",
      "secretsmanager",
      "get-secret-value",
    ]) {
      expect(
        WORKFLOW_DIRECTIVES,
        `${forbidden} must be absent from every step`,
      ).not.toContain(forbidden);
    }
  });

  it("asserts the parameter NAME and TYPE, and compares nothing else", () => {
    const script = step(DEPLOY, "invite-email HMAC SecureString").run as string;

    expect(script).toContain("Key=Name,Option=Equals");
    // A parameter created as a plain `String` holds the key unencrypted and the
    // Lambda's WithDecryption read would still succeed, so the TYPE is what makes
    // that misconfiguration visible.
    expect(script).toContain("Parameters[0].Type");
    expect(script).toContain('test "${type}" = "SecureString"');
    expect(script).toContain("exit 1");
    // `Values=` is the filter's own syntax; a `.Value` PROJECTION is what would
    // put the key into the run log, and there is none.
    expect(script).not.toContain("Parameters[0].Value");
    expect(script).not.toContain("Parameter.Value");
  });

  it("names the parameter path and never a key value", () => {
    expect(DEPLOY.env.INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME).toBe(
      "/nixus-household/invite-email-hmac-key",
    );
    expect(WORKFLOW_DIRECTIVES).not.toContain("HMAC_KEY=");
    expect(WORKFLOW_DIRECTIVES).not.toContain("openssl rand");
  });

  it("writes nothing to a run output, summary, or environment file", () => {
    for (const leak of ["GITHUB_STEP_SUMMARY", "GITHUB_OUTPUT", "GITHUB_ENV"]) {
      expect(WORKFLOW_DIRECTIVES, leak).not.toContain(leak);
    }
  });

  /* NFR-5: no step may print membership data. There is no `dynamodb get-item`,
   * `query` or `scan` anywhere, and the deploy role holds no data action on the
   * table either. */
  it("reads no membership record at any point", () => {
    for (const forbidden of [
      "dynamodb get-item",
      "dynamodb query",
      "dynamodb scan",
      "dynamodb put-item",
      "s3 cp",
      "s3api get-object",
    ]) {
      expect(WORKFLOW_DIRECTIVES, forbidden).not.toContain(forbidden);
    }
  });
});

describe("deploy step", () => {
  /* CloudFormation PRESERVES a previous value for any parameter a deploy omits,
   * which is how a superseded value survives a deploy and nobody notices - so
   * every parameter the template declares has to be passed explicitly. */
  it("passes EVERY template parameter in --parameter-overrides", () => {
    const commands = runCommands(DEPLOY);

    expect(commands).toContain("sam deploy");
    expect(commands).toContain("--no-fail-on-empty-changeset");
    expect(commands).toContain("--no-confirm-changeset");

    for (const parameter of [
      "CognitoUserPoolArn=",
      "CognitoUserPoolId=",
      "ApiDomainName=",
      "AlertEmail=",
      "HouseholdFunctionReservedConcurrency=",
      "DeploymentRevision=",
    ]) {
      expect(commands, `missing override ${parameter}`).toContain(parameter);
    }

    expect(step(DEPLOY, "Deploy stack")["working-directory"]).toBe(
      "apps/api-household",
    );
  });

  it("uploads to the explicit bootstrap-owned bucket under a stable prefix", () => {
    const commands = runCommands(DEPLOY);

    expect(commands).toContain("--s3-bucket");
    expect(commands).toContain('"${SAM_ARTIFACT_BUCKET}"');
    expect(commands).toContain('test -n "${SAM_ARTIFACT_BUCKET}"');
    expect(WORKFLOW_TEXT).toContain("SAM_ARTIFACT_PREFIX: nixus-household");
    expect(SAMCONFIG_TEXT).toContain("resolve_s3 = false");
  });

  it("builds the artifact before deploying it", () => {
    expect(stepIndex(DEPLOY, "Build SAM application")).toBeLessThan(
      stepIndex(DEPLOY, "Deploy stack"),
    );
  });

  it("names no second stack to deploy anywhere", () => {
    expect(DEPLOY.env.HOUSEHOLD_STACK_NAME).toBe("nixus-household");
    expect(SAMCONFIG_TEXT).toContain('stack_name = "nixus-household"');
    expect(SAMCONFIG_TEXT).toContain('region = "us-east-1"');
    // The other four stacks appear only as names this deploy READS.
    expect(runCommands(DEPLOY)).not.toContain("--stack-name nixus-sync");
  });

  /* CAPABILITY_NAMED_IAM would let the stack create a named IAM resource, which
   * the application template never does and which the bootstrap's prefix grants
   * could not bound. */
  it("pins the capability set to CAPABILITY_IAM and never named-IAM", () => {
    expect(SAMCONFIG_TEXT).toContain('capabilities = "CAPABILITY_IAM"');
    expect(SAMCONFIG_TEXT).not.toContain("CAPABILITY_NAMED_IAM");
    expect(SAMCONFIG_TEXT).toContain("confirm_changeset = false");
    expect(SAMCONFIG_TEXT).toContain("lint = true");
    expect(SAMCONFIG_TEXT).not.toMatch(/^parameter_overrides\s*=/m);
  });
});

describe("post-deploy gates", () => {
  const MAPPING_GATE = "existing mappings on the shared domain are unchanged";
  const ROUTING_GATE =
    "profile, billing and hosted-AI routes still reach their own stacks";
  const SMOKE_GATE = "refuses an unauthenticated call";
  const MATRIX_GATE = "Live household isolation matrix";

  it("runs every gate after the deploy", () => {
    const deployIndex = stepIndex(DEPLOY, "Deploy stack");

    for (const fragment of [
      MAPPING_GATE,
      ROUTING_GATE,
      "household table is still PITR-enabled",
      "reserved concurrency is in force",
      SMOKE_GATE,
      MATRIX_GATE,
    ]) {
      expect(stepIndex(DEPLOY, fragment), fragment).toBeGreaterThan(deployIndex);
    }
  });

  /* HD-13's release gate (Story 36.5). The authenticated proofs this pipeline
   * CAN make: the credentials are minted by the deployed broker from a real
   * user's access token, so nothing long-lived is held anywhere. */
  describe("the live isolation matrix", () => {
    const MATRIX = step(DEPLOY, MATRIX_GATE);
    const script = MATRIX.run as string;

    it("is the LAST step of the deploy job, after every other gate", () => {
      expect(DEPLOY.steps[DEPLOY.steps.length - 1]?.name).toBe(MATRIX.name);
    });

    it("runs the committed script and nothing else", () => {
      expect(script).toContain("infra/household/live-isolation-test.py");
      expect(existsSync(
        new URL("../../../infra/household/live-isolation-test.py", import.meta.url),
      )).toBe(true);
      expect(script.trimStart().startsWith("set -euo pipefail")).toBe(true);
    });

    /* A violation must FAIL the run. `continue-on-error` here would turn a
     * release gate into a notification. */
    it("cannot be soft-failed", () => {
      expect(MATRIX["continue-on-error"]).toBeUndefined();
      expect(MATRIX.if).toBeUndefined();
      expect(script).not.toContain("|| true");
      expect(script).not.toContain("exit 0");
    });

    /* The test users are secrets, never repository variables: a variable is
     * readable by anyone who can read the repository settings, and these are
     * real credentials for real accounts in the production pool. */
    it("takes every test credential from secrets", () => {
      const env = JSON.stringify(MATRIX.env);

      for (const name of [
        "NIXUS_HOUSEHOLD_TEST_POOL_CLIENT_ID",
        "NIXUS_HOUSEHOLD_TEST_USER_A_USERNAME",
        "NIXUS_HOUSEHOLD_TEST_USER_A_PASSWORD",
        "NIXUS_HOUSEHOLD_TEST_USER_B_USERNAME",
        "NIXUS_HOUSEHOLD_TEST_USER_C_USERNAME",
        "NIXUS_HOUSEHOLD_TEST_USER_D_USERNAME",
        // Story 37.1's removed-member fixture (FR-42).
        "NIXUS_HOUSEHOLD_TEST_USER_E_USERNAME",
        "NIXUS_HOUSEHOLD_TEST_USER_E_PASSWORD",
      ]) {
        expect(env, `${name} is not wired`).toContain(name);
        expect(env, `${name} must come from secrets`).toContain(
          `secrets.${name}`,
        );
      }
      expect(env).not.toContain("vars.NIXUS_HOUSEHOLD_TEST");
    });

    /* It must never be runnable from a workstation: local AWS calls are
     * prohibited, and the credentials it uses do not exist there. */
    it("is reachable from no package script", () => {
      const packageJson = readRepoFile("apps/api-household/package.json");
      expect(packageJson).not.toContain("live-isolation");
    });

    /* The matrix proves ISOLATION; it must not be able to change membership.
     * No route that writes membership may appear in it, and nothing deletes. */
    it("mutates no membership and deletes nothing it did not write", () => {
      const matrix = readRepoFile("infra/household/live-isolation-test.py");

      for (const forbidden of [
        '"/invites"',
        "handleCreate",
        "delete_bucket",
        "put_bucket_policy",
        "dynamodb",
      ]) {
        expect(matrix, `the matrix uses ${forbidden}`).not.toContain(forbidden);
      }
      // Structured so Epic 37 adds the removed-member and grace-member cases
      // rather than rewriting it (the story's own acceptance criterion).
      expect(matrix).toContain("EPIC_37_PLACEHOLDERS");
      expect(matrix).toContain("removed_member_denied_after_900s");
      expect(matrix).toContain("grace_member_is_read_only");
    });

    /* The runbook is where an operator decides whether a release may ship. */
    it("is marked release-blocking in the runbook", () => {
      const runbook = readRepoFile("docs/runbooks/household-operations.md");

      expect(runbook).toContain("infra/household/live-isolation-test.py");
      expect(runbook).toContain("release-blocking");
      expect(script).toContain("python3");
    });
  });

  /* Adding a mapping under a domain THREE other stacks already share is the one
   * change in this deploy that can break services it does not own. */
  it("proves the catch-all and the profile and billing mappings are unchanged", () => {
    const script = step(DEPLOY, MAPPING_GATE).run as string;

    expect(script).toContain("apigatewayv2 get-api-mappings");
    expect(script).toContain("--logical-resource-id HostedAiApi");
    expect(script).toContain('select((.ApiMappingKey // "") == "")');
    expect(script).toContain('select(.ApiMappingKey == "v1/profile")');
    expect(script).toContain('select(.ApiMappingKey == "v1/billing")');
    expect(script).toContain('test "${catch_all}" = "${bedrock_api_id}"');
    expect(script).toContain('test "${profile_mapped}" = "${profile_api_id}"');
    expect(script).toContain('test "${billing_mapped}" = "${billing_api_id}"');
    expect(script).toContain("exit 1");
  });

  it("proves the new v1/household mapping points at this stack's API on stage v1", () => {
    const script = step(DEPLOY, MAPPING_GATE).run as string;

    expect(script).toContain('select(.ApiMappingKey == "v1/household")');
    expect(script).toContain("HouseholdApiId");
    expect(script).toContain(
      'test "${household_mapped}" = "${household_api_id}"',
    );
    expect(script).toContain('test "${household_stage}" = "v1"');
  });

  /* The mapping assertions prove the CONFIGURATION; this proves the deployed
   * reality, which is the half that catches a longest-prefix surprise. A 403 or
   * 404 means the request reached the wrong API. */
  it("calls the other three stacks' routes and expects their own 401", () => {
    const script = step(DEPLOY, ROUTING_GATE).run as string;

    expect(script).toContain("v1/profile");
    expect(script).toContain("v1/billing/entitlement");
    expect(script).toContain("v1/ai/status");
    expect(script).toContain('test "${code}" = "401"');
    expect(script).toContain('.error.code == "unauthorized"');
    expect(script).toContain("exit 1");
    // No gate ever sends a token.
    expect(script).not.toContain("Authorization:");
  });

  it("asserts the retained table keeps point-in-time recovery after every deploy", () => {
    const script = step(DEPLOY, "household table is still PITR-enabled")
      .run as string;

    expect(script).toContain("describe-continuous-backups");
    expect(script).toContain("HouseholdTableName");
    expect(script).toContain('test "${pitr}" = "ENABLED"');
  });

  /* `0` is distinguished from the configured value on purpose: a reservation of
   * zero makes the function INERT - every invocation throttled - and it is the one
   * value that would look like a successful reservation in a template diff. */
  it("distinguishes a real reservation from None and from 0", () => {
    const script = step(DEPLOY, "reserved concurrency is in force")
      .run as string;

    expect(script).toContain("lambda get-function-concurrency");
    expect(script).toContain('test "${reserved}" != "None"');
    expect(script).toContain('test "${reserved}" != "0"');
    expect(script).toContain(
      'test "${reserved}" = "${HOUSEHOLD_FUNCTION_RESERVED_CONCURRENCY}"',
    );
    expect(DEPLOY.env.HOUSEHOLD_FUNCTION_RESERVED_CONCURRENCY).toBe("10");
  });

  /* The only smoke test this pipeline can make: every household route requires
   * the scope, and no user token exists in CI. It still proves the two things that
   * matter - the mapping routes /v1/household/me here, and the gateway response
   * carries NO envelope, because the closed union cannot name an unauthenticated
   * call (HD-12). */
  it("smoke-tests the unauthenticated refusal and nothing authenticated", () => {
    const script = step(DEPLOY, SMOKE_GATE).run as string;

    expect(script).toContain("/v1/household/me");
    expect(script).toContain('test "${code}" = "401"');
    expect(script).toContain('has("error") | not');
    expect(script).toContain('has("message") and has("request_id")');
    expect(script).not.toContain("Authorization:");
    expect(script).not.toContain("/v1/household/credentials");
  });

  it("uses unique temp files in every gate that writes one", () => {
    for (const fragment of [MAPPING_GATE, ROUTING_GATE, SMOKE_GATE]) {
      const script = step(DEPLOY, fragment).run as string;
      expect(script, fragment).toContain("mktemp -d");
      expect(script, fragment).toContain("trap cleanup EXIT");
      expect(script, fragment).not.toContain("/tmp/");
    }
  });
});

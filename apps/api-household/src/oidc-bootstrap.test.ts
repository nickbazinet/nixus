import { describe, expect, it } from "vitest";

import {
  actionsOf,
  loadTemplate,
  readRepoFile,
  resourcesOfType,
  statementsOf,
  type CfnTemplate,
  type IamStatement,
} from "./lib/testing/cfn.ts";

/*
 * Contract for the one-time OIDC bootstrap (infra/bootstrap/household-oidc-deploy.yaml,
 * written in Story 36.1 and applied by hand). Modelled on
 * apps/api-billing/src/oidc-bootstrap.test.ts, and this is the offline gate that
 * story could not have: the file existed before this package did.
 *
 * Four properties matter more than anything else here and none is visible from the
 * application stack:
 *
 *   1. the deploy role's trust is an EXACT subject match, because a loose one is
 *      account-wide privilege escalation reachable from any fork or branch;
 *   2. the pipeline cannot destroy the membership table, which is not
 *      reconstructible - a lost table un-households every member and orphans
 *      their objects;
 *   3. the pipeline cannot read one byte of user data. The household data path is
 *      device -> S3 (HD-3), so a workflow run holding these credentials must not
 *      be able to read a household's or a person's objects; and
 *   4. the pipeline cannot read the invite-email HMAC key, which is what keeps a
 *      stolen table dump from being matched against an email list (HD-5, NFR-5).
 */

const BOOTSTRAP = loadTemplate("infra/bootstrap/household-oidc-deploy.yaml");

const DEPLOY_ROLE = "HouseholdDeployRole";
const MANAGED_POLICIES = [
  "HouseholdDeployObservabilityPolicy",
  "HouseholdDeployEventsAndArtifactsPolicy",
] as const;

function managedStatements(logicalId: string): IamStatement[] {
  return BOOTSTRAP.resources[logicalId].Properties.PolicyDocument
    .Statement as IamStatement[];
}

function actionsIn(statement: IamStatement): string[] {
  return Array.isArray(statement.Action) ? statement.Action : [statement.Action];
}

/** Every statement the deploy role holds, inline and attached. */
function allStatements(): IamStatement[] {
  return [
    ...statementsOf(BOOTSTRAP, DEPLOY_ROLE),
    ...MANAGED_POLICIES.flatMap(managedStatements),
  ];
}

function allActions(): string[] {
  return allStatements().flatMap(actionsIn);
}

function statementWith(sid: string): IamStatement {
  const found = allStatements().find((statement) => statement.Sid === sid);
  expect(found, `no statement with Sid ${sid}`).toBeDefined();
  return found!;
}

function denies(): IamStatement[] {
  return allStatements().filter((statement) => statement.Effect === "Deny");
}

describe("the bootstrap is the out-of-band step, applied by hand", () => {
  it("declares itself one-time and is applied by no workflow", () => {
    expect(BOOTSTRAP.text).toContain("ONE-TIME");

    const workflow = readRepoFile(".github/workflows/household-ci.yml");
    // The workflow may LINT the bootstrap; it may never deploy it.
    expect(workflow).not.toMatch(/sam deploy[\s\S]{0,400}household-oidc-deploy/);
    expect(workflow).not.toMatch(
      /cloudformation (deploy|create-stack|update-stack)/,
    );
  });
});

describe("the deploy role's trust is an exact subject match", () => {
  const trust =
    BOOTSTRAP.resources[DEPLOY_ROLE].Properties.AssumeRolePolicyDocument
      .Statement[0];

  it("pins the repository and the environment with StringEquals", () => {
    expect(Object.keys(trust.Condition)).toEqual(["StringEquals"]);
    expect(
      trust.Condition.StringEquals["token.actions.githubusercontent.com:sub"],
    ).toEqual({
      __cfn: "Sub",
      value: "repo:${GitHubOrg}/${GitHubRepo}:environment:${GitHubEnvironment}",
    });
  });

  it("resolves to exactly repo:nickbazinet/nixus:environment:production", () => {
    expect(BOOTSTRAP.parameters.GitHubOrg.Default).toBe("nickbazinet");
    expect(BOOTSTRAP.parameters.GitHubRepo.Default).toBe("nixus");
    expect(BOOTSTRAP.parameters.GitHubEnvironment.Default).toBe("production");
  });

  it("uses no wildcard or prefix match anywhere in the trust policy", () => {
    const serialized = JSON.stringify(trust);

    expect(serialized).not.toContain("StringLike");
    expect(serialized).not.toContain("ForAnyValue");
    expect(serialized).not.toContain("*");
  });

  it("restricts the audience to sts.amazonaws.com", () => {
    expect(
      trust.Condition.StringEquals["token.actions.githubusercontent.com:aud"],
    ).toBe("sts.amazonaws.com");
    expect(trust.Action).toBe("sts:AssumeRoleWithWebIdentity");
  });

  /* Derived, not created: an account holds one provider per issuer URL and this
   * one already exists, retained, from the hosted-AI bootstrap. */
  it("derives the provider ARN rather than creating a second provider", () => {
    expect(trust.Principal.Federated).toEqual({
      __cfn: "Sub",
      value:
        "arn:${AWS::Partition}:iam::${AWS::AccountId}:oidc-provider/token.actions.githubusercontent.com",
    });
    expect(resourcesOfType(BOOTSTRAP, "AWS::IAM::OIDCProvider")).toEqual([]);
  });

  it("caps the session at an hour", () => {
    expect(BOOTSTRAP.resources[DEPLOY_ROLE].Properties.MaxSessionDuration).toBe(
      3600,
    );
  });
});

describe("no administrator access and no wildcard actions", () => {
  it("attaches no AWS-managed policy to the role", () => {
    expect(
      BOOTSTRAP.resources[DEPLOY_ROLE].Properties.ManagedPolicyArns,
    ).toBeUndefined();

    for (const forbidden of [
      "AdministratorAccess",
      "PowerUserAccess",
      "IAMFullAccess",
      "AmazonDynamoDBFullAccess",
      "AmazonS3FullAccess",
    ]) {
      expect(BOOTSTRAP.text, forbidden).not.toContain(forbidden);
    }
  });

  it("never grants a wildcard action, inline or attached", () => {
    for (const action of allActions()) {
      expect(action, `grants ${action}`).not.toMatch(/\*/);
      expect(action, action).toMatch(/^[a-z0-9-]+:[A-Za-z]+$/);
    }
  });

  it("keeps the only wildcard action in the bucket's TLS Deny", () => {
    const statement =
      BOOTSTRAP.resources.SamArtifactBucketPolicy.Properties.PolicyDocument
        .Statement[0];

    expect(statement.Action).toBe("s3:*");
    expect(statement.Effect).toBe("Deny");
  });

  /* A resource wildcard is permitted ONLY where the AWS call accepts no ARN at
   * all. Asserted as an exhaustive list, so a new unscoped statement is a
   * deliberate edit to this test. */
  it("uses a resource wildcard only where the action has no ARN to scope to", () => {
    const unscoped = allStatements()
      .filter(
        (statement) =>
          statement.Effect === "Allow" &&
          (statement.Resource === "*" ||
            (Array.isArray(statement.Resource) &&
              statement.Resource.includes("*"))),
      )
      .map((statement) => statement.Sid)
      .sort();

    expect(unscoped).toEqual([
      "FindExplicitLogGroups",
      "ProveTheHmacKeyExists",
      "TemplateValidationAndExportsAreNotStackScoped",
    ]);
  });

  it("gives every statement a Sid", () => {
    for (const statement of allStatements()) {
      expect(statement.Sid, JSON.stringify(statement.Action)).toBeDefined();
    }
  });
});

describe("the role cannot escalate itself", () => {
  it("denies every IAM write against its own ARN", () => {
    const deny = statementWith("NeverModifyThisRole");

    expect(deny.Effect).toBe("Deny");
    for (const action of [
      "iam:CreateRole",
      "iam:DeleteRole",
      "iam:UpdateAssumeRolePolicy",
      "iam:PutRolePolicy",
      "iam:AttachRolePolicy",
      "iam:PassRole",
    ]) {
      expect(actionsIn(deny), action).toContain(action);
    }
    expect(JSON.stringify(deny.Resource)).toContain(
      "role/${ApplicationStackName}-github-deploy",
    );
  });

  /* THE statement that bounds this pipeline's reach into user data. Written as
   * NotResource rather than as a Deny naming the sync bucket: a Deny built from a
   * bucket NAME goes silently inert the day the bucket is renamed or a second one
   * is added. */
  it("denies every S3 object action outside its own artifact bucket", () => {
    const deny = statementWith("NeverReachObjectDataOutsideTheArtifactBucket");

    expect(deny.Effect).toBe("Deny");
    expect(deny).not.toHaveProperty("Resource");
    expect(
      JSON.stringify(
        (deny as unknown as { NotResource: unknown }).NotResource,
      ),
    ).toContain("SamArtifactBucket.Arn");

    for (const action of [
      "s3:GetObject",
      "s3:GetObjectVersion",
      "s3:PutObject",
      "s3:DeleteObject",
    ]) {
      expect(actionsIn(deny), action).toContain(action);
    }
  });

  /* The application template must name every role it declares under this prefix,
   * which is what apps/api-household/src/iam-isolation.test.ts asserts from the
   * other side. The three roles named here are the ones HD-3 and HD-9 need
   * eventually; this build declares the first. */
  it("manages only the application's own roles, by prefix", () => {
    const statement = statementWith("ApplicationRoles");

    expect(statement.Resource).toEqual([
      {
        __cfn: "Sub",
        value:
          "arn:${AWS::Partition}:iam::${AWS::AccountId}:role/${ApplicationStackName}-${ApplicationRolePrefix}*",
      },
    ]);
    expect(BOOTSTRAP.parameters.ApplicationRolePrefix.Default).toBe("Household");
    expect(BOOTSTRAP.parameters.ApplicationStackName.Default).toBe(
      "nixus-household",
    );

    const allowed = allStatements()
      .filter((entry) => entry.Effect === "Allow")
      .flatMap(actionsIn);
    for (const forbidden of [
      "iam:AttachRolePolicy",
      "iam:CreatePolicy",
      "iam:CreateUser",
      "iam:CreateAccessKey",
      "iam:AddUserToGroup",
      "iam:CreateOpenIDConnectProvider",
    ]) {
      expect(allowed, `must not grant ${forbidden}`).not.toContain(forbidden);
    }
  });

  /* PassRole without a PassedToService condition is how a deploy role hands its
   * own permissions to a service of the caller's choosing. */
  it("scopes and conditions every iam:PassRole", () => {
    const passRoles = allStatements().filter(
      (statement) =>
        statement.Effect === "Allow" &&
        actionsIn(statement).includes("iam:PassRole"),
    );

    expect(passRoles).toHaveLength(2);
    expect(
      passRoles
        .map(
          (statement) =>
            statement.Condition?.StringEquals?.["iam:PassedToService"],
        )
        .sort(),
    ).toEqual(["cloudformation.amazonaws.com", "lambda.amazonaws.com"]);

    for (const statement of passRoles) {
      expect(actionsIn(statement), statement.Sid).toEqual(["iam:PassRole"]);
      expect(JSON.stringify(statement.Resource), statement.Sid).toContain(
        "${ApplicationRolePrefix}*",
      );
    }
  });

  it("scopes its CloudFormation rights to the one application stack", () => {
    expect(
      JSON.stringify(statementWith("DriveTheApplicationStackOnly").Resource),
    ).toContain("stack/${ApplicationStackName}/*");
  });

  /* The stacks this one depends on are READ-ONLY: the post-deploy routing
   * assertions need their ids, and the pre-deploy export assertion needs the sync
   * stack - and nothing else. */
  it("reads the four stacks it depends on and can change none of them", () => {
    const statement = statementWith("ReadTheStacksThisOneDependsOn");

    expect(actionsIn(statement).sort()).toEqual([
      "cloudformation:DescribeStackResource",
      "cloudformation:DescribeStacks",
    ]);
    const serialized = JSON.stringify(statement.Resource);
    expect(serialized).toContain("stack/nixus-bedrock-api/*");
    expect(serialized).toContain("stack/nixus-account/*");
    expect(serialized).toContain("stack/nixus-billing/*");
    expect(serialized).toContain("stack/${SyncStackName}/*");
    expect(BOOTSTRAP.parameters.SyncStackName.Default).toBe("nixus-sync");
  });

  /* HD-3: the object bucket belongs to nixus-sync and this role holds NO
   * permission on that stack or its bucket. The export is resolved by
   * CloudFormation, which needs no caller permission; `ListExports` exists only so
   * the pipeline can assert the export is present before a change set that imports
   * it is created. */
  it("can prove the sync export exists without touching the sync stack", () => {
    const statement = statementWith(
      "TemplateValidationAndExportsAreNotStackScoped",
    );

    expect(actionsIn(statement)).toContain("cloudformation:ListExports");
    const changing = allStatements()
      .filter((entry) => entry.Effect === "Allow")
      .filter((entry) =>
        JSON.stringify(entry.Resource ?? "").includes("${SyncStackName}"),
      )
      .flatMap(actionsIn);
    for (const action of changing) {
      expect(action, `${action} reaches the sync stack`).toMatch(
        /^cloudformation:Describe/,
      );
    }
  });
});

describe("the membership table cannot be destroyed by the pipeline", () => {
  /* `DeletionPolicy: Retain` stops CloudFormation; this explicit Deny stops a
   * direct API call. A Deny cannot be overridden by any later Allow. */
  it("denies deletion of the table and its backups outright", () => {
    const denied = denies().flatMap(actionsIn);

    for (const action of ["dynamodb:DeleteTable", "dynamodb:DeleteBackup"]) {
      expect(denied, `must deny ${action}`).toContain(action);
    }

    const tableDeny = statementWith(
      "NeverDeleteTheHouseholdTableOrItsBackups",
    );
    expect(JSON.stringify(tableDeny.Resource)).toContain(
      "table/${ApplicationStackName}-*",
    );
  });

  it("never ALLOWS either of them, in any statement", () => {
    const allowed = allStatements()
      .filter((statement) => statement.Effect === "Allow")
      .flatMap(actionsIn);

    for (const action of ["dynamodb:DeleteTable", "dynamodb:DeleteBackup"]) {
      expect(allowed, `must not allow ${action}`).not.toContain(action);
    }
  });

  it("still grants the table operations a deploy genuinely needs", () => {
    const table = statementWith("TheHouseholdTableWithoutDeletion");

    expect(actionsIn(table)).toContain("dynamodb:CreateTable");
    expect(actionsIn(table)).toContain("dynamodb:UpdateTable");
    expect(actionsIn(table)).toContain("dynamodb:UpdateContinuousBackups");
    // HD-5 expires invites by TTL rather than by a sweep, so a missing TTL grant
    // is a silently immortal invite.
    expect(actionsIn(table)).toContain("dynamodb:UpdateTimeToLive");
  });

  /* The reservation is a separate API from the function configuration: without
   * these the function deploys with NO reservation and nothing fails, which is
   * exactly the silent outcome the reservation exists to prevent. */
  it("grants the concurrency API the reservation needs", () => {
    const statement = statementWith("TheHouseholdFunctions");

    for (const action of [
      "lambda:PutFunctionConcurrency",
      "lambda:GetFunctionConcurrency",
      "lambda:DeleteFunctionConcurrency",
    ]) {
      expect(actionsIn(statement), action).toContain(action);
    }
  });
});

describe("the pipeline cannot read the invite-email HMAC key", () => {
  /* `DescribeParameters` returns metadata - name, type, last-modified - and has
   * no way to return a value. `GetParameter` would hand a workflow run the key
   * under which every invite email is hashed (HD-5), turning an offline
   * dictionary attack over an email list into a membership disclosure. */
  it("grants a metadata listing and no value read", () => {
    const ssmActions = allActions().filter((action) =>
      action.startsWith("ssm:"),
    );

    expect(ssmActions).toEqual(["ssm:DescribeParameters"]);
    for (const forbidden of [
      "ssm:GetParameter",
      "ssm:GetParameters",
      "ssm:GetParametersByPath",
      "ssm:PutParameter",
      "ssm:DeleteParameter",
    ]) {
      expect(ssmActions, `must not grant ${forbidden}`).not.toContain(forbidden);
    }
  });

  it("records why the listing is unscoped and a value read is refused", () => {
    expect(statementWith("ProveTheHmacKeyExists").Resource).toBe("*");
    expect(BOOTSTRAP.text).toContain("metadata only");
    expect(BOOTSTRAP.text).toContain("ssm:GetParameter");
  });

  it("grants the role no decrypt of the Parameter Store key either", () => {
    expect(allActions()).not.toContain("kms:Decrypt");
  });

  it("names the same parameter path the pipeline asserts on", () => {
    expect(BOOTSTRAP.parameters.InviteEmailHmacKeyParameterName.Default).toBe(
      "/nixus-household/invite-email-hmac-key",
    );
    expect(readRepoFile(".github/workflows/household-ci.yml")).toContain(
      "/nixus-household/invite-email-hmac-key",
    );
  });
});

describe("the shared domain is read, never changed", () => {
  it("denies every mutating verb on the bare domain resource", () => {
    const deny = statementWith("NeverChangeTheSharedDomainItself");

    expect(deny.Effect).toBe("Deny");
    expect(actionsIn(deny).sort()).toEqual([
      "apigateway:DELETE",
      "apigateway:PATCH",
      "apigateway:PUT",
    ]);
  });

  /* The residual exposure is real and is bounded by the post-deploy assertion
   * rather than by IAM, because API Gateway offers no way to scope a mapping grant
   * to one KEY. The template has to say so, or the next reviewer reads the prefix
   * grant as intentional breadth. */
  it("records that another stack's mapping is bounded by the post-deploy gate", () => {
    expect(BOOTSTRAP.text).toContain("RESIDUAL EXPOSURE");
    expect(BOOTSTRAP.text).toContain("v1/profile");
  });

  it("writes nothing to Cognito, only reading the resource server", () => {
    const cognito = allActions().filter((action) =>
      action.startsWith("cognito-idp:"),
    );

    expect(cognito).toEqual(["cognito-idp:DescribeResourceServer"]);
    // UpdateResourceServer is a FULL REPLACE, so a pipeline that could call it
    // could delete nixus-api/ai.invoke and take hosted AI down.
    expect(BOOTSTRAP.text).not.toContain("cognito-idp:UpdateResourceServer");
    // And it never emits an event either: HD-9's rules are wired by the
    // application stack, and the events come from billing.
    expect(allActions()).not.toContain("events:PutEvents");
  });
});

describe("the artifact bucket is private, encrypted, versioned, and retained", () => {
  const bucket = BOOTSTRAP.resources.SamArtifactBucket;

  it("is retained so a rollback can still fetch a previous package", () => {
    expect(bucket.DeletionPolicy).toBe("Retain");
    expect(bucket.UpdateReplacePolicy).toBe("Retain");
  });

  it("blocks all public access and refuses plaintext transport", () => {
    expect(bucket.Properties.PublicAccessBlockConfiguration).toEqual({
      BlockPublicAcls: true,
      BlockPublicPolicy: true,
      IgnorePublicAcls: true,
      RestrictPublicBuckets: true,
    });
    expect(
      BOOTSTRAP.resources.SamArtifactBucketPolicy.Properties.PolicyDocument
        .Statement[0].Condition.Bool["aws:SecureTransport"],
    ).toBe(false);
  });

  it("encrypts at rest and versions objects", () => {
    expect(
      bucket.Properties.BucketEncryption.ServerSideEncryptionConfiguration[0]
        .ServerSideEncryptionByDefault.SSEAlgorithm,
    ).toBe("AES256");
    expect(bucket.Properties.VersioningConfiguration.Status).toBe("Enabled");
  });

  it("gives the role upload rights but no bucket administration", () => {
    const s3Actions = allStatements()
      .filter((statement) => statement.Effect === "Allow")
      .flatMap(actionsIn)
      .filter((action) => action.startsWith("s3:"));

    expect(s3Actions).toContain("s3:PutObject");
    expect(s3Actions).not.toContain("s3:DeleteBucket");
    expect(s3Actions).not.toContain("s3:PutBucketPolicy");
    expect(s3Actions).not.toContain("s3:PutBucketVersioning");
    expect(s3Actions).not.toContain("s3:DeleteObject");
  });

  it("publishes the role ARN and the bucket name a rollout needs", () => {
    expect(Object.keys(BOOTSTRAP.outputs).sort()).toEqual([
      "ApplicationRoleNamePrefix",
      "DeployRoleArn",
      "InviteEmailHmacKeyParameterPath",
      "OidcProviderArn",
      "SamArtifactBucketName",
      "TrustedSubject",
    ]);
  });
});

/* The application stack must not define the role that deploys it. This bootstrap
 * stack is that requirement's counterpart, so the invariant is asserted from both
 * sides. */
describe("the application stack defines no OIDC provider", () => {
  const application: CfnTemplate = loadTemplate(
    "apps/api-household/template.yaml",
  );

  it("keeps the provider and the deploy role in the bootstrap stack only", () => {
    expect(application.text).not.toContain("AWS::IAM::OIDCProvider");
    expect(application.text).not.toContain("token.actions.githubusercontent.com");
    expect(application.text).not.toContain("AssumeRoleWithWebIdentity");
    expect(BOOTSTRAP.text).toContain(
      "oidc-provider/token.actions.githubusercontent.com",
    );
  });

  it("creates exactly one role in the bootstrap, and it is not an exec pair", () => {
    expect(
      resourcesOfType(BOOTSTRAP, "AWS::IAM::Role").map(([name]) => name),
    ).toEqual([DEPLOY_ROLE]);
    expect(
      resourcesOfType(BOOTSTRAP, "AWS::IAM::ManagedPolicy")
        .map(([name]) => name)
        .sort(),
    ).toEqual([...MANAGED_POLICIES].sort());
  });

  /* Inline policies are capped at 10,240 bytes in aggregate per role, which the
   * full grant set exceeds - hence the two customer-managed policies. They are
   * attached only to this role, which holds no IAM permission on managed
   * policies, so it cannot change them either. */
  it("attaches the managed policies to the deploy role alone", () => {
    for (const policy of MANAGED_POLICIES) {
      expect(BOOTSTRAP.resources[policy].Properties.Roles).toEqual([
        { __cfn: "Ref", value: DEPLOY_ROLE },
      ]);
    }
    expect(actionsOf(BOOTSTRAP, DEPLOY_ROLE)).not.toContain(
      "iam:CreatePolicyVersion",
    );
  });
});

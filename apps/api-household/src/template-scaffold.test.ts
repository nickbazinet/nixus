import { describe, expect, it } from "vitest";
import {
  HOUSEHOLD_GATEWAY_RESPONSES,
  type HouseholdGatewayResponseType,
} from "@nixus/shared";

import { ME_ROUTE, ROUTE_KEYS } from "./functions/api.ts";
import {
  BILLING_EVENT_DETAIL_TYPE,
  BILLING_EVENT_SOURCE,
} from "./functions/lifecycle.ts";
import { INVITE_ID_PATH_PARAMETER } from "./handlers/invites.ts";
import { MEMBER_SUB_PATH_PARAMETER } from "./handlers/members.ts";
import {
  getAtt,
  loadTemplate,
  readRepoFile,
  ref,
  resourcesOfType,
} from "./lib/testing/cfn.ts";

/*
 * Infrastructure-as-tested-contract for the nixus-household stack. Everything the
 * spine fixes about the edge, the authorizer, the table, the IAM grant and the
 * operating envelope is asserted structurally here, because none of it is
 * reachable from a unit test and all of it is a one-line change away from being
 * wrong.
 */

const TEMPLATE = loadTemplate("apps/api-household/template.yaml");
const MAKEFILE = readRepoFile("apps/api-household/Makefile");
const SAMCONFIG = readRepoFile("apps/api-household/samconfig.toml");
const PACKAGE_JSON = readRepoFile("apps/api-household/package.json");

/* eslint-disable @typescript-eslint/no-explicit-any */
function props(logicalId: string): any {
  return TEMPLATE.resources[logicalId].Properties;
}

interface ApiEvent {
  readonly Type: string;
  readonly Properties: {
    readonly Path: string;
    readonly Method: string;
    readonly RestApiId: unknown;
    readonly Auth?: { readonly Authorizer?: string };
  };
}

function events(): Record<string, ApiEvent> {
  return props("HouseholdFunction").Events as Record<string, ApiEvent>;
}
/* eslint-enable @typescript-eslint/no-explicit-any */

/* Structural, not textual, and resources only: the template's comments
 * deliberately NAME what this stack refuses to declare - the other three scopes,
 * the managed execution policy, the member role that arrives in 36.5 - so a
 * raw-text scan would match that prose. This is what every absence assertion
 * searches instead. */
const DECLARED = JSON.stringify({
  Resources: TEMPLATE.resources,
  Outputs: TEMPLATE.outputs,
});

describe("template conventions", () => {
  /* Node 22 ARM64, as the household spine's Stack table and Story 36.3 fix it -
   * deliberately NOT api-billing's nodejs24.x, and the esbuild target matches so
   * a bundle can never be newer than the runtime loading it. */
  it("is a SAM template on Node 22 ARM64, matching its own build target", () => {
    expect(TEMPLATE.doc.Transform).toBe("AWS::Serverless-2016-10-31");
    expect(TEMPLATE.doc.Globals.Function.Runtime).toBe("nodejs22.x");
    expect(TEMPLATE.doc.Globals.Function.Architectures).toEqual(["arm64"]);
    expect(MAKEFILE).toContain("--target=node22");
    expect(PACKAGE_JSON).toContain('"node": ">=22"');
  });

  it("declares every parameter the deploy passes, with a description", () => {
    const required = [
      "AlertEmail",
      "ApiDomainName",
      "BillingTableName",
      "CognitoUserPoolArn",
      "CognitoUserPoolId",
      "DeploymentRevision",
      "HouseholdFunctionReservedConcurrency",
      "InviteEmailHmacKeyParameterName",
      "SyncStackName",
    ];

    expect(Object.keys(TEMPLATE.parameters).sort()).toEqual(required);
    for (const name of required) {
      expect(
        typeof TEMPLATE.parameters[name].Description,
        `${name} has no description`,
      ).toBe("string");
    }

    expect(TEMPLATE.parameters.ApiDomainName.Default).toBe("api.nixusapp.com");
    // No committed address: the operator supplies it from the production
    // environment, exactly as the other three services do.
    expect(TEMPLATE.parameters.AlertEmail).not.toHaveProperty("Default");
    // A default could only name a table this stack does not own, and a wrong one
    // would deny every household operation while looking configured (billing
    // AD-17).
    expect(TEMPLATE.parameters.BillingTableName).not.toHaveProperty("Default");
  });

  /* A 40-hex git sha, like api-bedrock's and api-billing's, so a Lambda whose
   * configuration drifted is reconciled by a deploy of the same commit. */
  it("takes the deployed revision as a 40-hex sha", () => {
    expect(TEMPLATE.parameters.DeploymentRevision.AllowedPattern).toBe(
      "^[0-9a-f]{40}$",
    );
    expect(TEMPLATE.parameters.DeploymentRevision).not.toHaveProperty("Default");
  });

  it("takes the existing pool as an input and owns neither it nor a client", () => {
    expect(resourcesOfType(TEMPLATE, "AWS::Cognito::UserPool")).toEqual([]);
    expect(
      resourcesOfType(TEMPLATE, "AWS::Cognito::UserPoolResourceServer"),
    ).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::Cognito::UserPoolClient")).toEqual(
      [],
    );
  });

  /* The domain, its certificate and its DNS record belong to nixus-bedrock-api.
   * Owning any of them here is how a household deploy takes hosted AI, the
   * profile API and billing down at once. */
  it("never declares, imports, exports, or re-certifies the shared domain", () => {
    expect(resourcesOfType(TEMPLATE, "AWS::ApiGateway::DomainName")).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::ApiGatewayV2::DomainName")).toEqual(
      [],
    );
    expect(
      resourcesOfType(TEMPLATE, "AWS::CertificateManager::Certificate"),
    ).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::Route53::RecordSet")).toEqual([]);
    expect(props("HouseholdApi")).not.toHaveProperty("Domain");
  });

  /* HD-3: the object bucket belongs to nixus-sync and is consumed through that
   * stack's export - never declared, policied or deleted here. Every import is
   * THAT export and nothing else, and the only prefixes this stack may name are
   * the owner pin (its single exception to "never in the data path") and the
   * household prefix the member role is conditioned on.
   * src/sync-bucket-export.test.ts pins the export name against the pipeline's
   * pre-deploy assertion. */
  it("declares no S3 resource and imports only the sync bucket ARN", () => {
    expect(resourcesOfType(TEMPLATE, "AWS::S3::Bucket")).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::S3::BucketPolicy")).toEqual([]);

    const imports = [...DECLARED.matchAll(/Fn::ImportValue/g)];
    expect(imports.length).toBeGreaterThan(1);
    const exportNames = new Set(
      [...DECLARED.matchAll(/"Fn::ImportValue":\{"__cfn":"Sub","value":"([^"]+)"/g)]
        .map((match) => match[1]),
    );
    expect([...exportNames]).toEqual(["${SyncStackName}-bucket-arn"]);

    // The only object keys the BROKER may name, each inside its own grant: the
    // owner pin (HD-3's single exception to "never in the data path") and -
    // from Story 37.1 - the two per-member namespaces a removal deletes. A
    // household is still never named literally: the wildcard stands for the id.
    expect(DECLARED).toContain("/hh/*/owner");
    expect(DECLARED).toContain("/hh/*/members/*");
    expect(DECLARED).toContain("/hh/*/inbox/*");
    const BROKER_KEYS = ["*/owner", "*/members/*", "*/inbox/*"];
    for (const [, path] of DECLARED.matchAll(/"\/hh\/([^"]*)"/g)) {
      const named = path ?? "";
      // Everything else is a member-role resource conditioned on the household
      // session tag, which starts with the policy variable.
      expect(
        BROKER_KEYS.includes(named) || named.startsWith("$"),
        named,
      ).toBe(true);
    }
    // And the listing condition's prefixes, which take no leading slash.
    for (const [, prefix] of DECLARED.matchAll(/"hh\/\*\/([^"]*)"/g)) {
      expect(["members/*", "inbox/*"], prefix).toContain(prefix);
    }
  });

  /* An export would make this stack's lifecycle mutually blocking with any stack
   * importing it, and nothing outside this stack has business reading
   * membership. */
  it("creates no CloudFormation export on any output", () => {
    for (const [name, output] of Object.entries(TEMPLATE.outputs)) {
      expect(output, `${name} must not be exported`).not.toHaveProperty(
        "Export",
      );
    }
    expect(DECLARED).not.toContain("Export");
  });

  it("never defines the OIDC deploy role or provider that deploys this stack", () => {
    expect(resourcesOfType(TEMPLATE, "AWS::IAM::OIDCProvider")).toEqual([]);
    expect(DECLARED).not.toContain("token.actions.githubusercontent.com");
    expect(TEMPLATE.text).not.toContain("AssumeRoleWithWebIdentity");
  });

  it("uses no wildcard action anywhere", () => {
    expect([...DECLARED.matchAll(/"[a-z0-9-]+:\*"/g)]).toEqual([]);
  });
});

describe("the edge and the authorizer", () => {
  it("is a Regional REST API with no reachable default endpoint", () => {
    expect(props("HouseholdApi").EndpointConfiguration).toBe("REGIONAL");
    expect(props("HouseholdApi").DisableExecuteApiEndpoint).toBe(true);
    expect(props("HouseholdApi").MinimumCompressionSize).toBe(1024);
  });

  /* Story 36.3's acceptance criterion: a Cognito authorizer requiring
   * nixus-api/household on EVERY route. ai.invoke authorizes the Bedrock API,
   * profile the account API and billing the billing API; none of them may appear
   * here, in any form. */
  it("requires the nixus-api/household scope and never another service's", () => {
    const auth = props("HouseholdApi").Auth;

    expect(auth.DefaultAuthorizer).toBe("CognitoAuthorizer");
    expect(auth.Authorizers.CognitoAuthorizer.UserPoolArn).toEqual(
      ref("CognitoUserPoolArn"),
    );
    expect(auth.Authorizers.CognitoAuthorizer.AuthorizationScopes).toEqual([
      "nixus-api/household",
    ]);

    expect(DECLARED).not.toContain("ai.invoke");
    expect(DECLARED).not.toContain("nixus-api/profile");
    expect(DECLARED).not.toContain("nixus-api/billing");
  });

  /* THE assertion that this service publishes nothing public. Unlike billing,
   * there is no closed set of unauthenticated routes to keep in step with the
   * dispatcher - one `Auth: {Authorizer: NONE}` here would publish an
   * unauthenticated membership route under the shared domain. */
  it("leaves NO route unauthenticated", () => {
    for (const [name, event] of Object.entries(events())) {
      expect(event.Properties, `${name} overrides the authorizer`).not.toHaveProperty(
        "Auth",
      );
    }
    expect(DECLARED).not.toContain("NONE");
    expect(props("HouseholdApi").Auth).not.toHaveProperty("ApiKeyRequired");
  });

  /* Every route of Story 36.4, from the ONE Lambda, and exactly the set the
   * dispatcher knows: a route in the template the dispatcher cannot serve answers
   * a 404 the client cannot explain, and a route the dispatcher knows but the
   * template never publishes is unreachable. */
  it("serves exactly the routes the dispatcher knows, from one Lambda", () => {
    const routes = Object.values(events()).map(
      (event) =>
        `${event.Properties.Method.toUpperCase()} ${event.Properties.Path}`,
    );

    expect(routes.sort()).toEqual([...ROUTE_KEYS].sort());
    expect(routes).toContain(`GET ${ME_ROUTE}`);
    // `/` IS `POST /v1/household`: the mapping strips the base path.
    expect(routes).toContain("POST /");

    // The mapping strips `v1/household`, so a resource that repeats it would be
    // reachable only at /v1/household/v1/household.
    for (const event of Object.values(events())) {
      expect(event.Type).toBe("Api");
      expect(event.Properties.Path).not.toContain("v1");
      expect(event.Properties.Path).not.toContain("household");
      expect(event.Properties.RestApiId).toEqual(ref("HouseholdApi"));
    }

    // TWO functions from Story 37.5 on: the API, and the lapse lifecycle, which
    // serves no route at all (asserted below).
    expect(resourcesOfType(TEMPLATE, "AWS::Serverless::Function")).toHaveLength(
      2,
    );
    expect(resourcesOfType(TEMPLATE, "AWS::Lambda::Function")).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::Lambda::Url")).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::Serverless::Api")).toHaveLength(1);
  });

  /* Every path parameter the template declares has to be one the dispatcher reads
   * by that exact name: API Gateway supplies `pathParameters` keyed by the name in
   * the resource path, so a rename here makes the handler see `undefined` and
   * answer "malformed request" for a perfectly good id. */
  it("names its path parameters the way the dispatcher reads them", () => {
    const parameters = new Set(
      Object.values(events()).flatMap((event) =>
        [...event.Properties.Path.matchAll(/\{([^}]+)\}/g)].map(
          (match) => match[1],
        ),
      ),
    );

    expect([...parameters].sort()).toEqual(
      [INVITE_ID_PATH_PARAMETER, MEMBER_SUB_PATH_PARAMETER].sort(),
    );
  });

  /* Request and response bodies carry display names, household names and - from
   * 36.5 - brokered credentials, none of which may reach CloudWatch (NFR-5). */
  it("throttles the stage, traces no data and logs no body", () => {
    /* eslint-disable @typescript-eslint/no-explicit-any */
    const settings = props("HouseholdApi").MethodSettings as any[];
    /* eslint-enable @typescript-eslint/no-explicit-any */

    expect(settings).toHaveLength(1);
    const wildcard = settings[0];
    expect(wildcard.HttpMethod).toBe("*");
    expect(wildcard.ResourcePath).toBe("/*");
    expect(typeof wildcard.ThrottlingRateLimit).toBe("number");
    expect(typeof wildcard.ThrottlingBurstLimit).toBe("number");
    expect(wildcard.DataTraceEnabled).toBe(false);
    expect(wildcard.MetricsEnabled).toBe(true);
    expect(wildcard).not.toHaveProperty("LoggingLevel");
    expect(props("HouseholdApi")).not.toHaveProperty("AccessLogSetting");
  });
});

describe("the API mapping onto the shared domain", () => {
  const mapping = TEMPLATE.resources.HouseholdApiMapping;

  it("attaches by an ApiGatewayV2 mapping on the key v1/household", () => {
    expect(mapping.Type).toBe("AWS::ApiGatewayV2::ApiMapping");
    expect(mapping.Properties.ApiMappingKey).toBe("v1/household");
    expect(mapping.Properties.ApiId).toEqual(ref("HouseholdApi"));
    expect(mapping.Properties.DomainName).toEqual(ref("ApiDomainName"));
  });

  /* `Stage` takes a stage NAME. A Ref to the stage resource would resolve to a
   * logical id, and the mapping would fail to find a stage by that name. */
  it("names the stage as a literal string matching the API's own stage", () => {
    expect(mapping.Properties.Stage).toBe("v1");
    expect(typeof mapping.Properties.Stage).toBe("string");
    expect(props("HouseholdApi").StageName).toBe("v1");
  });

  /* The mapping is created in the same change set as the stage, so without this
   * the first deploy races the stage into existence. The referenced logical id is
   * the one the SAM transform generates: <ApiLogicalId><StageName>Stage. */
  it("waits for the SAM-generated stage resource", () => {
    expect(mapping.DependsOn).toBe("HouseholdApiv1Stage");
    expect(mapping.DependsOn).toBe(
      `HouseholdApi${props("HouseholdApi").StageName}Stage`,
    );
  });

  it("declares exactly one mapping, so no other stack's key is touched", () => {
    expect(
      resourcesOfType(TEMPLATE, "AWS::ApiGatewayV2::ApiMapping"),
    ).toHaveLength(1);
  });
});

describe("HD-12 gateway responses match the shared contract exactly", () => {
  const responses = props("HouseholdApi").GatewayResponses as Record<
    string,
    {
      StatusCode?: number;
      ResponseTemplates: Record<string, string>;
    }
  >;

  it("declares every enumerated type and no others", () => {
    expect(Object.keys(responses).sort()).toEqual(
      Object.keys(HOUSEHOLD_GATEWAY_RESPONSES).sort(),
    );
  });

  /* The load-bearing half of HD-12: every entry but THROTTLED maps to
   * `code: null`, which means NO envelope - not an envelope carrying a guessed
   * code. The closed union has no neutral member, so a gateway rejection
   * answered as `not_member` would tell someone they had been removed. */
  it("emits the contract's status, and an envelope only where a code exists", () => {
    for (const [type, expected] of Object.entries(HOUSEHOLD_GATEWAY_RESPONSES)) {
      const response = responses[type as HouseholdGatewayResponseType]!;
      const body = JSON.parse(response.ResponseTemplates["application/json"]!);

      if (expected.code === null) {
        expect(body, `${type} must carry no envelope`).not.toHaveProperty(
          "error",
        );
        expect(Object.keys(body).sort(), `${type} members`).toEqual([
          "message",
          "request_id",
        ]);
        expect(body.request_id).toBe("$context.requestId");
        expect(typeof body.message, `${type} message`).toBe("string");
      } else {
        expect(body.error.code, `${type} code`).toBe(expected.code);
        expect(body.error.request_id, `${type} request id`).toBe(
          "$context.requestId",
        );
        expect(Object.keys(body.error).sort(), `${type} members`).toEqual([
          "code",
          "message",
          "request_id",
        ]);
        expect(typeof body.error.message, `${type} message`).toBe("string");
      }

      if (expected.status === null) {
        // Keeps the gateway's own status, which is the one thing it does know.
        expect(response, `${type} status`).not.toHaveProperty("StatusCode");
      } else {
        expect(response.StatusCode, `${type} status`).toBe(expected.status);
      }
    }
  });

  it("answers JSON and never leaks API Gateway's own error text", () => {
    for (const [type, response] of Object.entries(responses)) {
      expect(
        response.ResponseTemplates["application/json"],
        type,
      ).not.toContain("$context.error");
      expect(
        /* eslint-disable-next-line @typescript-eslint/no-explicit-any */
        (response as any).ResponseParameters.Headers["Content-Type"],
        type,
      ).toBe("'application/json'");
    }
  });
});

describe("HD-5 household storage", () => {
  const table = TEMPLATE.resources.HouseholdTable;

  it("keeps a pk/sk schema on the one on-demand household table", () => {
    expect(table.Type).toBe("AWS::DynamoDB::Table");
    expect(table.Properties.BillingMode).toBe("PAY_PER_REQUEST");
    expect(table.Properties.KeySchema).toEqual([
      { AttributeName: "pk", KeyType: "HASH" },
      { AttributeName: "sk", KeyType: "RANGE" },
    ]);
    expect(table.Properties.AttributeDefinitions).toEqual([
      { AttributeName: "pk", AttributeType: "S" },
      { AttributeName: "sk", AttributeType: "S" },
      // Story 37.5's sparse index key. Declared even though only SOME items
      // carry it, which is what makes the index sparse.
      { AttributeName: "lifecycle_status", AttributeType: "S" },
    ]);
  });

  /* Nothing reconstructs membership: a lost table silently un-households every
   * member and orphans household objects this service is not in the data path
   * of. The bootstrap also DENIES dynamodb:DeleteTable outright, so Retain is
   * what keeps a rollback from stalling on an authorization failure. */
  it("is PITR-enabled, encrypted, and retained against deletion or replacement", () => {
    expect(table.Properties.PointInTimeRecoverySpecification).toEqual({
      PointInTimeRecoveryEnabled: true,
    });
    expect(table.Properties.SSESpecification).toEqual({ SSEEnabled: true });
    expect(table.DeletionPolicy).toBe("Retain");
    expect(table.UpdateReplacePolicy).toBe("Retain");
  });

  /* Story 36.3's acceptance criterion names the TTL attribute. It carries the
   * INVITE# records only, and it reclaims storage rather than defining the expiry
   * check - DynamoDB deletes expired items "within a few days". */
  it("declares the TTL attribute invites expire by", () => {
    expect(table.Properties.TimeToLiveSpecification).toEqual({
      AttributeName: "expires_at",
      Enabled: true,
    });
  });

  /* ONE index, added by Story 37.5, and deliberately NOT an index over
   * membership: `lifecycle_status` is on a MEMBER# row exactly while that row
   * owes the lifecycle work, so this is a sparse WORK QUEUE the daily sweep
   * reads instead of scanning the table (the lifecycle role grants no Scan).
   *
   * It projects the two IDENTIFIERS and nothing else. An index is a second copy
   * of whatever it projects, so a display name, a household name or a grace
   * deadline in here would be membership data duplicated into an eventually
   * consistent store (NFR-5). */
  it("declares one sparse discovery index projecting no personal data", () => {
    const indexes = table.Properties.GlobalSecondaryIndexes as {
      IndexName: string;
      KeySchema: { AttributeName: string; KeyType: string }[];
      Projection: { ProjectionType: string; NonKeyAttributes: string[] };
    }[];

    expect(indexes).toHaveLength(1);
    expect(indexes[0]!.IndexName).toBe("member-lifecycle-index");
    expect(indexes[0]!.KeySchema).toEqual([
      { AttributeName: "lifecycle_status", KeyType: "HASH" },
      { AttributeName: "sk", KeyType: "RANGE" },
    ]);
    expect(indexes[0]!.Projection.ProjectionType).toBe("INCLUDE");
    expect(indexes[0]!.Projection.NonKeyAttributes.sort()).toEqual([
      "household_id",
      "member_sub",
    ]);
    for (const forbidden of ["display_name", "name", "grace_ends_at"]) {
      expect(
        indexes[0]!.Projection.NonKeyAttributes,
        `projects ${forbidden}`,
      ).not.toContain(forbidden);
    }
  });

  it("names the table under the stack's own prefix", () => {
    expect(table.Properties.TableName).toEqual({
      __cfn: "Sub",
      value: "${AWS::StackName}-household",
    });
  });
});

describe("the Lambda", () => {
  it("builds the one entry point through the makefile builder", () => {
    expect(TEMPLATE.resources.HouseholdFunction.Metadata.BuildMethod).toBe(
      "makefile",
    );
    expect(props("HouseholdFunction").Handler).toBe("api.handler");
    expect(props("HouseholdFunction").CodeUri).toBe("./");
    expect(props("HouseholdFunction").Role).toEqual(
      getAtt("HouseholdApiFunctionRole.Arn"),
    );

    expect(MAKEFILE).toContain("build-HouseholdFunction");
    expect(MAKEFILE).toContain("ENTRY_POINT := src/functions/api.ts");
    expect(MAKEFILE).toContain('{"type":"commonjs"}');
    expect(MAKEFILE).toContain("exports no handler");
    expect(MAKEFILE).toContain("exports no dispatcher");

    // Exactly TWO entry points, one per function, each built the same way: a
    // third would be a Lambda the template does not declare.
    const entryPoints = [...MAKEFILE.matchAll(/src\/functions\/\S+\.ts/g)];
    expect(new Set(entryPoints.map((match) => match[0]))).toEqual(
      new Set(["src/functions/api.ts", "src/functions/lifecycle.ts"]),
    );
  });

  it("reserves function-level concurrency with a floor of one", () => {
    expect(props("HouseholdFunction").ReservedConcurrentExecutions).toEqual(
      ref("HouseholdFunctionReservedConcurrency"),
    );
    expect(
      TEMPLATE.parameters.HouseholdFunctionReservedConcurrency.MinValue,
    ).toBe(1);
    expect(
      TEMPLATE.parameters.HouseholdFunctionReservedConcurrency.Default,
    ).toBe(10);
  });

  it("logs to a CloudFormation-created group with 14-day retention", () => {
    expect(props("HouseholdFunction").LoggingConfig.LogGroup).toEqual(
      ref("HouseholdLogGroup"),
    );
    expect(props("HouseholdLogGroup").RetentionInDays).toBe(14);
    expect(props("HouseholdLogGroup").LogGroupName).toEqual({
      __cfn: "Sub",
      value: "/aws/lambda/${AWS::StackName}-api",
    });
  });

  /* Exactly what this build reads, and NO SECRET of any kind: the invite HMAC key
   * crosses this boundary as a parameter NAME, and the key itself is read at cold
   * start and lives only in the container's memory (HD-5, NFR-5). */
  it("passes every name the service reads, and never a secret value", () => {
    const env = props("HouseholdFunction").Environment.Variables as Record<
      string,
      unknown
    >;

    expect(Object.keys(env).sort()).toEqual([
      "BILLING_TABLE_NAME",
      "COGNITO_USER_POOL_ID",
      "DEPLOYMENT_REVISION",
      "HOUSEHOLD_MEMBER_ROLE_ARN",
      "HOUSEHOLD_OBJECT_BUCKET",
      "HOUSEHOLD_OBJECT_BUCKET_ARN",
      "HOUSEHOLD_TABLE_NAME",
      "INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME",
    ]);
    expect(env.HOUSEHOLD_TABLE_NAME).toEqual(ref("HouseholdTable"));
    expect(env.BILLING_TABLE_NAME).toEqual(ref("BillingTableName"));
    expect(env.COGNITO_USER_POOL_ID).toEqual(ref("CognitoUserPoolId"));
    expect(env.DEPLOYMENT_REVISION).toEqual(ref("DeploymentRevision"));
    expect(env.INVITE_EMAIL_HMAC_KEY_PARAMETER_NAME).toEqual(
      ref("InviteEmailHmacKeyParameterName"),
    );
    // The NAME is a path, and the path is all this carries. A variable holding
    // the key itself would put it in every `get-function-configuration`.
    expect(TEMPLATE.parameters.InviteEmailHmacKeyParameterName.Default).toBe(
      "/nixus-household/invite-email-hmac-key",
    );

    /* Derived from the imported ARN, not taken as a parameter: field 5 of an S3
     * ARN IS the bucket name, so the bucket the Lambda writes to and the bucket
     * the IAM grant covers cannot be different values. */
    expect(env.HOUSEHOLD_OBJECT_BUCKET).toEqual({
      __cfn: "Select",
      value: [
        5,
        {
          __cfn: "Split",
          value: [
            ":",
            { "Fn::ImportValue": { __cfn: "Sub", value: "${SyncStackName}-bucket-arn" } },
          ],
        },
      ],
    });

    /* The SAME import, unsliced: the session policy and the member role's own
     * policy are written against the ARN while the device is handed the NAME, so
     * taking both from one import is what makes it impossible to grant one
     * bucket and address another (HD-3). */
    expect(env.HOUSEHOLD_OBJECT_BUCKET_ARN).toEqual({
      "Fn::ImportValue": { __cfn: "Sub", value: "${SyncStackName}-bucket-arn" },
    });
    // The EXACT role ARN, not a pattern: the identity-based grant matches it by
    // pattern only because a GetAtt in both directions would be a cycle.
    expect(env.HOUSEHOLD_MEMBER_ROLE_ARN).toEqual(
      getAtt("HouseholdMemberRole.Arn"),
    );
  });

  /* The stack creates neither a secret store nor a parameter of its own: the
   * invite HMAC SecureString is made by hand, out of band (HD-5). */
  it("creates no secret, parameter or key of its own", () => {
    expect(resourcesOfType(TEMPLATE, "AWS::SecretsManager::Secret")).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::SSM::Parameter")).toEqual([]);
    expect(resourcesOfType(TEMPLATE, "AWS::KMS::Key")).toEqual([]);
  });
});

describe("cost and error controls", () => {
  /* Story 36.3's acceptance criterion: 5xx and throttle alarms. The 4xx alarm is
   * where a STAGE throttle shows up - a throttled request is answered 429 by API
   * Gateway and never reaches the Lambda, so it appears in no Lambda metric. */
  it("declares the 5xx, 4xx, error and throttle alarms on one topic", () => {
    const alarms = resourcesOfType(TEMPLATE, "AWS::CloudWatch::Alarm");

    expect(
      alarms.map(([, alarm]) => alarm.Properties.MetricName).sort(),
    ).toEqual([
      "4XXError",
      "5XXError",
      "ApproximateNumberOfMessagesVisible",
      // One per function: the API's and - from Story 37.5 - the lifecycle's,
      // which fails DELIBERATELY so EventBridge retries it.
      "Errors",
      "Errors",
      "Throttles",
    ]);

    for (const [name, alarm] of alarms) {
      expect(alarm.Properties.TreatMissingData, name).toBe("notBreaching");
      expect(alarm.Properties.AlarmActions, name).toEqual([
        ref("HouseholdAlertTopic"),
      ]);
      expect(alarm.Properties.AlarmName, name).toEqual(
        expect.objectContaining({ __cfn: "Sub" }),
      );
    }
  });

  /* A single throttled invocation is the signal: the function HAS a reservation,
   * so a throttle means this stack exhausted its OWN bounded share. */
  it("alarms on the first function throttle", () => {
    expect(props("HouseholdFunctionThrottleAlarm").Threshold).toBe(1);
    expect(props("HouseholdFunctionThrottleAlarm").Dimensions).toEqual([
      { Name: "FunctionName", Value: ref("HouseholdFunction") },
    ]);
  });

  it("subscribes the parameterized alert email to the alarm topic", () => {
    expect(props("HouseholdAlertSubscription").Protocol).toBe("email");
    expect(props("HouseholdAlertSubscription").Endpoint).toEqual(
      ref("AlertEmail"),
    );
    expect(resourcesOfType(TEMPLATE, "AWS::SNS::Topic")).toHaveLength(1);
  });

  /* Story 36.3's $10 budget. S3 is deliberately absent from the filter: the
   * object bucket has its own budget in nixus-sync (HD-3: one bucket, one
   * lifecycle policy, one budget), and counting it twice would make both ceilings
   * meaningless. */
  it("declares a $10/month budget alerting at 80% and 100% on actual spend", () => {
    const budget = props("HouseholdMonthlyBudget").Budget;

    expect(budget.BudgetType).toBe("COST");
    expect(budget.TimeUnit).toBe("MONTHLY");
    expect(budget.BudgetLimit).toEqual({ Amount: 10, Unit: "USD" });
    expect(budget.CostFilters.Service.sort()).toEqual([
      "AWS Lambda",
      "Amazon API Gateway",
      "Amazon DynamoDB",
      // Story 37.5: the lifecycle's two triggers are billed per event and its
      // dead letter per request, so the ceiling has to cover both.
      "Amazon EventBridge",
      "Amazon Simple Queue Service",
    ]);
    expect(budget.CostFilters.Service).not.toContain("Amazon Simple Storage Service");

    const notifications = props("HouseholdMonthlyBudget")
      .NotificationsWithSubscribers as {
      Notification: { Threshold: number; NotificationType: string };
    }[];
    expect(
      notifications
        .map((entry) => entry.Notification.Threshold)
        .sort((a, b) => a - b),
    ).toEqual([80, 100]);
    for (const entry of notifications) {
      expect(entry.Notification.NotificationType).toBe("ACTUAL");
    }
  });
});

describe("outputs and committed config", () => {
  it("exposes the shared-domain base URL and the values a deploy asserts on", () => {
    expect(Object.keys(TEMPLATE.outputs).sort()).toEqual([
      "AlertTopicArn",
      "ApiEndpoint",
      "CognitoUserPoolIdEcho",
      "FunctionName",
      "HouseholdApiId",
      "HouseholdMemberRoleArn",
      "HouseholdTableArn",
      "HouseholdTableName",
      "LifecycleDeadLetterQueueUrl",
      "LifecycleFunctionName",
    ]);

    expect(TEMPLATE.outputs.ApiEndpoint.Value).toEqual({
      __cfn: "Sub",
      value: "https://${ApiDomainName}/v1/household",
    });
    expect(JSON.stringify(TEMPLATE.outputs)).not.toContain("execute-api");
  });

  it("pins the one production stack, region, and capability set", () => {
    expect(SAMCONFIG).toContain('stack_name = "nixus-household"');
    expect(SAMCONFIG).toContain('region = "us-east-1"');
    expect(SAMCONFIG).toContain("lint = true");
    expect(SAMCONFIG).toContain('capabilities = "CAPABILITY_IAM"');
    expect(SAMCONFIG).not.toContain("CAPABILITY_NAMED_IAM");
    expect(SAMCONFIG).toContain("confirm_changeset = false");
    expect(SAMCONFIG).toContain("resolve_s3 = false");
    expect(SAMCONFIG).toContain(
      'tags = "app=nixus service=household managed-by=sam"',
    );
  });

  it("commits no account-specific parameter override", () => {
    expect(SAMCONFIG).not.toMatch(/^parameter_overrides\s*=/m);
    expect(SAMCONFIG).not.toContain("arn:aws");
    expect(SAMCONFIG).not.toContain("us-east-1_");
  });

  /* Story 36.3's acceptance criterion: local deploy is impossible. Only
   * household-ci.yml deploys this stack, federating via OIDC, so the package
   * exposes the two offline SAM scripts and no deploy script at all. */
  it("exposes only the offline sam scripts, never a deploy", () => {
    const scripts = (
      JSON.parse(PACKAGE_JSON) as { scripts: Record<string, string> }
    ).scripts;

    expect(Object.keys(scripts).sort()).toEqual([
      "lint",
      "sam:build",
      "sam:validate",
      "test",
      "test:watch",
      "typecheck",
    ]);
    expect(JSON.stringify(scripts)).not.toContain("sam deploy");
    expect(JSON.stringify(scripts)).not.toContain("aws ");
  });
});

/*
 * Story 37.5 - the lapse lifecycle, which is infrastructure almost entirely:
 * two triggers, a retry bound, a dead-letter queue and a schedule. None of it is
 * reachable from a unit test, and a rule whose pattern does not match what the
 * handler dispatches on, or a schedule that silently stopped being declared,
 * fails nowhere else.
 */
describe("the lapse lifecycle function (HD-9)", () => {
  /* eslint-disable @typescript-eslint/no-explicit-any */
  const lifecycle = () => props("HouseholdLifecycleFunction");
  const lifecycleEvents = () =>
    lifecycle().Events as Record<string, { Type: string; Properties: any }>;
  /* eslint-enable @typescript-eslint/no-explicit-any */

  it("builds its own entry point and runs as its own role", () => {
    expect(
      TEMPLATE.resources.HouseholdLifecycleFunction.Metadata.BuildMethod,
    ).toBe("makefile");
    expect(lifecycle().Handler).toBe("lifecycle.handler");
    expect(lifecycle().Role).toEqual(
      getAtt("HouseholdLifecycleFunctionRole.Arn"),
    );
    expect(MAKEFILE).toContain("build-HouseholdLifecycleFunction");
    expect(MAKEFILE).toContain(
      "LIFECYCLE_ENTRY_POINT := src/functions/lifecycle.ts",
    );
  });

  /* THE assertion that no client can reach it. The API's authorizer is the gate
   * on every household route; a lifecycle function with an Api event would be a
   * route that removes members, reachable from the internet. */
  it("serves no HTTP route at all", () => {
    for (const [name, event] of Object.entries(lifecycleEvents())) {
      expect(event.Type, `${name} is an HTTP trigger`).not.toBe("Api");
      expect(event.Properties).not.toHaveProperty("RestApiId");
      expect(event.Properties).not.toHaveProperty("Path");
    }
    expect(resourcesOfType(TEMPLATE, "AWS::Serverless::HttpApi")).toEqual([]);
    expect(lifecycle()).not.toHaveProperty("FunctionUrlConfig");
  });

  /* Story 37.4's announcement, on the DEFAULT bus and matched by source AND
   * detail-type - the two values src/functions/lifecycle.ts dispatches on. A
   * pattern wider than this delivers events the handler can only acknowledge as
   * unrecognised; narrower, and a lapse never starts. */
  it("consumes nixus.billing/entitlement.changed and declares no bus of its own", () => {
    const rule = lifecycleEvents().EntitlementChanged!;

    expect(rule.Type).toBe("EventBridgeRule");
    expect(rule.Properties.Pattern).toEqual({
      source: [BILLING_EVENT_SOURCE],
      "detail-type": [BILLING_EVENT_DETAIL_TYPE],
    });
    // No EventBusName: the default bus is where billing puts it (Story 37.4),
    // and a bus declared here would be a bus nothing publishes to.
    expect(rule.Properties).not.toHaveProperty("EventBusName");
    expect(resourcesOfType(TEMPLATE, "AWS::Events::EventBus")).toEqual([]);
  });

  /* HD-9's missed-event safety net. Daily, because a dropped announcement must
   * not need a human to notice it (Story 37.4: emitting is best-effort). */
  it("runs a daily sweep on a cron schedule", () => {
    const schedule = lifecycleEvents().DailySweep!;

    expect(schedule.Type).toBe("Schedule");
    expect(String(schedule.Properties.Schedule)).toMatch(/^cron\(/);
    // Once a DAY: a `rate(...)` or an hourly cron would re-read every member's
    // entitlement far more often than a 7-day window needs.
    expect(schedule.Properties.Schedule).toBe("cron(15 3 * * ? *)");
    expect(typeof schedule.Properties.Description).toBe("string");
  });

  /* The retry and the DLQ are the recovery path for an evaluation that fails,
   * and the handler throws deliberately to use them. The bound is short because
   * the daily sweep is the real safety net: an event that cannot be applied
   * belongs where an operator sees it, not in a 24-hour retry loop. */
  it("bounds its retries and dead-letters what never succeeds", () => {
    expect(lifecycle().DeadLetterQueue).toEqual({
      Type: "SQS",
      TargetArn: getAtt("HouseholdLifecycleDeadLetterQueue.Arn"),
    });
    expect(lifecycle().EventInvokeConfig.MaximumRetryAttempts).toBe(2);
    expect(
      lifecycle().EventInvokeConfig.MaximumEventAgeInSeconds,
    ).toBeLessThanOrEqual(21600);

    const queue = props("HouseholdLifecycleDeadLetterQueue");
    // A message body is an EventBridge event carrying a `sub`.
    expect(queue.SqsManagedSseEnabled).toBe(true);
    // 14 days: a weekend incident is still inspectable on Monday.
    expect(queue.MessageRetentionPeriod).toBe(1209600);
    expect(resourcesOfType(TEMPLATE, "AWS::SQS::Queue")).toHaveLength(1);
  });

  it("alarms on its own errors and on anything reaching the queue", () => {
    expect(props("HouseholdLifecycleErrorAlarm").Dimensions).toEqual([
      { Name: "FunctionName", Value: ref("HouseholdLifecycleFunction") },
    ]);
    expect(props("HouseholdLifecycleDeadLetterAlarm").Dimensions).toEqual([
      {
        Name: "QueueName",
        Value: getAtt("HouseholdLifecycleDeadLetterQueue.QueueName"),
      },
    ]);
    // A single message has no benign reading, unlike a single error.
    expect(props("HouseholdLifecycleDeadLetterAlarm").Threshold).toBe(1);
  });

  /* Bounded in both directions, as the API function is: the sweep cannot starve
   * membership reads, and a storm of entitlement changes cannot run away with
   * the account's shared pool. */
  it("reserves its own concurrency and takes a sweep-sized timeout", () => {
    expect(lifecycle().ReservedConcurrentExecutions).toBe(2);
    expect(lifecycle().Timeout).toBeGreaterThan(29);
    expect(lifecycle().LoggingConfig.LogGroup).toEqual(
      ref("HouseholdLifecycleLogGroup"),
    );
    expect(props("HouseholdLifecycleLogGroup").RetentionInDays).toBe(14);
  });

  /* It reads the table, billing's entitlement record and the bucket name, and
   * NOTHING ELSE: no invite HMAC parameter name, no user pool, no member role -
   * every one of which its role is also denied. */
  it("passes only the names the sweep reads", () => {
    const env = lifecycle().Environment.Variables as Record<string, unknown>;

    expect(Object.keys(env).sort()).toEqual([
      "BILLING_TABLE_NAME",
      "DEPLOYMENT_REVISION",
      "HOUSEHOLD_OBJECT_BUCKET",
      "HOUSEHOLD_TABLE_NAME",
    ]);
    expect(env.HOUSEHOLD_TABLE_NAME).toEqual(ref("HouseholdTable"));
    expect(env.BILLING_TABLE_NAME).toEqual(ref("BillingTableName"));
  });
});

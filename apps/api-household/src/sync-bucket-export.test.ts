import { describe, expect, it } from "vitest";

import { loadTemplate, readRepoFile } from "./lib/testing/cfn.ts";

/*
 * HD-3's "same bucket as personal sync (one bucket, one budget, one lifecycle
 * policy). `nixus-sync` exports the bucket ARN; `nixus-household` imports it."
 *
 * Story 36.3 added the EXPORT and the pipeline assertion that it exists; Story
 * 36.5 added the `Fn::ImportValue` that consumes it, in `HouseholdMemberRole`'s
 * own policy and in the Lambda's environment.
 *
 * This file is the offline half of that contract and it asserts the coupling in
 * both directions: an export whose NAME drifted, or a pipeline asserting a name
 * nobody publishes, would both fail here rather than mid-change-set on a deploy.
 * It also carries HD-3's other half - the personal identity-pool role must never
 * gain `hh/` - which has to hold from now on, not from 36.5.
 */

const SYNC = loadTemplate("infra/sync/template.yaml");
const WORKFLOW = readRepoFile(".github/workflows/household-ci.yml");

const SYNC_AUTHENTICATED_ROLE = "SyncAuthenticatedRole";

describe("nixus-sync publishes the bucket ARN under a pinned export name", () => {
  it("exports BucketArn as <stack>-bucket-arn", () => {
    expect(SYNC.outputs.BucketArn.Export).toEqual({
      Name: { __cfn: "Sub", value: "${AWS::StackName}-bucket-arn" },
    });
    expect(SYNC.outputs.BucketArn.Value).toEqual({
      __cfn: "GetAtt",
      value: "SyncBucket.Arn",
    });
  });

  /* The pipeline's pre-deploy assertion resolves the export by NAME, and the
   * bootstrap grants `cloudformation:ListExports` for exactly that. A name
   * published here but asserted differently there is a deploy that fails half way
   * through a change set. */
  it("is the same name household-ci.yml asserts before deploying", () => {
    expect(WORKFLOW).toContain(
      "SYNC_BUCKET_ARN_EXPORT_NAME: nixus-sync-bucket-arn",
    );
    expect(WORKFLOW).toContain("cloudformation list-exports");
  });

  /* One export only. Every other output stays unexported: an export pins the
   * value against change while it is imported, which is wanted for the bucket ARN
   * and is dead weight for anything nobody consumes. */
  it("exports nothing else from the sync stack", () => {
    const exported = Object.entries(SYNC.outputs)
      .filter(([, output]) => output.Export !== undefined)
      .map(([name]) => name);

    expect(exported).toEqual(["BucketArn"]);
  });

  /* An export is the ONLY thing this story changes in the sync stack. The bucket,
   * its policy, the identity pool and the role are `sync-infra.yml`'s to deploy
   * and household work must not touch them. */
  it("leaves the bucket retained and the identity pool untouched", () => {
    expect(SYNC.resources.SyncBucket.DeletionPolicy).toBe("Retain");
    expect(SYNC.resources.SyncBucket.UpdateReplacePolicy).toBe("Retain");
    expect(SYNC.resources).toHaveProperty("SyncIdentityPool");
    expect(SYNC.resources).toHaveProperty(SYNC_AUTHENTICATED_ROLE);
  });
});

describe("the personal identity-pool role never reaches household objects", () => {
  /* HD-3 and the sync spine's AD-7: the identity-pool role is scoped to
   * `acct/<identity-id>/` and must never gain `hh/*`. Household access is brokered
   * by a SEPARATE role with a session policy, so a personal credential reaching
   * `hh/` would make the whole brokering pointless. */
  it("names only acct/ prefixes, never hh/", () => {
    const policies = SYNC.resources[SYNC_AUTHENTICATED_ROLE].Properties
      .Policies as {
      PolicyDocument: { Statement: unknown[] };
    }[];
    const statements = JSON.stringify(
      policies.flatMap((policy) => policy.PolicyDocument.Statement),
    );

    expect(statements).toContain("acct/");
    expect(statements).not.toContain("hh/");
    expect(statements).not.toContain("household");
  });

  /* Household objects live under `hh/<hid>/`, so a bucket policy statement naming
   * the prefix would be a second, unreviewed access path to them. */
  it("keeps every mention of hh/ out of the bucket policy too", () => {
    expect(
      JSON.stringify(SYNC.resources.SyncBucketPolicy.Properties.PolicyDocument),
    ).not.toContain("hh/");
  });

  /* Story 36.5's acceptance criterion, with both halves in one place: the two
   * roles share ONE bucket and must not share a single prefix. The reverse
   * direction is asserted statement by statement in src/iam-isolation.test.ts. */
  it("and the household member role never names acct/", () => {
    const household = loadTemplate("apps/api-household/template.yaml");
    const policies = household.resources.HouseholdMemberRole.Properties
      .Policies as { PolicyDocument: { Statement: unknown[] } }[];
    const statements = JSON.stringify(
      policies.flatMap((policy) => policy.PolicyDocument.Statement),
    );

    expect(statements).toContain("hh/");
    expect(statements).not.toContain("acct/");
    expect(statements).not.toContain("cognito");
  });
});

# Runbook — Nixus household (`nixus-household`) operations

Owner: Nixus operator (single-operator service)
Stack: `nixus-household` · region `us-east-1` · one production stack, no staging

**Status: SKELETON (Story 36.1).** This file is created with the Phase 0
prerequisites, before the stack exists. What is written here is the owner's
pre-flight — the Cognito scope, the invite-email HMAC key, the OIDC deploy role
and the Stripe check — plus the pointers the later stories fill in. Sections
marked **TO BE WRITTEN** name the story that writes them, so a half-built runbook
is never mistaken for a complete one.

The household service brokers *membership*, never data: the device talks to S3
directly with short-lived credentials this service mints (HD-3). That is why the
pre-flight below is load-bearing — a missing scope or a missing HMAC key takes out
invites and credentials, not a cosmetic surface.

Every step here is run by the owner from a workstation **except the deploy
itself**, which only `.github/workflows/household-ci.yml` may perform, federating
via GitHub OIDC. There is no long-lived AWS key for this service.

---

## 0. What this stack is and what it owns

| Owns | Does not own |
|---|---|
| The `HOUSEHOLD#`, `USER#`, `INVITE#` and `EVENT#` records in its own table (HD-5) | The Cognito user pool, its `nixus-api` resource server, or the `api.nixusapp.com` domain itself |
| `HouseholdMemberRole` and the session policies minted from it (HD-3) | The object bucket, which belongs to `nixus-sync`; this stack imports its ARN and never defines it |
| The lapse state machine: `entitlement.changed` consumer + daily sweep (HD-9) | The entitlement record, which belongs to `nixus-billing`; this stack only READS it through the canonical path (billing AD-4) |
| Deleting a removed member's published projection and inbox (HD-9) | The household log, snapshots and blobs — never deleted by this service |

**The household table has exactly one writer: the `nixus-household` API Lambda**
(profile AD-11). No console write, no second stack, and no device ever changes
membership.

---

## 1. Phase 0 — the four owner prerequisites

All four must be true before a desktop build carrying household code is
**released**. None of them blocks development: Stories 36.1–40.5 are built and
tested offline against fakes.

| # | Prerequisite | Verify with | Blocks |
|---|---|---|---|
| 1 | Scope `household` on the `nixus-api` resource server | §1.1 | Sign-in itself, once a build requests it — see the warning in §1.1 |
| 2 | SecureString for the invite-email HMAC key | §1.2 | Invites (the service cannot hash an address) |
| 3 | The `nixus-household` OIDC deploy role | §1.3 | Every deploy |
| 4 | Stripe Classic **and** Advance metadata list `household_net_worth` | `docs/runbooks/billing-operations.md` §3 | Eligibility: a paying member is refused `premium_required` |

### 1.1 Add the `household` scope — read, merge, then submit the FULL list

> **This is the one pre-flight item that can break something that works today.**
> `COGNITO_SCOPES` in `apps/desktop/src-tauri/src/commands/auth.rs` requests
> `nixus-api/household` on **every** authorize request as of Story 36.1. Cognito
> refuses an authorize request naming a scope the resource server does not have,
> with `invalid_scope` — so a desktop build carrying that constant must not be
> **released** before this step is applied. Nothing in the repository is affected
> until a build ships; the test
> `scopes_include_the_household_resource_server_scope` pins the exact string the
> resource server has to carry.

**`UpdateResourceServer` is a full replace, not a merge.** Submitting `--scopes`
with only `household` **deletes `ai.invoke`, `profile` and `billing`** and takes
hosted AI, the profile API and billing down for every user, instantly and
silently. The console merges for you; the CLI does not.

Read what is there now:

```bash
set -euo pipefail
: "${USER_POOL_ID:?set USER_POOL_ID to the console-managed user pool id}"

aws cognito-idp describe-resource-server \
  --user-pool-id "${USER_POOL_ID}" \
  --identifier nixus-api \
  --region us-east-1 \
  --query 'ResourceServer.{Name: Name, Scopes: Scopes}'
```

Then submit **every** scope, the existing three included, with the name and
descriptions exactly as `describe-resource-server` returned them (`--name` is
also replaced, so a different value renames the resource server):

```bash
set -euo pipefail
: "${USER_POOL_ID:?set USER_POOL_ID to the console-managed user pool id}"

aws cognito-idp update-resource-server \
  --user-pool-id "${USER_POOL_ID}" \
  --identifier nixus-api \
  --name "Nixus API" \
  --region us-east-1 \
  --scopes \
    'ScopeName=ai.invoke,ScopeDescription=Invoke Nixus hosted AI' \
    'ScopeName=profile,ScopeDescription=Read and edit the Nixus Cloud profile' \
    'ScopeName=billing,ScopeDescription=Read and manage the Nixus Cloud subscription' \
    'ScopeName=household,ScopeDescription=Read and manage a Nixus household'
```

Confirm all four survived:

```bash
set -euo pipefail
: "${USER_POOL_ID:?set USER_POOL_ID to the console-managed user pool id}"

aws cognito-idp describe-resource-server \
  --user-pool-id "${USER_POOL_ID}" --identifier nixus-api --region us-east-1 \
  --query 'ResourceServer.Scopes[].ScopeName'
```

The output must contain `ai.invoke`, `profile`, `billing` **and** `household`.
The scope must also be on the desktop app client's allowed-scopes list.

**Sessions issued before this scope existed never acquire it.** The refresh grant
replays the originally granted scopes, so the first household call on an old
session fails and is classified `reauthentication_required` — expected, with its
own copy (Story 36.8). It is deliberately **not** in
`REQUIRED_RESOURCE_SCOPES`: listing it there would report every pre-existing
session as stale and push every user through a sign-in for a feature they may
never use.

### 1.2 The invite-email HMAC key

An invitee's email address is never stored. It is resolved server-side from the
Cognito `sub` (verified addresses only) and stored and looked up **only** as
`HMAC-SHA256(server_key, lower(trim(email)))` (HD-5, NFR-5). The key is a
`SecureString` at `/nixus-household/invite-email-hmac-key`.

Create it once, from a value the shell generates — never a value typed into this
document or into a chat window:

```bash
set -euo pipefail
HMAC_KEY="$(openssl rand -base64 48)"

aws ssm put-parameter \
  --name /nixus-household/invite-email-hmac-key \
  --type SecureString \
  --value "${HMAC_KEY}" \
  --description "HMAC key for household invite-email hashing (HD-5)" \
  --region us-east-1
unset HMAC_KEY
```

Verify it exists **without reading it**. This is the same call the deploy role is
granted and the only Parameter Store call the pipeline may make; it returns
metadata and never a value:

```bash
set -euo pipefail

aws ssm describe-parameters \
  --parameter-filters 'Key=Name,Values=/nixus-household/invite-email-hmac-key' \
  --region us-east-1 \
  --query 'Parameters[].{Name: Name, Type: Type, Modified: LastModifiedDate}'
```

Expect exactly one row, `Type: SecureString`.

**Rotating the key invalidates every pending invite hash**, because a stored hash
cannot be re-derived without the old key. Rotation is therefore: revoke pending
invites, rotate, tell the inviters to re-send. Never rotate with invites
outstanding and no warning. Only the Lambda's execution role may read the value,
and only at cold start — `ssm:GetParameter` is deliberately absent from the
deploy role's grant, because that key is what keeps a stolen table dump from
being matched against an email list.

### 1.3 Apply the OIDC bootstrap stack

Plain CloudFormation, applied by hand, once. `CAPABILITY_NAMED_IAM` is required
because the role carries a fixed name the workflow's secret refers to.

```bash
set -euo pipefail

aws cloudformation deploy \
  --template-file infra/bootstrap/household-oidc-deploy.yaml \
  --stack-name nixus-household-github-oidc \
  --capabilities CAPABILITY_NAMED_IAM \
  --region us-east-1
```

Every parameter defaults: `GitHubOrg=nickbazinet`, `GitHubRepo=nixus`,
`GitHubEnvironment=production`, `ApplicationStackName=nixus-household`,
`ApplicationRolePrefix=Household`, `SyncStackName=nixus-sync`,
`ApiDomainName=api.nixusapp.com`, `CognitoUserPoolId=<the console pool>`,
`InviteEmailHmacKeyParameterName=/nixus-household/invite-email-hmac-key`.

It does **not** create the GitHub OIDC provider: the account already holds one
for `token.actions.githubusercontent.com`, created and retained by the hosted-AI
bootstrap, and an account may hold only one per issuer URL.

Read the outputs:

```bash
set -euo pipefail

aws cloudformation describe-stacks \
  --stack-name nixus-household-github-oidc --region us-east-1 \
  --query 'Stacks[0].Outputs[].{Key: OutputKey, Value: OutputValue}' --output table
```

Three properties of that role worth knowing before the first deploy:

- **It cannot read user data.** An explicit `Deny` on every S3 object action
  outside its own artifact bucket (`NotResource`) means a workflow run holding
  these credentials cannot read one byte of a household's or a person's objects.
  It is written as `NotResource` rather than as a Deny naming the sync bucket so
  that it cannot go inert when a bucket is renamed or added.
- **It cannot delete the membership table**, its backups, or the shared API
  domain. Those are `Deny` statements, which no later `Allow` overrides.
- **It can create and update the application's own roles**, including
  `HouseholdMemberRole`, because that role is part of the application. That is
  the residual exposure, stated in the template: what bounds it is the template
  test asserting the deployed trust and permission policy, plus the live
  isolation matrix (HD-13) that runs after every deploy.

Whenever the bootstrap template changes, re-apply it by hand **first**, then let
the application deploy. `household-ci.yml` lints the template on every push that
touches it; it never applies it.

### 1.4 Stripe metadata for Classic and Advance

Household eligibility is the `household_net_worth` capability, read from the
canonical entitlement (billing AD-4) by both the desktop and the broker (HD-4).
Classic and Advance must both grant it, or a paying member is refused
`premium_required` with no way to self-diagnose. The verification procedure, and
what to do when a tier is missing it, live with the catalog they describe:
**`docs/runbooks/billing-operations.md` §3, "Verifying a capability a release
depends on"**.

---

## 2. Wire the `production` environment — **TO BE WRITTEN (Story 36.3)**

Secret `AWS_HOUSEHOLD_DEPLOY_ROLE_ARN` and variable
`HOUSEHOLD_SAM_ARTIFACT_BUCKET` from §1.3's outputs, plus
`HOUSEHOLD_DEPLOY_ENABLED`, following `account-rollout.md` §4 and
`billing-operations.md`. Until that variable is set, the deploy job is skipped
entirely, so merging deploy-capable source cannot deploy anything.

## 3. Deploy and verify by hand — **TO BE WRITTEN (Story 36.3)**

## 4. The isolation matrix — **TO BE WRITTEN (Stories 36.5 and 40.5)**

HD-13's release gate: non-member denied; a member of H1 denied H2; a grace member
denied writes; a removed member denied after 900 s; the personal identity-pool
role denied `hh/*`; member A denied writes to `members/B/*` and `inbox/B/*`. Run
from CI after deploy, scripted in the style of
`infra/sync/live-two-account-test.py` — **never from a workstation**, which has no
credentials for it by design.

## 5. Lapse, grace and removal — **TO BE WRITTEN (Story 37.5)**

## 6. Alarm response — **TO BE WRITTEN (Story 36.3)**

## 7. If something goes wrong — **TO BE WRITTEN (Story 36.3)**

---

## 8. Closing table

| Thing | Where |
|---|---|
| Bootstrap template | `infra/bootstrap/household-oidc-deploy.yaml` |
| Bootstrap stack name | `nixus-household-github-oidc` |
| Deploy identity | `nixus-household-github-deploy` |
| Trusted subject | `repo:nickbazinet/nixus:environment:production`, audience `sts.amazonaws.com` |
| Artifact bucket | `nixus-household-artifacts-<account>-<region>`, owned by the bootstrap stack |
| CI | `.github/workflows/household-ci.yml` |
| Cognito scope | `nixus-api/household`, on the `nixus-api` resource server (§1.1) |
| Invite-email HMAC key | `/nixus-household/invite-email-hmac-key`, `SecureString` (§1.2) |
| Object bucket | owned by `nixus-sync`; household objects live under `hh/<household-id>/` |
| Requirements | `_bmad-output/planning-artifacts/prds/prd-household-2026-12-02/prd.md` |
| Architecture | `_bmad-output/planning-artifacts/architecture/architecture-household-2026-12-02/ARCHITECTURE-SPINE.md` |

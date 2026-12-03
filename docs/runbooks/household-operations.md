# Runbook — Nixus household (`nixus-household`) operations

Owner: Nixus operator (single-operator service)
Stack: `nixus-household` · region `us-east-1` · one production stack, no staging

**Status: COMPLETE (§8 written in Story 40.4).** This file started as the Phase 0
prerequisites, before the stack existed, and was filled in by the story that
built each part: §1 is the owner's pre-flight — the Cognito scope, the
invite-email HMAC key, the OIDC deploy role and the Stripe check; §2/§3/§6/§7 are
Story 36.3's application stack; §4 is Story 36.5's release-gating isolation
matrix; §5 is Story 37.5's lapse lifecycle; §8 is Story 40.4's by-hand support
procedures (manual removal, archived households, erasure on request, reading the
`EVENT#` trail). No section is marked TO BE WRITTEN any more. §8.5 is the index
of which section answers which need.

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
| The `HOUSEHOLD#`, `USER#`, `INVITEE#`, `INVITE#` and `EVENT#` records in its own table (HD-5) | The Cognito user pool, its `nixus-api` resource server, or the `api.nixusapp.com` domain itself |
| `HouseholdMemberRole` and the session policies minted from it (HD-3) | The object bucket, which belongs to `nixus-sync`; this stack imports its ARN and never defines it |
| `hh/<hid>/owner`, the create-only owner pin — the ONE object this service writes (HD-3) | Every other object under `hh/<hid>/`, which only a device writes with brokered credentials |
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

## 2. Wire the `production` environment (Story 36.3)

Three values on the **protected `production` GitHub environment**, all from §1.3's
outputs. Until the variable in row 3 is set, `household-ci.yml`'s deploy job is
**skipped entirely** — merging deploy-capable source cannot deploy anything, which
is what keeps the stack dark until a desktop release ships.

| # | Kind | Name | Value |
|---|---|---|---|
| 1 | Secret | `AWS_HOUSEHOLD_DEPLOY_ROLE_ARN` | `DeployRoleArn` output |
| 2 | Variable | `HOUSEHOLD_SAM_ARTIFACT_BUCKET` | `SamArtifactBucketName` output |
| 3 | Variable | `HOUSEHOLD_DEPLOY_ENABLED` | `true`, when you want deploys to start |

The workflow also reads these, which the billing and account pipelines already
set on the same environment — reuse them, do not duplicate: `API_DOMAIN_NAME`
(variable), `COGNITO_USER_POOL_ARN`, `COGNITO_USER_POOL_ID` and `ALERT_EMAIL`
(secrets).

`production` must keep its **deployment branch policy limited to `master`**. That
is the second of the two independent controls on default-branch-only deployment:
an IAM trust policy `sub` claim can encode a repository and an environment but not
a branch, so the workflow's own `push: branches` plus job `if` is the first control
and this is the second.

## 3. Deploy and verify (Story 36.3)

**You never run `sam deploy` yourself.** There is no `deploy` script in
`apps/api-household/package.json`, and no workstation holds credentials for this
stack: the deploy role trusts `repo:nickbazinet/nixus:environment:production` and
nothing else. What you run locally are the offline gates:

```bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

pnpm --filter @nixus/api-household lint
pnpm --filter @nixus/api-household typecheck
pnpm --filter @nixus/api-household test
AWS_DEFAULT_REGION=us-east-1 pnpm --filter @nixus/api-household sam:validate
AWS_DEFAULT_REGION=us-east-1 pnpm --filter @nixus/api-household sam:build
```

Deploying is either a push to `master` touching `apps/api-household/**`, or:

```bash
set -euo pipefail

gh workflow run household-ci.yml --ref master
```

### What the pipeline proves, and in what order

Pre-deploy, each one failing closed:

1. the shared domain still accepts API mappings (in `ROUTING_RULE_ONLY` a mapping
   is created and silently never matches, so `/v1/household` would answer with
   the Bedrock API's own 403);
2. the `nixus-api` resource server holds **all four** scopes — `ai.invoke`,
   `billing`, `household`, `profile` (§1.1);
3. the invite-email HMAC parameter exists **and is a `SecureString`** (a plain
   `String` would hold it unencrypted while the Lambda's `WithDecryption` read
   still succeeded, so the type is what makes that visible);
4. `nixus-sync` is in a steady state and still exports `nixus-sync-bucket-arn`
   (HD-3's one bucket; asserted before the deploy because a change set importing
   a missing export fails mid-change-set);
5. `nixus-bedrock-api`, which owns the domain, exists and is steady.

The deploy step itself resolves one more value: `nixus-billing`'s
`BillingTableName` output, passed as the `BillingTableName` parameter. It is read
from the billing stack rather than from a repository variable so there is no
second place for the name to be wrong, and a stack that publishes no such output
fails the deploy — rather than deploying a Lambda that answers every entitlement
read with "no record" and refuses every household operation while looking
configured (billing AD-17, HD-4).

Post-deploy:

6. the four mappings under `api.nixusapp.com` are unchanged — the Bedrock
   catch-all, `v1/profile`, `v1/billing` — and `v1/household` points at this
   stack's API on stage `v1`;
7. `/v1/profile`, `/v1/billing/entitlement` and `/v1/ai/status` still answer
   **401 with their own stack's envelope** (a 403 or 404 means this mapping stole
   the route);
8. the household table is still `PITR` `ENABLED`;
9. the Lambda's reserved concurrency is in force, and is neither `None` nor `0`
   (a reservation of zero makes the function inert, which looks like a successful
   reservation in a template diff);
10. `GET /v1/household/me` answers **401 with no `error` envelope** — the closed
    error union cannot name an unauthenticated call, so the gateway returns
    `{message, request_id}` (HD-12);
11. `POST /v1/household` and `POST /v1/household/invites` answer **401** too,
    which proves the resources exist at all: a 403 or 404 there means the
    template never created them.

There is deliberately **no authenticated smoke test**: no user token exists in CI,
and minting one would mean exactly the long-lived credential this pipeline avoids.
The live isolation matrix arrives with Story 36.5, which is what adds the brokered
credentials it exercises (§4).

### Verify by hand after a deploy

```bash
set -euo pipefail

# 401, and a body with `message`/`request_id` and NO `error` member.
curl -sS -i https://api.nixusapp.com/v1/household/me | head -20
```

```bash
set -euo pipefail

aws cloudformation describe-stacks --stack-name nixus-household \
  --region us-east-1 \
  --query 'Stacks[0].Outputs[].{Key: OutputKey, Value: OutputValue}' --output table
```

A signed-in check needs a real access token carrying `nixus-api/household`, which
means the desktop app — not this runbook. `GET /me` for a user in no household
returns `{"membership":null,"pending_invites":[]}` with HTTP 200.

## 4. The isolation matrix — the release gate (Story 36.5)

`infra/household/live-isolation-test.py` is **release-blocking**: if it fails, or
if it has never run green against the current `nixus-household` stack, **do not
ship a desktop build that can reach a household**. It is the last step of every
deploy (`household-ci.yml` → job `deploy` → "Live household isolation matrix"),
and it never runs from a workstation — the credentials it uses are minted by the
deployed broker from a real user's access token, and no workstation has that.

What it proves, with real logins and real S3:

| Claim | Why it is the one that matters |
|---|---|
| a non-member is refused `credentials` (403 `not_member`), with no credential material in the body | isolation starts at the broker, before S3 is involved (HD-3) |
| a **removed** member is refused `credentials` (403 `not_member`) and `GET /me` reports no membership, while the household still shows their tombstone | Story 37.1 / FR-42, and the signal HD-10 turns into the departing member's local copy |
| a brokered session's `expires_at` is at most 900 s away — and, with `NIXUS_HOUSEHOLD_MATRIX_WAIT_FOR_EXPIRY=true`, the same session really is denied once it is up | FR-42's bound on how long a removed member keeps reading |
| a member of H1 cannot read, write or list H2 | guessing another household's UUID must buy nothing |
| member A cannot write or delete `members/B/*` or `inbox/B/*` | HD-8's single-writer rule, enforced by the `member_sub` session tag |
| no household session can read `acct/`, list `hh/`, or list the bucket root | the personal side of the one shared bucket stays personal |
| the personal identity-pool role cannot touch `hh/` | HD-3's other direction; that role is `nixus-sync`'s and must never gain `hh/*` |
| a member cannot overwrite `hh/<hid>/owner` | the sync engine's pin check reads it; only the broker writes it, create-only |

Two bounds make each denial hold independently, and the matrix is what proves
the pair is really in force:

1. the **session policy** the broker passes to `sts:AssumeRole`
   (`apps/api-household/src/lib/sts.ts`), which names `hh/<hid>/` literally and
   drops its write statement for a `grace` member; and
2. `HouseholdMemberRole`'s **own permission policy**, which names no household at
   all — every statement is conditioned on `${aws:PrincipalTag/household_id}`,
   the per-member namespaces additionally on `${aws:PrincipalTag/member_sub}`,
   and both **write** statements on `${aws:PrincipalTag/access} = read_write`,
   which the broker sets from the member's status.

Effective permissions are the intersection, so a bug in one cannot widen access.
Sessions last **900 seconds** (STS's minimum), which is the upper bound on how
long a removed member keeps reading.

### The fixtures (`infra/household/seed-isolation-fixtures.py`)

The matrix signs in as six **synthetic** users in three **pre-existing**
households. It creates none of them: it forms no household, sends no invite,
removes nobody and holds no table access at all, which is what makes it unable to
manufacture the state it asserts about. The fixtures are created once, by the
owner, from a workstation:

```bash
set -euo pipefail
export AWS_PROFILE=... AWS_DEFAULT_REGION=us-east-1

# Idempotent. Re-run it any time; it rotates no credential without the flag.
./infra/household/seed-isolation-fixtures.py

# Also generates one fresh password per user and pushes all twelve user secrets
# to the `production` environment with `gh`. No password is ever printed, written
# to disk, or passed as a command-line argument.
./infra/household/seed-isolation-fixtures.py --set-github-secrets
```

The script's own docstring is the authoritative list of what it writes; the
shape of it:

| Fixture | What / why |
|---|---|
| `household-matrix-{a..f}@example.invalid` | six Cognito users in the production pool. `example.invalid` is RFC 2606-reserved, so no real mailbox can ever receive anything for a fixture; `email_verified` is set because the service resolves an invitee's address from verified claims only, and the password is **permanent** so there is no `NEW_PASSWORD_REQUIRED` challenge to branch on |
| H1 `11111111-1111-4111-8111-111111111111` | A and B `active`, plus E's `removed` tombstone. Max members 2, so the tombstone really is occupying nothing |
| H2 `22222222-2222-4222-8222-222222222222` | C `active`. A different household is the whole cross-household half of the matrix |
| H3 `33333333-3333-4333-8333-333333333333` | F `grace`, `grace_ends_at` ten years out. H3 rather than H1, because the grace case probes keys under its own prefix |
| `USER#<sub>/MEMBERSHIP` for A, B, C, F | the authoritative pointer. **Absent for E** — deleting it is what the removal transaction does, and its absence is what makes `/credentials` answer 403 `not_member` while H1's roster still shows E's tombstone. **Absent for D**, who is in no household at all |
| `ENTITLEMENT` records for A, B, C | `capabilities: ["household_net_worth"]` in the billing table, read through the canonical path (billing AD-4, HD-4). An `active` member with no capability is refused `premium_required` |
| `ENTITLEMENT` record for F | `capabilities: []`. **Deliberate**: F is in grace *because* the capability is gone. A `grace` member who still held it would be restored to `active` by the first daily sweep, and the matrix's `access == read_only` claim would start failing hours after seeding, looking exactly like an isolation regression |
| `hh/<hid>/owner` × 3 | byte-identical to what the broker writes at create time (`household:<hid>`), create-only. The sync engine refuses a prefix whose pin does not match its scope (HD-2), and "a member cannot overwrite the owner pin" needs an object that is really there — a denial on a key nobody ever wrote proves nothing |

**The daily sweep must change none of it, and the values above are chosen so it
cannot** (see 5): A, B and C are `active` with the capability present
(`unchanged`); F is `grace` with the capability absent and a deadline far in the
future (`unchanged`); E's tombstone carries `objects_cleaned` and therefore **no**
`lifecycle_status`, so it is not in the discovery index at all and is never
re-processed. Every item carries `synthetic_for: household-isolation-matrix`, and
`--teardown` refuses to delete anything that does not.

To remove the fixtures:

```bash
set -euo pipefail
export AWS_PROFILE=... AWS_DEFAULT_REGION=us-east-1

# Deletes the six users, the marked table items, the three hh/ prefixes.
./infra/household/seed-isolation-fixtures.py --teardown

# Then the secrets, and last the app client (which the script will not touch).
for n in POOL_CLIENT_ID USER_{A,B,C,D,E,F}_{USERNAME,PASSWORD}; do
  gh secret delete "NIXUS_HOUSEHOLD_TEST_${n}" --env production --repo nickbazinet/nixus || true
done
aws cognito-idp delete-user-pool-client --user-pool-id "${USER_POOL_ID}" \
  --client-id "${MATRIX_CLIENT_ID}" --region us-east-1
```

### The app client, and why it needs the OAuth code flow

Every route of the household API sits behind a Cognito authorizer whose
`AuthorizationScopes` is `nixus-api/household`, so API Gateway validates the
bearer as an **access token** and compares its `scope` claim. **Cognito only puts
resource-server scopes into an access token issued by `/oauth2/token`**: an
`InitiateAuth` (`USER_PASSWORD_AUTH`) access token carries
`scope: "aws.cognito.signin.user.admin"` and nothing else, so every call would
answer 401 and not one claim in the matrix could be proven. That was measured
against this pool, not assumed.

So `sign_in` drives the same flow the desktop drives — `/oauth2/authorize`, the
managed-login form post, then the authorization-code exchange — and the app
client is created accordingly. One client, used by nothing else:

```bash
set -euo pipefail
: "${USER_POOL_ID:?}"

aws cognito-idp create-user-pool-client \
  --user-pool-id "${USER_POOL_ID}" \
  --client-name nixus-household-isolation-matrix \
  --no-generate-secret \
  --explicit-auth-flows ALLOW_USER_PASSWORD_AUTH ALLOW_REFRESH_TOKEN_AUTH \
  --supported-identity-providers COGNITO \
  --allowed-o-auth-flows code \
  --allowed-o-auth-scopes openid email 'nixus-api/household' \
  --allowed-o-auth-flows-user-pool-client \
  --callback-urls 'http://localhost:52848/matrix-callback' \
  --prevent-user-existence-errors ENABLED \
  --enable-token-revocation \
  --region us-east-1

# The pool's domains are managed login (version 2), where a client with no
# branding resource serves "Login pages unavailable. Please contact an
# administrator." instead of a sign-in form. Per-client, so this affects nothing
# that `nixus-desktop` or `nixus-account-web` serves.
aws cognito-idp create-managed-login-branding \
  --user-pool-id "${USER_POOL_ID}" \
  --client-id "${MATRIX_CLIENT_ID}" \
  --use-cognito-provided-values --region us-east-1
```

The callback URL is required by Cognito for the `code` flow but **nothing ever
listens on it**: the matrix reads the authorization code out of the 302's
`Location` header. A **pre-token-generation trigger is not an option** and none
exists — it would mean this gate's tokens were shaped by a Lambda rather than by
the pool every real user signs in through.

The matrix's **personal** half — "the identity-pool role cannot touch `hh/`" —
signs in through a *second* client, the one `nixus-sync`'s identity pool names in
its `CognitoIdentityProviders` (the desktop's), read from that stack's
`AppClientId` parameter. The identity pool refuses an ID token from any client it
does not name, so this is not a choice: it is also the stronger form of the
claim, because the credential it denies is the one every signed-in user already
holds. Nothing has to be added to the identity pool, and `nixus-sync` is
untouched.

### The `production` environment secrets

Set as **secrets**, never variables — they are real credentials in the
production pool:

| Secret | What it is |
|---|---|
| `NIXUS_HOUSEHOLD_TEST_POOL_CLIENT_ID` | the `nixus-household-isolation-matrix` app client above — the OAuth `code` flow with the `nixus-api/household` scope |
| `NIXUS_HOUSEHOLD_TEST_USER_A_USERNAME` / `..._A_PASSWORD` | member of household H1 |
| `NIXUS_HOUSEHOLD_TEST_USER_B_USERNAME` / `..._B_PASSWORD` | the other member of H1 |
| `NIXUS_HOUSEHOLD_TEST_USER_C_USERNAME` / `..._C_PASSWORD` | member of a different household, H2 |
| `NIXUS_HOUSEHOLD_TEST_USER_D_USERNAME` / `..._D_PASSWORD` | in no household at all |
| `NIXUS_HOUSEHOLD_TEST_USER_E_USERNAME` / `..._E_PASSWORD` | a **removed** member of H1 — their `MEMBER#` row is a `removed` tombstone and their `USER#/MEMBERSHIP` pointer is gone (Story 37.1) |
| `NIXUS_HOUSEHOLD_TEST_USER_F_USERNAME` / `..._F_PASSWORD` | a member of a third household H3 whose `MEMBER#` row is **`grace`** with a `grace_ends_at` still in the future (Story 37.5). H3 rather than H1, because this case probes keys under its own prefix |

One optional repository **variable**, not a secret, because it holds no
credential: `HOUSEHOLD_MATRIX_WAIT_FOR_EXPIRY=true` also runs the 900-second
expiry proof, which holds the deploy job for a quarter of an hour. Leave it
unset for ordinary deploys; set it when the credential duration, the member role
or the session policy has changed.

The three households and the memberships are **pre-existing fixtures**: the
script forms no household, sends no invite, removes nobody and sets nobody's
status, and holds no table access at all. So a run cannot change membership. It
writes only run-tagged keys inside each household's own prefix. The fixtures are
created once by `infra/household/seed-isolation-fixtures.py` — see above — which
is a workstation script and is granted to no CI role.

Epic 37's grace case (`grace_member_is_read_only`, read-only access, FR-41) is
Story 37.5's and is named in `EPIC_37_PLACEHOLDERS` at the script's foot;
`removed_member_denied_after_900s` is Story 37.1's and is implemented.

### Reading a failure

```bash
set -euo pipefail

# Which role a session was minted from, and the broker's own grant.
aws cloudformation describe-stacks --stack-name nixus-household \
  --region us-east-1 \
  --query "Stacks[0].Outputs[?OutputKey=='HouseholdMemberRoleArn'].OutputValue" \
  --output text
```

- **Every claim fails with a 401, or `GET /me` answers 401.** The app client lost
  its `nixus-api/household` allowed scope, or its managed-login branding, or the
  `code` flow. A `USER_PASSWORD_AUTH` token cannot authorize this API at all —
  see "The app client" above.
- **Every claim fails with `AccessDenied`, including the ones that should pass.**
  The broker's identity-based grant and the member role's real name have drifted
  apart: the grant matches `nixus-household-HouseholdMemberRole-*` by pattern,
  because naming the role by `GetAtt` in both directions would be a dependency
  cycle. Compare the output above with that pattern.
- **A denial claim SUCCEEDED.** Treat it as a confirmed isolation defect: hold
  the release, and read `HouseholdMemberRole`'s deployed policy against
  `apps/api-household/src/iam-isolation.test.ts`, which asserts the same shape
  offline.
- **The skip message.** The accounts are not wired; the gate is not met.

## 5. Lapse, grace and removal (Story 37.5)

This is the one part of the stack that acts with **no client involved** (FR-41,
FR-42, HD-9). A member whose plan stops including `household_net_worth` gets a
7-day read-only grace window; if the capability does not come back, the server
removes them. The lapsed user never has to open the app, and their partner is
never punished for it.

### What runs it

| Thing | What it is |
|---|---|
| `nixus-household-lifecycle` | The second Lambda. No route, no authorizer, no caller. |
| `nixus.billing` / `entitlement.changed` | Story 37.4's best-effort announcement on the **default** EventBridge bus. Names a `sub`. |
| `cron(15 3 * * ? *)` | The daily sweep — HD-9's missed-event safety net. |
| `member-lifecycle-index` | A **sparse** GSI over `lifecycle_status`: the member rows that still owe the lifecycle work. It is how the sweep finds members without a table Scan (which is granted nowhere). |
| `nixus-household-lifecycle-dlq` | Where a delivery that exhausted 2 retries lands. |

### The two facts that explain every incident here

1. **The event is a trigger, not data.** The lifecycle reads the `sub` and
   ignores the payload's `capabilities` and `version`; the answer always comes
   from a strongly-consistent read of billing's own `ENTITLEMENT` record. So an
   out-of-order delivery, a duplicate delivery and a **dropped** delivery are all
   harmless — the worst case is latency, bounded by the next sweep.
2. **Every step is idempotent.** The member row's update pins the status the run
   read, so a re-delivery is cancelled and writes no second `EVENT#`. That is why
   a DLQ message can always be replayed, and why a failed sweep is simply
   re-driven in full.

### The state machine

| From | The entitlement says | Result |
|---|---|---|
| `active` | capability gone | `grace`, `grace_ends_at = now + 7 d`, `EVENT# member_grace_started` |
| `grace` | capability back | `active`, deadline cleared, `EVENT# member_grace_ended`. **No data step.** |
| `grace` | still gone, deadline passed | removed with `reason: lapsed`, through the same removal path as `/leave` — one transaction, then their own `members/<sub>/` and `inbox/<sub>/` objects. Last live member out ⇒ `META.status = archived` (FR-40). |
| `grace` | capability back, deadline already passed | `active`. The **lapse** is the reason for a removal, never the date: a member who has paid is not removed. |
| `removed`, cleanup unproven, tombstone older than 900 s | — | their two namespaces are re-deleted and the tombstone is marked `objects_cleaned`. Their brokered session could rewrite those objects for up to 900 s after the removal, so this is the only thing that empties them for good. |

The household's `log/`, `snap/`, `blob/`, `head/`, `roster`, `acks/` and `owner`
are **never** deleted by any of it, and no IAM resource in either role can reach
them.

### Reading one run

```bash
set -euo pipefail

# The last sweep, as counts only - no subs, no households.
aws logs filter-log-events \
  --log-group-name /aws/lambda/nixus-household-lifecycle \
  --region us-east-1 \
  --filter-pattern '{ $.event = "household_lifecycle_sweep" }' \
  --start-time "$(( ($(date +%s) - 172800) * 1000 ))" \
  --query 'events[].message' --output text
```

A healthy sweep finds candidates and changes nothing: `grace_started`,
`grace_ended`, `removed` and `failed` are all `0` most days. `failed > 0` means
the handler also **failed the invocation** on purpose, so the whole sweep is
being re-driven — look at the DLQ next.

```bash
set -euo pipefail

# Is anything dead-lettered? Every message here is replayable.
aws sqs get-queue-attributes \
  --queue-url "$(aws cloudformation describe-stacks --stack-name nixus-household \
    --region us-east-1 \
    --query 'Stacks[0].Outputs[?OutputKey==`LifecycleDeadLetterQueueUrl`].OutputValue' \
    --output text)" \
  --attribute-names ApproximateNumberOfMessages \
  --region us-east-1
```

### If a grace window never started

Work down this list; each step rules out one layer.

1. Did billing announce it? `Nixus/Billing` has no `EntitlementAnnounceFailure`
   datapoint when the emit succeeded (Story 37.4). If it failed, nothing is
   broken here — the next sweep catches it.
2. Did the rule deliver? A `household_anomaly` line with
   `lifecycle_event_unrecognized` means the rule's pattern and the handler's
   dispatch disagree; the handler acknowledges such a delivery rather than
   retrying it, so this line is the only trace.
3. Did the sweep see the member? A member row missing `lifecycle_status` is
   invisible to the discovery index. The writers in `src/lib/membership.ts`
   maintain it on the row itself, so this can only happen to a row written
   before Story 37.5 shipped — see the OWNER ACTION in the ledger.
4. `lifecycle_member_unreadable` means the index named a member the household
   does not have, or a `grace` row carried no deadline. The lifecycle takes the
   safe branch (nothing, or re-opening the 7-day window) and removes nobody.

### What you never do by hand

Do not edit a member's `status`, `grace_ends_at` or `lifecycle_status` in the
table. Every transition is a conditional transaction that also bumps
`META.version` and writes an `EVENT#`; a hand-edited row has no audit entry, and
the next transaction's guard will cancel against it. To re-drive the lifecycle,
replay the DLQ message or wait for the daily sweep — both are idempotent.

## 6. Alarm response (Story 36.3)

Six alarms, all on `nixus-household-alerts` (the `AlertTopicArn` output), all
`TreatMissingData: notBreaching`. None of them stops traffic.

| Alarm | Means | First thing to do |
|---|---|---|
| `nixus-household-api-5xx` | ≥ 5 API Gateway 5XX in 5 min | Check `nixus-household-function-errors` first: a Lambda fault shows up in both. If only this one breaches, the fault is at the edge — authorizer or integration — and `sam validate`/the template tests will not show it. |
| `nixus-household-function-errors` | ≥ 5 Lambda errors in 5 min | Filter the log group for `household_unhandled_error` (a throw the service did not classify) and `household_anomaly` (a record it refused to trust). See below. |
| `nixus-household-function-throttles` | ≥ 1 throttle | The stack exhausted its **own** reservation (10), not the account pool. Raise `HouseholdFunctionReservedConcurrency` by a deploy; it cannot starve hosted AI or billing, because the reservation bounds this stack in both directions. |
| `nixus-household-api-4xx` | ≥ 50 4XX in 5 min | Where a **stage throttle** shows up: a throttled request is answered 429 by API Gateway and reaches no Lambda metric at all. A 401 from an expired session and a 403 from a non-member are ordinary, which is why the threshold is high. |
| `nixus-household-lifecycle-errors` | ≥ 3 lifecycle Lambda errors in 5 min | The lifecycle fails **deliberately** so EventBridge retries it, so one datapoint is ordinary. A sustained count means grace windows are not starting and lapsed members are not being removed. Read the `household_lifecycle_sweep` line (§5) for how much of the last run got through. |
| `nixus-household-lifecycle-dlq` | ≥ 1 message on the queue | No benign reading: an entitlement change or a sweep exhausted its retries, so that member's transition was never applied by the event path and is waiting for the daily sweep. Every message is replayable (§5). |

### Reading the logs

Two log groups, both with 14-day retention: `/aws/lambda/nixus-household-api` for
every request, and `/aws/lambda/nixus-household-lifecycle` for the lapse
lifecycle (§5). Five event names between them, and **nothing else is ever
emitted** (HD-12's allow-list serializer):

- `household_request` — `request_id`, `sub`, `route`, `method`, `status`,
  `latency_ms`, `error_code`. No email, display name, household name or object key
  can reach a log line; `src/no-personal-data.test.ts` is the gate. The
  `household_id` is deliberately absent here too: a request line is emitted on
  every call, so carrying it would publish "this person belongs to this household"
  on every read for 14 days.
- `household_unhandled_error` — `request_id` and the error's **class name only**.
  An exception message can carry an email address or a composed key, so the
  message, the stack and the cause are all dropped.
- `household_anomaly` — a closed name (`dangling_membership`,
  `malformed_record`, `invite_lookup_unavailable`,
  `member_objects_not_deleted`, `lifecycle_event_unrecognized`,
  `lifecycle_member_unreadable`), the `request_id`, the `sub` and the
  `household_id`.
- `household_lifecycle` — one member's transition: `request_id`, `sub` and a
  closed `outcome`. Emitted only when something CHANGED, so a sweep that finds
  nothing to do writes none of these. It carries no `household_id`, for the
  reason the request line does not.
- `household_lifecycle_sweep` — one sweep, as **counts only**: `candidates`,
  `grace_started`, `grace_ended`, `removed`, `objects_recleaned`, `contended`,
  `unreadable`, `failed`, `latency_ms`. No subs, no households.

The third anomaly is the one that is **not** a contradiction.
`invite_lookup_unavailable` means `GET /v1/household/me` could not resolve the
caller's pending invites — `cognito-idp:AdminGetUser` or the Parameter Store read
of the invite HMAC key failed — and answered `pending_invites: []` with HTTP 200
instead of a 503 (NFR-8: a household outage must never hide "am I in a
household", which is the answer the desktop decides whether to make a local copy
on). The visible symptom is an invitee who sees no invitation. Check, in order:
the SecureString still exists and is still `SecureString` (§1.2), the Lambda's
`ssm:GetParameter` and `kms:Decrypt` grants are intact, and the Cognito pool is
healthy. A burst of these alongside `nixus-household-function-errors` is a
permissions regression; a steady trickle is Cognito throttling.

`member_objects_not_deleted` (Story 37.1) means a member really was removed —
the transaction committed, the roster and `GET /me` already agree — but deleting
their `hh/<hid>/members/<sub>/*` or `hh/<hid>/inbox/<sub>/*` objects did not
finish. **Nothing is wrong with the membership**; what is left is the departed
member's own published projection or undelivered inbox sitting in the bucket. The
household's log, snapshots, blobs, roster and acks are never deleted by this path
and are not involved. Re-running the removal finishes the job (the operation is
idempotent and the cleanup rediscovers its work by listing), so the fix is to
call the same removal again, or wait for Story 37.5's daily sweep. If it repeats,
check the Lambda's `DeleteARemovedMembersOwnProjectionAndInboxOnly` and
`ListOnlyThePerMemberNamespacesBeingCleanedUp` grants and the bucket's own
policy: an `AccessDenied` here is the expected shape of a regression in either.

```bash
set -euo pipefail

aws logs filter-log-events \
  --log-group-name /aws/lambda/nixus-household-api \
  --filter-pattern '{ $.event = "household_anomaly" }' \
  --region us-east-1 --max-items 20 \
  --query 'events[].message' --output text
```

## 7. If something goes wrong (Story 36.3)

**`GET /v1/household/me` answers 404.** The `v1/household` mapping is not in
force. Check the mappings on the shared domain; the post-deploy gate asserts
exactly this, so a 404 after a green deploy means the mapping was changed
out-of-band.

```bash
set -euo pipefail

aws apigatewayv2 get-api-mappings --domain-name api.nixusapp.com \
  --region us-east-1 \
  --query 'Items[].{Key: ApiMappingKey, Api: ApiId, Stage: Stage}' --output table
```

**Everything answers 403 for a signed-in user.** The session does not carry
`nixus-api/household`. Sessions issued before the scope existed never acquire it —
the refresh grant replays the originally granted scopes — so the desktop
classifies it `reauthentication_required` and the fix is a fresh sign-in, not a
deploy. If a *new* sign-in is also 403, the scope is missing from the resource
server or from the app client's allowed scopes (§1.1).

**`GET /me` answers 503 and the log shows `dangling_membership`.** A
`USER#<sub>/MEMBERSHIP` record points at a household whose `META` or whose own
`MEMBER#` row is not there. The service refuses to answer "you have no household"
on the strength of its own broken record, because the desktop would turn that into
a local copy and delete the household dataset (HD-10). This is a defect in the
table's single writer, so: find the two records, decide which is the truth from
the `EVENT#` audit trail in the household partition, and repair by hand. **Never
delete a `MEMBER#` row to make the error go away** — it is the tombstone a
departure is audited by.

**The deploy fails on `Export nixus-sync-bucket-arn is missing`.** Deploy
`infra/sync/template.yaml` first (`sync-infra.yml`): HD-3 gives the household
member role a session policy scoped to the bucket ARN that export publishes.

**The deploy fails on an authorization error naming an IAM role.** Every role in
the application template must be named `nixus-household-Household*`, because that
is all the deploy role's IAM grant reaches
(`apps/api-household/src/iam-isolation.test.ts` asserts the prefix, and
`src/oidc-bootstrap.test.ts` the grant). If the bootstrap template changed,
re-apply it by hand **first** (§1.3), then deploy.

**A deploy was cancelled and the stack is stuck in `UPDATE_IN_PROGRESS`.** The
deploy job's concurrency group is `cancel-in-progress: false` precisely to prevent
this, so it means someone cancelled the run by hand. Wait for CloudFormation's own
timeout, or `cancel-update-stack`; never start a second deploy against it.

**The table must never be deleted to fix anything.** It carries `Retain`, the
deploy role is explicitly **denied** `dynamodb:DeleteTable`, and nothing
reconstructs it: a lost table silently un-households every member and orphans
their household objects — which this service is not in the data path of and cannot
rebuild. Recovery is PITR, not re-creation.

## 8. Operating a household by hand (Story 40.4)

Everything in this section is a **support** procedure, not a routine one. The
service has exactly one writer (§0), so nothing here edits the table except
where it says so explicitly — and where it does, the `EVENT#` trail is read
first.

### 8.1 Removing a member on request

There is no admin route. A removal is performed **by a member**, from the app:
either member can remove the other, and either can leave (FR-38). So the
procedure is to tell the requester which action is theirs:

| What the person asks | What they do | What happens |
|---|---|---|
| "take me out of this household" | **Leave**, from household settings | They keep a private local copy; their published items and inbox are deleted; the other member keeps the live household (FR-39) |
| "take the other person out" | **Remove the other member**, from household settings | Same, applied to the other member. A `grace` actor is refused `household_read_only` — they can still leave |
| "we both want out" | Each leaves in turn | Last member out ⇒ `META.status = archived` (§8.2) |
| "their plan lapsed, do nothing" | nothing | The lifecycle removes them after the 7-day grace window on its own (§5). Do not pre-empt it |

A member who **cannot** reach the app (lost computer, no session) is the only
case that needs you, and the answer is still not a hand edit: the other member
removes them from their own app, which is a legitimate action for that member to
take and produces the same server-side transaction and audit entry. If neither
member can act, PITR and a hand repair are the only remaining option — in which
case treat it as the `dangling_membership` procedure in §7, and never delete a
`MEMBER#` row (it is the tombstone the departure is audited by).

**Verify it from the household's own partition, and read §8.4 first for why
this runbook gives you parameters and not a command.** The removed member must
appear as a `removed` *tombstone*, never as an absent row:

| | |
|---|---|
| Partition key | `PK = HOUSEHOLD#<hid>` |
| Sort key | `begins_with(SK, "MEMBER#")` |
| Project | `SK`, `status`, `lifecycle_status`, `removal_reason`, `removed_at`, `objects_cleaned` (`status` is reserved, so it needs an expression-attribute name) |
| Expect | the remaining member `active`; the departed one `removed` with a `removal_reason` of `left`, `removed_by_member` or `lapsed` |

If a tombstone shows no `objects_cleaned`, the member's own
`members/<sub>/*` / `inbox/<sub>/*` objects may still be in the bucket —
that is `member_objects_not_deleted` (§6), it is re-driven by the daily sweep,
and the household's shared data is not involved.

### 8.2 Archived households

A household whose last member left carries `META.status = archived`. What that
state means, exactly:

- **No credentials are ever minted for it again.** `/credentials` answers
  `not_member`, not `household_read_only` — deliberately, because the device must
  make its local copy rather than keep syncing a dead prefix (36.5's decision).
- **Writes and accepts are refused**, revoke and decline still work.
- **Its objects are retained.** `hh/<hid>/` keeps the log, snapshots, blobs,
  head, roster, acks and owner pin. **No billing event deletes them** (FR-40),
  and no lifecycle path reaches them.
- **It is not reopened.** There is no un-archive route. A couple that wants to
  share again forms a new household.

So an archived household costs storage and nothing else, and there is **no
routine reason to enumerate them** — this runbook deliberately carries no
whole-table listing (§8.4). You arrive at one household at a time, from a
request naming it: read that household's `META` (`PK = HOUSEHOLD#<hid>`,
`SK = META`) and check `status`. A `Scan` of this table is granted to no Lambda
and no deploy role, and the reason is the same one that keeps it out of here —
a full listing of `META` rows is a list of every couple using Nixus.

### 8.3 Erasure on request

Two different things can be asked for, and they are deleted by different means.
Confirm **which** before doing anything, in writing, from the address on the
account.

| Asked for | What it is | How |
|---|---|---|
| "delete my household's data" | the objects under `hh/<hid>/` | §8.3.1 — only for an **archived** household |
| "delete my account's data" | the personal prefix, profile, billing record | the account runbook (`docs/runbooks/account-rollout.md`) and `billing-operations.md`; a household is separate from all of it |

**Never erase a household that still has a live member.** Its remaining member's
app is still syncing against that prefix; deleting objects under it corrupts the
ledger they are actively using, and the engine has no way to tell erasure from
loss. Only an archived household (§8.2) is erasable, and only after the
requester is confirmed to have been one of its members (the `EVENT#` trail in
§8.4 is the evidence; a `MEMBER#` tombstone is the other half).

#### 8.3.1 The procedure

1. **Confirm** the household is `archived` (§8.2) and that the requester appears
   in its `MEMBER#` rows.
2. **Record** the request: who asked, when, for which `hid`, and what you
   confirmed. There is no ticketing system; the record is the audit.
3. **Delete the objects**, prefix by prefix, nothing outside `hh/<hid>/`:

```bash
set -euo pipefail
: "${SYNC_BUCKET:?set to the nixus-sync object bucket name}"
: "${HID:?set to the ARCHIVED household id}"

# Read what is there FIRST, and keep the listing with the request record.
aws s3 ls --recursive "s3://${SYNC_BUCKET}/hh/${HID}/" --region us-east-1
```

```bash
set -euo pipefail
: "${SYNC_BUCKET:?}" ; : "${HID:?}"

# Then, and only for an archived household:
aws s3 rm --recursive "s3://${SYNC_BUCKET}/hh/${HID}/" --region us-east-1
```

4. **Leave the membership records in place**, unless erasure of the membership
   metadata was also requested. They hold no email address, no financial value
   and no display name beyond the one the member chose for the household (HD-5,
   NFR-5) — and they are the only proof that the deletion was authorised. If the
   requester does ask for them too, delete the household's whole partition
   (`PK = HOUSEHOLD#<hid>`) **and** each member's `USER#<sub>/MEMBERSHIP`
   pointer if any still exists, in that order; a pointer surviving its household
   is the `dangling_membership` fault in §7.
5. **Confirm back to the requester**, and note the completion on the record.

Neither CI nor any Lambda can perform step 3: the deploy role is explicitly
denied every S3 object action outside its own artifact bucket (§1.3), and the
API role's `s3:DeleteObject` reaches only `members/*` and `inbox/*`. That is
deliberate — household erasure is a human decision with a human record.

### 8.4 Reading a household's `EVENT#` history

`EVENT#` rows are the audit trail of **membership**, and the vocabulary is
closed (`HOUSEHOLD_EVENT_ACTIONS`): `household_created`, `household_renamed`,
`invite_created`, `invite_revoked`, `invite_declined`, `member_joined`,
`member_removed`, `member_grace_started`, `member_grace_ended`. The attribute is
`action`. Leaving, being removed by the other member and being removed for a
lapse are **one** action, `member_removed`, distinguished by `reason`
(`left`, `removed_by_member`, `lapsed`) — the same value as the tombstone's
`removal_reason`, so the two cannot disagree. Grace events name the member as
`subject_sub` with the lifecycle's own actor and no reason. None of these rows
carries a financial value. They are what you read to answer "what happened to
this household", and they are the evidence for §8.3.

**This runbook carries no pasteable membership read, deliberately.** Every
`EVENT#`, `MEMBER#` and `META` read in §8 is given as *parameters* rather than as
an `aws dynamodb` command line, and `src/household-runbook.test.ts` fails the
build if one appears (NFR-5, HD-5). Two reasons, and the second is the real one:

1. A command in a runbook is pasted without being read. A sort-key typo turns a
   one-household Query into a wider read, and a `Scan` left in a document is
   eventually run "just to see".
2. Membership metadata is the whole of what this service stores about people
   (§0). "No procedure in the runbook dumps membership" is a property worth
   being able to *prove*, and a tested absence proves it; a comment asking an
   operator to be careful does not.

So compose the read yourself, against **one named household**, in the console's
item explorer or with your own ad-hoc call, and only when a request or an
incident named that household:

| | |
|---|---|
| Partition key | `PK = HOUSEHOLD#<hid>` |
| Sort key | `begins_with(SK, "EVENT#")` |
| Project | `SK`, `action`, `actor_sub`, `subject_sub`, `reason` |
| Order | keys sort lexically and the sort key carries the ISO instant, so the natural order is **oldest first**; reverse the index direction for "what just happened" |
| Window | a time range is a `begins_with` on the timestamp prefix — e.g. everything in a month is `EVENT#2026-12` |

Three things this trail proves that nothing else does:

1. **Who removed whom.** A removal names both the actor and the subject, so
   "my partner removed me" and "I left" are distinguishable months later.
2. **Whether a removal was a lapse.** The lifecycle writes `reason: lapsed`;
   a member-initiated removal does not. A member who paid is never removed for
   the date alone (§5), so a `lapsed` reason with a paid entitlement is a defect
   worth escalating, not a support answer.
3. **That a transition really applied.** Every transition is one conditional
   transaction that also bumps `META.version` and writes its `EVENT#`. An
   expected event with no row means the transaction never committed — look for
   `household_anomaly` and the DLQ (§6), not for a second attempt.

A hand-edited row has **no** `EVENT#`, which is the other reason §5's "what you
never do by hand" exists: it makes this trail lie.

### 8.5 Where the rest of it already is

| Need | Section |
|---|---|
| The four owner prerequisites (Cognito scope, HMAC key, OIDC role, Stripe metadata) | §1 |
| Wiring the `production` environment | §2 |
| Deploying, and what the pipeline proves | §3 |
| Running the isolation matrix, and reading a failure | §4 |
| Lapse, grace, automatic removal, the daily sweep, the DLQ | §5 |
| Alarms, including the two lifecycle/DLQ alarms, and the log event vocabulary | §6 |
| Incidents (404s, 403s, `dangling_membership`, stuck deploys) | §7 |

---

## 9. Release gate checklist (Story 40.5, HD-13)

Nothing in this section is optional and nothing in it may be weakened: HD-13 is
the list of proofs that stand between a beta couple and somebody else's money.
Work it top to bottom and record the run in the tables below — an unrecorded
pass is not a pass.

### 9.1 What CI already proves, on every change

| Gate | Where it runs |
|---|---|
| Household-scope convergence simulator (2 members × 2 installs, incl. the 39.1 ingest and 39.4 snapshot cases) | `desktop-ci.yml` → `Verify` → "Rust tests" (`sync::sim::`), both platforms when `src/sync/`, `src/db/`, `src/household/`, the migrations or the dependencies moved |
| Per-scope registry classification + `sync/**` scope source guard | `desktop-ci.yml` → `Verify` → "Rust tests" (`sync::registry`, `sync::scope`) |
| Write-site ratchet (AD-3/AD-19) | `desktop-ci.yml` → `Verify` → "Write-site ratchet" |
| Locale parity (EN/FR, incl. `household.*`) | `desktop-ci.yml` → `Frontend` → "Desktop frontend unit tests" (`src/locales/__tests__/`) |
| Lifecycle tests (event-driven grace, regain, sweep removal, last-member archive) | `household-ci.yml` → `Verify` → "Unit and infrastructure contract tests" |
| Closed error union + wire contract parity | `household-ci.yml` → "Shared contract tests" and the Rust parity test in `household/client.rs` |

The full Playwright suite (the household journeys, the accessibility specs
(UX-DR25) and every surface spec) is **not** in that table: it is slow, so it no
longer runs on any push or pull request. It is its own manual workflow,
`desktop-e2e.yml` (Actions → Desktop E2E → Run workflow), and **running it
green on the release candidate is part of this checklist** — nothing in CI
enforces it any more. It runs the **whole** suite by name, never a
path-filtered subset: a filter is exactly how a household journey or an
accessibility spec would be skipped by the change that breaks it.

### 9.2 Isolation matrix run record (§4)

The matrix is live-only — it needs the deployed broker and real logins, so it
cannot be run from a workstation or from this checklist. Trigger it through
`household-ci.yml` → job `deploy` → "Live household isolation matrix" and copy
the result here. One row per release candidate; every case must read `pass`.

| Date (UTC) | Stack / build | Non-member denied | H1 → H2 denied | Grace writes denied | Removed member denied ≤ 900 s | Identity-pool role denied `hh/*` | A → `members/B/*` denied | A → `inbox/B/*` denied | `owner` overwrite denied | Run URL |
|---|---|---|---|---|---|---|---|---|---|---|
|  |  |  |  |  |  |  |  |  |  |  |
|  |  |  |  |  |  |  |  |  |  |  |
|  |  |  |  |  |  |  |  |  |  |  |

A skipped run (§4, "While the test accounts do not exist") is **not** a pass:
record it as `skipped` with the reason, and the gate stays red.

### 9.3 Production secrets and configuration, before any cohort

Every item is asserted by `household-ci.yml` at deploy time, and every one of
them is a human action in the console first:

| Requirement | Where | Proof |
|---|---|---|
| `nixus-api/household` scope on the `nixus-api` resource server | Cognito console (§1.1) | deploy step "Assert the nixus-api resource server holds all four scopes" |
| Invite-email HMAC key, `SecureString` | SSM `/nixus-household/invite-email-hmac-key` (§1.2) | deploy step "Assert the invite-email HMAC SecureString exists" |
| GitHub OIDC deploy role + artifact bucket | `nixus-household-github-oidc` stack (§10 closing table) | `aws cloudformation describe-stacks` |
| Custom-domain API mapping still free for `/v1/household` | shared domain (§1) | deploy step "Assert the shared domain still accepts API mappings" |

Record the console changes in the release ticket. Never read a parameter with
decryption to "check" it: existence is the only fact this gate needs.

### 9.4 Internal cohort first

Household is gated by the plan, so the cohort IS the entitlement: enable it by
granting **Classic or Advance to internal accounts only**, and to nobody else.

1. Confirm no external account carries a household-capable plan (billing
   console / `nixus-billing` records). No code flag is used or needed — there is
   none to forget to turn off.
2. Grant Classic/Advance to the internal accounts taking part, one at a time,
   and note each `sub` in the release ticket.
3. Each internal couple creates a household and uses it normally for **one
   week**. Do not invite the beta cohort during that week.

### 9.5 One-week cost measurement (NFR-6)

NFR-6's threshold is **< $0.05 per active household per month**. Measure it from
Cost Explorer with read-only queries, at the end of the internal week — never
from an estimate:

```bash
set -euo pipefail
# Read-only. Replace the dates with the measured week.
export AWS_PAGER=""
aws ce get-cost-and-usage --region us-east-1 \
  --time-period Start=2026-12-08,End=2026-12-15 \
  --granularity DAILY --metrics UnblendedCost \
  --group-by Type=DIMENSION,Key=SERVICE \
  --filter '{"Dimensions":{"Key":"SERVICE","Values":[
      "AWS Lambda","Amazon DynamoDB","Amazon Simple Storage Service",
      "Amazon EventBridge","AWS Secrets Manager","AmazonCloudWatch"]}}'
```

Then:

1. Subtract the same query over the week **before** the cohort was enabled —
   that is the personal-sync baseline, and the difference is Household's.
2. Divide by the number of active households in the week (households with at
   least one member write; count them from the `EVENT#` history, §8.4, not from
   a guess).
3. Scale the week to a month (`× 30 / 7`).
4. **Pass is strictly less than $0.05 per active household per month.** Record
   the number below before the beta cohort is invited; a fail blocks the invite
   and goes to the ledger as an open item, not into a rounded-down cell.

| Week measured (UTC) | Household delta ($) | Active households | $/household/month | Threshold | Verdict |
|---|---|---|---|---|---|
|  |  |  |  | < $0.05 | |
|  |  |  |  | < $0.05 | |

### 9.6 Billing event live proof

`nixus.billing` events drive grace and the regain path (§5). The unit and
contract tests prove the handler; only production proves the **bus**. After the
first internal lapse/renewal, record the EventBridge rule match and the
resulting `household_grace_started` / `household_grace_ended` log events (§6)
in the release ticket. Until that is recorded, treat lifecycle as unproven.

---

## 10. Closing table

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
| Project rules | `docs/project-context.md` §13 |

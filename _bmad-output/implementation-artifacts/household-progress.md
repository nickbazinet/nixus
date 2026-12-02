# Household — progress ledger (cross-story contract)

Orchestrator: lead engineer. Builders append ONLY to "Decisions & conflicts" (`printf -- '- [story N] text\n' >> <this file>`) and KNOWN ISSUES. The orchestrator edits the table.

## OWNER ACTIONS

1. Pre-flight (assumed done, NOT verifiable offline): Cognito scope `nixus-api/household` on the `nixus-api` resource server; SSM SecureString for the invite-email HMAC key; apply `infra/bootstrap/household-oidc-deploy.yaml` (written in 36.1); Stripe Classic + Advance metadata include `household_net_worth`.
2. [36.1] **RELEASE BLOCKER until pre-flight #1 is applied.** `COGNITO_SCOPES` now requests `nixus-api/household` on every authorize request. Cognito refuses an authorize request naming a scope its resource server does not have (`invalid_scope`), so **do not release a desktop build before the scope exists on the `nixus-api` resource server**. Nothing in the repo or in a deployed stack is affected until a build ships. Procedure (read → merge → submit the FULL list, never a partial `--scopes`): `docs/runbooks/household-operations.md` §1.1.
3. [36.1] Apply the bootstrap by hand, once: `aws cloudformation deploy --template-file infra/bootstrap/household-oidc-deploy.yaml --stack-name nixus-household-github-oidc --capabilities CAPABILITY_NAMED_IAM --region us-east-1`, then set `AWS_HOUSEHOLD_DEPLOY_ROLE_ARN` (secret) and `HOUSEHOLD_SAM_ARTIFACT_BUCKET` (variable) on the `production` environment from its outputs. `docs/runbooks/household-operations.md` §1.3. Not applied from here: local AWS calls are prohibited.
4. [36.1] Create the SecureString `/nixus-household/invite-email-hmac-key` (§1.2 of the same runbook) and verify with `aws ssm describe-parameters` — metadata only, never `get-parameter`.
5. [36.1] Verify from the **live** catalog that every paid Price lists `household_net_worth` (Classic + Advance, monthly, yearly, `advance_trial`): `docs/runbooks/billing-operations.md` §3 → "Verifying a capability a release depends on". The committed Stripe fixture already sets it for all five; the live Products are the authority and were not reachable from here.
6. [36.1] Decide whether `_bmad-output/specs/**` should be versioned. It is gitignored, so the supersession note this story added to `_bmad-output/specs/spec-multi-device-sync/SPEC.md:71` lives only in your working copy and is not in any commit (its text is recorded in Decisions & conflicts below).

## Story table

| id | title | status | commit |
|---|---|---|---|
| 36.1 | Record the household scope change and provision prerequisites | done | e6e73b2, d819f97 |
| 36.2 | Household wire contract and error envelope | todo | |
| 36.3 | Household service stack and "who am I in a household" | todo | |
| 36.4 | Create a household and manage invitations (service) | todo | |
| 36.5 | Brokered household storage credentials and isolation gate | todo | |
| 36.6 | Sync scope — one engine, two kinds of mailbox | todo | |
| 36.7 | Household-scope merge rules, attribution and read-only guard | todo | |
| 36.8 | Create, join and discover a household on the desktop | todo | |
| 36.9 | Switch between Me and the household | todo | |
| 36.10 | Household settings — eligibility, create, invite, join | todo | |
| 36.11 | Existing money pages work as the joint ledger | todo | |
| 37.1 | Leave or remove a member (service) | todo | |
| 37.2 | Keep a private copy when I leave or am removed | todo | |
| 37.3 | Leave and remove from Settings | todo | |
| 37.4 | Billing announces entitlement changes | todo | |
| 37.5 | Grace and removal lifecycle (service) | todo | |
| 37.6 | Read-only grace experience on the desktop | todo | |
| 37.7 | Keep sync on while in a household | todo | |
| 38.1 | Choose which personal accounts and assets to share | todo | |
| 38.2 | Publish my shared items to the household | todo | |
| 38.3 | See what my partner shares, view-only | todo | |
| 38.4 | Household net worth and history | todo | |
| 38.5 | Household summary on my personal Today | todo | |
| 39.1 | Deliver personal items into the household reliably | todo | |
| 39.2 | Add a personal expense to the household budget | todo | |
| 39.3 | See member-added spending in the household budget | todo | |
| 39.4 | Move an account or asset into the household with its history | todo | |
| 39.5 | "Is this the same account?" for the partner | todo | |
| 40.1 | Household Today | todo | |
| 40.2 | Shared savings projects | todo | |
| 40.3 | AI that understands the household | todo | |
| 40.4 | Disclosure, documentation and copy | todo | |
| 40.5 | Release gates and beta rollout | todo | |

## KNOWN ISSUES

- [story 36.1] **FIXED by orchestrator (test now pins created_at to 2026-01-01)** — was: PRE-EXISTING, NOT CAUSED BY HOUSEHOLD WORK — `cargo test` is red on master as of 2026-12-01.** `commands::projects::tests_project_budget::a_template_pointing_at_a_savings_line_is_skipped_without_failing_the_batch` fails in isolation: `assertion left == right failed, left: 0, right: 1` (`src/commands/tests_project_budget.rs:557`). Root cause: the test inserts templates whose `created_at` defaults to **now** and then calls `apply_recurring_for_month(tx, 2026, 11)`; `occurrences_in_month` skips occurrences before `created_at`, so the batch creates nothing once "now" passes November 2026. A date time-bomb, not a regression — last green desktop-ci run was 2026-11-26 and the file was last touched 2026-11-19; nothing in 36.1 touches recurring, projects or dates. Minimal fix (for whoever owns that module, NOT done here to keep 36.1 in scope): give the inserted templates an explicit past `created_at`, or derive the applied month from `chrono::Local::now()`. Every story's `cargo test` gate will report this one failure until it is fixed; `2506 passed / 1 failed` is the expected shape.

## Decisions & conflicts
- [orchestrator] sprint planning done unattended by direct append of epic-36..40 + 33 story keys to sprint-status.yaml (existing slug convention, truncated); no other epic entries touched.
- [story 36.1] Supersession notes are ADDED text only (blockquote under the cited line, the `architecture-multi-device-sync:287` shape); no original line was rewritten. Six places: product brief L92 + L185, `_bmad-output/specs/spec-multi-device-sync/SPEC.md` L71, `ux-nixus-2026-08-01/EXPERIENCE.md` L39, `.decision-log.md` Entry 28 (amendment, Entry 26's shape), `architecture-user-profile.md` L88, billing `INVESTIGATION.md` D5.
- [story 36.1] `COGNITO_SCOPES` = `openid email profile nixus-api/ai.invoke nixus-api/profile nixus-api/billing nixus-api/household` (byte-exact test). `HOUSEHOLD_SCOPE` added next to `BILLING_SCOPE`, `#[allow(dead_code)]` until 36.3 reads it.
- [story 36.1] `HOUSEHOLD_SCOPE` is deliberately NOT in `REQUIRED_RESOURCE_SCOPES`: that list makes a session without the scope report as stale, which would push every pre-existing session through a sign-in for a feature it may never use. **36.3/36.8 must classify a missing household scope at the household call site** (`reauthentication_required`, like `billing_client.rs` does for its scope) — there is a test pinning this choice (`a_session_without_the_household_scope_is_not_reported_as_stale`).
- [story 36.1] The two byte-exact authorize-URL fixtures in `commands/auth.rs` (`authorize_url_is_byte_exact`, `signup_authorize_url_is_byte_exact`) carry the scope list; any later scope change updates both.
- [story 36.1] `privacy-claims-i18n.test.ts` gained `retires the single-user limitation exactly when household copy lands`: while no `household.*` / `settings.household*` locale key exists it asserts `settings.aboutLimitSingleUser` still claims "no household sharing"; as soon as one exists it asserts the claim is **gone**. **So the first story that adds a household locale key must also update `settings.aboutLimitSingleUser` in en.json AND fr.json** (PRD §8 copy, nominally Story 40.4). This is intentional, not a flake — do not weaken it.
- [story 36.1] `infra/bootstrap/household-oidc-deploy.yaml` requires the 36.3 application template to name **every** IAM role it declares `nixus-household-Household*` (parameter `ApplicationRolePrefix=Household`): `HouseholdApiFunctionRole`, `HouseholdLifecycleFunctionRole`, `HouseholdMemberRole`. A role outside that prefix cannot be created by the deploy role.
- [story 36.1] The bootstrap also assumes 36.3's template: table named `nixus-household-*` with `DeletionPolicy: Retain` (no `DeleteTable` is granted, and it is explicitly Denied), TTL on invites, functions named `nixus-household-*`, EventBridge rules named `nixus-household-*` on the **default** bus, logs/alarms/SNS/budget under the same prefix, and the object bucket consumed via `Fn::ImportValue` of a `nixus-sync` export (`ListExports` + `DescribeStacks` on `nixus-sync` are granted read-only for the pre-deploy assertion). **36.3 must add that export to `infra/sync/template.yaml`.** The deploy role is denied every S3 object action outside its own artifact bucket (`NotResource`), so CI can never read user data.
- [story 36.1] `.github/workflows/household-ci.yml` created verify-only (pinned `cfn-lint==1.57.*` on the bootstrap template). **36.3 extends it** (lint/typecheck/test, template + IAM-isolation + bootstrap tests, `sam validate`, `sam build`, then an OIDC deploy job) and must then remove `infra/bootstrap/household-oidc-deploy.yaml` from the `push` trigger, for the reason `billing-ci.yml` documents. 36.3 should also add `apps/api-household/src/oidc-bootstrap.test.ts` modelled on billing's, which is the offline gate this story could not have.
- [story 36.1] `docs/runbooks/billing-operations.md` was committed and pushed SEPARATELY with `[skip ci]`: that path is in `billing-ci.yml`'s `push` trigger, and GitHub evaluates path filters across every commit in a push — so bundling it would have redeployed production billing from a doc-only change. Later stories touching that file should do the same unless a billing deploy is intended (37.4 is).
- [story 36.1] `docs/runbooks/household-operations.md` is a SKELETON: §2, §3, §4, §5, §6, §7 are marked TO BE WRITTEN with the story that owns them (36.3, 36.5, 37.5, 40.5). The billing runbook's §3 now owns the capability-verification procedure for both features (it is where the catalog lives).
- [story 36.1] **`_bmad-output/specs/**` is gitignored** (`.gitignore:42` un-ignores only `planning-artifacts/` and `implementation-artifacts/`), so the supersession note added at `_bmad-output/specs/spec-multi-device-sync/SPEC.md:71` exists **only in the owner's working copy** and could not be committed. The note reads: the household/partner-sharing non-goal held for that spec's own release and is now its own feature (household PRD + spine), reusing this engine under `hh/<household-id>/` with the same merge/apply/identity/FK rules; mobile companion and advisor access remain non-goals. If that document should be versioned, the owner un-ignores the path and commits it (OWNER ACTION 6).

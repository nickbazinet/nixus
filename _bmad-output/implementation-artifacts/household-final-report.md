# Household (Epics 36–40) — final report

Date: 2026-12-03 · Branch: master (all pushed) · Ledger: `household-progress.md` (stories, OWNER ACTIONS, KNOWN ISSUES, ~430 decision lines).

RESULT: DONE (33/33 stories implemented; deploy-dependent gates NOT run, see below)

COMMITS: `e6e73b2` (36.1) … `9b87e2c` / `d599a04` (validator fixes) on origin/master. Per-story shas in the ledger table.

## Process

Builders per story; reviewers (read-only) on 36.4, 36.5, 36.6, 36.7, 37.1, 37.2, 37.5, 38.4, 39.1, 39.4 (every one returned must-fix items; all fixed in `fix(household): story N review findings` commits). Owner directives mid-run: lighter per-story testing, local commits and a single push at the end, read-only AWS (profile `temp`), approve deployments.

## Final gate (validators did not write the code)

| Gate | Result |
|---|---|
| `cargo clippy --all-targets -D warnings` | pass, 0 warnings (re-run after the last fixes) |
| `cargo build` | 0 warnings |
| full `cargo test` (incl. household-scope simulator, delivery/move cases, registry classification, scope source guard, write-site budget) | 2855 passed / 0 failed / 5 ignored (pre-existing ignores) |
| `tsc --noEmit` desktop, web, account, api-billing, api-account, api-bedrock, api-household, shared | 8/8 pass |
| desktop vitest (full) | 75 files / 1536 tests pass |
| api-household / api-billing / api-account / api-bedrock tests | 517 / 727 / 333 / 469 pass; `sam validate` + `sam build` pass |
| shared tests / web tests / web prerender | 172 / 87 / 20 routes pass |
| `pnpm desktop:build` | pass |
| cfn-lint (bootstrap + infra/sync + api-household) / `py_compile` live matrix | pass |
| full Playwright (local, 2 workers, one dev server) | 984 pass / 8 fail: 4 flakes (pass alone: accounts.spec ×3 delete tests, accessibility skip-link); 4 real failures: 2 caused by household (profile.spec 813/3074 — fixed in `7e07d3c`, re-verified) and 2 pre-existing, not household (`home-customization.spec.ts:329` chart colour, `profile.spec.ts:913` rail lockup selector) |
| household Playwright specs after final fixes (8 files, 31 tests) + household vitest/locales (1023) | pass |
| synthetic walkthrough create → invite → accept → switch → share → add to household budget → move review → grace → leave → copy | 6/6 steps pass; found and fixed: move dialog self-dismissing, Today firing profile IPC for non-members |
| forbidden patterns (new production code) | 0 `#[ignore]`, `@ts-ignore`, empty catch, `unwrap`/`panic`; 2 justified `.expect()` in `household/projection.rs` hex helper |
| FR coverage FR-1..44 | every FR has code + test; FR-28 / FR-34 out of scope by decision |

## CI (read-only review)

- Household CI: success on `e0d56ac` (earlier runtime-contract failure fixed in `6633c6a`). The deploy job is **skipped** (`HOUSEHOLD_DEPLOY_ENABLED` not set) → `nixus-household` is NOT deployed.
- Billing CI: the waiting production deploy of `d4479ea` (37.4 `entitlement.changed` emit + review fix) was **approved and succeeded**.
- Sync Infra `7257a09`: `nixus-sync` deploy (bucket-ARN export) succeeded, the post-deploy attestation FAILED on 2 claims unrelated to Household: the alert SNS topic has no email subscription, and the "nixus-bedrock-api untouched" baseline (2026-09-16) predates a legitimate bedrock redeploy (2026-11-24). Left unchanged (not weakened).
- Web CI: ran a **deploy** from household commit `ad82266` (pnpm-lock refresh in the push; copy at that time was pre-household). The household Privacy/Terms/pricing copy (`f776b2d`, `[skip ci]`) has NOT been deployed (a Web CI run on the docs commit was cancelled before any deploy step). Waiting Bedrock CI / Account CI deploys from the same lockfile push were cancelled, not approved.
- Desktop CI (latest, `73c1aa2`): SUCCESS — Frontend, the new Playwright job (986+ specs, `retries: 1` in CI as a last resort) green; Rust Verify skipped by path filter (tests-only change). Rust Verify on `9b87e2c`: Windows success, macOS failed once on `sync::tests_capture_latency::a_thousand_row_import_stays_within_the_recorded_latency_budget` (79x vs 70x ceiling on a shared runner; 42x locally ×3, passed on the previous run) — recorded as a runner-contention FLAKE, not changed. Earlier failures were fmt diffs (fixed), a Windows-only test that held a SQLite connection open while the directory was deleted (fixed `d599a04`) and the new Playwright job failing to install Chromium because `ubuntu-latest` is 26.04 (pinned to `ubuntu-24.04`, `ea5558b`). The run for the final commit was still in progress when this report was written; check `gh run list --workflow desktop-ci.yml`.

## LIVE ISOLATION MATRIX: NOT RUN

`infra/household/live-isolation-test.py` (cases: non-member, cross-household, identity-pool role vs `hh/*`, `members/<B>`/`inbox/<B>` writes, removed member ≤ 900 s, grace read-only) is wired into `household-ci.yml` after deploy but skips (exit 0, loud) until the stack is deployed and the production secrets exist. HD-13's release gate is therefore UNMET and no desktop build may ship until it passes.

## OWNER ACTIONS (full text in the ledger)

1. Add Cognito scope `nixus-api/household` to the `nixus-api` resource server (read → merge → submit the full list). Verified missing on 2026-12-02. **Release blocker: `COGNITO_SCOPES` now requests it, so an unpatched pool gives `invalid_scope`.**
2. Apply `infra/bootstrap/household-oidc-deploy.yaml`; set `AWS_HOUSEHOLD_DEPLOY_ROLE_ARN`, `HOUSEHOLD_SAM_ARTIFACT_BUCKET`, `HOUSEHOLD_DEPLOY_ENABLED=true` on the `production` environment; create SSM SecureString `/nixus-household/invite-email-hmac-key`.
3. Add the production secrets for the isolation matrix (test pool client, 2 fixture households, users incl. removed user E and grace user F) and run it; record results in runbook §9.
4. Verify live Stripe Classic + Advance metadata include `household_net_worth`.
5. Deploy the web Privacy/Terms/pricing copy WITH the household release; note that any push touching `apps/web/**`, `packages/shared/**` or `pnpm-lock.yaml` without `[skip ci]` would deploy it early.
6. Confirm the alert-topic email subscription and refresh the `nixus-bedrock-api` baseline in `infra/sync/attest-deployed.py` (pre-existing attest failures).
7. One-week internal cohort + NFR-6 cost measurement; live proof of the billing → household EventBridge path (first run of the lifecycle consumer).
8. Decide whether `_bmad-output/specs/**` (gitignored) is versioned: the sync SPEC supersession note exists only in the working copy.
9. Desktop release is yours (no version bump, tag or release was done).

## DECISIONS worth review

1. Household access is brokered with 900 s STS credentials and an `access` session tag; the role itself denies writes for grace members (reviewer finding), grace ends enforced server-side.
2. `Invite.email` is always null (NFR-5: only an HMAC is stored); the inviter's pending list is a local record on the inviting computer.
3. Household net worth snapshots are skipped unless every member's projection is cached (never a wrong figure); proper fix is one snapshot row per member (OPEN in ledger).
4. Move is chunked + manifest, personal originals deleted only after every chunk ack; the "restorable 30 days" restore grouping of moved children is an OPEN gap (each moved row restores individually).
5. Billing emits EventBridge through a small hand-written SigV4 client (avoids a lockfile change in a billing-deploying commit); swap to `@aws-sdk/client-eventbridge` is OPEN.

## KNOWN ISSUES (see ledger)

Playwright config runs 2 workers against one dev server (flake class); 2 pre-existing failing specs above; a mid-flight household transfer actor cannot be awaited on departure; simulator fuzz surface excludes delivery/overlay tables (covered by direct tests); `shared` pill shadow token follow-up; FR-15 `canadian_starter` has no end-to-end test; no `last seen` sub-line (no data source).

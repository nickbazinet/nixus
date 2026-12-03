# Insights on Classic — final report (2026-12-03)

RESULT: DONE for everything the agent may do. Three things wait on the owner: approve the pending
production deploys, change Stripe, then release (see OWNER ACTIONS).

COMMITS: 3a3c35c..24c9501 on origin/master (13 commits, one per story plus OPS and journey).
STORIES: done 11/11. None blocked.
TIME: about 1 h in total (10:46 to 11:46 EST, target ~2 h). Over target: 42.3 (about 25 min, target 15), because nine Playwright
specs needed `grantInsights()` and three retirement tests needed readiness waits once the gate resolved first.

## Gates (§6.3 step 1)

| Command | Result |
|---|---|
| `cargo test` | pass, 2867 passed, 0 failed, 5 ignored |
| `cargo clippy --all-targets -- -D warnings` | pass, clean |
| desktop `tsc --noEmit` | pass |
| desktop vitest | 1611 passed, 1 failed (pre-existing: `cloud-profile-disclosure-i18n`, avatar hint, owner commit 1d93aa9) |
| desktop Playwright (full) | 998 passed, 15 failed: 13 red on the commit before this feature, 2 contention flakes that pass alone. The new `insights-gate` (12) and `insights-journey` (1) specs are green, and `nav-qa` (red before) is now green |
| shared test and typecheck | pass (172 tests) |
| api-billing test and typecheck | pass (750 tests; lint clean) |
| api-bedrock test and typecheck | pass (469 tests; one timeout flake under 11 parallel jobs, passes alone) |
| api-household test and typecheck | pass (517 tests) |
| account test, typecheck, `test:e2e` | pass (1715 tests; e2e 83 passed, 1 skipped, after rebuilding the packaged bundle) |
| web with the patch applied: `vitest`, `tsc`, `build`, `verify:prerender`, `verify:routes`, `lint` | pass (90 tests), then `apps/web` restored; `git apply --check` OK |

## E2E journey: `apps/desktop/tests/insights-journey.spec.ts`

Steps 1–10 pass in one test: local locked with notice and no gated read, YTD to locked Year summary,
Migrate/SignUp `start_login`, Free upgrade CTA, Checkout `classic_monthly_cad`, unlock in place on focus,
four pages and gated reads only afterwards, retirement `set_` command, unverified with retry and no Checkout,
household hides Insights, Advance renders all four.

## CI (latest, `gh run list`)

- desktop-ci: running on the last push. It was already red before this feature (same 13 specs), so expect red until those are fixed.
- billing-ci, account-ci, api-bedrock-ci, household-ci: verify jobs green, **deploy jobs `waiting` for owner approval of the `production` environment**.
- web-ci: failed on the 41.2 push, before any deploy step, on `tests/e2e/bilingual.spec.ts:134`. It also failed on the commit before this feature. Never dispatched.

## OPS

- billing/account deploy: **pending owner approval** (the `production` environment requires review by nickbazinet; the agent did not approve its own deploys).
- stack outputs: ApiEndpoint `https://api.nixusapp.com/v1/billing`, BillingTableName `nixus-billing-billing`.
- catalog check: **MISSING** `insights` on all 5 lookup keys (Stripe not yet edited).
- reconverge: **pending owner**. Dry run recorded: scanned 13, paid 8, already_granted 2 (the 2 live Stripe subscriptions, equal to the unchanged catalog), would_update 0, admin_would_update 6, skipped_unusable_key 0. `--apply` withheld, as required while the catalog check prints MISSING. Re-checked at the end: still MISSING.

## OWNER ACTIONS (in this order, HARD STOP before 4)

1. Approve the pending `production` deployments in GitHub for the newest Billing CI, Account CI, API Bedrock CI and Household CI runs on master.
2. Stripe (live), Dashboard, metadata `nixus_capabilities` (the field is replaced, not merged):
   - Classic = `household_net_worth,insights,multi_device_sync`
   - Advance = `hosted_ai,household_net_worth,insights,multi_device_sync`
3. Catalog check, then reconverge with AWS profile `temp` (exact commands in `insights-gate-release-checklist.md` §2–3 and the ledger): expect `OK insights` x5; dry run `would_update 2`, `admin_would_update 6`; `--apply`; dry run again with 0.
4. Manual QA matrix, version-bump v0.6.0 with the `version-bump` skill, desktop release.
5. `git apply _bmad-output/implementation-artifacts/insights-gate-web-copy.patch`, commit `feat(web): Insights moves to Classic`, push (web-ci deploys; fix or skip the red `bilingual.spec.ts:134` first).

## DECISIONS worth your review

1. **Reconverge reads `GET /plans`**, the authority's own derived catalog, instead of Stripe or a second derivation: no Stripe key, same answer the server gives. `--apply` refuses unless every plan lists `insights`.
2. **I did not approve the production deployments** even though `gh` runs as the reviewer account: the review gate is a human control. Billing/account deploy is therefore not live yet.
3. **Rust gate is pinned by a source guard** (each command async, first statement `require_insights()`), because a Tauri `State<DbState>` cannot be built in a unit test. The helper has real refuse/pass tests.
4. **Unlock after Checkout can lag up to 5 minutes**: Rust revalidates the statement at most once per 5-minute window, and the locked page only invalidates the query on focus. A forced revalidation would fix it and is not in scope.
5. **`grantInsights()` wraps each spec's own mock** and turns the profile cloud-linked and signed in. Three `retirement.spec.ts` tests gained explicit readiness waits. `datasetSwitch.test.ts` changed from three to four profile-scoped keys on purpose. A pre-existing D11 gap (`household-share-toggle.spec.ts` lacked the entitlement mock) was fixed along the way.

Known issues that predate this feature are in the ledger (`insights-gate-progress.md`).

## Update after the owner's Stripe edit

- Deploys approved and green (billing, account, bedrock, household).
- Catalog: Advance OK on all three Prices. **Classic is wrong**: both Classic Prices publish only `household_net_worth`, so the Classic Product's `nixus_capabilities` carries neither a valid `insights` nor `multi_device_sync`. Fix it to exactly `household_net_worth,insights,multi_device_sync`; until then new Classic subscribers get no sync.
- Reconverge: dry run only (would_update 2, admin_would_update 6). `--apply` was refused by the script's guard and by my own review: it would have stripped `multi_device_sync` from the live Classic subscriber. The script now also refuses any apply that would remove a capability.
- Remaining owner steps: fix Classic in Stripe, then catalog check + reconverge (checklist §2-3), then QA, v0.6.0 release, web patch.

## Update 2: OPS complete

Classic metadata fixed in Stripe. Catalog check `OK insights` x5. Reconverge applied: updated 2, admin_updated 6, skipped_version 0, failed 0; the follow-up dry run reports 0 to update (already_granted 8). Remaining owner steps: QA matrix, v0.6.0 + desktop release, then `git apply` of the web patch.

## Update 3: everything deployed, every pipeline green (2026-12-03)

Authorised by the owner: deploy all, bump the version, get the production pipelines green.

- Deployed and green: Billing CI (ba493dc), Account CI, API Bedrock CI, Household CI (22fb4f7), Web CI and Sync Infra (6b728ec), Desktop CI (macOS, Windows, Frontend, Playwright).
- Live: `GET /plans` lists `insights` on all five Prices; nixusapp.com EN and FR pricing carry the Insights copy; account site deployed with the `insights` label.
- Version bumped to 0.6.0 (`package.json`, `tauri.conf.json`, `Cargo.toml`, `Cargo.lock`), committed and pushed. **No tag was pushed**, so no desktop release build exists yet: `git tag v0.6.0 && git push --tags` starts `release.yml`, which makes a DRAFT you publish.
- Red pipelines repaired (none were caused by Insights):
  - Desktop: `householdIdOfDataset` crashed on a profile answer with no `kind` (took out income and recurring specs, 7 of them); avatar hint lost its Nixus Cloud disclosure (restored next to the new size guidance); picker specs and the header search spec updated to the current design (raster mark, flex header); the Windows-only CRLF failure in my source guard fixed.
  - Web: the announcement-bar spec asserted "French home only", but the bar is in the root layout on every page (owner commit 1d93aa9). The spec now pins "every French page".
  - Sync Infra: the attestation pinned `nixus-bedrock-api` LastUpdatedTime to an exact 2026-09-16 value, which any bedrock deploy breaks. It is now a floor (status still exact). The email-subscription failure was a race right after deploy and passed on re-run.

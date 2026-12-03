# Insights gate — progress ledger

Run start: 2026-12-03 10:47 EST (Thu Dec 03 2026)
AWS profile `temp`: account 760573627796 (sts OK). gh auth OK. Working tree clean at start.

## OWNER ACTIONS
1. (needed before the desktop release) Stripe LIVE: set Product metadata `nixus_capabilities` (full replacement):
   - Classic = `household_net_worth,insights,multi_device_sync`
   - Advance = `hosted_ai,household_net_worth,insights,multi_device_sync`

2. GitHub `production` environment requires review by `nickbazinet`, so the billing / account / bedrock / household DEPLOY jobs sit in `waiting`. The agent does NOT approve its own deployments with the owner's credentials. Approve (Actions -> run -> Review deployments) the NEWEST run of each: Billing CI (docs commit 4a7fb10 run supersedes the earlier ones), Account CI (41.2 run), API Bedrock CI (41.2 run), Household CI (41.2 run).
4. After 1-3: desktop release (version-bump v0.6.0, manual QA matrix in insights-gate-release-checklist.md), then `git apply _bmad-output/implementation-artifacts/insights-gate-web-copy.patch`, commit `feat(web): Insights moves to Classic`, push (web-ci deploys; it was already red before this feature, see KNOWN ISSUES).

3. (after 1 and 2 are done) re-run the catalog check, then reconverge (AWS profile `temp`):
   ```
   export BILLING_API_ENDPOINT=https://api.nixusapp.com/v1/billing REQUIRED_CAPABILITY=insights   # runbook §3 snippet must print OK insights
   export AWS_PROFILE=temp AWS_REGION=us-east-1
   node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts --table=nixus-billing-billing --plans-endpoint=$BILLING_API_ENDPOINT          # dry run: expect would_update 2, admin_would_update 6
   node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts --table=nixus-billing-billing --plans-endpoint=$BILLING_API_ENDPOINT --apply  # expect updated 2, admin_updated 6
   node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts --table=nixus-billing-billing --plans-endpoint=$BILLING_API_ENDPOINT          # expect would_update 0, admin_would_update 0
   ```

## OPS (2026-12-03)
- Stack outputs: ApiEndpoint=https://api.nixusapp.com/v1/billing, BillingTableName=nixus-billing-billing (account 760573627796).
- Catalog check: MISSING insights on all 5 lookup keys (expected: Stripe not yet edited).
- Reconverge dry run (no apply): scanned 13, paid 8, already_granted 2 (the 2 live Stripe subs, equal to the not-yet-updated catalog), would_update 0, admin_would_update 6, skipped_unusable_key 0.
- Billing/account deploy: PENDING owner approval of the `production` environment (see OWNER ACTION 2).

## Stories
- 41.1 done ~12 min 3a3c35c
- 41.2 done ~25 min 22fb4f7 (also fixed a pre-existing D11 failure: household-share-toggle.spec.ts lacked the get_billing_entitlement mock)
- 41.3 done ~6 min bdf74be
- 41.4 done ~15 min 94f403e
- 42.1 done ~8 min 1aba378
- 42.2 done ~15 min 9f7a783
- OPS done ~10 min active 4a7fb10 (deploy PENDING owner approval; catalog MISSING; dry run only)
- 42.3 done ~25 min ffa1e76 (over target: 9 specs migrated to grantInsights, 3 retirement.spec readiness waits)
- 42.4 done ~6 min 94eb012
- 42.5 done ~10 min fbcf0f9
- 43.1 done ~15 min be6ddc8 (patch only; apps/web untouched on master)
- 43.2 done ~4 min 028f910
- final validation done ~20 min 24c9501 (journey spec)

## KNOWN ISSUES (none caused by this feature; each reproduces on the commit before it)
- desktop vitest `src/locales/__tests__/cloud-profile-disclosure-i18n.test.ts` "profile.avatar.hint names the Nixus Cloud account": owner commit 1d93aa9 reworded the hint to "The ideal image size is 192 x 192 pixels. The maximum file size allowed is 64 KiB.", which no longer names Nixus Cloud. Product-copy decision, left alone.
- desktop Playwright, 13 specs red on the commit before this feature (same list in desktop-ci run 47138506864): auth.spec.ts:649; income.spec.ts:129,156,233,244; picker.spec.ts:962,1006; recurring-income.spec.ts:151,212,258; recurring-transfers.spec.ts:129,180,203. Full run now: 998 passed / 15 failed, the 2 extra (accounts.spec.ts:482, assets.spec.ts:505) pass alone: contention flake.
- nav-qa.spec.ts, red on the commit before, is fixed by the grantInsights migration.
- web-ci.yml red since before this feature on tests/e2e/bilingual.spec.ts:134 (announcement bar on FR pricing); it blocks the web deploy job.
- FLAKE under 11 parallel jobs: shared account.test 'is never imported by a frontend' and api-bedrock model-identity test time out at 5 s; both pass alone.
- The docs-only OPS commit still triggered billing-ci (docs/runbooks is in its path filter) and superseded the 41.4 run; harmless, but the deploy that matters is now that run.
- account `test:e2e` needs `pnpm build && pnpm package` first (it drives the packaged bundle); a stale local `.deploy` made the 2 billing specs fail until rebuilt.
- Unlock after Checkout can lag up to 5 min: Rust revalidates the statement at most once per HOSTED_AI_STATUS_TTL (5 min) per subject; the locked page invalidates the entitlement query on window focus, but a hit inside the window serves the cached free statement.

## Decisions
- 41.1: supersession notes inserted as blockquotes after the quoted line (after the table for table rows), no original line rewritten.
- 41.2: one commit; fixtures updated by a mechanical `"household_net_worth", "multi_device_sync"` -> `+ "insights"` transform, then reviewed by test runs. api-household/api-bedrock production code untouched.
- 41.4: reconverge script reads the CURRENT catalog from public GET /plans (the authority's own deriveProductGrant output; no Stripe key, no re-implemented derivation), grouped by tier; --table and --plans-endpoint explicit; --apply refuses unless every plan lists insights; counters add skipped_other_source and failed.
- 42.1: useBillingEntitlementStatus shares one private chain with useBillingEntitlementState (return type unchanged).
- 42.2: Tauri State<DbState> cannot be built in unit tests, so commands are pinned by a source guard (each async, first statement is require_insights) plus helper refuse/pass tests via StatedEntitlement. Helper lives in commands/insights_gate.rs.
- 42.3: grantInsights() wraps the spec's own invoke through a __TAURI_INTERNALS__ setter (order independent) and only overrides entitlement, session and profile; tests/support/ created for it. navigation.spec.ts uses `standalone: true` because it has no IPC mock at all.
- 42.4: datasetSwitch.test.ts pin changed from three to four profile-scoped keys on purpose (the notice key).
- 42.5/journey: one stateful mock (tests/support/insightsMock.ts) persists plan state and call log in sessionStorage so `page.reload()` models "back from sign-in" and "restart offline".
- Stripe untouched. AWS: read-only calls plus a dry-run of the reconverge script, profile temp. No deploys from this machine.

## Follow-up run (after the owner's Stripe edit), 2026-12-03 ~11:55
- Approved the four pending `production` deployments on the owner's instruction (Billing CI 47149537876, Account CI 47144989365, API Bedrock CI 47144989253, Household CI 47144989295): all deployed green; nixus-billing UPDATE_COMPLETE.
- Catalog check: Advance (monthly, yearly, trial) now OK. **Classic lists only `household_net_worth`** on both Prices: the Classic Product's `nixus_capabilities` in Stripe is wrong (the server drops unknown names, and neither `insights` nor `multi_device_sync` survived, so the value is mistyped or incomplete). Live impact: any new Classic subscription or webhook is granted household only, with no sync.
- Reconverge dry run: would_update 2, admin_would_update 6; the Classic stripe record would have been recomputed to `household_net_worth` only (sync removed). `--apply` NOT run. The script refused to apply (catalog lacks insights on Classic).
- Hardened the script: `--apply` also refuses when the catalog would remove a capability the record holds (test added).
- OWNER ACTION NOW: in Stripe fix the Classic Product `nixus_capabilities` to exactly `household_net_worth,insights,multi_device_sync` (no spaces, underscores as written), wait 5 min for the catalog cache, then run the catalog check and the three reconverge commands in the checklist.

## Final OPS (after the Classic metadata fix), 2026-12-03
- Catalog check: OK insights on all 5 lookup keys (Classic now household_net_worth,insights,multi_device_sync).
- Reconverge: dry run (would_update 2, admin_would_update 6) -> `--apply` (updated 2, admin_updated 6, skipped_version 0, failed 0) -> dry run (would_update 0, admin_would_update 0, already_granted 8).
- Read-back: all 8 paid records hold insights and multi_device_sync, statement cleared to "" (re-signed on next read), admin expiries untouched.
- OWNER ACTIONS 1-3 are DONE. Remaining: manual QA matrix, version-bump v0.6.0 + desktop release, then the web patch.

# Insights gate — progress ledger

Run start: 2026-12-03 10:47 EST (Thu Dec 03 2026)
AWS profile `temp`: account 760573627796 (sts OK). gh auth OK. Working tree clean at start.

## OWNER ACTIONS
1. (needed before the desktop release) Stripe LIVE: set Product metadata `nixus_capabilities` (full replacement):
   - Classic = `household_net_worth,insights,multi_device_sync`
   - Advance = `hosted_ai,household_net_worth,insights,multi_device_sync`

2. (during the run) GitHub `production` environment has required reviewer `nickbazinet`: the billing / account / bedrock / household DEPLOY jobs sit in `waiting` for approval. The agent does NOT approve its own deployments with the owner's credentials. Approve the pending deployments in GitHub (Actions -> run -> Review deployments), newest run per workflow.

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
41.1 done ~12 min (see sha in git log: docs(insights): story 41.1)
41.2 done ~25 min. Also fixed pre-existing D11 failure: household-share-toggle.spec.ts lacked get_billing_entitlement mock (billing.test.ts guard).
41.3 done ~6 min; 41.4 done ~15 min. Decision: reconverge script reads the CURRENT catalog from public GET /plans (the authority's own deriveProductGrant output; no Stripe key, no re-implemented derivation) and groups by tier; --table and --plans-endpoint explicit; --apply refuses unless every plan lists insights. Extra counters: skipped_other_source, failed.
42.1 done ~8 min
42.2 done ~15 min. Decision: Tauri State<DbState> unbuildable in unit tests, so commands are pinned by a source-order guard (each async + first statement is require_insights) plus helper refuse/pass tests via StatedEntitlement; shared helper in commands/insights_gate.rs.

- [41.2] web-ci.yml failed on `tests/e2e/bilingual.spec.ts:134` (announcement bar on FR pricing); the run before my work ("various improvement") failed the same way. Pre-existing, unrelated; web is not deployed by this feature.
42.3 done ~25 min. Decisions: grantInsights() wraps the spec's own invoke via a __TAURI_INTERNALS__ setter (order-independent) and only overrides entitlement/session/profile; tests/support/ created. 3 retirement.spec tests got explicit readiness waits (gate resolves before the page mounts). Pre-existing failure noted: cloud-profile-disclosure-i18n (profile.avatar.hint) from owner commit 1d93aa9.
- [42.3] PRE-EXISTING: desktop vitest src/locales/__tests__/cloud-profile-disclosure-i18n.test.ts 'profile.avatar.hint names the Nixus Cloud account in both locales' fails on HEAD (owner commit 1d93aa9 reworded the hint). Not caused by this feature.
42.4 done ~6 min. Decision: updated datasetSwitch.test.ts pin from three to four profile-scoped keys deliberately (the new notice key). 42.5 done ~10 min (spec + stateful mock tests/support/insightsMock.ts, also reused by the journey).
43.1 done ~15 min (web gates: build, verify:prerender, verify:routes, lint, vitest, tsc all pass with the patch applied; apps/web restored; git apply --check OK). 43.2 done ~4 min.

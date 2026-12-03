# Insights gate — progress ledger

Run start: 2026-12-03 10:47 EST (Thu Dec 03 2026)
AWS profile `temp`: account 760573627796 (sts OK). gh auth OK. Working tree clean at start.

## OWNER ACTIONS
1. (needed before the desktop release) Stripe LIVE: set Product metadata `nixus_capabilities` (full replacement):
   - Classic = `household_net_worth,insights,multi_device_sync`
   - Advance = `hosted_ai,household_net_worth,insights,multi_device_sync`

## Stories
41.1 done ~12 min (see sha in git log: docs(insights): story 41.1)
41.2 done ~25 min. Also fixed pre-existing D11 failure: household-share-toggle.spec.ts lacked get_billing_entitlement mock (billing.test.ts guard).
41.3 done ~6 min; 41.4 done ~15 min. Decision: reconverge script reads the CURRENT catalog from public GET /plans (the authority's own deriveProductGrant output; no Stripe key, no re-implemented derivation) and groups by tier; --table and --plans-endpoint explicit; --apply refuses unless every plan lists insights. Extra counters: skipped_other_source, failed.
42.1 done ~8 min
42.2 done ~15 min. Decision: Tauri State<DbState> unbuildable in unit tests, so commands are pinned by a source-order guard (each async + first statement is require_insights) plus helper refuse/pass tests via StatedEntitlement; shared helper in commands/insights_gate.rs.

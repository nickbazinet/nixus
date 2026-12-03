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

# File map: the Insights precedent, by layer

Every file the Insights-on-Classic change touched, grouped by phase. To see exactly how a layer
was done, run `git show <sha>`. Line numbers drift, so search for the symbol instead.

| Phase | Commit(s) |
|---|---|
| P0 decisions | `3a3c35c` |
| P1 contract | `22fb4f7` |
| P2 runbook | `bdf74be` |
| P2 reconverge script | `94f403e`, `c569f5f` |
| P2 OPS record | `4a7fb10`, `ba493dc` |
| P4 access model | `1aba378` |
| P4 Rust gate | `9f7a783`, `132bbbb` (CRLF fix) |
| P4 destination gate + locked page | `ffa1e76` |
| P4 moved notice (later removed by the owner in `e3e5c6e`) | `94eb012` |
| P4 gate matrix spec | `fbcf0f9` |
| Journey spec | `24c9501` |
| P5 web | `10ee2f9` |

## P1 — Contract (one commit)

**Shared contract**
- `packages/shared/src/types/billing.ts`: `BILLING_CAPABILITIES` (sorted, closed). Also fix any
  comment that lists capabilities.
- `packages/shared/src/types/billing.fixtures.json`: the Classic, Advance and `advance_trial`
  catalog entries, `entitlement_paid`, the admin override and `statement_claims_paid`.
- `packages/shared/src/types/billing.test.ts`: the pinned union, the Classic and Advance grant
  tests, and the paid fixture list.

**Rust mirror (desktop)**
- `apps/desktop/src-tauri/src/entitlements.rs`:
  - `pub const <NAME>: Capability`, `CAPABILITY_COUNT` and `CAPABILITIES`;
  - the `claims()` used by `a_genuine_statement_grants_exactly_the_capabilities_it_carries`;
  - `the_capability_names_are_the_ones_the_spec_pins`.

  The parity test `the_capability_union_matches_the_shared_contract_exactly` reads `billing.ts`.
- `apps/desktop/src-tauri/src/statement_cache.rs`, `commands/billing.rs` and `billing_client.rs`:
  test lists only.

**Billing service**
- `apps/api-billing/scripts/stripe-sandbox-setup.ts` `PLANS`: code only, never run it (Stripe is
  live).
- `apps/api-billing/scripts/backfill-entitlements.ts` `ADVANCE_CAPABILITIES`, plus
  `src/backfill-script.test.ts`.
- `apps/api-billing/src/**/*.test.ts` fixtures: `webhook`, `plans`, `checkout`, `entitlement`
  (handlers and lib), `catalog`, `api`, `signing`, `validation` (full-union test), `events`.

**Other services (test fixtures only)**
- `apps/api-bedrock/src/{handlers/invoke,handlers/status,lib/entitlement}.test.ts`
- `apps/api-household` test fixtures, if any spell a paid list.

**Account site**
- `apps/account/src/locales/{en,fr}.json`: `billing.capability.<name>`. This is **required**:
  `locale-parity.test.ts` fails without it.
- `apps/account/src/lib/billing-plans.test.ts`, `src/server/billing-view.test.ts`,
  `tests/e2e/support/billing-api.ts` (stubs) and `tests/e2e/billing.spec.ts`
  (`billing-capability-<name>`).

**Desktop test fixtures that spell Classic or Advance lists**
- `src/components/auth/__tests__/ProfileMenu.test.tsx`
- `src/components/settings/__tests__/ReadingStatementsSettings.test.tsx`
- `src/lib/__tests__/billing.test.ts`
- `tests/profile.spec.ts`, `tests/household-share-toggle.spec.ts`

## P2 — Billing operations

- `docs/runbooks/billing-operations.md`:
  - §3: the catalog check snippet, `REQUIRED_CAPABILITY=<name>`;
  - §3a: adding a capability to an existing tier, the order, and the dated counters table;
  - §5: admin override example body;
  - §8: backfill conventions.
- `apps/api-billing/src/billing-runbook.test.ts` pins §3a wording.
- `apps/api-billing/scripts/reconverge-entitlements.ts`, with `src/reconverge-script.test.ts`:
  - Requires `--capability=<name>` and `--tiers=<tier,tier>`.
  - Reads `GET /plans` and needs no Stripe key.
  - Dry run by default; `--apply` writes.
  - Clears `statement` so the read path re-signs it.
  - Writes are conditional on `version`.
  - Refuses to apply if a plan of the `--tiers` lacks the capability, or the catalog would remove one.
- Stack outputs:
  `aws cloudformation describe-stacks --stack-name nixus-billing --profile temp --region us-east-1 --query "Stacks[0].Outputs"`
  gives `ApiEndpoint` (`https://api.nixusapp.com/v1/billing`) and `BillingTableName`
  (`nixus-billing-billing`).

## P4 — Desktop

**Frontend: access and gate**
- `src/lib/billing.ts`: `INSIGHTS_CAPABILITY`, `CLASSIC_PLAN_LOOKUP_KEY`,
  `ADVANCE_PLAN_LOOKUP_KEY`, `holdsCapability`, `lacksCapability`.
- `src/hooks/useAuth.ts`: `useBillingEntitlementStatus()` returns
  `{ entitlement, resolving, sessionLoggedIn }`, built on the private
  `useBillingEntitlementChain`.
- `src/lib/capabilityAccess.ts` (+ `__tests__/capabilityAccess.test.ts`): the pure six-state
  function. Reuse it.
- `src/hooks/useCapabilityAccess.ts`: the generic reader. Reuse it.
- `src/components/billing/CapabilityGate.tsx`: gates a section inside a free page.
- `src/lib/insightsAccess.ts`, `src/hooks/useInsightsAccess.ts`: one-line Insights wrappers.
- `src/routes/insights.tsx`: the layout route that wraps `<Outlet/>` in the gate.
  `src/routeTree.gen.ts` is regenerated.
- `src/components/insights/InsightsGate.tsx`: `CapabilityGate` with a skeleton and the locked page.
- `src/components/insights/InsightsLockedPage.tsx`: a CTA per state. Uses `useSignIn`
  (Migrate/Login), `BillingUpgradeAction` and focus invalidation.
- `src/components/insights/InsightsPreview.tsx`: a static, `aria-hidden` preview.
- `src/locales/{en,fr}.json`: the `insights.locked.*` keys.
- Templates for the look: `src/components/home/HomeUpgradePitch.tsx`,
  `src/components/home/HomeAccessNotice.tsx`, `src/components/billing/BillingUpgradeAction.tsx`.
- Household scope: `src/lib/householdScope.ts` (hidden routes) and
  `src/components/household/HouseholdRouteGuard.tsx`.

**Rust**
- `src-tauri/src/commands/capability_gate.rs`: `require(capability, refusal)` and
  `premium_required(message)`. Reuse them.
- `src-tauri/src/commands/insights_gate.rs`:
  - `require_insights()` and `insights_refusal()`, thin wrappers over it;
  - a source-guard test listing the gated commands (each `async`, first statement is the check,
    CRLF normalised);
  - an ungated-shared-command test.
- Gated commands: `commands/spending_trends.rs`, `commands/projection.rs`,
  `commands/retirement.rs`. `commands/yearly_summary.rs` is deliberately left open.
- `src-tauri/src/commands/mod.rs` registers the module. `lib.rs` registration is unchanged, since
  the command names stay the same.
- Server-side precedents for kind D: `apps/api-bedrock/src/lib/entitlement.ts` (`hosted_ai`) and
  `apps/api-household/src/lib/entitlement.ts` (`household_net_worth`).

**Tests**
- `tests/support/capabilities.ts`: `grantCapabilities(page, { capabilities, tier, standalone? })`,
  which wraps the spec's own mock. Reuse it.
- `tests/support/insights.ts`: `grantInsights(page, { grant })`, a wrapper over it.
- `tests/support/insightsMock.ts`: a stateful mock with `NO_PLAN`, `FREE_PLAN`, `CLASSIC_PLAN`,
  `ADVANCE_PLAN`, `GATED_DATA_COMMANDS` and the invoke log.
- `tests/insights-gate.spec.ts`: one test per state, plus "no gated invoke while locked".
- `tests/insights-journey.spec.ts`: one stateful end-to-end walk.
- Specs migrated to `grantInsights()`:
  - `spending-trends`, `year-summary`, `retirement`, `retirement-controls`
  - `compact-page-inputs`, `navigation`, `nav-qa`
  - `dashboard`, `household-switcher`

**Docs**
- `docs/project-context.md` §14: the rule section to copy for the next feature.

## P5 — Marketing site

- `apps/web/src/content/en.ts` and `fr.ts`:
  - `pricing.compare.groups[].rows[]` (row `values` and its group);
  - `pricing.plans.<plan>.features`;
  - `pricing.lead`, `pricing.compare.lead`;
  - the features "toolbox" cards (reword only, because `FeaturesPage.tsx` `TOOLBOX_ICONS` is
    index-matched);
  - the features closing line, and the FAQ "Is Nixus on my computer really free?"
- `apps/web/src/content/copy.test.ts`:
  - the "Insights is a Classic feature" pin block, to copy;
  - EN/FR structure parity, NBSP, no English in FR, "forfait".
- `apps/web/src/lib/planPrices.test.ts` pins the FAQ phrases "no time limit" and "7-day free
  trial".
- `apps/web/scripts/verify-prerender.ts` pins "Free on your computer", "Compare the plans" and
  "Comparer les forfaits".
- `apps/web/tests/e2e/bilingual.spec.ts`.

## CI and deploys

| Workflow | Runs on | Effect |
|---|---|---|
| `billing-ci.yml` | `apps/api-billing/**`, `packages/shared/**` | Deploys `nixus-billing` (production approval) |
| `account-ci.yml` | `apps/account/**`, `apps/api-account/**`, `packages/shared/**` | Deploys `nixus-account` (production approval) |
| `api-bedrock-ci.yml`, `household-ci.yml` | their own paths | Deploy their stacks (production approval) |
| `web-ci.yml` | `apps/web/**`, `packages/shared/**`, `pnpm-lock.yaml` | Deploys nixusapp.com. A shared-only change redeploys unchanged content |
| `desktop-ci.yml` | desktop | Tests only |
| `desktop-e2e.yml`, `account-e2e.yml` | manual | Playwright suites |
| `release.yml` | `v*` tags | Draft desktop release. Owner only |

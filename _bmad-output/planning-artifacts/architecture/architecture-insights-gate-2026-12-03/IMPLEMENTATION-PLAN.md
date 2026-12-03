---
title: 'Implementation Plan — Insights on Classic'
date: 2026-12-03
spine: ARCHITECTURE-SPINE.md
stories: ../../epics-insights-gate.md
prompt: IMPLEMENTER-PROMPT.md
status: final
---

# Implementation Plan — Insights on Classic

The binding rules are in [ARCHITECTURE-SPINE.md](ARCHITECTURE-SPINE.md) (IG-1 to IG-13, owner
decisions D-1..D-3). The stories with acceptance criteria are in
[`../../epics-insights-gate.md`](../../epics-insights-gate.md) (Epics 41–43). This plan orders
the work and separates what an agent builds from what the owner runs.

## Order

```
P0 ──► P1+P3 ──► P2-tooling ──► 42.1, 42.2 ──► OPS ──► 42.3 → 42.5 ──► P5 (patch) ──► P6 (pack) ──► E2E validation
41.1   41.2      41.3, 41.4                    │                       43.1            43.2
                    │                          └─ agent: GitHub deploy check, catalog check, reconverge (AWS profile temp)
                    └── GitHub Actions deploys billing + account on push
OWNER: Stripe metadata (live, non-blocking) ──► OWNER: desktop release v0.6.0 ──► OWNER: apply web patch
```

- **Agent work:** every story in order, the OPS step, and the final end-to-end validation.
  - Deploys go through GitHub Actions only.
  - AWS access goes through the profile `temp` only.
- **Owner work:** the live Stripe metadata change (the agent never blocks on it), the desktop
  release, and applying the web patch. Nothing the agent pushes changes user-visible behaviour in
  production:
  - The contract commit adds a capability nobody gates on yet.
  - The desktop gate sits on `master` unreleased until the owner cuts v0.6.0.
  - The web copy is a patch file, not a commit.

**Time awareness:** expect about 2 hours of agent time for the whole feature, including the final
validation. Every piece copies an existing pattern. Rough targets per story (guidance, not hard
limits; see IMPLEMENTER-PROMPT §4.1):

| Story | Rough target |
|---|---|
| 41.1 | ~5 min |
| 41.2 | ~15 min |
| 41.3 | ~5 min |
| 41.4 | ~10 min |
| 42.1 | ~5 min |
| 42.2 | ~10 min |
| OPS | ~10 min |
| 42.3 | ~15 min |
| 42.4 | ~5 min |
| 42.5 | ~5 min |
| 43.1 | ~5 min |
| 43.2 | ~2 min |
| Final end-to-end validation | ~25 min |

**Testing strategy:** minimal per story (it compiles, and its own new tests pass). Full suites
and one end-to-end journey spec (`insights-journey.spec.ts`) run once, at the end.

## P0 — Decisions on paper → Story 41.1

Supersession notes and decision-log Entry 29, written before any code. See the IG-13 file list.
Add text only; never rewrite original lines.

## P1 + P3 — Contract and account site in one commit → Story 41.2

One commit, because `apps/account`'s label parity test and the Rust parity test both fail the
moment the TS union grows alone (IG-2).

- **CI side effects on push:**
  - `billing-ci.yml` deploys `nixus-billing`: wanted (IG-3 step 2).
  - `account-ci.yml` deploys `nixus-account`: harmless. Its BFF drops names Stripe does not send
    yet.
  - `web-ci.yml` redeploys the site because `packages/shared/**` changed. The content is
    unchanged, so this is harmless.
  - `api-bedrock-ci.yml` / `household-ci.yml` run only if their paths are touched. Fixture-only
    changes there are fine to deploy.
- Exact touch list: spine IG-2 and story 41.2 acceptance criteria.

## P2 — Billing tooling → Stories 41.3, 41.4

- **41.3:** runbook §3a plus the runbook test.
- **41.4:** `reconverge-entitlements.ts` plus tests (IG-4).

Real data today:
- **Stripe is live.** Every Stripe change is made by the owner. The agent records the exact
  change, assumes it is done, and never blocks on it.
- Stripe-sourced subscribers, and the 8 `source = admin` Advance records from the Epic G backfill
  (runbook §8), must all gain `insights`, or paying users lose a feature they have today. The
  reconverge script handles both.

Who does what (agent with AWS profile `temp`; deploys via GitHub Actions only):
1. **Agent:** confirm `nixus-billing` and `nixus-account` deployed green via GitHub Actions after
   41.2 / 41.4 (`gh run watch`).
2. **Owner (Stripe, live):** set `nixus_capabilities` on the Products to
   `household_net_worth,insights,multi_device_sync` (Classic) and
   `hosted_ai,household_net_worth,insights,multi_device_sync` (Advance). The field is replaced,
   not merged.
3. **Agent:** run the §3 check with `REQUIRED_CAPABILITY=insights` (read-only). All five lookup
   keys must pass.
4. **Agent, once step 3 passes:** run `reconverge-entitlements.ts` as a dry run, then `--apply`,
   then a dry run again (expect 0 to update). If step 3 hasn't passed by the end of the run, these
   become owner actions with the exact commands.
5. **Owner:** desktop release (v0.6.0), then apply the web patch.

## P4 — Desktop gate → Stories 42.1 to 42.5

| Story | Delivers | Spine |
|---|---|---|
| 42.1 | `INSIGHTS_CAPABILITY`, `CLASSIC_PLAN_LOOKUP_KEY`, `useBillingEntitlementStatus` (adds the missing `resolving` flag), `insightsAccessOf`, `useInsightsAccess`, unit tests | IG-5 |
| 42.2 | Rust gate on `get_spending_trends`, `generate_trends_insight`, `get_projection_input`, all `get_/set_/clear_retirement_*`. `get_yearly_summary` stays open | IG-8 |
| 42.3 | `routes/insights.tsx` layout + `InsightsGate` + `InsightsLockedPage`, i18n, `grantInsights()` helper, every existing Insights spec migrated | IG-6, IG-7, IG-12 |
| 42.4 | One-time moved notice, profile-scoped dismissal | IG-10 |
| 42.5 | `insights-gate.spec.ts` matrix, full desktop gates | IG-13 |

Key facts verified on 2026-12-03:
- Insights routes are flat files `insights.{index,trends,year-summary,projection,retirement}.tsx`.
  There is no parent `insights.tsx` yet, so 42.3 creates it.
- Callers of the gated commands, from the frontend: `useSpendingTrends`, `useTrendsInsight`,
  `useProjectionInput` and `useRetirement*`. All are called only from `routes/insights.*` and
  `components/{spending-trends,projection,retirement}`.
- `useYearlySummary` is also used by `routes/index.tsx:85`, `HomeGreeting.tsx:62` and
  `wealth.net-worth.tsx:122`. That is why it is not gated in Rust.
- The `Migrate` login intent exists in Rust (`commands/auth.rs` L153, `cloud_link.rs`
  `resolve_intent`) but has no UI caller today. The locked page becomes its first caller.
  `ActiveProfile.dataset_id` supplies `source_dataset_id`.
- `BillingUpgradeAction` defaults to `ADVANCE_PLAN_LOOKUP_KEY`. The locked page must pass
  `CLASSIC_PLAN_LOOKUP_KEY` explicitly.
- Every Playwright spec mocks `get_billing_entitlement` as unestablished. Every spec opening
  `/insights/*` breaks under the gate until it calls `grantInsights()`.

## P5 — Marketing copy → Story 43.1

Edit `apps/web/src/content/{en,fr}.ts` and `copy.test.ts`. Verify locally with every web gate.
Deliver it as `_bmad-output/implementation-artifacts/insights-gate-web-copy.patch`, **not
committed**. A push to `master` would deploy production immediately, and IG-3 says the web copy
ships after the desktop release.

## P6 — Release readiness → Story 43.2

`_bmad-output/implementation-artifacts/insights-gate-release-checklist.md`. It holds owner steps
in IG-3 order, the manual QA matrix, v0.6.0 bump instructions, draft release notes (EN and FR),
and the web patch apply step.

## Top risks

| Risk | Mitigation |
|---|---|
| Paying users (Stripe subscribers and the 8 admin-granted Advance users) lose Insights | 41.4 handles both. The reconverge must run (by the agent in OPS, or by the owner if the Stripe change came later) before v0.6.0 is released. That's the hard stop on the checklist |
| Owner releases a desktop build from `master` before reconverge | The checklist's first line is a hard stop. The ledger's OWNER ACTIONS repeat it |
| Locked page leaks real numbers or costs IPC | IG-7: the locked page replaces `<Outlet/>`. The spec asserts no gated invoke |
| Upsell shown offline to a paying user | IG-5: `unverified` never renders Checkout. Unit and e2e tests pin it |
| Migrate CTA on a local profile hits an edge case (the account already has a cloud profile) | Rust already owns that path (`migrate_to_cloud_dataset_at`). 42.3 tests only the invoke payload. Manual QA covers it |
| Old desktop builds keep Insights free | Accepted (AD-13). `MINIMUM_CLIENT_VERSION` deliberately untouched |
| Web copy and app disagree | Patch applied only after the desktop release. `copy.test.ts` pins `free: false` |

---
stepsCompleted: [1, 2, 3, 4]
status: final
workflowMode: owner-approved plan (2026-12-03, "ok agreed"); decisions D-1..D-3 confirmed in the spine
inputDocuments:
  - _bmad-output/planning-artifacts/architecture/architecture-insights-gate-2026-12-03/ARCHITECTURE-SPINE.md
  - _bmad-output/planning-artifacts/architecture/architecture-insights-gate-2026-12-03/IMPLEMENTATION-PLAN.md
  - _bmad-output/planning-artifacts/architecture/architecture-billing-2026-11-18/ARCHITECTURE-SPINE.md
  - docs/runbooks/billing-operations.md
  - docs/project-context.md
epicNumbering: 'Epics 41–43 (continues after Household Epic 40). Mapping to the implementation plan: 41 ⇐ P0 + P1 + P2 tooling + P3; 42 ⇐ P4; 43 ⇐ P5 + P6 preparation.'
---

# Nixus - Epic Breakdown: Insights on Classic

## Overview

The whole **Insights** destination (Spending trends, Year summary, Projection, Retirement) moves
from Free to **Classic and Advance**. This document breaks the change into stories.

- Every story cites the spine rules it implements (IG-n) and, where UI is involved, the UX
  requirements below (UX-DR-n).
- The spine wins on any conflict.
- Owner decisions D-1..D-3 are confirmed. Don't re-open them.

There is no separate mockup file. The visual contract is UX-DR1..UX-DR6 below, built from
existing components only. The closest existing visual is `components/home/HomeUpgradePitch.tsx`.

## Requirements Inventory

### Functional Requirements

FR-1: Insights requires the capability `insights`, granted by Classic and every higher tier. Gates read capabilities, never tiers.
FR-2: The Insights tab stays visible for every non-household profile. Without the capability, every Insights route renders a locked page instead of the destination.
FR-3: The locked page offers the one way forward that fits the profile's state:
- local profile → move this profile to Nixus Cloud (or sign in to an existing account)
- signed-out cloud profile → sign in
- signed-in account without the capability → add Insights to the plan (Classic Checkout)
- plan not verifiable → retry, never an upsell
FR-4: A user who gains the capability (Checkout complete, statement refreshed) sees Insights unlock without restarting the app.
FR-5: Insights-only device commands refuse without the capability. Free surfaces (Today, Home, Net worth, savings advice) are unchanged.
FR-6: Nothing is deleted at the cut. Saved retirement settings remain and reappear on upgrade. A one-time notice on the locked page says so.
FR-7: Existing Classic and Advance records (Stripe and admin) gain `insights` before any gating desktop build ships.
FR-8: The account site lists Insights in plan descriptions for Classic and Advance, with no code change beyond the label.
FR-9: The marketing site shows Insights as Classic and Advance only (compare table, Classic card, leads, features, FAQ), in EN and FR, deployed only after the desktop release.

### NonFunctional Requirements

NFR-1: No paying user is ever locked out by rollout order (IG-3 exit checks).
NFR-2: No upsell is ever shown to an unverifiable entitlement (billing AD-9, AD-12).
NFR-3: A locked page never reads or renders the user's Insights data (IG-7).
NFR-4: All new strings in EN and FR, with existing parity tests green.
NFR-5: Zero new TS errors, Rust warnings or clippy warnings. Full Playwright suite green.
NFR-6: Offline behaviour follows the existing 24h statement window (D-2).

### Additional Requirements

- Brownfield. Follow `docs/project-context.md`:
  - `#[tauri::command(rename_all = "snake_case")]` returning `Result<T, AppError>`
  - query keys in `lib/constants.ts`
  - i18n everywhere
  - `@/` imports
  - check `@nixus/shared` before creating a component
- The capability union is closed in `packages/shared/src/types/billing.ts`, with a Rust mirror in `entitlements.rs`. The parity test `the_capability_union_matches_the_shared_contract_exactly` reads the TS file from disk.
- `apps/account` `locale-parity.test.ts` L139–142 requires a label for every union member.
- Billing scripts are dry-run by default with `--apply`, hold no KMS grant, and sign nothing. The read path re-signs a record whose `statement` is `""`.
- AWS only through the profile `temp`; deploys only through GitHub Actions. Stripe is live and owner-only: the agent never calls it, records the needed change, and continues as if it's done.

### UX Design Requirements

UX-DR1: **Locked page frame.**
- The destination `PageHeader` (eyebrow "INSIGHTS", title and subtitle of the current sub-tab, from the existing `surface.subtitle.*` keys) stays.
- The four sub-tab pills stay visible and navigable.
- Each pill shows the same locked page, with the benefit row for that sub-tab first.
- Below the header: one `Card tone="glass"` pitch laid out like `HomeUpgradePitch`, with no dismiss button:
  - title with a `text-gradient` accent: "Insights come with **Nixus Cloud Classic**"
  - body: "See how your spending moves, look back on your year, and project your net worth and retirement. Included with Classic and Advance."
  - the CTA row (UX-DR2)
  - on the right, a list of four benefits, each an `IconChip`, a title and a caption: Spending trends, Year summary, Projection, Retirement
- Under the card, a **static** preview: an inert, `aria-hidden` illustrative chart with no user values, using the chart ramp tokens.

UX-DR2: **CTA by state.**

| State | Primary | Secondary |
|---|---|---|
| `local_profile` | "Create a Nixus Cloud account with this profile". `useSignIn` with `{ intent: { kind: "Migrate", source_dataset_id: activeProfile.dataset_id }, entry: "SignUp" }` | Ghost "I already have an account". `{ intent: { kind: "Login" }, entry: "SignIn" }`. Caption: "Your profile is copied to your account. Nothing leaves this computer until you sign in." |
| `signed_out` | "Sign in to Nixus Cloud". `{ intent: { kind: "Login" }, entry: "SignIn" }` | none |
| `upgrade` | `BillingUpgradeAction` with `labelKey="insights.locked.ctaUpgrade"` ("Add Insights to my plan"), `planLookupKey={CLASSIC_PLAN_LOOKUP_KEY}`, `testId="insights-locked-upgrade"`, `size="lg"` | none |
| `unverified` | Not the pitch card. An `Alert variant="caution"`: title "We couldn't confirm your plan", body "Connect to the internet to keep using Insights. Your plan is checked at least once a day.", with a "Try again" button | none |

On sign-in failure, toast `datasets.cloudFailed`, matching `ProfileMenu.startCloudFlow`.

UX-DR3: **Moved notice (one time).**
- An `Alert variant="info"` above the pitch card: "Insights is now part of Nixus Cloud Classic. Your retirement settings are saved and come back when you upgrade."
- It has a ghost "Got it" dismiss button.
- It shows only on the locked page and only until dismissed. The dismissal is stored profile-scoped.

UX-DR4: **Resolving.** While the profile or entitlement is still resolving, the gate shows the destination's existing page skeleton. It never flashes the locked page or the content.

UX-DR5: **Unlock.**
- While the locked page is mounted, the billing entitlement query is invalidated on window focus.
- When access flips to `granted`, the requested sub-route renders in place, with no navigation and no toast.

UX-DR6: **Accessibility.**
- The pitch is a `section` labelled by its title.
- The preview is `aria-hidden="true"`.
- CTAs are real buttons with visible focus.
- The FR copy has an NBSP before `: ; ! ?`, per project rules.

## Epic List

- **Epic 41 — The `insights` capability (contract, billing, account site).** P0 + P1 + P2 tooling + P3. Nothing changes for users.
- **Epic 42 — Insights gated on the desktop.** P4. The behaviour-changing desktop code. It stays unreleased until the owner completes IG-3 steps 3–4.
- **Epic 43 — Marketing copy and release readiness.** P5 + P6 preparation. Web copy is delivered as a patch the owner applies at release.

---

## Epic 41: The `insights` capability

### Story 41.1: Decisions on paper

As the product owner,
I want the plan change recorded where the old promise lives,
So that no document or doc-grep guard still says Insights is free or that local mode gates nothing (IG-13).

**Acceptance Criteria:**

**Given** `ux-designs/ux-nixus-2026-08-01/.decision-log.md`
**When** this story is done
**Then** it has Entry 29 in the shape of Entry 28. Entry 29:
- states D-1, D-2 and D-3
- names the capability `insights`
- explains why `get_yearly_summary` stays ungated (IG-8)
- links the Insights spine

**Given** EXPERIENCE.md L39, L54, L77, product brief 2026-10-13 L124 and L173, `prd.md` FR67–FR69 and Must-Have #8, `architecture-login.md` NFR1 (L39, L297), and `epics-login.md` L415
**When** this story is done
**Then** each carries a dated `> **Supersession note (2026-12-03):** …` block linking the Insights spine
**And** no original line is rewritten.

**Given** the billing spine (`architecture-billing-2026-11-18/ARCHITECTURE-SPINE.md`)
**When** this story is done
**Then** AD-1's launch set has an amendment note adding `insights`
**And** the Deferred item "Per-capability offline windows" has an amendment line naming `insights` as the first device-run capability, which deliberately keeps the single 24h window.

**Given** `docs/project-context.md`
**When** this story is done
**Then** it has a rule covering:
- the Insights gate reads `insights` only through `useInsightsAccess`
- Playwright specs that open `/insights/*` must call `grantInsights()`
- Insights-only Rust commands start with the capability check

**Given** existing doc and locale guards (`privacy-claims-i18n.test.ts`, `billing-runbook.test.ts`)
**When** the full doc changes are in
**Then** those tests still pass.

### Story 41.2: Add `insights` to the closed capability contract (one commit)

As a developer,
I want the new capability to exist on every side of the contract at once,
So that no CI breaks and no service drops it (IG-1, IG-2).

**Acceptance Criteria:**

**Given** `packages/shared/src/types/billing.ts`
**When** the union is changed
**Then** `BILLING_CAPABILITIES` is `["hosted_ai", "household_net_worth", "insights", "multi_device_sync"]`
**And** the stale "has no consumer yet" comment (L26–27) is corrected.

**Given** `billing.fixtures.json` and `billing.test.ts`
**When** updated
**Then**:
- Classic, Advance, `advance_trial`, `entitlement_paid`, the admin-override fixtures and `statement_claims_paid` carry `insights`
- the pinned-union test, the Classic grant test and the "Classic three, Advance four" test pass

**Given** `entitlements.rs`
**When** `INSIGHTS` is added
**Then**:
- `CAPABILITY_COUNT == 4`, and `CAPABILITIES` is in sorted order
- `the_capability_union_matches_the_shared_contract_exactly`, `the_capability_names_are_the_ones_the_spec_pins` and `a_genuine_statement_grants_exactly_the_capabilities_it_carries` (claims extended) pass
- the L69 comment is corrected
- the L85–93 comment states IG-9

**Given** `statement_cache.rs` and `commands/billing.rs` tests
**When** updated
**Then** the Advance-shaped and Classic-shaped cases include `insights`.

**Given** `apps/api-billing`
**When** updated
**Then**:
- every Classic and Advance fixture across `src/**/*.test.ts` includes `insights`
- `validation.test.ts` L197–208 expects the four-member union
- `stripe-sandbox-setup.ts` `PLANS` lists `insights` on all five Prices, and `assertPlanIsContractValid` passes
- `backfill-entitlements.ts` `ADVANCE_CAPABILITIES` includes it
- `iam-isolation.test.ts` still passes

**Given** `apps/api-bedrock` and `apps/api-household`
**When** their test fixtures spell a paid list
**Then** those fixtures include `insights`
**And** no production code changes.

**Given** `apps/account`
**When** updated
**Then**:
- `billing.capability.insights` exists in `en.json` ("Spending trends, forecasts and retirement planning") and `fr.json` ("Tendances de dépenses, projections et planification de la retraite")
- `locale-parity.test.ts` passes
- `billing-plans.test.ts` L176–183, `billing-view.test.ts` L60 and `tests/e2e/support/billing-api.ts` are updated
- `tests/e2e/billing.spec.ts` asserts `billing-capability-insights` on the Classic and Advance active-plan cards

**Given** the whole commit
**When** it is checked
**Then** no gate behaviour changes anywhere
**And** all of these pass:
- typecheck of desktop, web, account, api-billing, api-bedrock and api-household
- `cargo test`
- `cargo clippy --all-targets -- -D warnings`

### Story 41.3: Runbook for adding a capability to an existing tier

As the operator,
I want a written, tested procedure,
So that Stripe and stored records are converged in the right order (IG-3, IG-4).

**Acceptance Criteria:**

**Given** `docs/runbooks/billing-operations.md`
**When** this story is done
**Then** a new §3a "Adding a capability to an existing tier" lists, in order:
1. deploy the contract (GitHub Actions)
2. owner edits the live Product `nixus_capabilities` in Stripe (full replacement, with the exact strings for Classic and Advance)
3. run the §3 `REQUIRED_CAPABILITY=insights` check
4. run `reconverge-entitlements.ts` dry-run, then `--apply` (AWS profile `temp`)
5. re-run the dry-run, expecting 0 to update
6. record the counters in a dated table

**And** the §5 admin-override example body lists the four capabilities.

**Given** `billing-runbook.test.ts`
**When** run
**Then** it asserts §3a exists and names the reconverge script and the order "contract before Stripe before reconverge".

### Story 41.4: Reconverge existing entitlement records

As the operator,
I want one dry-run-first script that gives existing paid records the new capability,
So that no subscriber waits for their next invoice (IG-4, FR-7, NFR-1).

**Acceptance Criteria:**

**Given** `apps/api-billing/scripts/reconverge-entitlements.ts`
**When** run without flags
**Then** it writes nothing and prints these counters: `scanned`, `paid`, `already_granted`, `would_update`, `admin_would_update`, `skipped_unusable_key`.

**Given** a `source = stripe` record of a paid tier
**When** run with `--apply`
**Then**:
- `capabilities` (and `stripe_capabilities` if present) are recomputed from the current catalog with the authority's existing derive helpers
- `statement` is set to `""`
- `version` is bumped, with a condition on the previous `version`

**Given** a `source = admin` record (live override or Epic G backfill) that grants a paid capability set
**When** run with `--apply`
**Then** `insights` is added, the override expiry is unchanged, `statement` is cleared and `version` is bumped conditionally.

**Given** a free or `none` record, a record already holding `insights`, or a version race
**When** run
**Then** the record is untouched (or counted as `skipped_version`)
**And** a second `--apply` run is a no-op.

**Given** the script
**When** inspected by test
**Then** it imports no KMS client and calls no signing function, matching the backfill's "statement minted on read" rule
**And** it refuses to run without an explicit table name and region, following the backfill's argument conventions.

**Given** `reconverge-script.test.ts`
**When** run
**Then** it covers every case above against an in-memory table double.

---

## Epic 42: Insights gated on the desktop

### Story 42.1: Access model

As a developer,
I want one pure function that names the user's Insights state,
So that every surface agrees, and only a fixable state sells (IG-5, NFR-2).

**Acceptance Criteria:**

**Given** `src/lib/billing.ts`
**When** this story is done
**Then** it exports:
- `INSIGHTS_CAPABILITY: BillingCapability = "insights"`
- `CLASSIC_PLAN_LOOKUP_KEY = "classic_monthly_cad"`, next to `ADVANCE_PLAN_LOOKUP_KEY`

**Given** `src/lib/insightsAccess.ts`
**When** `insightsAccessOf({ profile, resolving, sessionLoggedIn, entitlement })` is called
**Then** it returns `resolving | granted | local_profile | signed_out | upgrade | unverified` exactly per the IG-5 table.

**Given** `hooks/useAuth.ts`
**When** `useBillingEntitlementStatus()` is added
**Then**:
- it returns `{ entitlement, resolving, sessionLoggedIn }`
- it and `useBillingEntitlementState()` share one private `profile → session → entitlement` helper
- `useBillingEntitlementState()`'s return type and behaviour are unchanged (its existing tests pass untouched)

**Given** `src/hooks/useInsightsAccess.ts`
**When** used
**Then** it composes `useActiveProfile()` and `useBillingEntitlementStatus()` and adds no new `invoke`.

**Given** `src/lib/__tests__/insightsAccess.test.ts`
**When** run
**Then**:
- every IG-5 row is covered
- `resolving: true` yields `resolving` whatever the entitlement says (no flash of the locked page)
- a cloud-linked profile whose session is not `LoggedIn` yields `signed_out`
- one test asserts an unestablished entitlement never yields `upgrade`, for every profile kind
- a Classic-shaped grant and an Advance-shaped grant both yield `granted`
- a `hosted_ai`-only grant yields `upgrade`

### Story 42.2: Rust gate on Insights-only commands

As the product owner,
I want Insights-only device commands to refuse without the capability,
So that a patched webview cannot read Insights (IG-8, FR-5).

**Acceptance Criteria:**

**Given** `get_spending_trends`, `generate_trends_insight`, `get_projection_input`, `get_retirement_input` and every `set_*` / `clear_*` command in `commands/retirement.rs`
**When** called without `INSIGHTS` in `account_capabilities()`
**Then** each returns `AppError::Billing` with code `premium_required`, built by one shared `insights_refusal()` helper
**And** the capability check runs **before** the `DbState` lock is taken.

**Given** the same commands with `INSIGHTS` granted
**When** called
**Then** they behave exactly as before. Existing Rust tests pass unchanged, apart from the async signature.

**Given** `get_yearly_summary`
**When** this story is done
**Then** it is unchanged and ungated
**And** a comment at its definition says why (IG-8).

**Given** `generate_trends_insight`
**When** gated
**Then** its existing own-key / `hosted_ai` resolution is unchanged and runs after the `insights` check.

**Given** Rust tests
**When** run
**Then** each gated command has a refuse test and a pass test, using the existing `account_capabilities` test seam
**And** `cargo clippy --all-targets -- -D warnings` is clean.

**Given** `src/lib/appError.ts`
**When** a `premium_required` billing error arrives from these commands
**Then** it narrows like other billing errors (no generic message). The gate should make this unreachable in normal use.

### Story 42.3: Insights destination gate and locked page

As a Free or local user,
I want to see what Insights offers and how to get it,
So that the tab is discoverable and never a dead end (IG-6, IG-7, IG-12, FR-2, FR-3, FR-4, UX-DR1, UX-DR2, UX-DR4, UX-DR5, UX-DR6).

**Acceptance Criteria:**

**Given** a new layout route `src/routes/insights.tsx` rendering `<InsightsGate><Outlet /></InsightsGate>`
**When** `routeTree.gen.ts` is regenerated
**Then** `/insights/trends`, `/insights/year-summary`, `/insights/projection` and `/insights/retirement` are its children
**And** `/insights/` still redirects to `/insights/trends`.

**Given** `access === "granted"`
**When** any Insights route opens
**Then** it renders exactly as before.

**Given** any other state
**When** any Insights route opens
**Then**:
- `InsightsLockedPage` renders instead of `<Outlet />`, per UX-DR1 and UX-DR2
- no `get_spending_trends`, `get_projection_input`, `get_retirement_input` or `generate_trends_insight` invoke happens

**Given** the `resolving` state
**When** rendered
**Then** the page skeleton shows (UX-DR4).

**Given** the `upgrade` state
**When** the CTA is clicked
**Then** `open_billing_checkout` is invoked with `plan_lookup_key: "classic_monthly_cad"`.

**Given** the `local_profile` state
**When** the primary CTA is clicked
**Then** `start_login` is invoked with `{ intent: { kind: "Migrate", source_dataset_id: <active dataset id> }, entry: "SignUp" }`
**And** the secondary CTA invokes it with `{ intent: { kind: "Login" }, entry: "SignIn" }`.

**Given** the `unverified` state
**When** "Try again" is clicked
**Then** `queryKeys.billingEntitlement` is invalidated
**And** no Checkout control is present.

**Given** the locked page is mounted
**When** the window regains focus and the entitlement now grants `insights`
**Then** the requested sub-route renders in place (UX-DR5).

**Given** the nav
**When** any non-household profile is active
**Then** the Insights tab and its four pills are visible. In household view they stay hidden, as today.

**Given** Today's `YearToDateCard` while not granted
**When** clicked
**Then** the user lands on the locked Year summary page.

**Given** `src/locales/en.json` and `fr.json`
**When** this story is done
**Then** the new `insights.locked.*` keys exist in both with parity:
- `title`, `titleAccent`, `body`
- `benefit.{trends,year,projection,retirement}.{title,body}`
- `ctaUpgrade`, `ctaCreateAccount`, `ctaHaveAccount`, `createAccountCaption`, `ctaSignIn`
- `unverifiedTitle`, `unverifiedBody`, `retry`

**Given** every existing Playwright spec that opens an `/insights/*` route
**When** the gate lands
**Then** it calls a new shared helper `grantInsights()` in `apps/desktop/tests/support/`, which mocks a cloud-linked signed-in profile and a Classic entitlement with `insights`
**And** every one of those specs passes:
- `spending-trends`, `year-summary`, `retirement`, `retirement-controls`
- `compact-page-inputs`, `navigation`, `nav-qa`
- `dashboard` L771–776
- `household-switcher` L331–335
- any other spec found by `grep -l "/insights" apps/desktop/tests`

### Story 42.4: One-time "Insights moved" notice

As an existing Free or local user,
I want to be told plainly what changed and that my settings are safe,
So that the lock doesn't read as a bug or data loss (IG-10, FR-6, UX-DR3).

**Acceptance Criteria:**

**Given** the locked page in any state except `unverified`
**When** the notice has not been dismissed in this profile
**Then** the info Alert from UX-DR3 shows above the pitch.

**Given** "Got it" is clicked
**When** the app reloads
**Then** the notice stays dismissed for this profile, under the profile-scoped storage key `insights.movedNotice.dismissed`. It must be cleared by `clearProfileScopedState`, following `lib/homeUpgradePrompt.ts`.

**Given** a `granted` user
**When** they open Insights
**Then** the notice never renders.

**Given** this release
**When** inspected
**Then** no migration, deletion or rewrite of the retirement config keys exists in the diff (IG-10).

**Given** `en.json` and `fr.json`
**When** this story is done
**Then** `insights.locked.movedNotice` and `insights.locked.movedDismiss` exist in both.

### Story 42.5: Gate matrix spec

As a developer,
I want one end-to-end spec that proves every state,
So that the boundary can't regress silently (IG-13, NFR-3, NFR-5).

**Acceptance Criteria:**

**Given** `apps/desktop/tests/insights-gate.spec.ts`
**When** run
**Then** it covers:
- local → create-account and have-account CTAs
- signed-out → sign-in CTA
- Free (`established: true, capabilities: []`) → upgrade CTA invoking Checkout with `classic_monthly_cad`
- a `hosted_ai`-only grant → upgrade (Insights is its own capability)
- unestablished signed-in → unverified, with no Checkout control
- Classic → all four sub-pages render
- Advance → all four sub-pages render
- YTD card → locked Year summary
- the moved notice dismiss persists across reload
- all four pills are visible while locked

**And** for every locked state it records the invoke log and asserts none of the four gated data commands was called.

**Given** the story's minimal checks
**When** run
**Then** `insights-gate.spec.ts` passes on its own.
The full desktop gates (`tsc --noEmit`, full Playwright suite, vitest, `cargo test`, clippy) run
once, in the final end-to-end validation, together with `insights-journey.spec.ts`. That spec is
one stateful walk: local → locked → Migrate CTA → Free → upgrade → Classic unlocks in place →
all four pages → retirement edit → unverified → retry → household hidden → Advance.

---

## Epic 43: Marketing copy and release readiness

### Story 43.1: Marketing site copy (prepared, not deployed)

As a visitor,
I want the pricing and features pages to say Insights comes with Classic,
So that what I buy matches the app (IG-11, FR-9).

**Acceptance Criteria:**

**Given** `apps/web/src/content/en.ts` and `fr.ts`
**When** this story is done
**Then**:
- the row "Insights, forecasts and retirement planning" / "Analyses, projections et planification de la retraite" has `values: { free: false, classic: true, advance: true }`
- the row has moved from the free group to the Cloud group (next to "Cloud backup and sync" and "Household sharing"), with group order and keys identical in both languages
- its hint reads "Spending trends, a year in review, net worth projections and retirement." / "Tendances de dépenses, bilan de l'année, projections de valeur nette et retraite."

**Given** the Classic plan card
**When** this story is done
**Then** `features` gains "Insights: spending trends, forecasts and retirement" / "Analyses : tendances, projections et retraite" (FR with an NBSP before the colon)
**And** Free `features` is unchanged.

**Given** `pricing.lead`, `pricing.compare.lead`, the features toolbox cards "Trends and year in review" and "Forecasts and retirement" (reworded only; no card added or removed, because `TOOLBOX_ICONS` is index-matched), the features closing line, and the FAQ "Is Nixus on my computer really free?"
**When** this story is done
**Then** each says Insights comes with Classic
**And** the FAQ still matches `/no time limit/i` and `/7-day free trial/` (FR: `/sans limite de temps/`, `/essai gratuit de 7 jours/`)
**And** the pages still contain "Free on your computer", "Compare the plans" and "Comparer les forfaits" (`verify-prerender.ts`).

**Given** `copy.test.ts`
**When** run
**Then** a new test asserts the Insights compare row is `free: false` in EN and FR
**And** the existing parity, NBSP, no-English-in-FR and "forfait" tests pass.

**Given** the web gates (`lint`, `typecheck`, `test`, `build`, `verify:prerender`, `verify:routes`, `test:e2e`)
**When** run locally
**Then** they pass.

**Given** the IG-3 deploy timing
**When** the story is delivered
**Then** the change is **not committed to `master`**. It is saved as `_bmad-output/implementation-artifacts/insights-gate-web-copy.patch` (`git diff` of `apps/web/**` only), with apply instructions in the ledger's OWNER ACTIONS
**And** the working tree is reverted for those paths only after the patch is verified to re-apply cleanly (`git apply --check`).

### Story 43.2: Release readiness pack

As the owner,
I want everything I must do, in order, in one place,
So that I can ship without re-reading the plan (IG-3).

**Acceptance Criteria:**

**Given** `_bmad-output/implementation-artifacts/insights-gate-release-checklist.md`
**When** this story is done
**Then** it lists the remaining steps as checkboxes with exact commands, skipping any the agent already completed in OPS:
- the exact live Stripe `nixus_capabilities` strings (owner)
- the §3 check command
- reconverge dry-run then `--apply` (AWS profile `temp`), and the expected counters
- the manual QA matrix (local, Free → Checkout → unlock, Classic offline over 24h → unverified → reconnect, retirement settings survive)
- version bump to v0.6.0 via the `version-bump` skill
- desktop release
- then `git apply` of the web patch and push

**And** it includes draft EN and FR release notes: "Insights (Spending trends, Year summary, Projection, Retirement) is now part of Nixus Cloud Classic and Advance. Your saved settings are kept."

**Given** the final report
**When** written
**Then** it records every auto-decision worth the owner's review and every OWNER ACTION.

## Deferred (not in these epics)

- A lock glyph on the Insights tab (needs a `SegmentedNav` adornment API in `packages/shared`).
- Per-capability offline windows (D-2).
- A "Compare plans" link from the locked page to nixusapp.com/pricing.
- Rewording `nav.insights` in FR ("Tendances" today reads like the sub-tab).

---
name: 'Nixus Insights on Classic'
type: architecture-spine
purpose: build-substrate
altitude: feature
paradigm: 'One new closed-union billing capability (`insights`) granted by Classic and every higher tier, read through the signed statement by one pure access function and one destination-level gate, with Rust defence in depth on Insights-only commands'
scope: 'The whole Insights destination (Spending trends, Year summary, Projection, Retirement) moves from Free to Classic and Advance. Covers the shared contract, billing service, Stripe catalog, existing subscriber records, desktop gate, account site and marketing site'
status: final
created: '2026-12-03'
updated: '2026-12-03'
binds: [IG-1..IG-13]
sources:
  - ../architecture-billing-2026-11-18/ARCHITECTURE-SPINE.md
  - ../architecture-cloud-profile-billing-2026-11-17/ARCHITECTURE-SPINE.md
  - ../architecture-household-2026-12-02/ARCHITECTURE-SPINE.md
  - ../architecture-nixus-2026-08-18/ARCHITECTURE-SPINE.md
  - ../../ux-designs/ux-nixus-2026-08-01/EXPERIENCE.md
companions:
  - IMPLEMENTATION-PLAN.md
  - IMPLEMENTER-PROMPT.md
  - ../../epics-insights-gate.md
owner_decisions:
  - 'D-1 (2026-12-03): Free accounts and local profiles keep a VISIBLE Insights tab that opens a locked page with a way forward. The tab is never hidden for plan reasons'
  - 'D-2 (2026-12-03): Offline rule unchanged. `insights` lives under the single 24-hour statement window like every other capability (billing AD-9). No per-capability window'
  - 'D-3 (2026-12-03): Hard cut at the release that adds the gate. No grace period. Nothing is deleted; saved retirement settings return on upgrade'
---

# Architecture Spine — Insights on Classic

## Design Paradigm

**Insights is a capability, not a tier, and it is checked in exactly one place.** The billing
architecture already turns "which plan includes what" into a closed list of capability names
carried in a signed statement (billing AD-1, AD-9, AD-13). This feature adds one name to that
list, `insights`, grants it from Classic and Advance in Stripe metadata, and gates the Insights
destination on it.

The gate is three layers, each owning one question:

| Layer | Question | Where |
|---|---|---|
| Access function | *Which of five states is this profile in?* | `apps/desktop/src/lib/insightsAccess.ts` (pure) |
| Destination gate | *Render the destination, or the locked page?* | `apps/desktop/src/routes/insights.tsx` (layout route) → `InsightsGate` |
| Rust defence in depth | *May this Insights-only command run?* | `commands/{spending_trends,projection,retirement}.rs` |

What makes this different from every earlier capability: **Insights runs entirely on the
device.** Every earlier paid capability needed the network (sync, hosted AI, household broker),
so the server was the real boundary. Here, the only authority is the signed statement verified in
Rust. That is accepted (billing AD-10: device-run features gate on the signed statement, the
residual risk is "own data, own disk").

```text
Stripe Product metadata ─nixus_capabilities─► nixus-billing (catalog, webhook, derive, sign)
  Classic: household_net_worth,insights,multi_device_sync          │
  Advance: hosted_ai,household_net_worth,insights,multi_device_sync│ ENTITLEMENT record + signed statement
                                                                   ▼
                  scripts/reconverge-entitlements.ts ──► existing records gain `insights` (once)
                                                                   │
Desktop ── get_billing_entitlement (Rust verifies statement, 24h) ─┤
   │                                                               │
   ├─ insightsAccessOf({profile, session, entitlement}) ─► granted | local_profile | signed_out | upgrade | unverified
   ├─ routes/insights.tsx ─► InsightsGate ─► <Outlet/> or <InsightsLockedPage state=…/>
   └─ Rust: account_capabilities().grants(INSIGHTS) on Insights-only commands

apps/account ─ billing.capability.insights label (rendered automatically from capabilities)
apps/web     ─ compare row moves to the Cloud group, free:false; Classic card bullet
```

## Inherited Invariants

| Inherited | From | Binds here |
|---|---|---|
| AD-1 capabilities only; tiers are labels; closed union with parity test | Billing | Every Insights gate reads `insights`. No code compares `tier`. Union and Rust mirror change in one commit (IG-2) |
| AD-4 one canonical entitlement read path | Billing | The reconverge script reuses the authority's own derive and record code. No second derivation (IG-4) |
| AD-6 names from Stripe metadata validated against the union, unknown dropped | Billing | The server must know `insights` **before** Stripe lists it (IG-3) |
| AD-9 signed statement, single 24h window, fail-closed offline | Billing | Unchanged by D-2. An expired statement is the `unverified` state, never an upsell (IG-5, IG-9) |
| AD-10 device-run features gate on the signed statement | Billing | UI gate reads the Rust-verified entitlement. Rust gates Insights-only commands (IG-8) |
| AD-12 refusals name the capability; only a state a purchase repairs may sell | Billing | Only `upgrade` shows Checkout. Copy names "Insights", never "premium" (IG-5, IG-11) |
| AD-13 additive evolution; clients ignore unknown capability names | Billing | Old desktop builds ignore `insights` and stay ungated. Accepted. `MINIMUM_CLIENT_VERSION` is NOT raised (IG-3) |
| AD-8 Checkout opens in the system browser; no payment UI in the app | Billing | Locked page uses `BillingUpgradeAction` only |
| FR-12 / `householdScope.ts` Insights hidden in household view | Household | Unchanged and takes precedence over this gate (IG-6) |
| "Local mode needs no account" | UX EXPERIENCE.md L39, L77; decision-log 26, 28 | **Declared supersession, scoped:** true for every destination except Insights. Recorded as decision-log Entry 29 before code lands (IG-13) |
| D11 always-mounted invokes must be in every Playwright mock | Desktop tests | The gate adds no new always-mounted invoke. It reuses `get_active_profile` and `get_billing_entitlement`, already mocked everywhere |

## Invariants & Rules

### IG-1 — One capability, named `insights`, granted by Classic and every higher tier

- **Prevents:** tier comparisons; a second "is paid" boolean; Insights silently tied to `hosted_ai`
  or `household_net_worth`.
- **Rule:**
  - `BILLING_CAPABILITIES` becomes `["hosted_ai", "household_net_worth", "insights", "multi_device_sync"]`.
    It stays sorted.
  - Rust: `pub const INSIGHTS: Capability = Capability("insights");` and `CAPABILITY_COUNT = 4`.
  - Stripe `nixus_capabilities`: Classic is `household_net_worth,insights,multi_device_sync`.
    Advance and `advance_trial` are `hosted_ai,household_net_worth,insights,multi_device_sync`.
  - Every gate calls `holdsCapability` / `lacksCapability` / `grants(INSIGHTS)`. None reads `tier`,
    and none reuses `holdsPaidPlan` for Insights.
  - The AI card inside Spending trends keeps its own existing rule (own key, or `hosted_ai`) **in
    addition**. A Classic user without their own key sees the card's existing "set up AI" state.

### IG-2 — The contract changes in one commit across every language

- **Prevents:** a red CI on the account site (label parity), a red parity test in Rust, fixtures
  that disagree.
- **Rule:** one commit changes all of the following:
  - `packages/shared` (union, fixtures, tests)
  - `entitlements.rs` (constant, count, array, tests)
  - `statement_cache.rs` / `commands/billing.rs` tests
  - `apps/api-billing` fixtures and `stripe-sandbox-setup.ts` `PLANS`
  - `apps/api-bedrock` / `apps/api-household` test fixtures that spell a paid list
  - `apps/account` `billing.capability.insights` EN/FR and its fixtures

  Nothing in that commit changes any gate behaviour.

### IG-3 — Rollout order is fixed, and each step has an exit check

- **Prevents:** Stripe listing a name the server drops; a gating desktop build locking out a
  paying user; the website selling a gate that does not exist yet, or calling Insights free once
  it isn't.
- **Rule:**

  | # | Step | Exit check |
  |---|---|---|
  | 1 | Decision-log Entry 29 + supersession notes (IG-13) | Docs merged |
  | 2 | Contract commit (IG-2) deployed: `nixus-billing`, `nixus-account`, `api-bedrock`, `nixus-household` | CI green on `master` |
  | 3 | **Owner (Stripe is live):** `nixus_capabilities` updated on the Classic and Advance Products. The agent records it as an owner action and does not block on it | Runbook §3 check `REQUIRED_CAPABILITY=insights` passes for all five lookup keys |
  | 4 | Reconverge existing records (IG-4) | Script dry-run reports 0 paid records lacking `insights` |
  | 5 | Desktop release with the gate | Manual QA matrix (IMPLEMENTATION-PLAN P6) |
  | 6 | Marketing copy deployed | `copy.test.ts` pin green; live page shows the new row |

  - **Who does what:**
    - Steps 2 and 4 are done by the agent: the deploy goes through GitHub Actions, and the
      reconverge runs with AWS profile `temp` once the catalog check passes.
    - Step 3 (Stripe, live) is **owner-only**. The agent records it and never blocks on it.
    - Steps 5–6 (desktop release, web patch) are owner-only.
  - Old desktop builds ignore the new name (AD-13) and stay ungated until they update. This is
    accepted.

### IG-4 — Existing records are reconverged once, by the authority's own code

- **Prevents:** a yearly Classic subscriber waiting up to a year for `insights`; a second
  derivation that disagrees with the webhook; the script becoming a statement signer.
- **Rule:**
  - New `apps/api-billing/scripts/reconverge-entitlements.ts`, **dry-run by default**, applied
    only with `--apply`. It uses the same conventions as `backfill-entitlements.ts`.
  - It pages every `ENTITLEMENT` record and acts only on records whose `tier` is a paid tier the
    catalog currently publishes (operations may act on `tier`; gates may not).
  - **`source = stripe`:**
    - Recompute `capabilities` from the current catalog for the record's tier with the
      authority's existing derive helpers. Never re-implement them.
    - When an admin override is not live, write `capabilities`.
    - Clear the stored `statement` to `""` so the read path re-signs it (precedent: the
      backfill's "statement minted on read").
    - If `stripe_capabilities` is present, update it the same way.
  - **`source = admin`** (including the 8 Epic G backfill records): add `insights` to
    `capabilities` only if the record already grants a paid capability set, and keep the override
    expiry. Clear `statement` the same way.
  - Every write is conditional on the record's `version` and bumps it. A version mismatch is
    counted and skipped, never retried blindly.
  - The script holds **no** KMS grant and signs nothing.
  - It prints counters: `scanned`, `paid`, `already_granted`, `updated`, `skipped_version`,
    `skipped_unusable_key`, `admin_updated`. The run is recorded in `billing-operations.md` §3a.
- **Gate:** `reconverge-script.test.ts` covers:
  - a Stripe Classic record
  - a Stripe Advance record
  - a live admin override
  - an admin backfill record
  - a free/none record (untouched)
  - a version race (skipped)
  - re-run is a no-op

### IG-5 — One pure access function, five states, and only one of them sells

- **Prevents:** an upsell shown to a user whose connection failed (AD-9); a local user offered a
  Checkout that would refuse (no subject); three components each re-deriving access differently.
- **Rule:** `insightsAccessOf(input: { profile: ActiveProfile | undefined; resolving: boolean; sessionLoggedIn: boolean; entitlement: BillingEntitlement }): InsightsAccess`.
  Evaluate in this order:

  | # | Condition | State |
  |---|---|---|
  | 1 | `resolving` (profile, session or entitlement query still loading) | `resolving` (the gate shows the page skeleton, never a locked page) |
  | 2 | `holdsCapability(entitlement, INSIGHTS_CAPABILITY)` | `granted` |
  | 3 | `profile.kind === "local"` | `local_profile` |
  | 4 | cloud-linked and (`!profile.is_signed_in` or `!sessionLoggedIn`) | `signed_out` |
  | 5 | `lacksCapability(entitlement, INSIGHTS_CAPABILITY)` | `upgrade` |
  | 6 | anything else (signed in, entitlement not established) | `unverified` |

  - Household profiles never reach this: the route is hidden and redirected (IG-6).
  - `useInsightsAccess()` gets its inputs from a new sibling hook in `hooks/useAuth.ts`,
    `useBillingEntitlementStatus(): { entitlement, resolving, sessionLoggedIn }`.
    - It shares the exact `profile → session → entitlement` chain of
      `useBillingEntitlementState()`. Refactor both onto one private helper, so the chain is
      assembled once.
    - It leaves `useBillingEntitlementState()`'s return type unchanged for its existing callers.
    - It adds no new IPC.
  - Only `upgrade` renders `BillingUpgradeAction` (with `CLASSIC_PLAN_LOOKUP_KEY`).
  - `unverified` renders a Retry that invalidates `queryKeys.billingEntitlement`.

### IG-6 — One gate, at the destination, in a component

- **Prevents:** four per-page gates drifting; a `beforeLoad` that pays an IPC round-trip on
  every navigation (the `HouseholdRouteGuard` reasoning); a hidden tab (D-1).
- **Rule:**
  - New layout route `apps/desktop/src/routes/insights.tsx` renders
    `<InsightsGate><Outlet /></InsightsGate>`. It is the parent of the four `insights.*.tsx`
    routes (TanStack flat-file convention; `routeTree.gen.ts` regenerates).
  - `insights.index.tsx` keeps redirecting to `/insights/trends`.
  - The nav entry in `lib/navigation.ts` is unchanged and stays visible for every non-household
    profile.
  - Household hiding (`householdScope.ts` + `HouseholdRouteGuard`) runs first and is untouched.

### IG-7 — A locked surface never reads the user's Insights data

- **Prevents:** the "preview" leaking real numbers; locked pages costing the same IPC as granted
  ones; Rust refusals surfacing as error toasts on a locked page.
- **Rule:**
  - Insights data hooks (`useSpendingTrends`, `useTrendsInsight`, `useProjectionInput`,
    `useRetirement*`, and `useYearlySummary` *as called by the Year summary page*) run only
    inside the granted subtree. The gate renders the locked page **instead of** `<Outlet/>`,
    never on top of it.
  - The locked page's preview is static artwork or a skeleton chart with no user values.
  - Playwright asserts that no `get_spending_trends`, `get_projection_input`,
    `get_retirement_input` or `generate_trends_insight` invoke is recorded while locked.

### IG-8 — Rust gates Insights-only commands; shared reads stay open

- **Prevents:** a patched webview reading Insights; breaking Today, Home or Net worth, which share
  `get_yearly_summary`; holding the DB lock across an `.await`.
- **Rule:**
  - **Gated** (Insights-only callers, verified 2026-12-03):
    - `get_spending_trends`
    - `generate_trends_insight`
    - `get_projection_input`
    - `get_retirement_input`
    - every `set_*` / `clear_*` command in `commands/retirement.rs`
  - **Not gated:** `get_yearly_summary`. Its callers are `routes/index.tsx` (Today),
    `HomeGreeting.tsx` and `wealth.net-worth.tsx`, besides Year summary. `db::spending_trends` used
    by `commands/projects.rs` is a `db/` call, so it is unaffected.
  - Shape for each gated command:
    - It becomes `async`.
    - First line:
      `if !entitlements::account_capabilities().await.grants(entitlements::INSIGHTS) { return Err(insights_refusal()); }`
    - Only then take `DbState`.
  - The refusal is `AppError::Billing { code: premium_required, … }` with a message naming the
    capability. `insights_refusal()` lives once in `commands/billing.rs` (or a tiny
    `commands/insights_gate.rs`), never copy-pasted.
  - Pattern precedent: `commands/household.rs` L199–202.
  - `account_capabilities()` answers empty for local profiles and unverifiable statements, so the
    Rust gate fails closed exactly where IG-5 does.

### IG-9 — Offline follows the existing 24h window (D-2)

- **Rule:**
  - No change to `entitlements.rs` windows.
  - A paying user whose statement is older than 24h with no network gets `unverified`: neutral
    copy ("We couldn't confirm your plan. Connect to the internet to keep using Insights.") plus
    Retry. No upsell.
  - Update the comment at `entitlements.rs` L85–93 to say Insights is the first device-run
    capability and deliberately shares the window.
  - The billing spine Deferred item ("per-capability offline windows") stays deferred. It gets an
    amendment line naming `insights` as the case that would motivate it.

### IG-10 — Hard cut, nothing deleted (D-3)

- **Prevents:** data loss on downgrade; a confusing silent lock for existing free users.
- **Rule:**
  - No migration, no deletion.
  - The config keys `retirement_pension_cents`, `employer_pension_cents`,
    `employer_pension_start_age`, `pension_tax_rate_percent` and `age_override` are untouched and
    keep syncing.
  - The locked page shows a one-time, dismissible notice ("Insights is now part of Nixus Cloud
    Classic. Your retirement settings are saved and come back when you upgrade."), stored in
    profile-scoped localStorage (`insights.movedNotice.dismissed`), following
    `lib/homeUpgradePrompt.ts`.
  - The notice appears only on the locked page and is never shown to a `granted` user.

### IG-11 — Copy names the feature, never the tier as a gate

- **Rule:**
  - **Account site label:** `billing.capability.insights`.
    - EN: "Spending trends, forecasts and retirement planning"
    - FR: "Tendances de dépenses, projections et planification de la retraite"
    - Must not contain "premium", "classic" or "advance" (`locale-parity.test.ts` L163–184).
  - **Desktop locked copy:** a plan name may appear as *information* ("Included with Classic and
    Advance"), because marketing does the same. The button label names the capability ("Add
    Insights to my plan"), matching `BillingUpgradeAction`'s rule.
  - **Marketing:**
    - The compare row "Insights, forecasts and retirement planning" becomes
      `{ free: false, classic: true, advance: true }` and moves to the Cloud group (EN and FR in
      lockstep; `copy.test.ts`).
    - Classic `features` gains an Insights bullet.
    - Leads, features toolbox, the features closing line and the FAQ say Insights comes with
      Classic.
  - **Deploy timing:** marketing copy reaches production only after the desktop release is
    published (IG-3 step 6). An unattended agent prepares it as a patch file and does not push it.

### IG-12 — Free surfaces outside the destination are unchanged

- **Rule:**
  - Today's `YearToDateCard`, `HomeGreeting`, Net worth, savings-project advice and every Spending
    and Wealth page behave exactly as before for Free and local users.
  - The YTD card still links to `/insights/year-summary`, which shows the locked page.
  - No other entry point links into Insights (verified: Home, ⌘K, notifications, onboarding,
    deep links).

### IG-13 — Decisions are on paper before code, and tests pin the boundary

- **Rule:**
  - **Docs first.** Add only; never rewrite original lines (household precedent).
    - Decision-log Entry 29
    - Supersession notes in EXPERIENCE.md (L39, L54, L77), product brief (L124, L173), `prd.md`
      (FR67–69, Must-Have #8), `architecture-login.md` NFR1 and `epics-login.md` L415
    - Billing spine AD-1 launch-set amendment and the Deferred-item amendment
    - `docs/project-context.md` rule
  - **Tests:**
    - `insightsAccess.test.ts` covers every row of IG-5, including "unestablished never yields
      `upgrade`".
    - Rust: each gated command refuses without `INSIGHTS` and runs with it.
    - Shared Playwright helper `grantInsights()` (in `apps/desktop/tests/support/`) is used by
      every spec that opens an Insights route.
    - `insights-gate.spec.ts` covers the full state matrix plus the IG-7 no-invoke assertion.
    - `copy.test.ts` pins `free: false` on the Insights row in EN and FR.
    - Account `billing.spec.ts` asserts `billing-capability-insights` on Classic and Advance.

## Out of scope

- Per-capability offline windows (stays deferred, D-2).
- Raising `MINIMUM_CLIENT_VERSION`.
- Any gate on `get_yearly_summary`, Today, Home or Wealth.
- Partial Insights (for example "Spending trends free, Retirement paid"). The whole destination
  moves.
- A new pricing tier, or price changes.
- Gating Insights-like answers in AI chat (chat tools are unchanged).

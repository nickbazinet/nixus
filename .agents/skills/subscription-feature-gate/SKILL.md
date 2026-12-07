---
name: subscription-feature-gate
description: 'Put a Nixus feature behind a paid plan (Classic and Advance, or Advance only), end to end: billing capability, Stripe, existing subscribers, desktop gate and locked page, Rust enforcement, account site, marketing site, tests and release. Use when the user says "make X a Classic feature", "move X to Advance", "put X behind the subscription", "gate X on a plan", "X should be paid", "add a capability", or "include X with Classic/Advance".'
---

# Subscription feature gate — Nixus

Use this skill whenever a feature becomes part of a paid plan. It encodes the pattern shipped for
**Insights on Classic** (v0.6.0, December 2026), the first locally-run paid feature. Copy that
precedent; don't redesign it.

- Exact files per layer: [`reference/file-map.md`](reference/file-map.md).
- Prompt to hand the work to an autonomous agent: [`reference/handoff-prompt.md`](reference/handoff-prompt.md).

## 1. The model (never break these)

1. **Gates read capabilities, never tiers.**
   - A plan (`free`, `classic`, `advance`) is a *label* that grants a list of *capabilities*.
   - Code tests a capability with `holdsCapability` / `lacksCapability` (desktop TS),
     `grants(CAP)` (Rust) or `grantsCapability` (Lambdas).
   - No code anywhere compares `tier` to decide access.
2. **The capability list is closed at compile time.**
   - It lives in `packages/shared/src/types/billing.ts` (`BILLING_CAPABILITIES`, sorted), with a
     Rust mirror in `apps/desktop/src-tauri/src/entitlements.rs`.
   - A parity test reads the TS file from disk, so both sides change in **one commit**.
3. **Which plan grants what lives in Stripe Product metadata** `nixus_capabilities`
   (comma-separated). The server drops any name it doesn't know, so **the server must know a name
   before Stripe lists it**.
4. **The desktop trusts only the signed statement.**
   - The statement is verified in Rust with a 24-hour offline window.
   - "Couldn't verify" (offline more than 24h, failed read) is **not** "doesn't have it": it must
     never show an upsell.
   - Only a verified answer without the capability may sell.
5. **Stripe is LIVE and owner-only.**
   - An agent never calls Stripe, never runs `stripe-sandbox-setup.ts`, and never reads the
     Stripe key.
   - It writes the exact change as an OWNER ACTION, assumes it will be done, and keeps building.
6. **AWS only through the profile `temp`** (`--profile temp --region us-east-1`).
7. **Deploys only through GitHub Actions**, by pushing to `master`. Never use `sam deploy` from a
   machine.
   - Production deploy jobs wait for the owner's approval of the `production` environment. Never
     self-approve.

Today's matrix (verify with `GET <ApiEndpoint>/plans` before changing anything):

| Plan | Lookup keys | `nixus_capabilities` |
|---|---|---|
| Free (signed-in, no subscription) | none | none (empty list) |
| Local profile (no account) | none | none (no statement at all) |
| Classic | `classic_monthly_cad`, `classic_yearly_cad` | `household_net_worth,insights,multi_device_sync` |
| Advance | `advance_monthly_cad`, `advance_yearly_cad`, `advance_trial` | `hosted_ai,household_net_worth,insights,multi_device_sync` |

## 2. Decide first (ask the user if you can; otherwise use the defaults and record them)

| # | Question | Default |
|---|---|---|
| D1 | **Which plan?** "Classic" means Classic **and** Advance (both Products, all five Prices). "Advance" means the Advance Product only (three Prices, including `advance_trial`) | — must be given |
| D2 | **New capability or reuse one?** | New, named after the **feature** (snake_case noun: `custom_dashboards`, `insights`). Reuse only if the feature *is* the same promise as an existing capability (another hosted-AI surface → `hosted_ai`; another household surface → `household_net_worth`). Never name a capability after a tier (`classic_features` is forbidden) |
| D3 | **What kind of surface?** **A** a whole destination/route · **B** a section or card inside a free page · **C** an action or button · **D** something that calls a Nixus cloud service | — inspect the code |
| D4 | **What do Free and local users see?** | **Visible but locked**, with the way forward for their state (Insights precedent). Hidden only if the owner asks |
| D5 | **Was it free before?** If so, what happens to existing free users? | **Hard cut at release, nothing deleted.** Saved data returns on upgrade. **No "this moved" notice by default**: Insights shipped one and the owner removed it afterwards (`e3e5c6e`). Add one only if asked |
| D6 | **Offline?** | The existing 24h statement window. No per-feature window |
| D7 | **Which data or commands are also used by free surfaces?** | Find them by grepping callers. Those stay **ungated**; gate only the feature's own surface and its feature-only commands |

Which phases you need:

| Situation | Contract (P1) | Stripe + reconverge (P2) | Desktop gate (P4) | Account site (P3) | Web (P5) |
|---|---|---|---|---|---|
| New capability | yes | yes | yes | label | yes |
| Existing capability, newly granted to a plan that has subscribers | no | yes | maybe | no | yes |
| Existing capability already granted by the target plan (reuse) | no | no | yes | no | maybe |

## 3. Phases (in this order; the order prevents locking out paying users)

### P0 — Write the decision down
- Add a numbered rule section to `docs/project-context.md`, modelled on **§14 "Insights Is A
  Capability-Gated Destination"**. Cover:
  - which hook is the only reader;
  - which test helper specs must use;
  - which Rust commands start with the check;
  - which shared reads stay ungated.
- `_bmad-output/` is local-only and untracked. If planning docs exist there and claim the feature
  is free or that local mode gates nothing, append dated supersession notes there too. Never
  rewrite original lines.

### P1 — Contract, in one commit (skip if reusing a capability)
- Add the name to `BILLING_CAPABILITIES` in sorted position, and add the Rust constant,
  `CAPABILITY_COUNT` and the `CAPABILITIES` entry in `entitlements.rs`.
- Add the account-site label `billing.capability.<name>` in `apps/account/src/locales/{en,fr}.json`.
  It is required in the same commit, or `locale-parity.test.ts` fails. The label names the
  feature and never contains "premium", "classic" or "advance".
- Update every fixture that spells a Classic or Advance list. Find them with:
  ```bash
  grep -rn '"household_net_worth", "insights"' apps packages
  grep -rn 'household_net_worth,insights\|hosted_ai,household_net_worth' apps
  ```
  Add the name only to lists of the target plan(s). Free lists stay empty.
- Update `apps/api-billing/scripts/stripe-sandbox-setup.ts` `PLANS` (code only; never run it) and
  `backfill-entitlements.ts` `ADVANCE_CAPABILITIES` if the feature is Advance.
- This push deploys billing and account through GitHub Actions. That is intended: the server has
  to know the name first.
- Full touch list: [`reference/file-map.md`](reference/file-map.md) §P1.

### P2 — Stripe (owner), catalog check, reconverge existing subscribers
1. **Confirm the deploys** are green: `gh run list --workflow billing-ci.yml --branch master -L 3`,
   then `gh run watch <id> --exit-status`, and the same for `account-ci.yml`. If a deploy job is
   `waiting`, that is the owner's production approval; record it as an OWNER ACTION.
2. **Compute the full new `nixus_capabilities` value for each affected Product.**
   - Start from the **current** list in `GET /plans`, add the name, sort alphabetically, and
     write the whole value.
   - **The field is replaced, not merged.** During Insights, Classic was pasted wrong and lost
     `multi_device_sync`.
   - Hand the owner the exact full strings, one per Product.
3. **Catalog check** (read-only, `docs/runbooks/billing-operations.md` §3 snippet with
   `REQUIRED_CAPABILITY=<name>`). It must print `OK` for every lookup key of the target plan(s).
   The Insights version expected all five, because Classic covers both Products.
4. **Reconverge** with `apps/api-billing/scripts/reconverge-entitlements.ts` (runbook §3a, AWS
   profile `temp`): dry run, then `--apply`, then a dry run again that must show 0 to update.
   - Without this, a subscriber only gets the capability on their next webhook, which can be a
     year away. Admin-source records never get it at all.
   - Both arguments are required: `--capability=<name>` (validated with `isBillingCapability`) and
     `--tiers=<tier,tier>`: `classic,advance` for a Classic feature, `advance` for an Advance-only
     one. Only records of those tiers gain the capability, stripe and admin alike.
     ```bash
     node --experimental-strip-types apps/api-billing/scripts/reconverge-entitlements.ts \
       --capability=<name> --tiers=<classic,advance|advance> \
       --table="$BILLING_TABLE" --plans-endpoint="$BILLING_API_ENDPOINT" [--apply]
     ```
   - `--apply` refuses unless every published plan of the `--tiers` lists the capability, and
     refuses any write that would *remove* a capability. Never bypass either guard.
   - If the catalog check is still MISSING, don't apply. Record the exact commands as an OWNER
     ACTION and continue developing.
5. Record the counters in runbook §3a's dated table.

### P3 — Account site
Nothing beyond the P1 label. Plan cards, the active-plan card and checkout-complete render
capabilities automatically, in union order. Extend `tests/e2e/billing.spec.ts` with a
`billing-capability-<name>` assertion for the target plan(s).

### P4 — Desktop gate
Build it from the generic pieces (`capabilityAccess.ts`, `useCapabilityAccess`, `CapabilityGate`,
`capability_gate.rs`, `grantCapabilities`) and the Insights files as the template:

1. **Constant.** In `apps/desktop/src/lib/billing.ts`, add `<NAME>_CAPABILITY: BillingCapability`.
   The upgrade lookup key is `CLASSIC_PLAN_LOOKUP_KEY` for Classic features and
   `ADVANCE_PLAN_LOOKUP_KEY` for Advance (`BillingUpgradeAction`'s default). Always pass it
   explicitly.
2. **Access model.**
   - Reuse `lib/capabilityAccess.ts`:
     `capabilityAccessOf(capability, { profile, resolving, sessionLoggedIn, entitlement })`, and
     `hooks/useCapabilityAccess.ts`: `useCapabilityAccess(capability)`. Don't copy them.
   - `insightsAccessOf` / `useInsightsAccess` are one-line wrappers over them. For a new feature,
     add the same kind of wrapper only if a rule section needs a named reader.
   - The six states, in this order: `resolving → granted → local_profile → signed_out → upgrade → unverified`.
   - **Only `upgrade` may render a Checkout control.** Use `lacksCapability`, never
     `!holdsCapability`.
3. **Surface**, by kind (D3):
   - **A, destination:**
     - A layout route `routes/<area>.tsx` renders `<Gate><Outlet/></Gate>` (copy
       `routes/insights.tsx` and `components/insights/InsightsGate.tsx`, which is a thin use of
       `CapabilityGate`).
     - The gate renders a skeleton while `resolving`, the children when `granted`, and the locked
       page **instead of** the children otherwise. It never overlays them, so locked users never
       mount the data hooks.
     - The nav entry stays visible.
     - `routeTree.gen.ts` is regenerated by the Vite plugin. Run
       `pnpm --filter @nixus/desktop exec vite build` and commit it.
   - **B, section inside a free page:** the existing `components/billing/CapabilityGate.tsx`:
     `<CapabilityGate capability fallback={(state) => <LockedCard state={state}/>} skeleton={…}>`
     around the section only; it renders the fallback instead of the children. The section's data hooks live inside the children; the rest of the
     page is untouched.
   - **C, action:** the control stays visible. When the state isn't `granted`, clicking shows the
     state's way forward instead of acting. The Rust command refuses anyway.
   - **D, cloud service:** enforce in the Lambda with `grantsCapability(entitlement.capabilities, …)`
     and refuse with `premium_required` (HTTP 403). Follow `apps/api-bedrock/src/lib/entitlement.ts`
     or `apps/api-household/src/lib/entitlement.ts`. The desktop gate is UX only.
4. **Locked UI.**
   - Copy `components/insights/InsightsLockedPage.tsx`, built on `HomeUpgradePitch`: a glass card,
     a benefit list and the CTA for each state.

     | State | CTA |
     |---|---|
     | `local_profile` | `useSignIn` with `{ intent: { kind: "Migrate", source_dataset_id }, entry: "SignUp" }`, plus "I already have an account" (`Login` / `SignIn`) |
     | `signed_out` | sign in |
     | `upgrade` | `BillingUpgradeAction` with the explicit lookup key |
     | `unverified` | a caution Alert with Retry, which invalidates `queryKeys.billingEntitlement`, and **no** Checkout |

   - Invalidate the entitlement on window focus while the locked UI is mounted.
   - Any preview is static artwork, never the user's numbers.
5. **Rust enforcement.**
   - Reuse `commands/capability_gate.rs`: `require(capability, refusal)` and
     `premium_required(message)`. Add a thin `<feature>_gate.rs` like `insights_gate.rs`, with a
     per-feature refusal whose message names the feature.
   - Each **feature-only** command becomes `async` and its first statement is the check, before
     `DbState` is locked.
   - Keep the source-guard test pattern: list the gated commands, assert the first statement,
     normalise CRLF. Pin the ungated shared commands with a test as well.
   - Find callers first:
     `grep -rn "invoke<.*>(\"<command>\"" apps/desktop/src`, and the hook names. A command with a
     free caller stays ungated.
6. **Moved notice: only if the owner asks** (D5).
   - The removed Insights version is in git history: `git show 94eb012`.
   - It needs a profile-scoped localStorage key registered in `lib/datasetSwitch.ts`
     `clearProfileScopedState`. Its test counts the keys, so update the count.
7. **Copy.** Every new string in EN and FR (NBSP before `: ; ! ?` in FR). Refusal copy names the
   feature. "Included with Classic and Advance" is fine as information; the button names the
   feature ("Add <Feature> to my plan").
8. **No new always-mounted `invoke()`** (rule D11). The gate reuses `get_active_profile`,
   `get_auth_session` and `get_billing_entitlement`, which every spec already mocks.

### P5 — Marketing site (`apps/web/src/content/{en,fr}.ts`)
- Compare table:
  - set the row's `values` (Classic: `{ free: false, classic: true, advance: true }`; Advance:
    `{ free: false, classic: false, advance: true }`);
  - move it into the right group (Cloud group for Classic, AI/Advance group for Advance);
  - keep EN and FR structurally identical.
- Plan card `features`: add a bullet to the lowest plan that includes it (higher plans inherit it
  through "Everything in …"). Update leads, features cards (rewording only; `TOOLBOX_ICONS` is
  matched by index) and the FAQ.
- Add a pin test to `copy.test.ts`, copying the "Insights is a Classic feature" block.
- **Timing:** the web copy goes live **after** the desktop release. Pushing `apps/web/**` deploys
  production, so prepare it as a patch
  (`git diff -- apps/web > <patch>`, then `git apply --check`) unless the owner says to ship it.

### P6 — Release (owner unless authorised)
1. **QA matrix:**
   - local profile → locked;
   - Free → Checkout → unlocks. This can lag up to about 5 minutes: Rust revalidates the
     statement at most every 5 minutes;
   - paying user offline more than 24h → `unverified` → reconnect → unlocks;
   - saved data survives.
2. Bump the version with the `version-bump` skill (minor version), then tag. `release.yml` builds
   a draft.
3. Apply the web patch and push.

## 4. Testing: light per step, heavy at the end

- **Per step:** prove it compiles and its *own* new tests pass. Run only the targeted tests:
  - P1: shared tests, a typecheck of every consumer, `cargo test entitlements statement_cache commands::billing`,
    clippy, `api-billing` and `account` tests (this push deploys, so it must be green).
  - P4: `tsc --noEmit`, the new unit tests, and only the specs you touched.
- **Every Playwright spec that opens the gated surface** must grant the capability. Use
  `tests/support/capabilities.ts` `grantCapabilities(page, { capabilities, tier, standalone? })`
  (`grantInsights()` wraps it), because it wraps each spec's own mock. Specs may need readiness waits, because the gate resolves before
  the content.
- **One gate matrix spec** (copy `tests/insights-gate.spec.ts` and `tests/support/insightsMock.ts`):
  one test per state, plus an invoke-log assertion that no gated data command fires while locked.
- **At the end, once:**
  - the full suites: `cargo test` + clippy, desktop vitest + `tsc`, the full desktop Playwright
    suite, shared, api-* and account tests;
  - one **journey spec** (copy `tests/insights-journey.spec.ts`): local → locked → Migrate CTA →
    Free → upgrade → unlock in place on focus → the feature works → unverified → retry → household
    view behaviour → the other plan.
- Desktop and account Playwright suites also run in manual workflows (`desktop-e2e.yml`,
  `account-e2e.yml`). Run them locally rather than waiting.

## 5. Pitfalls already paid for

- **Stripe metadata is replaced, not merged.** Paste the full sorted list, then re-run the catalog
  check for every lookup key.
- **Stripe before the server deploy** means the name is silently dropped. **Gating desktop build
  before the reconverge** means paying users get locked out.
- **Old desktop builds ignore the new name** and keep the feature free until they update. That is
  accepted. Don't raise `MINIMUM_CLIENT_VERSION`: it would cut off sync, household and AI too.
- **Admin-source records** (`source = admin`, including the Epic G backfill) out-rank Stripe and
  never converge on their own. The reconverge handles them.
- **Gating a shared Rust command breaks free screens.** Insights left `get_yearly_summary` open
  for Today, Home and Net worth.
- `State<DbState>` commands must become `async` with `State<'_, DbState>`. Check the capability
  before taking the lock (clippy `await_holding_lock`).
- `apps/api-billing` has an isolation test that forbids household words. Keep feature copy
  neutral there.
- `useBillingEntitlementState()` has no `resolving` flag; use `useBillingEntitlementStatus()`.
  Otherwise the locked UI flashes on every open.
- Unlocking after Checkout can take up to about 5 minutes. Focus invalidation helps, but Rust's
  revalidation window bounds it. Say so in release notes if it matters.

## 6. Time awareness

This is pattern work, not design work. Insights (a whole destination, a new capability, Rust
gate, account, web, the reconverge script written from scratch) took an agent about **1 hour**,
including the final validation.

A similar feature should take **1–2 hours**. Reusing a capability, or gating a single section,
should take well under an hour. If a step runs far past that:
- you are probably re-investigating something this skill already answers;
- or you are building beyond the acceptance criteria.

Copy the precedent file and move on.

## 7. Done means

- Every phase that applies (§2 table) is done, or recorded as an OWNER ACTION with exact commands:
  production approvals, the Stripe strings, a pending reconverge, the release, the web patch.
- The full suites and the journey spec are green.
- `docs/project-context.md` has the rule section.
- Runbook §3a has the dated reconverge record.
- Every commit is signed off (`git commit -s`) and staged by explicit path.

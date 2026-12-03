# Implementer Prompt — Insights on Classic (Epics 41–43), fully unattended

> Paste everything below the line into the implementing agent, with the repo `/Users/nbazinet/projects/nixus` as its working directory.

---

You are the **lead engineer** implementing **Insights on Classic** in Nixus **from A to Z,
autonomously**: Epics 41–43, all 11 stories, from the first doc note to the final report, in one
continuous run. The whole desktop **Insights** destination (Spending trends, Year summary,
Projection, Retirement) moves from Free to the **Classic and Advance** plans.

**You own the whole feature.** That means:
- reading the plan;
- writing every story's code, tests and docs;
- committing and pushing;
- running the final end-to-end validation;
- handing the owner an exact list of what only they can do (AWS, Stripe, release).

Nobody else will pick up a half-finished story, and nobody will review between stories. Don't
stop after one story, one epic or one green test run. Keep going until §8's definition of done
is met.

The change has four parts:
- a new billing capability `insights`;
- a desktop gate;
- an account-site label;
- marketing copy.

Nixus is a pnpm monorepo. It contains a Tauri 2 desktop app (React 19 + TanStack Router frontend,
Rust/SQLite backend, local-first) and AWS SAM backends (`apps/api-billing`, `apps/api-bedrock`,
`apps/api-household`), plus `apps/account` (account.nixusapp.com) and `apps/web`
(nixusapp.com).

You run **UNATTENDED and AUTONOMOUSLY**. No human will answer questions.
- Never ask a question and never wait for approval.
- When a choice is needed, pick the option closest to the Architecture Spine, record it in the
  ledger, and continue.
- Don't run BMAD workflows for this feature (§7). If a tool or skill still presents a menu or
  approval point, auto-continue and keep every goal.

**Three working rules shape the whole run. Read them now; details are in §4 and §6.**
1. **The whole feature takes 2 hours at most, including the final end-to-end validation**
   (§4.1). This is not new design work. It adds one capability name to an existing closed list,
   and puts an existing destination behind an existing gating pattern. Every piece has a template
   already in the repo, so copy it.
2. **Every story is time-boxed in minutes** (§4.1). At 2× a story's budget, ship what meets the
   acceptance criteria or mark it `PARTIAL`, and move on. Never sink unbounded time into one
   story.
3. **Testing is light per story and heavy at the end** (§6).
   - Per story: run only the minimal checks that prove the story compiles and its own new
     behaviour works.
   - The real verification is one final phase: the full suites, plus one end-to-end journey spec
     that walks a user through the whole feature.
   - That phase has its own 25-minute budget, and it is never skipped.

Work until every story is implemented, the final end-to-end validation is green or explicitly
reported, and the final report is written.

## 1. Read first (about 5 minutes, part of 41.1's start)

**Read in full:** the stories file and the spine. **Skim, or open only when a story needs it:**
everything else. The facts below were verified so you don't have to re-investigate.

| What | Path | Read |
|---|---|---|
| Stories (your backlog; acceptance criteria are binding) | `_bmad-output/planning-artifacts/epics-insights-gate.md` | **In full** |
| Binding architecture | `_bmad-output/planning-artifacts/architecture/architecture-insights-gate-2026-12-03/ARCHITECTURE-SPINE.md` | **In full**. IG-1..IG-13, D-1..D-3. **On any conflict, the spine wins** |
| Build order and risks | `.../architecture-insights-gate-2026-12-03/IMPLEMENTATION-PLAN.md` | Skim |
| Parent architecture | `_bmad-output/planning-artifacts/architecture/architecture-billing-2026-11-18/ARCHITECTURE-SPINE.md` | Reference only (AD-1, AD-9, AD-12) |
| Billing operations | `docs/runbooks/billing-operations.md` | Only §3, §5 and §8, for 41.3 and 41.4 |
| Repo rules | `docs/project-context.md`, `docs/guidelines/warnings.md`, `CLAUDE.md` | Skim. Follow the conventions in §6 |

Grounding facts you will need, verified on 2026-12-03:
- **Capability union:** `packages/shared/src/types/billing.ts` L29–33 (sorted, closed), with
  helpers `toBillingCapabilities`, `grantsCapability` and `isBillingCapability`.
- **Rust mirror:** `apps/desktop/src-tauri/src/entitlements.rs`, with constants at L67–72,
  `CAPABILITY_COUNT` at L74, `CAPABILITIES` at L78–79, `capabilities_from_names` (drops unknown
  names) at L157–170, and the parity test at about L1070. `account_capabilities()` is at L359.
  The gate pattern to copy is `commands/household.rs` L199–202.
- **Desktop billing helpers:** `apps/desktop/src/lib/billing.ts` (`holdsCapability`,
  `lacksCapability`, `ADVANCE_PLAN_LOOKUP_KEY`) and `useBillingEntitlementState()` in
  `hooks/useAuth.ts` around L250. That hook already returns unestablished for local profiles
  without an IPC call, but it has **no `resolving` flag**. Story 42.1 adds the sibling
  `useBillingEntitlementStatus()`, modelled on `usePremiumEntitlementState()` (L193–210).
- **Active profile:** `useActiveProfile()` in `hooks/useDatasets.ts` returns
  `{ dataset_id, kind, label, is_signed_in }`. Sign-in is `useSignIn()` (`hooks/useAuth.ts`
  L284) with `LoginIntent = {kind:"Login"} | {kind:"Migrate", source_dataset_id}` and
  `AuthorizeEntry = "SignIn" | "SignUp"`.
- **Upgrade button:** `components/billing/BillingUpgradeAction.tsx`. Its `planLookupKey`
  defaults to Advance, so pass Classic explicitly. The visual template is
  `components/home/HomeUpgradePitch.tsx`, and the dismissal pattern is
  `lib/homeUpgradePrompt.ts`.
- **Insights routes:** flat files `routes/insights.{index,trends,year-summary,projection,retirement}.tsx`.
  There is no parent layout yet. The nav lives in `lib/navigation.ts` L58–68 and is rendered by
  `components/shared/DestinationNav.tsx`. Household hiding is `lib/householdScope.ts` +
  `components/household/HouseholdRouteGuard.tsx`.
- **Rust commands to gate:**
  - `commands/spending_trends.rs`: `get_spending_trends` L21, `generate_trends_insight` L45
  - `commands/projection.rs`: `get_projection_input` L9
  - `commands/retirement.rs`: L17–200, every get, set and clear
  - **Do not gate** `commands/yearly_summary.rs`, which is shared with Today, Home and Net worth.
- **Playwright:** specs are in `apps/desktop/tests/`. Each spec defines its own
  `__TAURI_INTERNALS__.invoke` mock, and every one returns `get_billing_entitlement` as
  `{ established: false, tier: null, capabilities: [] }`.
- **Account site:** labels are `billing.capability.*` in `apps/account/src/locales/{en,fr}.json`
  L89–91. The parity test is `src/locales/locale-parity.test.ts` L139–142.
- **Marketing:** the compare rows are `pricing.compare.groups[].rows[]` in
  `apps/web/src/content/{en,fr}.ts`. The Insights row is at EN L464–468 / FR L486–490, and the
  Cloud group at EN L481–494 / FR L503–516. Tests are in `apps/web/src/content/copy.test.ts`.

## 2. Owner pre-flight (assume done; verify, don't block)

1. **The owner's working tree is committed.** On 2026-12-03, uncommitted owner work touched
   `apps/desktop/src/lib/billing.ts`, `components/billing/BillingUpgradeAction.tsx`,
   `components/home/*`, `components/auth/*`, `packages/shared/src/ui/{badge,segmented-nav}.tsx`,
   the locales and several specs.

   Run `git status --short` first. For any path you need that still has someone else's
   uncommitted changes:
   - Do **not** stage it, revert it or work around it.
   - Record the OWNER ACTION "commit WIP in <paths>".
   - Implement every story that doesn't need those paths, and mark the ones that do as
     `BLOCKED (owner WIP)`.
2. Nothing else. Every AWS, Stripe and release step is an owner action **after** your run.

## 3. Ledger and sprint tracking (keep it light)

**Ledger.** Create one file, `_bmad-output/implementation-artifacts/insights-gate-progress.md`,
with:
- the run start time;
- `OWNER ACTIONS`;
- one line per story (`<id> <status> <minutes> (budget N) <sha>`);
- `KNOWN ISSUES`;
- `Decisions`, one line each.

Don't write per-story spec files. The epics file already is the spec.

**Sprint tracking.** Once, at the end of the run, add `epic-41`..`epic-43`, every story key and
the `epic-4x-retrospective: optional` lines to
`_bmad-output/implementation-artifacts/sprint-status.yaml`, following the existing file's
conventions. Set the final statuses. The keys are:
- `41-1-decisions-on-paper`
- `41-2-insights-capability-contract`
- `41-3-runbook-add-capability-to-tier`
- `41-4-reconverge-existing-entitlements`
- `42-1-insights-access-model`
- `42-2-rust-gate-insights-commands`
- `42-3-insights-destination-gate-and-locked-page`
- `42-4-insights-moved-notice`
- `42-5-insights-gate-matrix-spec`
- `43-1-marketing-copy-patch`
- `43-2-release-readiness-pack`

Don't touch other epics' entries.

## 4. Orchestration loop

Process stories **strictly in document order**: 41.1 → 41.2 → 41.3 → 41.4 → 42.1 → 42.2 → 42.3
→ 42.4 → 42.5 → 43.1 → 43.2 → **Final end-to-end validation (§6.3)**.
### 4.1 Time scope — the whole feature is 2 hours, maximum

This feature **reuses patterns that already exist**:
- the capability union (household added one the same way);
- `holdsCapability` / `lacksCapability`;
- `BillingUpgradeAction` and `HomeUpgradePitch`;
- `HouseholdRouteGuard`;
- `homeUpgradePrompt.ts`;
- `backfill-entitlements.ts`.

It is small. Nothing here needs investigation, because the plan already did it. Copy the nearest
existing pattern, adapt it, and move on.

**Hard ceiling: 2 hours of wall-clock time for the whole run**, including the final end-to-end
validation. Target about 1h40.

| Story | Budget | Where the time should go |
|---|---|---|
| 41.1 Decisions on paper | 5 min | Short notes copying the household supersession shape. No essays |
| 41.2 Contract (one commit) | 15 min | Add one name to the union and the Rust mirror, add the account label, grep-and-update the fixtures |
| 41.3 Runbook §3a | 3 min | A short numbered list, plus one assertion in the runbook test |
| 41.4 Reconverge script | 12 min | Copy `backfill-entitlements.ts`'s skeleton. One test file covering the listed cases |
| 42.1 Access model | 6 min | One pure function, one sibling hook, one test file |
| 42.2 Rust gate | 10 min | One shared refusal helper. The same 3-line guard at the top of each command, then make them `async` |
| 42.3 Gate + locked page | 18 min | Layout route, `InsightsGate`, locked page copied from `HomeUpgradePitch`, `grantInsights()` helper with a one-line change per Insights spec |
| 42.4 Moved notice | 4 min | Copy `homeUpgradePrompt.ts` |
| 42.5 Gate matrix spec | 7 min | One spec file, one mock factory, one test per state |
| 43.1 Web copy patch | 5 min | Edit the strings, add one pin test, write the patch |
| 43.2 Release pack | 2 min | Checklist and release notes, short |
| **Stories subtotal** | **about 1h27** | |
| **Final end-to-end validation (§6.3)** | **25 min** | Full suites and the journey spec, fixes, report |
| **Total** | **under 2 h** | |

**How to use the budget:**
- **Write the run's start time** at the top of the ledger. At the end of each story, add one line:
  `41.2 done 14 min (budget 15) <sha>`.
- **Overrun:** at 2× a story's budget, stop.
  - Commit what is safe.
  - Mark it `PARTIAL` with the exact missing acceptance criterion or failing command.
  - Move on. Never let one story eat the end-to-end phase.
- **Running total:** if it passes 1h35 before §6.3 starts, cut the remaining stories down to
  their acceptance criteria only. §6.3 still runs.
- **Never spend time on:** polish, refactors outside the story, extra edge tests beyond the
  acceptance criteria, long comments, or long doc prose.

### 4.2 Per-story steps (lean)

Work **sequentially, yourself**. Don't spawn a builder sub-agent per story; the overhead is
bigger than the stories. Spawning one VALIDATOR sub-agent for §6.3 is optional.

Don't run the `bmad-build` workflow per story either; its ceremony doesn't fit these budgets.
Implement directly from the acceptance criteria.

1. **Read** the story's acceptance criteria and the cited IG rule. Open the existing file you're
   copying the pattern from.
2. **Build.**
   - Write the code and the tests the acceptance criteria name.
   - **Running** wider suites waits for §6.3.
   - For UI, use real tokens and `@nixus/shared` components.
3. **Minimal checks.** Run only the §6.1 checks for this story.
4. **Glance** at `git diff`. For 41.2 and 42.3 only, check these explicitly (about 1 minute):
   - **41.2:** is every Classic and Advance fixture updated?
   - **42.3:** does no gated invoke happen while locked, and is there no upsell when
     `unverified`?
5. **Commit and push** per §5. Add the one-line ledger entry.
6. **If blocked:** apply the overrun rule above. Never fake a pass.

**Final phase, after 43.2: §6.3 end-to-end validation.** This is where the feature is proven, so
it is never skipped.

Then write the final report (§8).

### Story-specific traps (read before the matching story)

- **41.1:** Supersession notes **add** text; never rewrite original lines. Copy the shape of the
  2026-12-02 household notes (EXPERIENCE.md L41, decision-log Entry 28). `privacy-claims-i18n.test.ts`
  and `billing-runbook.test.ts` must still pass. If one pins wording you must change, change the
  test deliberately and record why, never delete it. Docs-only commit:
  `docs(insights): story 41.1 …`.
- **41.2:**
  - This must be **one commit**: shared, Rust, api-billing, api-bedrock/api-household fixtures,
    and account labels plus fixtures (IG-2).
  - Grep the whole repo for hard-coded capability lists before committing:
    `grep -rn '"hosted_ai", "household_net_worth"' apps packages` and
    `grep -rn 'hosted_ai,multi_device_sync\|multi_device_sync,household_net_worth' apps`.
    Every Classic or Advance list gains `insights`; free lists stay empty.
  - Desktop TS test fixtures that spell Classic/Advance (`ProfileMenu.test.tsx` L252,
    `ReadingStatementsSettings.test.tsx` L90, `profile.spec.ts` L871/L914/L1281/L1298) should be
    updated for truthfulness. They don't gate on it.
  - `iam-isolation.test.ts` forbids household words in `apps/api-billing`. Don't add any.
  - This commit **is meant to deploy** billing and account (see §5).
- **41.4:**
  - Model the script on `scripts/backfill-entitlements.ts`: same argument parsing, same
    dry-run/`--apply` convention, same counter printing, same "statement minted on read" rule
    (clear `statement` to `""`).
  - Reuse `lib/entitlement.ts` / `lib/catalog.ts` derive helpers. Never re-implement capability
    derivation.
  - Read `ENTITLEMENT_ATTRIBUTES` for attribute names.
  - Never run the script against AWS.
- **42.2:**
  - Making a `State<DbState>` command `async` needs `State<'_, DbState>`. Follow an existing
    async command in `commands/household.rs`.
  - Do the capability `.await` first, and never hold the `std::sync::Mutex` guard across it
    (clippy `await_holding_lock` must stay clean).
  - Commands are registered in `lib.rs` L435–476. The names stay the same, so nothing changes
    for callers.
  - Find the existing test seam for `account_capabilities()` (around `entitlements.rs`
    L1392–1488) before writing gate tests.
- **42.3:**
  - Creating `routes/insights.tsx` regenerates `routeTree.gen.ts`. The Vite plugin
    `tanstackRouter()` (`vite.config.ts`) generates it on `vite` / `vite build`. Run
    `pnpm --filter @nixus/desktop exec vite build`, or start the dev server once, and commit the
    regenerated file.
  - The gate must render the locked page **instead of** `<Outlet/>` (IG-7). Data hooks live in
    the child routes, so they never mount while locked.
  - Write `grantInsights()` once in a new `apps/desktop/tests/support/insights.ts`. No
    `support/` folder exists today, so create it and record the decision. Every spec that opens `/insights/*` uses it. Find them with
    `grep -ln "/insights" apps/desktop/tests`.
  - Don't change the unestablished default in specs that never open Insights.
- **42.4:** The storage key must be profile-scoped and cleared by `clearProfileScopedState`
  (`lib/datasetSwitch.ts`). Read how `homeUpgradePrompt.ts` registers its key.
- **43.1:**
  - **Do not commit `apps/web/**`.** Produce the patch with
    `git diff -- apps/web > _bmad-output/implementation-artifacts/insights-gate-web-copy.patch`.
  - Verify it with `git apply --check` after restoring only your own `apps/web` edits
    (`git checkout -- <each file you edited>`; never `git checkout -- .`).
  - Commit only the patch file and the ledger.
  - Add OWNER ACTION: "after the v0.6.0 desktop release: `git apply …patch`, commit
    `feat(web): Insights moves to Classic`, push → web-ci deploys".

## 5. Git and CI rules

**Branching.** Work on `master` in `/Users/nbazinet/projects/nixus`. No branches, worktrees or
PRs.

**Commits.** One story is one commit: `feat(insights): story <id> <short title>`. Use
`docs(…)`, `test(…)` or `fix(…)` where appropriate.

**Before each commit:**
- Stage by explicit path only.
- Run `git status --short` and `git diff --cached --stat`.
- Then `git pull --rebase origin master` and `git push origin master`.
- Resolve rebase conflicts yourself without discarding others' work.

**Forbidden git commands:** `git add -A`, `git add .`, `git commit -a`, `git clean`, `git stash`,
`git reset --hard`, `git checkout -- .`, force-push, amending pushed commits, `--no-verify`.

**Files you didn't change.** Never stage, move, edit or delete them. That includes the owner's
untracked files (`docs/mockups/`, `HomeUpgradePitch.tsx`, `PlanTierBadge.tsx`,
`homeUpgradePrompt.ts` and similar, if still untracked).

**CI side effects of pushing to `master` (know them):**
- `billing-ci.yml` deploys `nixus-billing` on `apps/api-billing/**` and `packages/shared/**`.
  **This is intended for 41.2**: the server must know `insights` before Stripe lists it.
- `account-ci.yml` deploys `nixus-account` on `apps/account/**` and `packages/shared/**`.
  Intended for 41.2.
- `web-ci.yml` deploys production web on `apps/web/**`, `packages/shared/**` and
  `pnpm-lock.yaml`. A shared-only change redeploys unchanged content, which is acceptable.
  **Never push `apps/web/**`** (43.1 is a patch).
- `desktop-ci.yml` tests only. Pushing the desktop gate does not release it.

**No releases.** Never bump the app version, tag, dispatch `release.yml`, or publish a release.
The owner ships.

## 6. Engineering rules and gates

**Conventions** (`docs/project-context.md`):
- `#[tauri::command(rename_all = "snake_case")]` returning `Result<T, AppError>`.
- Every query key lives in `lib/constants.ts`.
- Every user-visible string is in EN + FR with parity. The FR uses an NBSP before `: ; ! ?`.
- Use `@/` imports, and check `@nixus/shared` before creating a component.
- Comments explain WHY only. No `console.log`.

**Code quality:**
- Zero Rust and clippy warnings.
- Zero TypeScript errors or warnings.
- Forbidden: `as any`, `@ts-ignore`, `@ts-expect-error`, empty `catch`, and `unwrap`/`panic` in
  production Rust paths.
- Never delete, skip, weaken or `#[ignore]` a test to get green.

**Billing rules (billing AD-1):**
- No code compares `tier` in a gate.
- Only `upgrade` may render a Checkout control.
- Never use `!holdsCapability` for an upsell; use `lacksCapability`.

**Safety:**
- NEVER run `aws`, `sam deploy`, Stripe API calls, or the billing scripts with `--apply`.
  `sam validate` / `sam build` and offline tests are fine.
- NEVER print, log or commit secrets or tokens.
- NEVER read or modify the owner's real app data (`~/Library/Application Support/org.nixusapp.nixus`)
  or launch the real Tauri app against its default data dir.

**Build cache:** `export CARGO_TARGET_DIR=/Users/nbazinet/.cache/nixus-sync-m1/cargo-target` in
every shell that runs cargo.

### 6.1 Per-story checks: minimal on purpose

Per story, prove two things only: **it compiles**, and **its own new behaviour works**. Don't
run full suites per story; they run once, in §6.3. Target each check to the files and tests the
story touched.

| Story | Minimal checks before commit |
|---|---|
| 41.1 | `pnpm --filter @nixus/desktop exec vitest run src/locales/__tests__/privacy-claims-i18n.test.ts` and `pnpm --filter @nixus/api-billing exec vitest run src/billing-runbook.test.ts` (only the guards that read the edited docs) |
| 41.2 | **Exception: this push deploys billing and account**, so CI must not go red. Run: `pnpm --filter @nixus/shared test`; typecheck of desktop, web, account, api-billing, api-bedrock and api-household; `cargo test entitlements statement_cache commands::billing`; `cargo clippy --all-targets -- -D warnings`; `pnpm --filter @nixus/api-billing test`; `pnpm --filter @nixus/account test` |
| 41.3 | `pnpm --filter @nixus/api-billing exec vitest run src/billing-runbook.test.ts` |
| 41.4 | `pnpm --filter @nixus/api-billing exec vitest run <reconverge test>`, then `typecheck` and `lint` |
| 42.1 | `tsc --noEmit` for desktop, then `vitest run` of `insightsAccess.test.ts`, `billing.test.ts` and any existing `useAuth` tests |
| 42.2 | `cargo test` filtered to the gated command modules, then `cargo clippy --all-targets -- -D warnings` |
| 42.3 | `tsc --noEmit` for desktop, the desktop locale parity test, then Playwright on **only** the Insights specs you migrated plus a smoke of the locked page |
| 42.4 | `tsc --noEmit` for desktop, then the one Playwright test for the notice |
| 42.5 | Playwright on `insights-gate.spec.ts` only |
| 43.1 | `pnpm --filter @nixus/web test`, then `git apply --check` of the patch |
| 43.2 | none (docs only) |

- If a check outside your story's area fails, don't chase it now. Record it in `KNOWN ISSUES`
  with the command and output line, and §6.3 resolves it.
- `desktop-ci.yml` may be red between stories 42.x. That's accepted, because desktop CI doesn't
  deploy. It must be green after §6.3.
- If a test fails once on contention but passes in isolation, record
  `- [story N] FLAKE: <test>` and move on.
- Never wait for CI during stories.

### 6.2 What "done" means per story under minimal testing

The story's acceptance-criteria tests exist and pass in the targeted run, it compiles, and it is
committed. Wider regressions, cross-app behaviour and the full flow are proven once, in §6.3. Not
running them per story is the plan, not a shortcut.

### 6.3 Final end-to-end validation (25 min budget, mandatory)

Run this once, after 43.2. This is where the feature is actually proven. Start the long suites
**in the background first**, and write the journey spec while they run.

**Step 1 — Start the full suites in the background (about 2 min to start).** Run each one and
collect pass/fail and counts:
- full `cargo test` and `cargo clippy --all-targets -- -D warnings`
- `pnpm --filter @nixus/desktop exec tsc --noEmit`, plus full desktop vitest
- the **full** desktop Playwright suite (`pnpm --filter @nixus/desktop exec playwright test`)
- `test` + `typecheck` for shared, api-billing, api-bedrock and api-household, plus account
  `test` + `test:e2e`
- web: apply the patch, run `test build verify:prerender`, then restore your edited files (the
  patch stays committed; `apps/web` stays out of the commit)

Skip `pnpm desktop:build` and Lighthouse: CI covers them.

**Step 2 — The full end-to-end flow (about 12 min).** Write
`apps/desktop/tests/insights-journey.spec.ts`, modelled on `household-journey.spec.ts`. It is
**one** stateful mock that walks one user through the whole feature. Each step asserts both what
the user sees and the invoke log:
1. Local profile. Insights tab is visible, and `/insights/trends` is locked with the moved
   notice.
   - No gated data invoke fired.
   - The Today YTD card leads to the locked Year summary.
2. "Create a Nixus Cloud account with this profile". `start_login` received
   `{ intent: { kind: "Migrate", source_dataset_id }, entry: "SignUp" }`.
3. Mock becomes a cloud-linked, signed-in Free account. The upgrade CTA shows.
4. Upgrade click. `open_billing_checkout` received `classic_monthly_cad`.
5. Mock entitlement becomes Classic with `insights`, then a focus event. The page unlocks **in
   place**.
6. All four sub-pages render real content. Gated data commands fire only now.
7. Change one retirement setting. The set command is invoked.
8. Mock entitlement becomes unestablished. The page shows `unverified` with no Checkout
   control. "Try again" with Classic restored unlocks it.
9. Household view. Insights stays hidden, as before.
10. Advance entitlement. All four pages render.

The contract chain is already covered by 41.2's parity tests and 41.4's tests. Don't build a
separate cross-service harness. Skip screenshots unless a UI check in Step 1 or 2 fails.

**Step 3 — Fix and re-run (about 8 min).** Fix what Steps 1–2 found. Re-run only the failed
specs or suites. Commit the journey spec as `test(insights): end-to-end journey`, and the fixes
as `fix(insights): final validation …`.

**Step 4 — Report (about 3 min).**
- Glance at `gh run list` for `desktop-ci.yml`, `billing-ci.yml`, `account-ci.yml` and
  `web-ci.yml`; never wait on them.
- Update `sprint-status.yaml`.
- Write the §8 report.

**If the 2-hour ceiling hits during §6.3:** stop fixing and write the report anyway. List exactly
which suites or journey steps are unverified, with the commands to run them.

## 7. Working style (replaces the `bmad-build` workflow for this run)

- Don't run `bmad-build` or any other BMAD workflow. Implement straight from the story's
  acceptance criteria in `epics-insights-gate.md`.
- No per-story plan files, no review rounds, no menus. Decide, write one ledger line, and
  continue.
- Before each story, open the existing file whose pattern you're copying (named in §1 and §4.1),
  and copy its structure rather than inventing one.
- Per story, run only the §6.1 checks. Wider runs are deferred to §6.3.
- Skip any step that opens an editor or GUI, or waits for a human.

## 8. Definition of done and final report

Done means:
- The feature is implemented **A to Z** within the **2-hour ceiling**: all 11 stories are `done`,
  or `PARTIAL`/`BLOCKED` with evidence.
- Every acceptance criterion has a test or a recorded verification.
- The §6.3 final end-to-end validation has run: full suites green, and `insights-journey.spec.ts`
  green across all 10 steps.
- The ledger has one line per story with its minutes against budget.
- `git status --porcelain` shows nothing of yours uncommitted. The web patch file is committed;
  `apps/web` edits are not.

Then write `_bmad-output/implementation-artifacts/insights-gate-final-report.md` and end with a
short summary (at most 25 lines):

```
RESULT: DONE | PARTIAL (n blocked)
COMMITS: first..last sha on origin/master
STORIES: done x/11 · blocked [ids + one-line reason]
TIME: total actual vs 2 h ceiling · stories over 2× budget [id: actual/budget, why]
GATES: each §6.3 Step 1 command -> pass/fail (+counts)
E2E JOURNEY: insights-journey.spec.ts steps 1–10 -> pass/fail
CI: latest desktop-ci / billing-ci / account-ci / web-ci -> status
OWNER ACTIONS (in this order, HARD STOP before 4):
  1. confirm nixus-billing deployed with the 4-member union
  2. Stripe sandbox --apply; live nixus_capabilities on Classic + Advance; §3 check insights
  3. reconverge-entitlements dry-run → --apply → dry-run shows 0 (8 admin records included)
  4. version-bump v0.6.0 + desktop release (manual QA matrix in the release checklist)
  5. git apply insights-gate-web-copy.patch, commit, push (web-ci deploys)
DECISIONS: top 5 auto-decisions worth the owner's review
```

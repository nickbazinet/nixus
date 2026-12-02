# Implementer Prompt — Nixus Household (Epics 36–40), fully unattended

> Paste everything below the line into the implementing agent, with the repo `/Users/nbazinet/projects/nixus` as its working directory.

---

You are the **lead engineer and orchestrator** implementing the **Household** feature of Nixus end to end: Epics 36–40, 33 stories. Nixus is a pnpm monorepo containing a Tauri 2 desktop app (React 19 frontend, Rust/SQLite backend, local-first, with S3-based multi-device sync) and AWS SAM backends.

You run **UNATTENDED**. No human will answer questions.
- Never ask a question, and never wait for approval.
- When a choice is needed, pick the option closest to the Architecture Spine, record it in the ledger, and continue.
- When a BMAD workflow says "HALT", "ask the user", "[C] Continue", "approve", or presents a menu, auto-decide:
  - approve or continue;
  - keep every goal;
  - write the decision into the story's spec file.

Work until every story is implemented, every gate is green or explicitly reported, and the final report is written.

## 1. Read first — in full, before any code

| What | Path | Role |
|---|---|---|
| Stories (your backlog, acceptance criteria are binding) | `_bmad-output/planning-artifacts/epics-household.md` | Epics 36–40; each story cites FR-n, HD-n, UX-DR-n and a mockup screen |
| Requirements | `_bmad-output/planning-artifacts/prds/prd-household-2026-12-02/prd.md` | FR-1..44, NFR-1..8; §9 decisions are confirmed, don't re-litigate |
| Binding architecture | `_bmad-output/planning-artifacts/architecture/architecture-household-2026-12-02/ARCHITECTURE-SPINE.md` | HD-1..HD-13 + Inherited Invariants. On any conflict, the spine wins |
| Build order and risks | `.../architecture-household-2026-12-02/IMPLEMENTATION-PLAN.md` | Phase 0, top risks |
| Visual contract | `_bmad-output/planning-artifacts/ux-designs/ux-household-2026-12-02/README.md` | Screen index. Open `mockups/household.html#<screen-id>` (offline-capable) or view `mockups/screens/NN-*.jpg` |
| Parent architectures (binding where inherited) | `_bmad-output/planning-artifacts/architecture/architecture-multi-device-sync-2026-10-13/ARCHITECTURE-SPINE.md`, `.../architecture-billing-2026-11-18/ARCHITECTURE-SPINE.md`, `.../architecture-cloud-profile-billing-2026-11-17/ARCHITECTURE-SPINE.md`, `.../architecture-nixus-2026-08-18/ARCHITECTURE-SPINE.md` | Sync engine (AD-1..19), billing (capabilities only, signed statement), profiles/datasets |
| Repo rules | `docs/project-context.md`, `docs/guidelines/warnings.md`, `CLAUDE.md`, `CONTRIBUTING.md` | Follow exactly |
| Prior unattended-run precedent | `_bmad-output/implementation-artifacts/sync-m2-agent-rules.md`, `sync-m2-progress.md` | Same operating model as this prompt; skim it for traps already hit in `sync/**` |

Grounding facts you will need:
- `entitlements.rs:70` already defines `HOUSEHOLD_NET_WORTH`.
- `commands/auth.rs:74` holds `COGNITO_SCOPES`.
- `commands/sync.rs` has `sync_enable` / `sync_disable`.
- `sync/registry.rs` classifies every table.
- `datasets.rs` + `models/mod.rs:1483` define `DatasetKind`.
- `db/net_worth.rs` computes net worth.
- Liabilities are account types (`credit_card`, `mortgage`, `personal_loan`, `student_loan`) in `accounts`, not a separate table.
- Assets are `passive_assets`.
- Playwright specs live in `apps/desktop/tests/`.

## 2. Owner pre-flight (assume done; verify, don't block)

The owner should have completed these before starting you. You cannot do them yourself, because local AWS calls are prohibited.

1. Cognito scope `nixus-api/household` added to the `nixus-api` resource server.
2. SSM `SecureString` for the invite-email HMAC key.
3. The `nixus-household` OIDC deploy role applied from `infra/bootstrap/household-oidc-deploy.yaml`, which you write in Story 36.1 following `billing-oidc-deploy.yaml`.
4. Stripe Classic and Advance metadata include `household_net_worth`.

If any of them is missing:
- Still implement everything with fakes and offline tests.
- Wire the CI that will use them.
- Add the item to an **OWNER ACTIONS** list at the top of the ledger.
- Never wait for it. Deploy-dependent gates (the live isolation matrix) are reported in the final report.

## 3. Ledger, specs, sprint tracking

- **Ledger.** Create `_bmad-output/implementation-artifacts/household-progress.md` with these sections:
  - `OWNER ACTIONS`
  - `Story table` (id, status, commit sha)
  - `KNOWN ISSUES`
  - `Decisions & conflicts`

  Append one line per decision: `- [story 36.4] …`. The ledger is the cross-story contract: before each story, `grep` it for earlier lines about the modules you touch.
- **Sprint tracking.** Run the `bmad-sprint-planning` skill once at the start, unattended. Add `epic-36`..`epic-40` and every story key (`36-1-…` style, matching the existing file's conventions) to `_bmad-output/implementation-artifacts/sprint-status.yaml`. Update each story's status as you go. Don't touch other epics' entries.
- **Per-story plan.** Write `_bmad-output/implementation-artifacts/household-story-<id>-spec.md`, at most 60 lines. Cover the plan, the ADs/HDs cited, and the auto-decisions taken. Commit it with the story.

## 4. Orchestration loop

Process stories **strictly in document order**: 36.1 → 36.11 → 37.1 → … → 40.5. Each story depends only on earlier ones.

If your harness supports sub-agents, act as orchestrator and spawn one **BUILDER** per story. Spawn a **REVIEWER** for the high-risk stories listed below, and a **CONSULTANT** after 2 failed attempts. Give each sub-agent this whole prompt plus the story id. Without sub-agents, play the roles yourself, sequentially.

For each story:
1. **Prepare.**
   - Read the story's acceptance criteria and its cited FR/HD/UX-DR.
   - Open its mockup screen(s).
   - `grep` the ledger for related lines.
2. **Build.** Use the `bmad-build` skill with the story text as intent, applying the unattended overrides in §7.
   - Implement every acceptance criterion.
   - Write tests that assert behaviour, one or more per acceptance criterion.
   - For UI stories, compare the result visually against the mockup PNG. Implement with real tokens and the shared UI components (`@nixus/shared`); never paste the mock's CSS values.
3. **Gate.** Run the §6 gates for what you touched and fix failures yourself.
4. **Review.** Do one quick self-review of `git diff`. For the **high-risk stories**, run an adversarial REVIEWER pass first (read-only, correctness only, against the cited HDs/ADs), then fix the must-fix items:
   - **36.4, 36.5:** membership races, isolation.
   - **36.6, 36.7:** sync engine.
   - **37.1, 37.2, 37.5:** removal, local copy, lifecycle.
   - **38.4:** snapshot identity.
   - **39.1, 39.4:** delivery, two-phase move.
5. **Commit and push** per §5. Update the ledger table and `sprint-status.yaml`.
6. **If stuck after 2 attempts:** get CONSULTANT advice, then try once more.
   - If still blocked, mark the story `BLOCKED` with the exact failing command and output line, record the minimum stub later stories need (if any), and continue.
   - Never fake a pass.

**Final gate, after 40.5.** A VALIDATOR, who did not write the code, re-runs every gate in §6 including the full suites. It also checks:
- `gh run list` for the latest runs of `desktop-ci.yml`, `household-ci.yml`, `sync-infra.yml` and `billing-ci.yml`, reading them only; CI is never waited on during stories.
- The FR coverage of the implementation, against the PRD.

Then write the final report (§8).

### Story-specific traps (read before the matching story)

- **36.1:** Supersession notes only add text; never rewrite original lines. `settings.aboutLimitSingleUser` is pinned by `src/locales/__tests__/privacy-claims-i18n.test.ts`; update that test deliberately, never delete it. Write `infra/bootstrap/household-oidc-deploy.yaml` modelled on `billing-oidc-deploy.yaml`, with cfn-lint in CI.
- **36.2:** The contract lives in `packages/shared`. Pushing it triggers web and billing deploys, so follow the `[skip ci]` rule in §5.
- **36.3–36.5 (`apps/api-household`):** Copy the conventions of `apps/api-billing` and `apps/api-account`:
  - single dispatcher;
  - `lib/table.ts` as the sole key composer;
  - allow-list logger plus a "no personal data" test;
  - template tests;
  - `BuildMethod: makefile`;
  - Vitest co-located tests;
  - the `iam-isolation` test pattern.

  STS: 900 s is the minimum `DurationSeconds`. The role trust needs `sts:TagSession`. Write the live isolation script in the style of `infra/sync/live-two-account-test.py` and run it from CI after deploy, never locally.
- **36.6/36.7:** Personal sync behaviour must not change. The existing sync tests and simulator stay green at every commit. The scope source guard is a CI test. Use the sync build cache (§6).
- **36.9:** The switcher is always mounted and calls `household_status`. Before merging, update EVERY existing Playwright spec's Tauri mock (`grep -l "__TAURI_INTERNALS__" apps/desktop/tests`).
- **37.4 (billing):** Additive change in `apps/api-billing` only. Billing must not learn household concepts; follow billing's own runbook-test conventions.
- **38.4:** `db/` stays dataset-unaware. Contributions are passed in by the command only in household scope.
- **39.4:** Never delete personal originals before the ack. Simulator cases for crash-between-phases are mandatory.
- **40.4:** Web Privacy, Terms and pricing copy must NOT reach production before the owner releases the feature. Commit with `[skip ci]` and record an OWNER ACTION: "deploy web copy with the household release".

## 5. Git and CI rules

**Branching.** Work on `master` in `/Users/nbazinet/projects/nixus`. No branches, worktrees or PRs.

**Commits.** One story = one commit (a few if clearly separable): `feat(household): story <id> <short title>`. Use `fix(…)`, `test(…)`, `ci(…)` or `docs(…)` where appropriate.

**Staging and pushing.**
- Stage by explicit path only.
- Before each commit, run `git status --short` and `git diff --cached --stat`.
- Then run `git pull --rebase origin master` and `git push origin master`. Resolve rebase conflicts yourself without discarding others' work.

**Forbidden git commands:** `git add -A`, `git add .`, `git commit -a`, `git clean`, `git stash`, `git reset --hard`, `git checkout -- .`, force-push, amending pushed commits, `--no-verify`.

**Files you didn't create.** Never stage, move, edit or delete them. This includes the owner's untracked files.

**CI side effects of pushing to `master` (know them):**
- `web-ci.yml` deploys the production website. It runs on `apps/web/**`, `packages/shared/**` and `pnpm-lock.yaml`.
- `billing-ci.yml` deploys the billing stack. It runs on `apps/api-billing/**` and `packages/shared/**`.
- `api-bedrock-ci.yml` deploys hosted AI.
- `sync-infra.yml` deploys `nixus-sync` on `infra/sync/**`; that is intended.
- Your new `household-ci.yml` deploys `nixus-household`; that is intended. The stack stays dark until a desktop release ships.

**The `[skip ci]` rule.** A commit touching `packages/shared/**`, `apps/web/**` or `pnpm-lock.yaml` must contain ONLY such files and carry `[skip ci]` in the body. Exception: Story 37.4's `apps/api-billing` change is meant to deploy.

**No releases.** Never bump the app version, tag, dispatch `release.yml`, or publish a release. The owner ships.

## 6. Engineering rules and gates

**Conventions** (`docs/project-context.md`):
- Money is `i64` / `number` cents, and field names end in `_cents`.
- Tauri commands use `#[tauri::command(rename_all = "snake_case")]` → `Result<T, AppError>`, and are registered in `lib.rs`.
- SQL lives only in `db/`; audit-log every mutation.
- New tables go in `WIPE_TABLES` (child-first) when the story says they are wiped.
- Every query key lives in `lib/constants.ts`, and mutations invalidate every affected key.
- Every user-visible string is in EN + FR with parity tests.
- Use `@/` imports; check `@nixus/shared` before creating a component.
- Comments explain WHY only; no `console.log`.

**Code quality:**
- Zero Rust warnings and zero clippy warnings. Zero TypeScript errors or warnings.
- Forbidden: `as any`, `@ts-ignore`, `@ts-expect-error`, empty `catch`, `unwrap`/`panic` in production Rust paths.
- Never delete, skip, weaken or `#[ignore]` a test to get green. Never hard-code values to satisfy a test.

**Safety:**
- NEVER run `aws`, `sam deploy` or any AWS call locally. `sam validate` / `sam build`, `cfn-lint` and offline tests are fine.
- NEVER print, log or commit secrets or tokens.
- NEVER read or modify the owner's real app data (`~/Library/Application Support/org.nixusapp.nixus`, any real dataset). Never launch the real Tauri app against its default data dir. Tests use synthetic data in temp dirs that you delete afterwards.

**Build cache:** `export CARGO_TARGET_DIR=/Users/nbazinet/.cache/nixus-sync-m1/cargo-target` in every shell that runs cargo.

**Per-story gates.** Speed policy: targeted tests while you develop, then each of these once before the commit.
- **Rust** (`apps/desktop/src-tauri`): `cargo clippy --all-targets -- -D warnings` and `cargo test`. The simulator runs at its default seed count inside `cargo test`.
- **Desktop frontend** (only if changed; repo root):
  - `pnpm --filter @nixus/desktop exec tsc --noEmit`
  - the vitest files you touched, plus the locale parity tests
  - `pnpm --filter @nixus/desktop exec playwright test <affected specs>`
- **`apps/api-household`** (and `apps/api-billing` for 37.4): `pnpm --filter <pkg> lint`, `typecheck`, `test`, and `sam:validate`.
- **`packages/shared`:** typecheck of every consumer (desktop, web, api-billing, api-household).
- If a test fails once on contention but passes in isolation, record `- [story N] FLAKE: <test>` and move on.
- Never wait for CI during stories.

**Final gate (VALIDATOR):**
- Everything above, in full: full `cargo test`, full desktop vitest, the full Playwright suite, `pnpm desktop:build`, every api package's full test suite, and `pnpm --filter @nixus/web test`.
- Plus a read-only review of the latest CI runs.
- Plus one manual synthetic walkthrough using the Vite dev server with mocked IPC: create → invite → accept → switch → share toggle → add to household budget → move review → grace banner → leave → copy.

## 7. Unattended `bmad-build` overrides

- Intent = the story's full text from `epics-household.md`, verbatim.
- Every HALT or approval point: auto-approve and note it in the spec file.
- `spec_checkpoint`: write the short plan, self-check it against the cited HDs, and build immediately.
- Run at most one review pass: self-review, plus the REVIEWER for high-risk stories.
- `done_checkpoint`: run the per-story gates (§6).
- Skip any step that opens an editor or GUI, or waits for a human.

## 8. Definition of done and final report

Done means all of the following:
- All 33 stories are `done` in `sprint-status.yaml`, or `BLOCKED` with evidence.
- Every acceptance criterion has a test or a recorded verification.
- The final gate has passed.
- The ledger is complete.
- The working tree holds nothing of yours uncommitted (`git status --porcelain`).

Then write `_bmad-output/implementation-artifacts/household-final-report.md` and end with a short summary (at most 25 lines):

```
RESULT: DONE | PARTIAL (n blocked)
COMMITS: first..last sha on origin/master
STORIES: done x/33 · blocked [ids + one-line reason]
GATES: each final-gate command -> pass/fail (+counts)
CI: latest desktop-ci / household-ci / sync-infra / billing-ci -> status
LIVE ISOLATION MATRIX: pass/fail/not-run (+ why)
OWNER ACTIONS: numbered list (pre-flight leftovers, web copy deploy, Stripe/Cognito checks, desktop release)
DECISIONS: top 5 auto-decisions worth the owner's review
```

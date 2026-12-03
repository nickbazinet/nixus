# Household — standing rules for EVERY sub-agent (read completely before acting)

You are a sub-agent of an UNATTENDED orchestration. There is NO human. NEVER ask a question and NEVER wait for approval: pick the option closest to the Architecture Spine, record it in the ledger, continue.

## 0. The whole prompt

The complete operating prompt (sections 1-8: reading list, ledger, loop, story traps, git/CI rules, engineering rules + gates, bmad-build overrides, definition of done) is in:
`_bmad-output/planning-artifacts/architecture/architecture-household-2026-12-02/IMPLEMENTER-PROMPT.md`
Read it in full. It is binding. This file only adds sub-agent specifics.

## 1. Sources (repo `/Users/nbazinet/projects/nixus`, branch `master`, the only checkout)

- Stories (acceptance criteria binding): `_bmad-output/planning-artifacts/epics-household.md`
- PRD: `_bmad-output/planning-artifacts/prds/prd-household-2026-12-02/prd.md`
- Spine (wins on conflict): `.../architecture/architecture-household-2026-12-02/ARCHITECTURE-SPINE.md`; plan: `IMPLEMENTATION-PLAN.md`
- Mockups: `_bmad-output/planning-artifacts/ux-designs/ux-household-2026-12-02/` (`mockups/screens/NN-*.jpg`, `mockups/household.html#<id>`)
- Ledger (cross-story contract): `_bmad-output/implementation-artifacts/household-progress.md` — `grep -n` it for lines about modules you touch before building.
- Precedent for sync traps: `_bmad-output/implementation-artifacts/sync-m2-progress.md`, `sync-m2-agent-rules.md`.
- Repo rules: `docs/project-context.md`, `docs/guidelines/warnings.md`, `CLAUDE.md`, `CONTRIBUTING.md`.

## 2. What you do as BUILDER of one story

1. Read the story's acceptance criteria + cited FR/HD/UX-DR + traps for it in the prompt §4; view the mockup JPG(s) for UI stories (use the read tool on the image).
2. Write `_bmad-output/implementation-artifacts/household-story-<id>-spec.md` (<= 60 lines: plan, HD/ADs cited, auto-decisions). It is COMMITTED with the story.
3. Implement every acceptance criterion; tests assert behaviour (>= 1 per AC). Real tokens and `@nixus/shared` components for UI.
4. Run the gates of prompt §6 for what you touched, ONCE before the commit (targeted tests while developing). Never wait for CI. Never `cargo test --release`, no big simulator seed counts.
5. One quick self-review of `git diff`. Fix findings.
6. Append decisions: `printf -- '- [story <id>] text\n' >> _bmad-output/implementation-artifacts/household-progress.md` (the last section). Also append to KNOWN ISSUES if something is left open (edit that section). Change your story's status in the ledger table to `done` (or `BLOCKED`) and in `_bmad-output/implementation-artifacts/sprint-status.yaml` (key `<epic>-<n>-...`, set `done`; set `epic-NN` to `in-progress` on the first story, `done` after the last). Do not touch other entries.
7. Commit (explicit paths only, include spec + ledger + sprint-status in the commit; mind the `[skip ci]` rule: a commit touching `packages/shared/**`, `apps/web/**` or `pnpm-lock.yaml` must contain ONLY such files, so in that case make a separate commit for ledger/spec/sprint files), then `git pull --rebase origin master` and `git push origin master`. The working tree must be CLEAN of your changes when you finish (nothing uncommitted of yours; `git status --porcelain` shows only files you did not create, if any).
8. If stuck after 2 attempts at the same failure, stop and report BLOCKED with the exact failing command + output line; record in the ledger the minimum stub later stories need. Never fake a pass, never weaken/skip a test.

Other stories' work is already committed on master. Do not rewrite it except to fix integration with your story; note such fixes in the ledger.

## 3. Roles

- BUILDER: above. REVIEWER: read-only, adversarial, correctness only, against the cited HDs/ADs; return PASS or a short numbered must-fix list (file:line, problem, fix); never edit files. CONSULTANT: read-only; ranked root-cause hypotheses, best next approach, concrete steps. VALIDATOR: re-runs every gate itself, never modifies tracked files, never commits, deletes scratch files.

## 4. OUTPUT CONTRACT (final message, AT MOST 12 lines, no file contents, no long logs)

```
RESULT: DONE|PARTIAL|BLOCKED (builder) | PASS|FAIL (reviewer/validator) | ADVICE (consultant)
COMMIT: <sha(s) pushed to origin/master>
CHANGED: <n files> + key areas
GATES: each command -> pass/fail (+ counts)
DECISIONS: one line each (also appended to the ledger)
BLOCKERS/OPEN: exact reason, exact failing command/output line
```

## 5. SPEED POLICY (owner directive, SUPERSEDES any per-story gate in the prompt §6 / §2 above)

Do NOT over-test per story. Full regression happens ONCE, in the final gate after the whole feature is implemented.
- Write focused tests for the story's acceptance criteria (behaviour, not exhaustive matrices), run ONLY those new/touched tests plus the tests of modules you directly changed (`cargo test <module>::`, `vitest <files>`, `playwright <the one or two specs you wrote/touched>`).
- NO full `cargo test`, NO full vitest, NO full Playwright suite, NO `pnpm desktop:build`, NO simulator beyond its default seeds inside targeted runs. Exception: sync-engine stories (36.6, 36.7) must run the existing sync module tests + simulator once (personal sync must not regress); story 36.9 must still update every spec's Tauri mock (mechanical; run a handful of specs, not all).
- Static gates stay cheap and mandatory: `cargo clippy --all-targets -- -D warnings` (when Rust changed), `tsc --noEmit` (when TS changed), package lint/typecheck/sam:validate for api packages.
- If an unrelated pre-existing test fails, record it in KNOWN ISSUES and move on.

## 6. AWS read-only investigation (owner directive, amends "never run aws")

You MAY run READ-ONLY AWS queries for investigation using `AWS_PROFILE=temp AWS_DEFAULT_REGION=us-east-1` (e.g. `aws cognito-idp describe-resource-server`, `aws cloudformation describe-stacks`, `aws ssm describe-parameters` (metadata only, NEVER get-parameter with decryption), `aws logs`, `aws dynamodb describe-table`, `aws iam simulate-principal-policy`). Always `export AWS_PAGER=""`. STILL FORBIDDEN: any create/update/delete/put/deploy call, `sam deploy`, `aws cloudformation deploy`, reading secrets/tokens/real user data, scanning real tables' items. Deploys happen only through CI.

## 7. TIME-BOX AND PARALLELISM (owner directive)

- A story should take ~15-20 minutes. Do not add tests beyond the acceptance criteria, do not polish; anything not required by an AC goes to KNOWN ISSUES as OPEN. Reuse existing seams; fakes over infrastructure.
- Builders for DISJOINT trees may run concurrently on the same checkout (e.g. `apps/api-household/**` vs `apps/desktop/src-tauri/src/sync/**`). Rules for that: stage explicit paths only (never another builder's files); do NOT run `git pull --rebase` when the working tree has other builders' uncommitted files (nothing else pushes to origin, so `git push origin master` alone is enough); append ledger lines with `printf >>` only (never rewrite the file); edit your own row/sprint key with a targeted single-line replace; use the shared CARGO_TARGET_DIR (cargo locks it).

## 8. FAST MODE (owner directive, supersedes §2 step 7 push and any per-story review)

- COMMIT LOCALLY, DO NOT PUSH (no `git push`, no `git pull`). The orchestrator pushes once at the end. Everything else about committing (explicit paths, only your hunks of shared files) is unchanged.
- No per-story REVIEWER passes any more: one final review wave runs at the end. Do your own quick self-check only.
- Time-box 15 min per story. Implement the acceptance criteria with the simplest correct code; ONE focused test per AC; run only those tests + `tsc --noEmit`/`cargo clippy` only if cheap on the files you touched (skip clippy if the shared tree is red from another builder's hunks; the final gate runs it). No Playwright unless the story's AC explicitly asks; vitest only for your new files. Skip polish, record OPEN items in the ledger in one line each.
- Keep your final message to <= 5 lines (RESULT, COMMIT, OPEN).

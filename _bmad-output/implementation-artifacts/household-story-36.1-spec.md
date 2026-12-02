# Story 36.1 — Record the household scope change and provision prerequisites

**Story:** `_bmad-output/planning-artifacts/epics-household.md` §Story 36.1 · **Cites:** PRD §8, §9, FR-1;
spine HD-3, HD-4, HD-5, HD-9, HD-12, HD-13; IMPLEMENTATION-PLAN Phase 0. No UX screen (no UI in this story).

## Plan (what each acceptance criterion becomes)

**AC1 — supersession notes, no rewrites.** A `> **Supersession note (2026-12-02):**` blockquote added
*after* each cited line, in the precedent shape already used at
`architecture-multi-device-sync-2026-10-13/ARCHITECTURE-SPINE.md:287`. Six places:

| Document | Line | What the note says |
|---|---|---|
| `product-brief-nixus-2026-10-13.md` | 92 | Household is specified now; the personal ledger is still never shared (HD-8) |
| same | 185 | The household item only; mobile companion and advisor access unchanged |
| `_bmad-output/specs/spec-multi-device-sync/SPEC.md` | 71 | Household reuses this engine under `hh/<hid>/`; takes nothing back |
| `ux-designs/ux-nixus-2026-08-01/EXPERIENCE.md` | 39 | "No household sharing" stays true of **local mode**; false for a cloud member |
| same, `.decision-log.md` | Entry 28 | Amendment in Entry 26's shape, incl. the copy consequences (PRD §8) |
| `architecture-user-profile.md` | 88 | Tenancy asymmetry gains a second tenant kind; `db/` stays unaware (HD-1) |
| `architecture-billing-2026-11-18/INVESTIGATION.md` | D5 | Capability consumed; semantics broadened; **wire name unchanged** |

**AC1b — the i18n guard.** `privacy-claims-i18n.test.ts` is updated, not deleted: a new case ties
`settings.aboutLimitSingleUser` to the feature's own copy. While no `household.*` /
`settings.household*` key exists it asserts the claim is present; the moment household copy lands it
asserts the claim is gone. Passes today, fails loudly at the right commit (PRD §8, Story 40.4).

**AC2 — Cognito scope.** `nixus-api/household` appended to `COGNITO_SCOPES`
(`commands/auth.rs`), plus `HOUSEHOLD_SCOPE`. Three tests: exact-string, membership of the requested
set, byte-exact whole set. The resource-server side is an owner action (§1.1 of the new runbook).

**AC3 — Stripe.** `docs/runbooks/billing-operations.md` §3 gains "Verifying a capability a release
depends on": a read-only `GET /plans` check (no credential, no Stripe key) that fails on any paid
Price missing `household_net_worth`, why the live catalog and not the committed fixture is the
authority, and the Dashboard-only fix. Cannot be *run* from here (no AWS/Stripe) → owner action.

**AC4 — AWS prerequisites.** `infra/bootstrap/household-oidc-deploy.yaml` modelled on
`billing-oidc-deploy.yaml`, lint-gated by a new `.github/workflows/household-ci.yml` (cfn-lint,
pinned, verify-only). `docs/runbooks/household-operations.md` skeleton documents the SSM
`SecureString`, the bootstrap apply, and the Phase 0 table; later sections are marked TO BE WRITTEN
with the story that writes them.

## Auto-decisions (unattended; HALTs auto-approved)

1. **`HOUSEHOLD_SCOPE` is not added to `REQUIRED_RESOURCE_SCOPES`.** Doing so would report every
   session issued before the scope existed as stale and force a sign-in for a feature the user may
   never use. Classification stays at the household call sites (HD-4, Story 36.3). Tested.
2. **`household-ci.yml` is created now, verify-only.** The trap requires cfn-lint in CI and I push
   straight to `master`, so the bootstrap path is in the `push` trigger too; the file documents that
   36.3 must move it out when the deploy job lands (billing-ci's reason).
3. **The bootstrap denies S3 object access by `NotResource`** instead of naming the sync bucket: a
   Deny built from a bucket name goes inert on a rename. Residual exposure (the role can still
   update `HouseholdMemberRole`'s trust) is stated in the template, bounded by HD-13.
4. **`ApplicationRolePrefix=Household` is a parameter**, so the IAM grant reaches
   `nixus-household-Household*` and never `nixus-household-github-deploy`. 36.3's template must name
   its roles accordingly — recorded in the ledger.
5. **The billing-runbook edit is a `###` subsection of §3, not a new `## 15.`**: `billing-runbook.test.ts`
   asserts "fifteen numbered top-level sections" and slices sections by heading pairs.
6. **The billing runbook commits separately and is pushed on its own with `[skip ci]`.** That path is
   in `billing-ci.yml`'s `push` trigger, and GitHub evaluates path filters over every commit in a
   push — so a doc-only change would otherwise redeploy production billing.

## Gates run

`cargo clippy --all-targets -- -D warnings` · `cargo test` · `pnpm --filter @nixus/desktop exec tsc --noEmit` ·
desktop vitest (`privacy-claims-i18n`, locale parity) · `pnpm --filter @nixus/api-billing test` ·
`cfn-lint` (pinned 1.57.*) on the new bootstrap template.

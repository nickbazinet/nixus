# Story 40.5 — Release gates and beta rollout (builder spec)

HD-13, NFR-1/NFR-2/NFR-6. Offline-possible half only; the live half is OWNER ACTIONS.

## Plan

1. **Audit desktop CI against HD-13** and close the gaps without weakening anything.
2. **Write the missing journey specs** (`apps/desktop/tests/household-journey.spec.ts`).
3. **Runbook**: `docs/runbooks/household-operations.md` §9 "Release gate checklist".

## What the audit found

| HD-13 gate | State before | Action |
|---|---|---|
| Household-scope simulator (`sync::sim::the_household_scope_converges_…`, incl. 39.1/39.4 cases) | ran by `cargo test` on macOS always; Windows only when `src/sync|db`, migrations or deps moved — a `src/household/**` change skipped it there | `scripts/desktop-ci-changes.sh`: `sync` now also matches `${crate}src/household/` |
| Lifecycle tests | `household-ci.yml` → "Unit and infrastructure contract tests" | already covered (no change) |
| Per-scope registry classification + `sync/**` scope source guard | `cargo test` on both platforms, every Rust change | already covered |
| Locale parity (`src/locales/__tests__/household-i18n.test.ts`) | `desktop-ci.yml` → `Frontend` → vitest | already covered |
| Accessibility specs (UX-DR25) + full Playwright suite | **ran nowhere in CI** — `apps/desktop` had no `test:e2e` script and `desktop-ci.yml` had no Playwright job | new `e2e` job (ubuntu, Chromium, whole suite by name, report artifact on failure) + `test:e2e` script |

The new job is gated on the existing `frontend` classifier (anything under
`apps/desktop/` outside the crate, `packages/shared/**`, workspace manifests), and runs the
suite **unfiltered** on purpose: a path filter is how a journey spec gets skipped by the change
that breaks it.

## Journey specs (AC 2's Playwright list)

`household-journey.spec.ts`, one mock whose writes really move state, 5 short journeys:

1. create → invite → accept — **two mocked states** (the inviter, then the invitee with the
   invitation pending), since one process cannot be two people.
2. share toggle → move review dialog (FR-17, FR-29/FR-30), asserting nothing is published by
   reading the review.
3. assign: expense row → add-to-household dialog → confirm (FR-24, same-name chip).
4. grace banner, lapsed **and** partner (FR-41, both audiences, mutually exclusive).
5. leave → departure notice → the copy becomes the open profile (HD-10).

Patterns and command shapes reused verbatim from `household-settings`, `household-grace`,
`household-leave`, `household-shared-items` and `expenses` specs (there is no shared mock module
in this tree; the per-spec `setupMock` is the convention).

## Auto-decisions

- Playwright job is **Linux-only, dev-server-based**: the specs mock Tauri IPC in the page, so
  they assert nothing platform-specific and need no Rust build.
- `sync` classifier widened rather than adding a separate household classifier: the simulator and
  the latency gate are exactly the surfaces household code can move.
- Runbook renumbering: the old §9 closing table became §10.

## Not possible offline → OWNER ACTIONS (ledger)

Live isolation matrix run, one-week cost measurement (NFR-6), billing-event live proof, and the
Cognito scope / SSM key / OIDC role / production secrets. The runbook section carries the empty
run-record tables and the exact procedures so each is a transcription, not a design task.

Recorded state (read-only `aws cloudformation list-stacks`, profile `temp`): `nixus-household` is
**absent** — `nixus-billing`, `nixus-account`, `nixus-sync`, `nixus-bedrock-api` exist. So no live
gate can have run yet.

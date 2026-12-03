# Story 37.6 — Read-only grace experience on the desktop (FR-41, UX-DR23, UX-DR25, HD-9)

## Plan

1. **Status carries the grace facts.** `household::state::HouseholdState` gains `grace_ends_at` and
   `partner: PartnerStanding { display_name, status, grace_ends_at }`, both `#[serde(default)]`
   (an older file must not become an unparsable cache). Filled in `from_membership`, so every
   `/me`, create, accept and rename answer refreshes them. `HouseholdStatus` surfaces `access`,
   `grace_ends_at` and `partner`. Still a disk read, still offline (NFR-8).
2. **Read-only is one question.** `useHouseholdViewOnly()` = the household dataset is the OPEN one
   AND `read_only`. `ViewOnlyGate` wraps any affordance: `inert` + `aria-disabled` + a lock + the
   tooltip "View only until you renew", and a NO-OP otherwise (no element in the tree).
3. **Applied at shared seams, not page bodies** (38.3 owns Accounts/Assets): `PageHeader`'s
   `actions` (every surface's primary write affordance — add transactions, new account, add asset,
   new project), `InlineEditText`/`InlineEditMoney` (every budget target, category name, balance
   and amount), `ProjectRowMenu`'s trigger (project row actions).
4. **The two banners**, in one always-mounted shell component (`HouseholdGraceBanner`, above the
   surface, below the destination strip): the lapsed member's caution banner (`role="status"`,
   exact UTC-day deadline, `Renew plan` → the existing `open_billing_portal`, `What happens?` →
   explainer dialog) and the partner's dismissible glass info banner, which carries no reason
   because the status carries none.
5. **Regain without a restart.** New `household_recheck_access` command: a no-op unless this
   computer's dataset is read-only; otherwise `forget()` the held brokered session,
   re-`POST /credentials`, `record_brokered_access` (which flips `ActiveDataset.read_only` and
   emits `household:status`). The frontend calls it on window focus and every 120 s **only** while
   read-only.

## HDs / ADs / ledger lines honoured

- **HD-9**: the dataset mode comes from the brokered session's access level and nothing else;
  36.7's `write` guard is the authority, this story is the honesty layer on top of it.
- **36.5's order of refusal** is untouched; an elapsed grace still answers `not_member`, and the
  re-check routes `ended_membership()` into HD-10's `note_not_member` exactly as `connect` does.
- **37.5's rule** ("the event is a trigger, not data") is not violated: nothing here reads
  entitlement payloads; the answer always comes from `/credentials`.
- **36.6's margin** (80 % of the session lifetime) is unchanged; the re-check is the one caller
  that deliberately drops the held session.

## Auto-decisions (unattended)

1. **The deadline is rendered on the UTC calendar day** (`formatHouseholdDeadline`). The service
   enforces a UTC instant; local formatting shows a day early for every member west of Greenwich,
   which would understate the seven-day week.
2. **Gender-neutral partner copy** ("They can view…"), unlike the mockup's "She": the roster holds
   a display name only, so guessing a pronoun is worse than neutral prose.
3. **The lapsed banner is NOT dismissible** (the partner's is). It is the only statement of why
   the ledger stopped accepting changes, and the member has one week to act on it.
4. **`lapsed` beats `partner`** when both members are in grace: the member's own week is the one
   they can act on, and two banners would bury it.
5. **The gate is a wrapper, not a prop.** Threading `disabled` through a dozen pre-household
   surfaces is a dozen chances to miss one; a wrapper at an existing seam lets one place decide.
6. **No new always-mounted invoke.** `household_recheck_access` fires only when the cached status
   already says read-only, so every existing Playwright mock stays complete (36.9's 39-file edit
   is not repeated).

## Tests

- `src-tauri`: `household::state` (deadline recorded, replaced by a later answer, partner carries
  no reason, an old file still reads); `household::credentials` — the regain, with the fake broker:
  read-only session → `forget()` → `read_write` inside the refresh margin → recorded mode flips
  back to `ReadOnly::No`.
- vitest `components/household/__tests__/HouseholdGrace.test.tsx` (9): both banners, the portal
  link-out, the explainer, no disclosure, the dismissal, the gate on/off, the inline-edit lock,
  and "no re-check while writable".
- Playwright `tests/household-grace.spec.ts` (3): lapsed member on Budget, partner on Today,
  renewal on focus.

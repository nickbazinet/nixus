# Story 40.1 — Household Today (FR-14, UX-DR13, mockup `01-hh-today`)

## Plan

1. **Feed query (Rust, `db::household`)** — `household_feed(conn, since, my_sub, limit)` folds 36.11's
   `sync_roster::row_attribution` over an allow-list of four tables (`expenses`, `accounts`,
   `passive_assets`, `project_contributions`), keeps only rows whose newest field state is
   attributed to a member that is **not** this computer's, and turns each into a sentence's parts
   (entity, category, amount, `from_member_sub`, relative time). Newest first, at most 10.
2. **The mark** — `config` key `household_last_viewed_at` in the HOUSEHOLD dataset, written by
   `household_cache_summary` (which the swap already calls while the shared ledger is still open,
   i.e. exactly when the member leaves household view). `LocalOnly` in both scopes.
3. **Command** — `household_today_feed` in `commands::household_ledger` answers
   `{ since, my_sub, entries }`; empty outside household view.
4. **Surface** — `components/household/HouseholdToday.tsx`, chosen by `routes/index.tsx`
   (`inHousehold ? <HouseholdToday/> : <PersonalToday/>`): three `MetricTile`s (household net worth
   + month delta, budget left, shared projects), the "What changed since you last looked" card and
   the "Who brings what" split bar + legend, plus the `Household settings` button.
5. **Tests** — one Rust test for the feed query (`db::household`), three vitest cases
   (stats/split/CTA, feed sentences + `From <Name>` chip, empty state) and one i18n copy claim.

## HDs / ADs / ledger contracts honoured

- **36.11 (attribution seam)**: the feed resolves install → member through
  `db::sync_roster::row_attribution` and the stored roster map; "is this me" is decided on
  `member_sub`, never on the install. Display names come from `household_me` on the surface — this
  answer names nobody (HD-6, display only).
- **AD-6 / FR-14**: the only rows reachable are rows of the OPEN household dataset, so the feed
  structurally cannot read the partner's personal ledger.
- **38.4**: the split bar's figures are `splitHouseholdNetWorth` (Joint = total − Σ members), so the
  legend sums to the stat above it by construction.
- **39.1/39.2**: `expenses.from_member_sub` is what renders `From <Name>`.
- **AD-3 / HD-7**: the mark is written through `write_uncaptured` with a `CAPTURE-SANCTIONED`
  marker; the key is in `config::LOCAL_ONLY_KEYS` and outside the household allow-list, so it
  travels in neither scope (the write-site budget total is unchanged).

## Auto-decisions (unattended)

- **Mark location = household-dataset `config` key**, not 38.5's summary file: the feed compares it
  against `sync_field_state.updated_at`, so it must be SQLite's own `datetime('now')` in the same
  file — a string comparison rather than a parse, and it can never describe another household.
- **A first visit has no floor**: with no mark recorded, the feed answers the ten most recent
  partner changes (and the empty state reads `Nothing new yet.` instead of naming a time). Showing
  nothing on a first open would be a worse answer than catching the member up.
- **`added` vs `updated`** is derived from the row's own `created_at` against the floor: nothing
  created before the member last looked can have been *added* since.
- **An unattributable change is omitted**, not rendered as "somebody": the whole line is
  "<Name> did X", so there is no sentence without a name (a name the roster has not yet delivered
  falls back to `household.todayFeedSomeone`, which only a missing roster can produce).
- **The roster is read by this surface directly** (`useHouseholdMe`), not through
  `useHouseholdContributions().nameOf`: that one asks for the roster only once a shared ITEM exists,
  and the feed must name an author in a household where nobody shares anything.
- **`PersonalToday` is the old dashboard, unchanged**, extracted so neither surface pays for the
  other's reads; the personal body's `inHousehold` guards are left in place (now provably false, and
  harmless) rather than widening this diff.
- **Deviations from the mockup**, deliberate, time-boxed: the budget caption says
  "of $X budgeted" without the "29 days left" half (the days-left arithmetic already lives in
  `BudgetRemainingCard` and re-deriving it here would be a second authority); the header's greeting
  stays the surface's standard `Today` title + subtitle rather than "Good morning, <Name>"; the feed
  shows no member monogram (40.2's recorded avatar-chip gap), and no "From you" row — the AC
  restricts the feed to changes whose author is not me.

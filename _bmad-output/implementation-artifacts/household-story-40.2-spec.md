# Story 40.2 — Shared savings projects (FR-11, UX-DR11)

## Plan

Projects is already a household surface (`householdDestinations()` keeps `/wealth/projects`,
`isHouseholdHiddenRoute("/wealth/projects")` is false — pinned by `householdScope.test.ts`, now
also by an explicit case). So the story is three small claims, not a rewrite:

1. **The card keeps everything it has** (cards, priority ordering, suggested monthly split) and
   gains two rows from mockup `05-hh-projects`: "Set aside in <joint account>" and
   "Last added <Name> · $X · <date>". One new component,
   `components/household/HouseholdProjectRows.tsx`, rendered inside `ProjectRow`'s existing `<dl>`
   and MOUNTED ONLY in household view (`useInHouseholdView`), so a personal ledger starts none of
   the queries behind it. Both rows are drawn from `project_contributions`: only a contribution
   knows which joint account holds the money and which member added it.
2. **Attribution reuses 36.11's seam** — `project_contributions` joins
   `commands::household_ledger::ATTRIBUTED_TABLES` (Rust) and `ATTRIBUTED_TABLES` (TS), and the
   name comes from `useRowAuthor`. "By you" stays a FRONTEND decision (36.11's rule), and a change
   the roster cannot name omits the name rather than guessing: the row still says how much and when.
3. **The pickers need no scoping change and the test says why**: `ProjectContributionForm` reads
   `get_accounts`, which answers for the ACTIVE dataset, with no argument through which another
   ledger could be named; `ProjectForm` has no account picker at all. The test asserts the form
   issues `get_accounts` and NEVER `list_datasets` / `select_dataset` / `open_dataset` /
   `get_active_profile`. Budget-category ↔ project links are untouched (`useProjectBudgetActions`,
   `budget_categories.project_id`), so they behave as in personal by construction.
4. **Concurrent priority reorder = field-level LWW, no dialog**: nothing to implement, so the
   claim is pinned where it actually lives — `projects` is `Synced` and `projects.priority` is
   `Lww` in BOTH `ScopedRegistry::PERSONAL` and `::HOUSEHOLD`, so two reorders merge on
   `(hlc, install)` and the engine has no path that parks a message about them. A Rust unit test in
   `commands::household_ledger`, not a second two-replica overlay harness: `tests_household_overlay`
   is held by another builder and 36.11 already proved per-field merge end to end there.

## Auto-decisions (unattended, rules §3)

- A goal nobody has funded renders NEITHER row (no em-dash placeholder): "set aside in" has no
  answer before the first contribution.
- A goal funded from several joint accounts is named by its COUNT
  (`projects.setAsideInAccounts`) — a card has no room for a list, and naming only the newest
  account would be wrong about where the rest of the money is.
- "Last added" takes the NEWEST contribution by `date`, with the row id breaking a same-day tie.
- Keys live under `projects.*` (`setAsideIn`, `setAsideInAccounts`, `lastAdded`, `lastAddedYou`),
  not `household.*`: they are rows of the Projects surface, and `household-i18n.test.ts`'s
  declared-set assertion (owned by two other in-flight stories) stays untouched.
- No member AVATAR in the row (the mockup draws a monogram beside the name): `RowAttributionNote`
  and every other 36.11 cue are text, and the time-box ruled. OPEN in the ledger.

## Gates

`cargo test --lib commands::household_ledger` 2, `cargo clippy --all-targets -- -D warnings` clean,
`cargo fmt`; vitest `HouseholdProjects.test.tsx` 5 new + `householdScope` + `src/locales` 795;
`tsc --noEmit` clean. Per FAST MODE: no full suite, no Playwright.

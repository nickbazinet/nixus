# Story 38.5 — Household summary on my personal Today (FR-37, UX-DR14)

Mockup: `07-p-today`. Builder spec, committed with the story.

## Plan

1. `household::summary` — the cached figures as a JSON file at the GLOBAL root
   (`household-summary.json`), beside `household-state.json` and `household-sent-invites.json`.
2. `commands::household_summary` — `household_cache_summary` (takes the glance while the shared
   ledger is open) and `household_summary` (answers the cache, no dataset, no network).
3. `useSwitchContext` calls `household_cache_summary` BEFORE `select_dataset`: that is the swap,
   and after it the household's balances are unreachable (AD-6).
4. `HouseholdSummaryCard` on personal Today (`routes/index.tsx`, after row 1) + `useHouseholdSummary`.
5. EN/FR copy, parity-tested; vitest for the three card states; Rust test for the cache write.

## Auto-decisions (unattended; rules §3)

- **The cache is a global FILE, not a `LocalOnly` personal table.** The AC named a table; the brief
  allowed the cheapest classified-safe option and asked for the decision to be recorded. A personal
  row would have to be written by the swap, which runs while the HOUSEHOLD dataset is the open one —
  so it needs either a second connection to an inactive dataset (against AD-6) or a staging file
  plus an ingest on the next personal activation, i.e. the staging file anyway. A file that is part
  of no dataset cannot travel at all: no registry classification, no `sync_uuid` row, no migration,
  no `WIPE_TABLES` entry — which is the property `LocalOnly` was asked for, obtained by
  construction. 36.10's `household-sent-invites.json` is the precedent.
- **The wipe is a READ-TIME check, not a sixth delete call site.** `summary::load` serves the file
  only while `household::state` still reports the SAME household and `may_open()`, so a departure or
  a removal makes the cache inert without touching `commands/household.rs` (held dirty by another
  builder). `clear(root, sub)` exists and refuses to delete another subject's file.
- **`partner_changed` is a marker comparison, and absent beats wrong.** The cache records
  `head_seen` = the household dataset's `sync_applied_vector` for every install EXCEPT this one
  (the member's own segments are already in the figures). `record_head` writes `partner_head`
  without moving `as_of` or either figure — a head poll learns that something changed, never what.
  OPEN: nothing POLLS in personal view (FR-36 keeps the household's sync to household view, and a
  brokered HEAD request per Today render is not a cheap poll), so the line only renders once a
  poller calls `record_head`. See the ledger line.
- **The partner's name comes from `household_status`' cached `partner`, not from `household_me`:**
  the card must render on the first frame with no network call, and the name carried IN the cache
  (the one the figures were taken with) wins over a newer one.
- **The member's own avatar is the header's own resolution** (`get_active_profile` →
  `useUserAvatar`), with the household's name as the monogram fallback. Deviation from the mockup's
  `N` for a profile with no picture and no display name on this surface; the partner's `É` is real.

## Gates

`cargo test household::summary` 4; `cargo check --lib` + `cargo clippy --lib` clean; `tsc --noEmit`
clean for these files; vitest `HouseholdSummaryCard` 5, `household-i18n` 227. No migration, no
`WIPE_TABLES` change. Two new commands, neither always-mounted (the card's query is `enabled` only
for a member in personal view), so no Playwright mock audit.

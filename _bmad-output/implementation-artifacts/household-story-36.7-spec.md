# Story 36.7 — Household-scope merge rules, attribution and read-only guard

HD-6, HD-7, HD-9 (FR-13, FR-14, FR-16, FR-23, NFR-2). All four acceptance criteria implemented.

## Plan, as built

1. **Registry overlay as a VALUE in `sync/scope.rs`** (HD-2's fourth item, the rule 36.6 recorded):
   `ScopedRegistry { overrides, config_keys }` with `PERSONAL` (no overrides, AD-5's deny-list) and
   `HOUSEHOLD` (`HOUSEHOLD_TABLE_OVERRIDES` + `ConfigKeyPolicy::OnlyAllowed`). `SyncScope::registry()`
   is the only `match` on a scope variant; every consumer holds the value.
   Overrides: `chat_conversations`, `chat_messages` → `LocalOnly`; `household_contribution_cache` →
   `LocalOnly` (table lands in 38.3, entry is pending until then); `net_worth_snapshots` → `Natural`.
   `home_widgets` and everything else keep the base classification.
2. **Consumer wired today:** `sync::capture` (`Capture::for_scope_registry`) resolves its table shapes
   through the scope's registry, so a `LocalOnly`-in-household table gets no shape and no message can be
   built for it. `db::config::set` asks `capture::config_key_travels` instead of the constant, so a key
   outside the allow-list gains no `sync_uuid` row either (`db/` stays dataset-unaware — it asks capture).
3. **Per-scope classification tests** (`sync/tests_household_scope.rs`): every live table classified in
   both scopes, every live FK edge classified in both scopes **plus** the per-scope consistency rule
   (a travelling child may not point at a non-travelling parent), and a non-vacuity test that the
   pending-override set is exactly the one documented entry.
4. **Roster (HD-6):** `scope::RosterEntry { install, member_sub }`; `segment::Roster` gained an
   `install -> member_sub` map, emitted as a `members` object ONLY when non-empty (an account roster's
   bytes are unchanged), `join_roster_as` writes the scope's entry, `retaining` keeps attribution through
   AD-13's prune. `SyncScope::attributed_member(&Roster, install)` is the display-only resolution.
5. **Read-only guard (HD-9):** `ActiveDataset::read_only: ReadOnly::{No, Household}`, checked at the top
   of `write` before the connection, the transaction or the capture guard — so a refused write runs no
   closure and buffers nothing. Returns `AppError::Household { code: "household_read_only" }`.
6. **Simulator (NFR-2):** `runner::run_household` = the same real pipeline with `ScopedRegistry::HOUSEHOLD`;
   the new case runs 4 pinned seeds at 4 replicas (`household_member_of` = 2 members × 2 installs) and
   asserts the existing convergence properties plus non-vacuity of duplicated/reordered segments and
   concurrent delete-and-edit. In the default `cargo test`.

## Auto-decisions (unattended)

- **Allow-list = `["onboarding_completed"]`.** The only `config` key today that is a fact about the shared
  dataset rather than about a person or a computer. Default deny is the mechanism; the list is deliberately
  short and the test pins it so a key is added with a reason or not at all. The allow-list is INTERSECTED
  with AD-5's deny-list, so a credential-state key can never travel even if allow-listed.
- **`household_contribution_cache` is declared but pending.** The table does not exist yet, and the
  classification tests fail both ways; `pending_overrides()` reports it and a test asserts the set is
  exactly that one entry and that the table is still absent. 38.3 moves it into `registry::TABLES`.
- **`net_worth_snapshots` identity** = `identity::net_worth_snapshot(snapshot_date)` (UUIDv5, length-prefixed,
  frozen value pinned byte-for-byte). Binding happens at the insert site in household scope (AD-2) — Story
  38.4's call site. A test proves the write FAILS loudly today if the binding is forgotten, instead of minting
  a surrogate that would double the household's net worth.
- **Attribution overwrite, not merge:** an entry is written by the computer it describes, so a later claim for
  the same install replaces the earlier one (sign-out/sign-in on one machine).
- **`member_sub` is validated** (<= 64 chars, alphanumeric + `-_.:`), because the roster JSON is formatted by
  hand and a quote from the wire would corrupt the object for every member. Invalid entries are dropped, the
  way a malformed install id already is.
- **`write_uncaptured` is NOT blocked.** HD-9 names `ActiveDataset::write`; the uncaptured path is the
  restore/wipe/local-copy internals (37.2 must write to convert a read-only household into a local copy).
  Recorded in the ledger.
- Personal sync: `ScopedRegistry::PERSONAL` is the base registry with no overrides and no behaviour change;
  `cargo test sync::` 609 pass (was 593 at 36.6), both simulator engines green.

## Gates

`cargo test sync::` 609 passed / 0 failed / 4 pre-existing ignored (includes both convergence simulators and
the new household case). `cargo clippy --all-targets -- -D warnings` clean. `cargo fmt`. No full `cargo test`
(speed policy), no frontend change, no migration, no new Tauri command.

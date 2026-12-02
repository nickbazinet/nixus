# Story 37.2 — Keep a private copy when I leave or am removed

Cited: FR-39, FR-40, HD-10, UX-DR24; sync AD-9 (guarded file swap), AD-15 (sync state in the
dataset DB; clearing it IS the unlink), AD-4 (a copied file gets a new install id), AD-16.
Rust only (`apps/desktop/src-tauri/**`). No locale key: every new string is either a Rust
`AppError` message (existing precedent) or the generated profile label, like `"Local Profile n"`.

## The one idea

The conversion is a **durable marker plus an ordering**, not a transaction. `household-departure.json`
at the global root is written FIRST and kept until the member has read the notice; the order is
**copy → register → activate → delete the original**. The copy is therefore a complete, registered,
openable profile before the household dataset stops being one, so no crash can produce zero copies,
and a household dataset is the only one that ever existed, so none can produce two.

## What was built

- `household::lifecycle` (`Departure`, `DepartureNotice`, `Step`, `DepartureHost`):
  `record_departure` → `convert_to_private_copy` / `convert_up_to(.., last)`. Every step is
  idempotent by re-derivation from the marker plus the registry; `ensure_copy` consults the
  REGISTRY first (`household_copy_entry_for`, keyed on `linked_from`), so a run that died after the
  registry write but before the marker update adopts its own copy and never touches the source.
  No copy AND no original is reported as an error, never completed.
- `datasets::copy_household_to_local_dataset_at` — a `Local` entry with `household_copy: true`,
  `cognito_sub: None`, `linked_from: <household dataset>`; the seed copies `nixus.db`, re-mints the
  install identity (AD-4) and empties every `sync_` table of `WIPE_TABLES` (AD-15, derived not
  restated). `delete_household_dataset_at` — a second deleter, household kinds only, refuses the
  OPEN dataset, idempotent. `Dataset.household_copy` (`#[serde(default)]`) is the picker's badge.
- Commands `household_leave`, `household_remove_member`, `household_dismiss_departure` (registered
  in `lib.rs`), audit actions `left` / `removed_member`, `household:status` carrying the notice.
  `HouseholdStatus.departure` reads the marker, so a conversion finished at launch still produces
  the notice. Client `Route::Leave` (POST) and `Route::RemoveMember` (DELETE, validated segment).
- Triggers: a voluntary leave; `/me` answering `membership: null` or `not_member` (36.3's two
  shapes); `/credentials` answering `not_member` via `ScopeCredentialError::ended_membership` →
  `note_not_member`. `spawn_departure_recovery` from `lib.rs` `.setup()` finishes an interrupted one.

## Auto-decisions

1. **The marker is also the notice.** One file, two jobs: `completed: false` means work is owed,
   `true` means only the member's acknowledgement is. Alternative (an event alone) loses the notice
   when the conversion completes at launch before any surface is mounted.
2. **`household_remove_member` converts nothing locally.** The remaining member keeps the household;
   the departed member's copy is made on THEIR computer by their next `not_member` (HD-10).
3. **The status is marked `removed` before the first file is touched**, so a relaunch mid-conversion
   cannot reopen the shared ledger and capture an edit that could never publish.
4. **`household_read_only` is not a departure.** Only `not_member` is — converting on HD-9's grace
   refusal would take a lapsed member's household away a week early.
5. **The membership cache is cleared LAST**, after the original is gone: until then the `removed`
   status is the only thing refusing the household dataset.
6. **A second deleter** rather than widening `delete_dataset_at`, whose "no cloud profile here"
   refusal is the picker's rule and must stay.
7. The label is bounded by `MAX_DATASET_LABEL_CHARS`; the date wins and the household name is
   truncated, because the date is what identifies the copy a year later.

## Gates

`cargo test household::` (81), `datasets::` (109), `commands::household` (15), `sync::scope` (16),
`commands::datasets` (18), `sync::tests_scope_guard` (3), `sync::household_host` (2);
`cargo clippy --all-targets -- -D warnings`; `cargo fmt --check`. All pass.

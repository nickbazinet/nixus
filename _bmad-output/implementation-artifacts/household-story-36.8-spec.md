# Story 36.8 — Create, join and discover a household on the desktop

Plan, cited architecture, and the auto-decisions taken (unattended; rules §5 speed, §7 time-box).

## Cited

FR-3 (form a household, sync precondition, starting budget), FR-5 (accept/decline), FR-9 (which
personal-only operations have no household meaning), FR-10 (second computer, no prompt), FR-15
(copy carries the plan, not the spending), NFR-8 (a household outage never blocks launch or the
personal ledger). HD-1 (a household is a DATASET), HD-2 (one engine, two mailboxes), HD-4
(desktop commands), HD-9 (read-only grace is a dataset mode), HD-10 (a removed member keeps a
local copy), HD-12 (one client file, one error envelope), AD-3/AD-6 (registry is the sole source
of truth; one open dataset).

## Plan

1. `DatasetKind::Household { household_id }` — additive; serializes as
   `{"household":{"household_id":…}}`, a shape no shipped build can produce, so a downgrade SKIPS
   the entry instead of starting account sync for it. `household_id` lives IN the kind: it is the
   only thing that says which mailbox the dataset syncs against.
2. `datasets::find_or_create_household_dataset_at` keyed on `(household_id, cognito_sub)` under
   `REGISTRY_LOCK`, so interactive accept and sign-in discovery cannot mint two datasets for one
   mailbox. Returns `created`, which is what decides whether to bootstrap.
3. `household::state` — the on-disk cache of what this computer last knew (household, member
   status, brokered access level, dataset id). It exists ONLY because of NFR-8: every launch-path
   question has to be answerable with no network call. It is never an authority; `/credentials` is.
4. `authorize_selection`: a household opens for its own subject whose membership is not `removed`.
   `grace` opens (FR-41) and the dataset is read-only (HD-9). Nothing known locally still opens —
   the service is the only authority on membership, and refusing would lock a member out after a
   reinstall.
5. FR-9 refusals through ONE guard (`refuse_on_household` / `refuse_on_active_household`):
   danger-zone wipe, backup import, dataset copy. Backup EXPORT is deliberately unguarded.
6. Six commands in `commands/household.rs`, registered in `lib.rs`, each
   `#[tauri::command(rename_all = "snake_case")] -> Result<T, AppError>`, each emitting
   `household:status`. `household_create` runs `creation_preflight` BEFORE any request.
7. `household::lifecycle` owns the ORDER, the idempotence and the background scheduling of the
   first snapshot / bootstrap behind a `HouseholdTransfer` trait, tested with fakes.
8. `client.rs` gains `/me`, `POST /`, `/invites`, `DELETE /invites/{id}`, accept and decline, with
   per-route methods and a validated invite path segment.

## Auto-decisions (no human; spine-closest option taken)

- **`household_requires_sync` is checked before the entitlement.** "Turn sync on" is something the
  member can do on this computer now; "upgrade your plan" is a different errand, and sending them
  to pay when sync was the real problem is the worse failure.
- **`recoverable` for both desktop codes is the contract's** (`is_recoverable` → only
  `rate_limited`). The first draft asserted `household_requires_sync` was recoverable; the contract
  won and the test now pins the contract's value.
- **Accept seeds nothing** (`StartingBudget::Empty`): the household already has a budget and it
  arrives with the snapshot. Seeding would add a second set of groups nobody asked for.
- **`copy_mine` is NOT the template export path.** That path nulls every target by construction
  (FR96); "copy mine" is the one case where the targets are what the member asked to bring. New
  `db/household_seed.rs`, `db/`-shaped: it knows nothing about households. Savings-project lines
  are skipped (their project does not exist here).
- **A roster that does not name the caller is cached as `removed`** — refuses locally, leaves the
  broker to state what is true.
- **`is_signed_in` now admits a household dataset.** It is the single definition of "this dataset's
  own account is the one signed in", and a household dataset records an account.
- **`lifecycle::production_transfer` returns `None` until 36.9.** A stub answering `Ok(())` would
  record the work as DONE and a household's first snapshot would never upload. See OPEN in ledger.

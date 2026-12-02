# Story 36.8 (engine half) — the household `SyncHost` and the first transfers

Closes 36.8's OPEN ledger item: `lifecycle::production_transfer` returned `None`, so a household's
first snapshot was never uploaded, an accepted invite was never bootstrapped, and no household
dataset ever synced. Spine: HD-1 (the shared ledger is a dataset that syncs), HD-2 (one engine, two
kinds of mailbox), HD-3 (brokered 900 s session), HD-6 (roster attribution), HD-7 (registry
overlay), HD-9 (read-only grace), HD-10 (a removed member gets no engine).

## Plan, as built

1. **`sync/household_host.rs`** — `HouseholdDatasetHost: SyncHost`. The SAME actor, four different
   values: the store (`S3ObjectStore::for_brokered`, the broker's bucket/region/`hh/<hid>/`
   prefix), the pin (`AccountPin::new("hh/<hid>", "household:<hid>")` via
   `SyncScope::owner_claim`), the classification (`ScopedRegistry::HOUSEHOLD`), and the roster
   entry (`SyncScope::roster_entry`, carrying `member_sub`). `HouseholdLink` is its own
   `DatasetLink` (always linked) — `DatasetKind::is_cloud_linked` stays `false` for a household
   dataset, because that impl answers the ACCOUNT question and a `true` there would hand the
   household dataset an identity-pool vend for the member's own prefix.
2. **`HouseholdSlot`** — AD-9's file swap for a dataset that is usually NOT the open one: it
   closes `DbState`'s connection and republishes only when `is_active`, else it drops the proved
   connection (`backup::UnopenedDataset`'s rule). A bootstrap running during discovery must not
   point the UI at the household file.
3. **`connect()`** — `ensure_install` → gate (`MULTI_DEVICE_SYNC`, the member's own capability) →
   brokered session → `record_brokered_access` (HD-9's update half, the only place the access level
   is known) → prefix re-check → `pins.store(pin)` (AD-7: a dataset bound to one household can
   never write into another's). A broker answering for another household surfaces as
   `AuthError::PinMismatch` → `account_mismatch` → freeze, exactly like the account path.
4. **`manager.rs`** — `SyncHost::roster_entry` (default = bare, so an account roster's bytes are
   unchanged) and `join_roster_as` at the one call site. `segment::join_roster` is gone; its only
   caller was the manager.
5. **`commands/sync.rs`** — `start_actor` is generic over the host; the household mailbox is asked
   about first (the account host answers `Ok(None)` for a household dataset, which would otherwise
   read as "cannot sync"). Activating a household dataset therefore starts household sync and
   switching away stops it through the existing `stop` in `select_dataset_now`.
6. **`production_transfer`** — real. Both pieces of work are ONE engine operation: `join_at`
   derives `FirstEnable` (claim `owner`, publish the first snapshot) or `Restore` (download
   `snap/LATEST`, replay the tail) from the prefix itself. `Work` is the occasion, not the
   instruction. It uses the RUNNING actor when the dataset is already active (an accepted invite
   is selected right after the join), else spawns a standalone one, enables it and stops it.
   `HouseholdTransfer` is now async so "schedule and return" holds all the way down.
7. **`sync/tests_household_overlay.rs`** — the vacuous-coverage fix, on the RECEIVING side: two
   household computers, real captured writes, real framed segments, real apply. Chat never ships
   and never arrives (and still does between one person's own computers), only
   `onboarding_completed` arrives, and two members' net worth for one date converges on one row
   with both agreeing on the total.
8. **Flake fix** — `the_compiled_in_base_url_is_the_production_household_stage` now holds
   `credentials::test_keyring_guard()`, the same process-wide guard the loopback-stub tests hold
   while `NIXUS_TEST_HOUSEHOLD_API_BASE_URL` is set.

## Auto-decisions (unattended, rules §5)

- **The gate stays `AccountEntitlement`/`MULTI_DEVICE_SYNC`.** Household sync runs on the member's
  own sync capability; `household_create` already refuses `household_requires_sync` before the
  household exists, and `HOUSEHOLD_NET_WORTH` is checked there too. A household-specific capability
  source would be a second opinion on the same question.
- **`wipe_local` is refused, not performed.** FR-9 refuses "delete everything" on a household
  dataset, so nothing in this product writes a `wipe` marker into a household prefix. Answering
  `StateUnavailable` retries rather than erasing a shared ledger on the strength of a marker that
  cannot exist.
- **A `removed` membership gets no host at all** (HD-10): `for_dataset` answers `None`, so there is
  no actor, no broker call and no refusal loop while 37.2 offers the local copy.
- **`member_sub` comes from the dataset registry entry**, not from the live session: the dataset
  records the account it was made for, so a host is never built with another person's token.

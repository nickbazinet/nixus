# Story 38.1 — Choose which personal accounts and assets to share

FR-17, UX-DR5, UX-DR7, HD-7 (registry overlay), HD-8 (share flags are a synced LWW column).
Mockup: `08-p-accounts` (row menu with inline toggle + helper, `Shared with household` badge).

## Plan

1. **Migration 043** — `share_with_household INTEGER NOT NULL DEFAULT 0` on `accounts` and
   `passive_assets`. `DEFAULT 0` is the privacy claim: forming a household can never retroactively
   publish an item. No new table, so `WIPE_TABLES` is unchanged. Liabilities need no column of
   their own (they are account types).
2. **Registry (HD-7)** — `column("accounts"|"passive_assets", "share_with_household", Lww)` in the
   BASE table of facts, which is what both scopes read; `sync/tests_household_scope.rs` asserts the
   kind is `Lww` in PERSONAL *and* HOUSEHOLD, and `registry.rs`'s own coverage test fails on an
   unclassified live column. No household override: it is a preference about one person's own item,
   so nothing differs per scope, and a scope that merged it differently would make the member's own
   two computers disagree about which decision is the latest.
3. **Models / db / commands** — `share_with_household: bool` on `Account` and `PassiveAsset`;
   `db::account::set_share_with_household` / `db::asset::set_share_with_household` as the only
   statements that move it, `updated_at` deliberately untouched; two new commands
   (`set_account_share_with_household`, `set_asset_share_with_household`) registered in `lib.rs`,
   each writing one audit entry with the FLAG as old/new value, and none at all when the toggle
   decided nothing.
4. **UI (personal view, members only)** — `useCanShareWithHousehold()` = member && !inHousehold;
   `ShareWithHouseholdToggle` (row + inline switch + helper) mounted through `ShareAccountToggle` /
   `ShareAssetToggle` in both row menus and both edit forms; `SharedWithHouseholdChip` (brand-soft,
   house glyph) beside the name in the account, compact-asset and asset-card layouts;
   `WhatYouShareCard` mounted on Settings › Household.
5. **Copy** — seven `household.share*` / `household.whatYouShare*` keys in EN + FR, declared in
   `household-i18n.test.ts`'s `SHARING_KEYS` with copy claims (what is disclosed, view-only).

## Auto-decisions (unattended; no HALT, spec self-approved)

- **A dedicated command, not a widened `update_account`.** The AC requires "only
  `share_with_household` changes"; the update path writes four columns and bumps `updated_at`, so
  one Save for both would make that claim false. The edit form's toggle therefore saves on its own
  rather than with the form.
- **`updated_at` is not bumped.** It is the "this balance was believed on" signal the stale badge
  reads; a privacy decision is not a new reading of the balance.
- **An idempotent toggle writes nothing.** Re-asserting the current value returns the row, captures
  no message and records no audit entry — the log is a record of decisions, not of clicks.
- **No new query key.** The mutation invalidates `accounts` / `assets` only: sharing moves no money,
  so no net-worth or financial-health key is stale because of it (FR-21).
- **The partner's name comes from `household_me`**, fetched only for a member and only from the
  mounted control (a row menu / edit form mounts on open). `null` is a first-class answer with its
  own copy (`shareHelperGeneric`): the roster is a network read, the partner may not have accepted,
  and naming the wrong person on a privacy control is worse than naming nobody.
- **The toggle is a plain row, not a `DropdownMenuItem`.** A menu item closes the menu on click,
  which would make "did that work?" unanswerable right where consent is being given.
- **`WhatYouShareCard` renders nothing in household view**, because it reads the OPEN ledger's
  accounts and assets — in the household those are not the member's own items.

## Tests

- Rust: `db/tests_migration_043.rs` (pre-existing rows unshared incl. a liability, new rows
  unshared, `NOT NULL`, bool round trip); `commands/account.rs` + `commands/asset.rs` inline tests
  (audit entry written, old/new are the flag, no balance in the entry, nothing else in the row
  moved — compared as the serialized row minus the flag, so a later field is covered too);
  `sync/tests_household_scope.rs` (Lww in both scopes); `sync/tests_capture.rs` updated to expect
  the new captured field.
- Frontend: `components/household/__tests__/ShareWithHousehold.test.tsx` (named vs generic helper,
  invisible to a non-member, invisible in household view, the invoke payload is exactly the flag,
  the chip's copy, the Settings card's rows and its empty state) + the i18n parity/claims tests.

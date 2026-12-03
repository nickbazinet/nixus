# Story 36.11 — Existing money pages work as the joint ledger

FR-11, FR-13, FR-14, FR-44 · UX-DR4, UX-DR8, UX-DR12 · HD-2, HD-6, HD-7, HD-9 · mockups `02-hh-accounts`, `03-hh-assets`, `06-hh-budget`

## Plan

1. **Attribution, stored (HD-6).** The roster is a REMOTE object parsed only inside the sync
   actor's `PullCursor`, and a row cue has to render offline (NFR-3). `sync/manager.rs` writes the
   `install -> member_sub` map down after every `poll_roster`, through new
   `db::sync_roster::record_roster_members`. Scope-free: the map is EMPTY in account scope by
   construction (`SyncScope::roster_entry` records no `member_sub` there), and an empty map writes
   nothing — so no file outside `scope.rs` names a scope.
2. **Read.** `db::sync_roster::row_attribution(conn, table)` joins `sync_uuid` × `sync_field_state`
   and resolves the install of the newest field (`db::sync_capture::latest_install`, which owns the
   packed-map format) through the stored map. `commands::household_ledger::household_row_attribution`
   exposes it over an ALLOW-LIST of the five money surfaces' tables.
3. **UI.** `hooks/useRowAttribution.ts` (one query per table, one IPC call per list) +
   `components/household/RowAttributionNote.tsx` → "Updated 2 hours ago by Émilie" / "by you",
   wired into AccountRow, AssetRow, ExpenseList, IncomeEntryList, IncomeSourceRow and
   RecurringTemplateList. Renders NOTHING outside household view and nothing for a row it cannot
   attribute.
4. **Accounts in household view.** Stat cards Joint accounts / Joint debts (Cash and Investments
   hidden — a joint ledger does not split one person's money), primary action "Add a joint
   account", no Import. Shared sections are 38.3's.
5. **Budget in household view.** Subtitle "Joint spending plus anything one of you added from a
   personal card", Add-transactions menu loses the statement-import item.
6. **In-page Import CTAs** hidden in household view on Today (×2), Transactions, Budget, Accounts
   (closes 36.9's open item). The hidden-route ones (Insights, Where-to-put-your-money) need
   nothing: their whole surface is already unreachable.
7. **36.9's two other open items closed:** `get_active_profile` resolves the subject for a
   household dataset too, so `is_signed_in` is true in household view; the second header avatar is
   the PARTNER from the `household_me` roster, with the household name as fallback.
8. **FR-13** proved by a Rust integration test on the household overlay harness (two household
   replicas, the wire held while one is "offline").

## Auto-decisions (unattended; no HALT, spec self-approved)

- **The map lives in `config`, not in a new table.** A migration would have cost a registry
  classification, a `WIPE_TABLES` line, a schema bump and a migration-number race with the two
  concurrent builders, for a value one row holds. The key is in `config::LOCAL_ONLY_KEYS` and
  outside HD-7's allow-list, so it cannot travel in either scope, and `snapshot_strip` already
  empties it from a household snapshot. `db/sync_roster.rs` joins `SANCTIONED_PREFIXES` with the
  same justification `db/sync_segment.rs` carries: sync-path bookkeeping on the actor's own
  connection.
- **One command per TABLE, not per row**, and the time comes from `sync_field_state.updated_at`
  rather than each table's own `updated_at`: the cue is about the last CHANGE, and `accounts`'
  `updated_at` is deliberately not bumped by a share toggle (38.1).
- **"by you" is decided in the frontend**, by comparing the `member_sub` with `household_me`'s own
  — not by the install id. A member's SECOND computer is still them, and an install comparison
  would attribute their own laptop's edit to their partner.
- **FR-44 beats the mockup note on "paste".** `06-hh-budget`'s note says the menu keeps "manual
  entry and paste", but paste IS statement import here (`UploadZone`'s window paste handler sends
  a screenshot to Bedrock), and FR-44/FR-12 hide statement import in household view. The menu
  therefore keeps manual entry and the recurring backfill — the two entries that create a
  transaction locally — and nothing new was invented.
- **Only two stat cards in household view**, matching `02-hh-accounts`; the mockup's "Shared by
  members" / "Shared debts" pair is Epic 38.3's and is not stubbed here.

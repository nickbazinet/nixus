# Story 39.4 — Move an account or asset into the household with its history

HD-8 (two-phase move), FR-29..FR-32, UX-DR21, mockup `15-move-review`. Builds on 39.1's
envelope/outbox/ingest, 39.2's link table, 38.1's share flags, 31-5's project-funding block.

## Plan

1. `db/household_move.rs` — the PERSONAL side: `item_facts`, `counts`, `category_use`,
   `transfer_partners`, `children` (every moved row with its own source uuid), and the phase-2
   `delete_moved_item` (captured deletes, restorable 30 days). Plus the HOUSEHOLD side upserts
   (`upsert_moved_account|asset|income_entry|recurring_*|stock_holding`, `ensure_category`), each
   addressed by its derived identity so a double ingest writes one row.
2. `household/move_item.rs` — `review()` (counts, category mapping with `Same name` /
   `New in <household>`, net-worth delta, transfer conversion), `start()` (bundle + CHUNKED
   `move_bundle` enqueue + `household_links` row = the `Moving…` chip, ONE transaction),
   `complete_acked_moves()` (phase 2: only when EVERY chunk of that move is acked).
3. `household/ingest.rs` — `apply_move_bundle` fills 39.1's deferred `handle: None`.
4. `commands/household_move.rs` — `household_move_review`, `household_move_item`,
   `household_moving_items`, `household_completed_moves`.
5. `household/publisher.rs` — one line in the `MyLedger` arm after the drain: phase 2.
6. Frontend — `MoveToHouseholdDialog`, `MovingChip`, row-menu items on `AccountRow`/`AssetRow`,
   `useHouseholdMove.ts`, EN+FR keys.
7. `sync/tests_household_move.rs` — the four harness cases at quiescence.

## Auto-decisions (no human to ask; recorded in the ledger)

- **4 MiB cap (39.1's open question): CHUNKED, with a manifest in every chunk.** A per-kind cap
  cannot be applied where the cap lives (`put_immutable`/`get` see a KEY; the kind is inside the
  payload), and raising it for everything would widen the bounded decoder for all three kinds.
  Chunking composes with HD-8 instead of fighting it: every chunk is an ordinary `move_bundle`
  under the existing cap, every row in it is identified by UUIDv5(member_sub, source uuid, kind),
  so chunks apply idempotently in any order and a partially-delivered move is a partial household
  copy with the personal originals still intact — a temporary duplicate, never a loss. The sender
  deletes nothing until EVERY chunk of that `move_id` is acked.
- **The `Moving…` marker is a `household_links` row** (`source_kind` = `account`/`asset`), not a
  new table: no migration 047, and the chip is already `Synced` + `Natural` per 39.2, so the
  member's two computers agree on which item is in flight. `category_name` carries the item's
  DISPLAY NAME (the toast's text must survive the originals' deletion); recorded, because the
  column's 39.2 meaning is narrower.
- **Linked stock holdings of an ACCOUNT do not move**; a holding belongs to a `passive_assets` row
  which is an item in its own right and has its own `Move to household…`. An ASSET's one holding
  moves with it (the `holdings` tile).
- **Converted transfers (FR-31):** `account_transfers` rows are NEVER deleted — both ends are
  `ON DELETE SET NULL`, so the personal history line survives with one end blank — and the
  household gets the real entry: money that LEFT the moved account becomes a household expense,
  money that ARRIVED becomes a household income entry. `recurring_transfer_templates` CASCADE with
  the account, so each is carried as a converted recurring household expense/income.
- **Move mirrors 31-5's delete block**: `projects_db::get_project_names_funded_by_account` is the
  same predicate, in the command AND in `review()` (so the menu can disable with the reason).
- Edits made to the personal originals after bundling are discarded: the bundle holds what the
  action produced (39.1's rule for the outbox object), and the chip's tooltip says so.

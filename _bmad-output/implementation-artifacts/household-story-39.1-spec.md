# Story 39.1 — Deliver personal items into the household reliably

Cited: FR-27, FR-32, NFR-2, HD-8 (outbox/ingest/ack/30-day deletion), HD-3 (`inbox/<sub>/` single
writer, `acks/*` shared), HD-7 (per-scope classification), sync AD-2 (natural-key identity mapped
at explicit insert sites), AD-3 (one transaction holds rows + messages), AD-14 (the transport is
nameable only inside `sync/`), AD-16 (fixed labels, never prose).

## Plan

1. **Migration 045** — `household_outbox` (LocalOnly, personal dataset), `household_ingest_log`
   (Synced + Natural, household dataset, with `acked_at` added by the review fix),
   `expenses.from_member_sub` (additive, nullable).
2. **`household/inbox.rs`** — the FROZEN v1 envelope (`sync::object::ObjectHeader` + zstd JSON),
   the key composers (`inbox/<sub>/<seq>`, `acks/<sub>/<seq>`), the `seq` rule and the
   `DeliveryStore` port (list/get/put_immutable/delete). Golden byte-layout tests.
3. **`household/outbox.rs`** — `enqueue` takes the caller's `&Connection`, so the row is written in
   the user action's own transaction; `drain` uploads each pending row with `If-None-Match: *`,
   marks sent only on success, collects acks, and deletes inbox + ack objects 30 days after the ack.
4. **`household/ingest.rs`** — a dispatcher: one handler per `client::INBOX_MESSAGE_KINDS`, a
   generic idempotent apply (already-applied check, tombstone guard, derived identity, ack write).
   `assign_upsert`/`assign_remove` are implemented here; `move_bundle` is registered and DEFERS.
5. **`sync/household_host.rs`** — `BrokeredDeliveryStore`, the single implementation of the port.
6. **`household/publisher.rs`** — one loop already runs per 5 s; it now also drains the outbox when
   the member's own profile is open and ingests when the household dataset is open.
7. **`sync/tests_household_delivery.rs`** — two household computers through the REAL pipeline
   (captured write → `segment::cut` → `apply`) for the double-ingest, duplicate and reorder cases.

## Auto-decisions (unattended, rules §5)

- **Identity derivation is over the TARGET kind, not the message kind.** `assign_upsert` and
  `assign_remove` must address the SAME row, so the UUIDv5 material is
  `(member_sub, source_uuid, "assigned_expense")`. Each handler declares its target kind.
- **Tombstone semantics.** `household_ingest_log` records every applied message with the row
  identity it addressed. A remove is applied even when no row exists, and an upsert whose `seq` is
  BELOW an applied remove's `seq` for the same identity is skipped (and acked, so it is not
  retried forever). A later re-add (higher `seq`) applies normally.
- **`seq` = `{unix_millis:013}-{install8}-{ordinal:04}`**, fixed width so lexicographic order is
  time order; the install segment makes a member's two computers unable to collide, the ordinal
  makes two messages in one millisecond on one computer unable to. Accepted bound: ordering across
  the member's own two computers is their clocks' (the same bound AD-4 already lives with).
- **An unresolvable household category DEFERS** (no apply, no ack, object untouched): the household
  budget converges through sync, so "not here yet" must wait rather than invent a category or drop
  the expense. 39.2 owns the picker that makes this rare.
- **`move_bundle` is registered and defers to 39.4.** Its body is not fixed by any story yet;
  applying a guess would write wrong rows, and acking it would let the sender delete the object.
- **No audit row from ingest.** `db/` writes none (audit is the command layer's), and a row written
  once per ingesting computer would duplicate in a log that travels.
- **The ack lives under the SENDER's sub** (`acks/<sub>/<seq>`), which is what the template already
  grants every member (verified: `WriteTheSharedAreasOfTheTaggedHousehold` lists `acks/*`, and
  `WriteOnlyThisMembersProjectionAndInbox` covers `inbox/<own sub>/*` for the write AND the 30-day
  delete). **No template change was needed for HD-8.**
- **Integration fix in 38.2's publisher (data visibility):** `ActivePersonalItems` answered an
  EMPTY shared-item list whenever the active dataset was not the member's own profile, so opening
  the household view for 30 s published an empty projection and blanked the partner's view. The
  port now answers `Option` — `None` means "not readable now" → `NotPublishing` — and one test
  pins it. One helper (`active_role`) now answers "which dataset is open" for all three jobs.

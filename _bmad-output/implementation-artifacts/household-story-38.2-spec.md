# Story 38.2 — Publish my shared items to the household

FR-19, FR-20, FR-36 · HD-8 (publish, never replicate), HD-3 (brokered, single-writer `members/<sub>/`), HD-9 (grace is read-only) · NFR-3, NFR-8 · AD-6/AD-8/AD-14 (object port, header, gate boundary)

## Plan

1. `db/household.rs` (SQL only) — `shared_items(conn)`: both local tables where `share_with_household = 1`, joined to `sync_uuid`, ordered by kind then identity.
2. `household/projection.rs` — format v1 bytes: `sync::object::ObjectHeader` + zstd(JSON of the contract's `HouseholdProjectionV1`), `key_for(sub)`, `identity_hash`, `decode`. GOLDEN tests freeze the payload JSON byte for byte, the 46-byte header field by field, and the identity hash of a known projection.
3. `household/publisher.rs` — `Publisher<C>` (injectable `Clock`): recompute → hash → debounce 30 s → CAS. Ports: `SharedItems` (rows) and `ProjectionStore` (read/create/swap).
4. `sync/household_host.rs` (+88 lines) — `brokered_projection_store` + `BrokeredProjectionStore`, the one `ProjectionStore` impl, built from the brokered session.
5. `lib.rs` — one line: `household::publisher::spawn(&app_handle)` beside `spawn_departure_recovery`.

## Auto-decisions (unattended; no HALT, all goals kept)

- **Rederivation, not notification.** Every poll (5 s) rereads the shared rows and hashes them, instead of nudges wired into N write sites. A balance update, a rename, the share toggle and `updated_at` all come out of one read, so no write site can forget to publish and FR-20's "absent from the next projection" is free.
- **Two hashes.** The header's `content_sha256` stays the payload's own (AD-8, so corruption is detectable); the publisher compares an **identity hash** taken over the projection *without* `generated_at`. Without that exclusion every recompute would look like a change and the member's two computers could never agree that there is nothing to publish.
- **`source_uuid` is the row's `sync_uuid`.** A local rowid differs between the member's own computers, so a projection keyed on it would make the two publishers disagree. A row with no identity yet is left out, not published under an invented one.
- **Debounce measured from the FIRST unpublished change**, not reset by later ones: a resetting debounce never publishes while a member keeps editing, and the AC promises *within* 30 s.
- **CAS:** `If-None-Match: *` for the first publish, `If-Match` after. A lost condition re-reads; equal identity hash ⇒ `AlreadyConverged` and no write; different ⇒ swap against the new token (3 attempts, then the next poll).
- **An empty projection is published only if an object exists.** Absence already says "I share nothing" (38.3 reads a missing projection as no contribution); unsharing the last item still rewrites the object, which is what FR-20 needs.
- **`ProjectionStore` is a port in `household/`, implemented inside `sync/`.** AD-14's guard (`no_module_outside_sync_can_name_the_transport`) is honoured unweakened. The impl is deliberately **not** behind `GatedStore`: for this path the authority is stronger and server-side — `/credentials` refuses without `household_net_worth` + an `active` membership, and the session policy is what permits the write — and the gate's byte budget has nothing to measure (a few hundred bytes that replace themselves).
- **No publishing** when there is no household, the cached status is not `active`, or the brokered access is `read_only` (grace). Two independent refusals; a never-brokered `access` is not one, because the broker is the authority.
- **Never an error.** `poll` returns an `Outcome`; a store fault, a refused broker or a failed local read defers to the next poll (NFR-3/NFR-8). A failed local read never publishes an empty projection.
- **The loop is app-lifecycle, not view.** It reads the ACTIVE dataset and only when that is the member's own cloud-linked profile — the honest extent of what can be read without a second connection to an unopened dataset file. Nothing is missed: a personal item cannot change while the personal ledger is closed, and the first poll after switching back publishes.
- Brokered sessions are held once per process (`Arc<HouseholdCredentials>` in Tauri state) so polls coalesce on 36.6's 720 s refresh margin instead of brokering per poll.

## Tests (≥ 1 per AC)

`household::projection` 11 (3 golden + round-trip + empty + the two hash claims + 3 refusals + key/kinds) · `household::publisher` 9 (debounce+publish+no-upload-when-unchanged, unshare→empty, shares-nothing-publishes-nothing, two computers converge, lost CAS with newer data, unreachable store defers then publishes, failed local read keeps the old object, restart uploads nothing, the publish policy table) · `db::household` 3 (only shared+identified rows, unshare removes, order follows the identity).

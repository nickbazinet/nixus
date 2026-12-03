# Story 38.3 — See what my partner shares, view-only

FR-18, FR-20, FR-36 · HD-7, HD-8 · UX-DR6, UX-DR8, UX-DR9 · mockups `02-hh-accounts`, `03-hh-assets`

## Plan

1. **Table.** Migration `044_household_contribution_cache.sql`: one row per cached projection item,
   `UNIQUE(member_sub, source_uuid)`, the contract's item columns verbatim plus `as_of` (the owner's
   stamp) and `fetched_at` (bookkeeping, never displayed). Classified `LocalOnly` in
   `registry::TABLES` **and** kept in `HOUSEHOLD_TABLE_OVERRIDES` (that list is what a household
   snapshot empties). Added to `WIPE_TABLES`. 36.7's `PENDING_TABLES` pin is now empty, as its own
   message instructed.
2. **SQL (`db/household.rs`).** `replace_member_contributions` (delete-then-insert per member, which
   is FR-20), `purge_members_not_in` (empty list purges nothing), `cached_contributions`.
3. **Fetch (`household/contributions.rs`).** `ProjectionSource` port (read only), `fetch` per member
   through `projection::decode`, `store` into the cache. Three answers: decoded (replaces, even when
   empty), missing (no contribution), unreadable/unreachable (cache untouched).
4. **Transport.** `sync::household_host::brokered_projection_source` + `impl ProjectionSource for
   BrokeredProjectionStore`; AD-14 keeps the transport inside `sync/`.
5. **Commands.** `household_contributions` (local, offline) and `household_contributions_refresh`
   (fetch → cache → purge → answer). Both answer `{ member_sub, items }`.
6. **UI.** `lib/householdContributions.ts` (grouping + sums), `components/household/
   SharedContributionGroups.tsx` (`SharedAccountsGroup`, `SharedAssetsGroup`, `SharedMemberSplit`),
   wired into `wealth.accounts.tsx` (groups + Shared by members / Shared debts cards) and
   `wealth.assets.tsx` (groups + `By type | By who` `PillTabs` on the donut). 17 keys, EN + FR.

## Auto-decisions (unattended, per the standing rules)

- **"Shared by you" is the member's own published projection, fetched back** from
  `members/<own sub>/shared` and cached like a partner's. The household dataset cannot read the
  personal DB (AD-6: one open dataset), so this is the only honest source — and it means the member
  sees exactly what their partner sees.
- **The caller's own `member_sub` comes from the command**, read off the open dataset's registry
  entry, not from the roster: `household_me` is a network read and the "is this mine?" question must
  be right offline. The roster still supplies the display NAMES only.
- **Per-cycle refresh is driven by the surface**, through the `sync:applied` event, rather than by a
  hook inside the sync actor's cycle. FR-36 keeps the household's own sync to the time this view is
  open, so the two have the same lifetime, and the actor's cycle brokers no second kind of request.
  (Also avoids a concurrent edit of `sync/manager.rs`.)
- **A read-only (grace) session still gets a projection source.** HD-9 removes the ability to write,
  not to read; the publisher's store keeps refusing read-only sessions.
- **Writes go through `write_uncaptured`**: the table is `LocalOnly` in both scopes so there is
  nothing to capture, and a grace member's dataset refuses `write` by design (HD-9).
- **A projection labelled with another `member_sub` than the key it came from is refused**
  (`member_mismatch`), never relabelled. Single-writer prefixes (HD-3) make it impossible without a
  defect, and mislabelling whose money this is would be the one unacceptable error here.
- **Stock holdings are dropped from the shared asset groups** (`item_type == "stock"`): the holding
  sits inside an account whose balance is what its owner shares, so itemizing it would expose their
  book line by line and count the money twice (the AC's own rule).
- **`household.accountsSubtitle` now states both halves** ("plus accounts each of you chose to
  share"), which is what `02-hh-accounts` says now that the groups exist.
- **Two integration fixes to committed work**, both recorded in the ledger: `sync::registry`'s
  `LOCAL_ONLY_KEYS.len()` assertion still said 6 after 36.11 added the roster key (now 7, with the
  reason named), and `db::danger_zone`'s wipe seed needed a row for the new table.

## Not done (OPEN, recorded in the ledger)

- No net-worth arithmetic: 38.4 owns the household total and the contribution sum.
- `BrokeredProjectionStore`'s `ProjectionSource` impl has no test of its own (S3 needs a bucket);
  the port is fully covered by fakes, the adapter is 5 delegating lines.

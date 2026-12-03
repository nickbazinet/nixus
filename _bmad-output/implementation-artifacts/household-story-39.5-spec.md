# Story 39.5 — "Is this the same account?" for the partner (FR-33, UX-DR22, mockup `16-duplicate`)

## The shape of the problem

One dataset is open at a time (AD-6), so the household Accounts surface CANNOT read the member's
personal accounts — and the whole question ("is this moved-in account the one I track myself?")
needs both sides at once. 38.5 solved the mirror of this for the glance; this is the same trick in
the other direction.

## Plan

1. **`household/duplicates.rs`** — one global, non-dataset file `household-duplicate-candidates.json`
   beside `household-state.json` (38.5's reasoning verbatim: no registry classification, no
   `sync_uuid`, no migration, no `WIPE_TABLES` entry — it CANNOT travel, which is the `LocalOnly`
   the AC asks for). It holds:
   - `accounts`: the candidate list `(uuid, name, institution, account_type, balance_cents)` taken
     from the PERSONAL dataset by the swap, BEFORE `select_dataset`.
   - `decisions`: one record per `(household_identity, personal_identity)` pair with a verdict
     (`yes` / `no` / `later`), the launch `session` a `later` belongs to, `applied`, and a
     `blocked_reason`.
   - The MATCHER (pure): same institution and same type AND (similar name — normalized containment
     or Levenshtein ≤ 2 — OR equal `balance_cents`).
   - `load` refuses to serve a cache whose household/`member_sub` this computer no longer knows
     (38.5's read-time inertness), so a removed member is never prompted about a departed household.
2. **`commands/household_duplicates.rs`** — four commands:
   - `household_cache_personal_accounts`: no-op unless the open dataset is the member's OWN
     cloud-linked personal profile (so `useSwitchContext` stays one unconditional call, as with
     `household_cache_summary`), swallowed on failure.
   - `household_duplicate_prompts`: household view only. Household `accounts` × roster attribution
     (36.11's `sync_roster::row_attribution`, the same map that draws "Moved in by <Name>") filtered
     to rows the PARTNER wrote, matched against the cache, minus every decided pair. Done in Rust so
     the matcher has one home and one test suite.
   - `household_resolve_duplicate(household_identity, personal_identity, verdict)`.
   - the blocked notices ride along on `household_duplicate_prompts`' answer.
3. **Applying a `Yes` needs the personal dataset**, so it runs where 39.4's phase 2 runs: the
   publisher loop's `MyLedger` arm, under 39.1's `still_the_same_dataset` guard. It (a) merges the
   synced decisions INTO the file, (b) writes each decision as a `household_links` row
   (`source_kind = "duplicate_decision"` — 39.2's table is `Synced` + `Natural` in the personal
   dataset and `LocalOnly` in the household overlay, so the decision reaches the member's OTHER
   computer and the household never sees it: the simplest synced marker available, as the story
   asks), and (c) for a `yes`, deletes the personal account through `ActiveDataset::write` — an
   ordinary captured delete, restorable 30 days — after re-running 31-5's project-funding guard and
   recording its message as `blocked_reason` instead of deleting when it fires.
4. Callout `DuplicateAccountCallout` (glass `Card`, mockup `16-duplicate`) on `wealth.accounts`,
   above the stat cards: title, the fact line naming both accounts, the three actions and the
   30-day undo footnote. EN + FR, declared as `DUPLICATE_KEYS` in `household-i18n.test.ts`.

## Auto-decisions (unattended, recorded in the ledger)

- **A `later` is scoped to a LAUNCH**, not to a view visit: a per-process `session` id in the file.
  "Next session" in the AC can only mean a restart — suppressing until the next navigation would
  make "Decide later" indistinguishable from dismissing nothing.
- **The decision is recorded in the global file first and synced on the next personal activation.**
  A synced marker is not writable from household view at all (AD-6), so the file is the only place
  a decision taken in household view can land; the `household_links` row is written in the same
  transaction as the delete it explains.
- **A blocked delete stays PENDING** (not `applied`), so deleting the blocking contributions makes
  the next cycle succeed with no second decision from the member. Its message is surfaced on the
  callout instead of the prompt.
- Prompts are capped at the three newest matches, and one personal account can be claimed by only
  one household account per render — a cache with ten lookalikes must not become ten callouts.

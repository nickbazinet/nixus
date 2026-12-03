# Story 39.2 — Add a personal expense to the household budget

FR-24, FR-25, FR-26, FR-27, UX-DR20, spine HD-8. Mockup `09-p-transactions`.

## Plan

1. **Migration 046** — `household_links` in the PERSONAL dataset: `(household_id, member_sub,
   source_identity, source_kind, household_identity, category_name, category_identity)`,
   `UNIQUE (household_id, source_kind, source_identity)`. `Synced` + `Natural`
   (`identity::household_link`) in the base registry, `LocalOnly` in the household overlay,
   `WIPE_TABLES` + the danger-zone seed row.
2. **`household/assign.rs`** — assign / unassign / forget_link / reenqueue_after_edit. Each is ONE
   transaction: `outbox::enqueue` (39.1) + the link row, so a committed action can never be missing
   its message. The identity is 39.1's `household_delivered_row(member_sub, expense uuid,
   "assigned_expense")`, so the first assignment, every edit and the removal address one household
   row and both members' computers derive it identically.
3. **`household/categories.rs`** — the last-known household categories, cached as a file at the
   global root and refreshed from `household::publisher`'s cycle while the household view is open.
4. **`commands/household_budget.rs`** — 5 commands (categories, assigned list, assign, remove,
   delete-with-choice). Active member, personal view only.
5. **Edit hook** — `commands::expense::update_expense` re-enqueues inside the same write.
6. **Frontend** — `useHouseholdBudget.ts`, `AddToHouseholdBudgetDialog`, `InHouseholdBudgetChip`,
   and ExpenseList's row menu + bulk action + two-way delete prompt. EN+FR with parity.

## Auto-decisions (unattended, rules §3)

- **The household category is the LINK's, not the expense's.** The member chose it against the
  household budget, so re-categorizing my own expense does not move the shared copy, and
  re-categorizing in the household never touches my row (FR-25). An edit carries the stored
  category forward.
- **`expenses` has no `notes` column**, so the AC's "notes" is vacuous here: the re-enqueue covers
  merchant, amount and date, which is every editable fact the copy is made of.
- **The link row's PRESENCE is the link.** No `status` column: a removal deletes it (a captured
  delete, restorable 30 days) and the removal HISTORY that stops a late message from resurrecting a
  copy is `household_ingest_log`'s, on the household side (39.1).
- **The category cache is a FILE, not a config key.** A key in the household dataset is unreadable
  exactly when the dialog needs it, and a `LocalOnly` key in the personal dataset would have to be
  written while that dataset is closed. The refresh runs where the household IS open.
- **`grace` may not assign**: HD-9 brokers a read-only session, so the message could never be
  published. The command refuses `household_read_only`.
- **Household copies cannot trigger personal changes** by construction: nothing in household scope
  writes a link, and the overlay keeps the table local — so the edit hook is a no-op there.
- **Delete-with-choice is ONE command**, not an unassign followed by a delete: the alternative order
  can delete the original and then fail to tell the household, leaving a copy nothing can remove.

## 39.1 review fixes (separate commit, same session)

1. `publisher.rs`: the delivery jobs now carry the dataset id the role was decided from and refuse
   (`still_the_same_dataset`) per operation — a switch during the awaits used to write delivered
   household rows into the personal ledger and ack the message.
2. `household_ingest_log.acked_at` (folded into the unreleased migration 045, Lww): a failed ack is
   retried on a later cycle without re-reading or re-applying the message.
3. `MAX_INBOX_OBJECT_BYTES` / `MAX_INBOX_PAYLOAD_BYTES`: the delivery store caps both directions
   and `decode` decompresses through a bounded reader (delivery is not behind `GatedStore`).
4. Nits: the ingest validates `date` as a real calendar date; the 39.1 spec's "Migration 044" fixed.

## Not done (time-box, recorded in the ledger)

- No Playwright spec (`household-assign.spec.ts`), per the FAST MODE directive.
- The dialog's "From <Name>" fact names the partner and falls back to "you" for the member's own
  display name; no command exposes it on this surface yet.

# Story 39.3 — See member-added spending in the household budget (FR-24, UX-DR4, UX-DR12)

## Plan (as built)

1. **"Spent so far" already includes assigned expenses — verified, not changed.** `db::budget::get_budget_status`
   joins `expenses` on category and month with NO account predicate, so a delivered copy
   (`account_id` NULL for ever, 39.1) is spent money like any other row. Pinned by a Rust test
   (`member_added_expenses_names_only_the_rows_a_member_paid_for_and_the_budget_counts_both`).
2. **Who added what: one local read, one list.** New `db::household_delivery::member_added_expenses`
   (`SELECT id, from_member_sub FROM expenses WHERE from_member_sub IS NOT NULL`) behind new command
   `household_member_added_expenses`, in `commands/household_ledger.rs` beside the other offline
   household-ledger reads. A joint row is ABSENT from the answer, which is the same fact the NULL
   states, so the surface needs one lookup per row and no second query. `member_sub` (which member
   this computer is) comes from the open dataset's registry entry via the existing
   `active_member_sub`, so "From you" is right offline; display names come from the roster
   (`household_me`), and 36.11's rule holds — "by you" is decided on the MEMBER SUB, never an install.
3. **Filter math is client-side and pure** (`components/budget/memberSpend.ts`): `expensesForFilter`
   narrows the month's rows, `statusesForFilter` restates each category's `spent_cents` from the rows
   the segment keeps, `spentCentsOf` sums it, `addedByMembersCents` is the sub-line's figure. Recomputed
   from the ROWS the surface already shows (no new SQL path that could drift from `get_budget_status`),
   so group totals, meters, the status filter and the KPI row can never disagree with the list.
4. **Surface.** `BudgetSummaryStrip` gains `addedByMembersCents?`: the `Spent so far` caption becomes
   "53% of budget · $225.96 added by members" (household only). The route gains the
   `Everyone | Joint only | Added by members` `PillTabs` (household only), and `ExpenseList` gains the
   `From <Name>`/`From you` chip with the member avatar at xs plus the paying-card cell
   ("<Name>'s personal card") replacing the personal ledger's "Not linked" badge for a member-added row.
5. **Selection persists per session, per household**: `sessionStorage` key
   `nixus.household.budgetFilter.<household_id>` (`useMemberSpendFilter`).

## Auto-decisions (unattended, recorded per rules §2/§5)

- **sessionStorage, not a zustand store or `config`**: the lens is for one month-end review, not a
  preference — closing the app comes back to the whole picture — and keyed per household so two
  households never share it. Any storage failure degrades to `everyone`, never to an error.
- **The paying-card label is words, not a card name.** The mockup shows "Émilie's personal card" /
  "Your Mastercard"; a household copy deliberately names NO account (HD-8), so the member's actual
  card is unknowable here. The cell says "<Name>'s personal card" / "Your personal card" — the
  "paid personally" fact, never an invented card.
- **A savings-project line keeps its set-aside under `joint` and reads 0 under `members`**: its spend
  is project contributions, which no member adds from a personal card.
- **`Everyone` reuses the backend totals** (`useBudgetSummary`), so the unfiltered surface is byte-for-byte
  what 36.11 shipped; only a narrowed segment is recomputed.
- **A name the roster cannot supply reads "From a member"** (the roster is a network read, and a member
  removed since is no longer in it) — never a guessed name.
- No migration, no new table, no change to any existing SQL statement.

## Tests

- Rust (SQL added): `db::household_delivery::member_added_expenses_names_only_the_rows_a_member_paid_for_and_the_budget_counts_both`.
- vitest `components/budget/__tests__/memberSpend.test.tsx` (6): the sub-line figure, the segment's rows
  and restated totals, the savings-line rule, per-household persistence + unknown stored value, the chip's
  three forms with the avatar monogram, the paying-card cell.
- i18n parity: 11 new `household.*` keys in en + fr, declared as `MEMBER_SPEND_KEYS`.

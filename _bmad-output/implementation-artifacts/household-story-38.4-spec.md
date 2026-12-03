# Story 38.4 — Household net worth and history (spec)

FR-21, FR-22, FR-23, UX-DR10, HD-7. Mockup `04-hh-networth`. HIGH RISK: snapshot identity.

## Plan (as built)

1. **`db/net_worth.rs` stays dataset-unaware.** Both compute functions gained ONE argument,
   `Contributions<'_> = Option<&[MemberContribution]>`:
   - `None` = the personal path, byte-identical to what shipped (no member figure, no `household`
     object in the breakdown, no identity bound);
   - `Some(&[...])` is passed ONLY by `commands::net_worth`, and only when the open dataset's scope
     says the ledger is shared. `Some(&[])` is a real state (a household where nobody shares
     anything) and is deliberately NOT the same as `None`.
2. **The identity binding is at the one insert site and cannot be forgotten.**
   `bind_snapshot_identity` asks CAPTURE (new `capture::table_identity_is_natural(table)`, the
   third question of the kind `db::config::set` already asks) whether the running write's scope
   classifies `net_worth_snapshots` as `Natural`; if so it binds
   `identity::net_worth_snapshot(date)` (36.7's UUIDv5 over `(snapshot_date)`). Because the
   decision is the registry overlay's and not a caller's, all seven snapshot call sites get it for
   free — and a scope that says `Natural` with no binding is refused by capture (`capture.rs`'s
   `identity_of`), so a forgotten binding fails loudly instead of splitting one date in two.
3. **One snapshot writer.** `commands::net_worth::record_snapshot(&active)` resolves the scope into
   the argument; the six side-effect call sites (accounts, assets, stocks, expenses, income, the
   price refresh) now go through it. A source-scan test fails on a seventh caller.
4. **The scope question has a name:** `ScopedRegistry::is_shared_ledger()` (new `shared` field,
   declared in `scope.rs` with the overlay, per HD-2's "resolve the difference into a value").
5. **Contributions are a fold of 38.3's cache:** `db::household::member_contributions` — debts
   SUBTRACT (sign normalised, never trusted), `stock` assets are skipped (the money is already in
   the account balance), an item contradicting its own kind contributes nothing, ordered by
   `member_sub` so two computers serialize the same breakdown JSON.
6. **`breakdown_json` is extended ADDITIVELY:** `household: { joint_cents, members[] }`, absent
   from personal snapshots (`skip_serializing_if`), so every existing reader is unaffected.
   `parseNetWorthBreakdown` gained a numeric guard (it summed `Object.values`).
7. **The surface is a partition, not three sums.** `lib/householdNetWorth.ts` takes Rust's member
   figures and derives Joint as `total − Σ members`, so the three cards of
   `HouseholdNetWorthSections` cannot fail to sum to the hero total. Hero chart, period tabs and
   history are untouched; the household view adds the caption, the three cards, the partner's
   "As of", `Choose what you share →` (to `/settings/household`) and the "Your personal net worth
   doesn't change" card, and hides the personal composition cards / breakdown bar (`04-hh-networth`).

## Auto-decisions (unattended, no HALT)

- The info card does NOT quote the member's personal figure (the mockup's `$532,301.79`): one
  dataset is open at a time (AD-6), so the household ledger cannot read it. Copy states the fact
  without the number.
- Section titles reuse 38.3's `household.donutJoint|donutYourShares|donutMemberShares` rather than
  new keys — the Assets `By who` toggle names the same three groups.
- "Your shares" renders even when empty: it is where a member goes to START sharing.
- `db::yearly_summary` still passes `None` (its "what moved" card is hidden in household view).

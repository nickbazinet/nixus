-- FR-17 / HD-8: the per-item "show this to my partner" decision, on the member's OWN ledger.
--
-- `DEFAULT 0` is the whole privacy claim of this migration: every row that already exists becomes
-- explicitly NOT shared, so forming a household can never retroactively publish an account the
-- member never chose. The column is `NOT NULL` so the unshared state is a stored fact rather than
-- a NULL every reader would have to coalesce the same way.
--
-- It lives on `accounts` and `passive_assets` and nowhere else: liabilities ARE account types
-- (`credit_card`, `mortgage`, `personal_loan`, `student_loan`), so they are covered by the first
-- column without a table of their own. The flag is synced LWW across the member's own computers
-- (registry::COLUMNS) — it is a preference about one person's item, so the last decision that
-- person made on any of their computers wins.
ALTER TABLE accounts ADD COLUMN share_with_household INTEGER NOT NULL DEFAULT 0;
ALTER TABLE passive_assets ADD COLUMN share_with_household INTEGER NOT NULL DEFAULT 0;

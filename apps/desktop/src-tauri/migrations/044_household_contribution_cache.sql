-- FR-18 / HD-8: the other members' published projections, cached so the household view renders
-- offline with an honest "as of" age (Story 38.3).
--
-- It is a CACHE of remote objects, never a ledger: every row is a copy of one item of
-- `hh/<hid>/members/<sub>/shared`, replaced whole per member on each fetch. Nothing here is
-- editable, nothing here is a parent of anything, and `household_contribution_cache` is
-- classified `LocalOnly` in BOTH scopes (`sync::registry`, `scope::HOUSEHOLD_TABLE_OVERRIDES`):
-- a cache that replicated would make the owner's own published items travel a second time and be
-- double-counted by a household snapshot.
--
-- `member_sub` is the member the items belong to — including this member's OWN sub, because the
-- household dataset cannot read the personal one: "Shared by you" is the member's own projection
-- fetched back from `members/<own sub>/shared`, cached exactly like a partner's.
--
-- `UNIQUE(member_sub, source_uuid)` is the published identity of one item: the owner's row uuid is
-- unique within the owner, and two members may legitimately publish different items under the
-- same local uuid. Money stays integer cents, with exactly one money column per kind, which is
-- what the projection contract states (`balance_cents` on an account, `value_cents` on an asset).
--
-- `as_of` is the item's own timestamp as its owner published it (the moment that value was last
-- believed). `fetched_at` is when this computer last read the object; it is bookkeeping and never
-- a displayed age — showing the fetch time would claim a balance is fresh when all that happened
-- is that this computer asked again.
CREATE TABLE IF NOT EXISTS household_contribution_cache (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    member_sub TEXT NOT NULL,
    source_uuid TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    item_type TEXT NOT NULL,
    institution TEXT,
    currency TEXT,
    balance_cents INTEGER,
    value_cents INTEGER,
    as_of TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    UNIQUE (member_sub, source_uuid)
);

CREATE INDEX IF NOT EXISTS idx_household_contribution_cache_member
    ON household_contribution_cache (member_sub);

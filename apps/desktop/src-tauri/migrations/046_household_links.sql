-- Story 39.2 (HD-8, FR-24, FR-25, FR-26): which of my personal expenses I put into the shared
-- budget.
--
-- The row lives in the PERSONAL dataset and it travels (Synced): the `In household budget` chip is
-- a fact about MY expense, so it has to be on both of my computers, and the edit hook needs to
-- know on either of them that an edit owes the household another `assign_upsert`.
--
-- It carries everything the later messages need, so nothing has to be recomputed from rows that
-- may have moved on: the household the copy went to, the member who sent it (the identity of the
-- household row is derived from that sub), the household row's own identity, and the HOUSEHOLD
-- category the member chose — which is deliberately not the personal expense's category, because
-- re-categorizing my own expense must not silently move the shared copy.
--
-- The row's PRESENCE is the link. "Remove from household budget" deletes it (a captured delete,
-- restorable 30 days like any other), and so does keeping the copy while deleting the original:
-- in both cases there is nothing left to re-enqueue, and the removal history that stops a late
-- message from resurrecting a copy is `household_ingest_log`'s, on the household side.

CREATE TABLE household_links (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    household_id TEXT NOT NULL,
    -- The member who sent the copy. Stored rather than read from the session: the household row's
    -- identity is derived from it, so a link that did not carry it could not address its own copy
    -- after a sign-out and back in.
    member_sub TEXT NOT NULL,
    -- The personal row this link is about, as a hyphenated uuid. NOT named `*_uuid`:
    -- `sync::identity`'s guard reserves that spelling for the identity table, and this is a
    -- REFERENCE to another row (the same rule migration 045 follows).
    source_identity TEXT NOT NULL,
    -- What kind of personal row: `expense` today, which is the only thing 39.2 assigns.
    source_kind TEXT NOT NULL,
    -- The household copy's derived identity (`identity::household_delivered_row`), hyphenated, so
    -- an edit or a removal addresses exactly the row the first message created.
    household_identity TEXT NOT NULL,
    -- The chosen household category, as the household names it, plus its uuid when the picker had
    -- one. Both travel in every `assign_upsert` body: the uuid resolves across computers, the name
    -- is the case-insensitive fallback the `Same name` chip is built on.
    category_name TEXT NOT NULL,
    category_identity TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (household_id, source_kind, source_identity)
);

CREATE INDEX idx_household_links_source ON household_links(source_kind, source_identity);

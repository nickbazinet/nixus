-- Story 39.1 (HD-8, FR-27, FR-32): delivering personal items into the household.
--
-- Three additive pieces, and the split between them is the story's whole shape:
--
--   * `household_outbox` lives in the PERSONAL dataset and never travels (LocalOnly). It holds the
--     framed message bytes, so what is uploaded is exactly what the user action produced, and it
--     survives a restart because it is a committed row of the same transaction as that action.
--   * `household_ingest_log` lives in the HOUSEHOLD dataset and DOES travel: it is what stops the
--     member's two computers from applying one message twice, and its removal rows are the
--     tombstones that stop a late-arriving older `assign_upsert` from resurrecting a deleted copy.
--   * `expenses.from_member_sub` is who delivered a household copy. Nullable, so every row that
--     already exists reads as "not delivered by anyone" — joint spending.

CREATE TABLE household_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    household_id TEXT NOT NULL,
    member_sub TEXT NOT NULL,
    -- `{unix_millis:013}-{install8}-{ordinal:04}`: fixed width, so lexicographic order is time
    -- order, and unique across the member's two computers (see `household::inbox::seq`).
    seq TEXT NOT NULL,
    kind TEXT NOT NULL,
    -- The personal row this message is about, as a hyphenated uuid, or NULL for a message that is
    -- about no single row. NOT named `*_uuid`: `sync::identity`'s guard reserves that for the
    -- identity table, and this is a REFERENCE to a row in the OTHER dataset.
    source_identity TEXT,
    -- The framed object (header + zstd JSON) exactly as it will be uploaded.
    object BLOB NOT NULL,
    created_at TEXT NOT NULL,
    sent_at TEXT,
    acked_at TEXT,
    UNIQUE (household_id, member_sub, seq)
);

CREATE INDEX idx_household_outbox_unsent ON household_outbox(sent_at, seq);
CREATE INDEX idx_household_outbox_acked ON household_outbox(acked_at);

CREATE TABLE household_ingest_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    member_sub TEXT NOT NULL,
    seq TEXT NOT NULL,
    kind TEXT NOT NULL,
    -- The UUIDv5 row identity the message addressed, hyphenated, or NULL when it addressed none.
    -- TEXT and not BLOB on purpose: this table travels, and a captured value has to survive JSON.
    row_identity TEXT,
    applied_at TEXT NOT NULL,
    -- When `acks/<sub>/<seq>` was written for this message, or NULL while it still owes one.
    -- The apply and the ack are two different side effects — one local and transactional, one a
    -- remote PUT — and the ack can fail on its own. Recording it separately is what lets a later
    -- cycle retry JUST the acknowledgement, without re-reading or re-applying the message.
    acked_at TEXT,
    UNIQUE (member_sub, seq)
);

CREATE INDEX idx_household_ingest_log_identity ON household_ingest_log(row_identity, seq);

ALTER TABLE expenses ADD COLUMN from_member_sub TEXT;

CREATE INDEX idx_expenses_from_member_sub ON expenses(from_member_sub);

//! Every statement behind household DELIVERY (HD-8, Story 39.1): the personal outbox, the
//! household-side record of what has been applied, and the rows an ingested message writes.
//!
//! It lives in `db/` because that is where this project keeps SQL. `household::inbox` decides what
//! the delivered bytes look like, `household::outbox` decides when they are uploaded and
//! `household::ingest` decides what a message means.
//!
//! Two tables, in two different datasets, and the asymmetry is the design:
//!
//! - `household_outbox` is in the PERSONAL dataset and is `LocalOnly`. The row is written in the
//!   same transaction as the user action (so a committed action can never be missing its message)
//!   and it holds the FRAMED bytes, so what is uploaded is what the action produced rather than
//!   something recomputed later from rows that have moved on.
//! - `household_ingest_log` is in the HOUSEHOLD dataset and travels. It is both the "already
//!   applied" set that keeps the member's two computers from doing one message twice, and the
//!   tombstone record that stops a late-arriving older `assign_upsert` from resurrecting a copy
//!   its own `assign_remove` already deleted.
//!
//! Rows are addressed BY IDENTITY here, never by local id: the household copy of one assignment is
//! a different rowid on each member's computer, and the only name both of them have for it is the
//! UUIDv5 the message derives (AD-2).

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::sync_identity::{self, RowUuid};
use crate::error::AppError;

/// One queued message, as the drain needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxRow {
    pub id: i64,
    pub seq: String,
    pub kind: String,
    /// The framed object, exactly as it goes on the wire.
    pub object: Vec<u8>,
}

/// A message that has been uploaded and is waiting for (or has had) its ack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRow {
    pub id: i64,
    pub seq: String,
}

/// What one ingested message was recorded as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestedRow {
    pub member_sub: String,
    pub seq: String,
    /// Whether `acks/<sub>/<seq>` has been written for it. A message that was applied but not
    /// acknowledged is the one case the ingest must come BACK to: the apply is committed, so
    /// nothing may be re-applied, and the sender is still waiting to hear it may stop delivering.
    pub acked: bool,
}

/// Writes one message into the CALLER's transaction (AC 1).
///
/// `conn` is the caller's `WriteTx`, which is what makes "the row is written in the same
/// transaction as the user action" true by construction rather than by convention: there is no
/// second connection and no second commit for a crash to land between.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn enqueue(conn: &Connection, queued: &QueuedMessage<'_>) -> Result<i64, AppError> {
    conn.execute(
        "INSERT INTO household_outbox \
         (household_id, member_sub, seq, kind, source_identity, object, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            queued.household_id,
            queued.member_sub,
            queued.seq,
            queued.kind,
            queued.source_uuid,
            queued.object,
            queued.created_at
        ],
    )?;

    Ok(conn.last_insert_rowid())
}

/// One row of the queue, as the caller has it at the moment of the user action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessage<'a> {
    pub household_id: &'a str,
    pub member_sub: &'a str,
    pub seq: &'a str,
    pub kind: &'a str,
    /// The personal row this message is about, hyphenated, or `None`.
    pub source_uuid: Option<&'a str>,
    /// The framed object, exactly as it will be uploaded.
    pub object: &'a [u8],
    pub created_at: &'a str,
}

/// How many messages this member has already queued in the same millisecond, which is the ordinal
/// `household::inbox::seq` needs to stay unique on one computer.
pub fn ordinal_in_millisecond(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
    millis_prefix: &str,
) -> Result<u32, AppError> {
    let used: i64 = conn.query_row(
        "SELECT COUNT(*) FROM household_outbox \
         WHERE household_id = ?1 AND member_sub = ?2 AND seq LIKE ?3 || '-%'",
        params![household_id, member_sub, millis_prefix],
        |row| row.get(0),
    )?;

    Ok(u32::try_from(used).unwrap_or(u32::MAX))
}

/// Everything not yet uploaded, oldest first, so one member's stream is delivered in the order it
/// was produced.
pub fn unsent(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
) -> Result<Vec<OutboxRow>, AppError> {
    let mut statement = conn.prepare(
        "SELECT id, seq, kind, object FROM household_outbox \
         WHERE household_id = ?1 AND member_sub = ?2 AND sent_at IS NULL \
         ORDER BY seq",
    )?;
    let rows = statement.query_map(params![household_id, member_sub], |row| {
        Ok(OutboxRow {
            id: row.get(0)?,
            seq: row.get(1)?,
            kind: row.get(2)?,
            object: row.get(3)?,
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Uploaded, not yet acked: the set an ack listing is matched against.
pub fn awaiting_ack(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
) -> Result<Vec<SentRow>, AppError> {
    let mut statement = conn.prepare(
        "SELECT id, seq FROM household_outbox \
         WHERE household_id = ?1 AND member_sub = ?2 AND sent_at IS NOT NULL AND acked_at IS NULL \
         ORDER BY seq",
    )?;
    let rows = statement.query_map(params![household_id, member_sub], |row| {
        Ok(SentRow {
            id: row.get(0)?,
            seq: row.get(1)?,
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Acked at or before `cutoff`: HD-8's "deleted 30 days after the ack" set.
pub fn acked_before(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
    cutoff: &str,
) -> Result<Vec<SentRow>, AppError> {
    let mut statement = conn.prepare(
        "SELECT id, seq FROM household_outbox \
         WHERE household_id = ?1 AND member_sub = ?2 AND acked_at IS NOT NULL AND acked_at <= ?3 \
         ORDER BY seq",
    )?;
    let rows = statement.query_map(params![household_id, member_sub, cutoff], |row| {
        Ok(SentRow {
            id: row.get(0)?,
            seq: row.get(1)?,
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Marks one message uploaded. Only ever called after the store reported the object is there.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn mark_sent(conn: &Connection, id: i64, at: &str) -> Result<(), AppError> {
    conn.execute(
        "UPDATE household_outbox SET sent_at = ?2 WHERE id = ?1 AND sent_at IS NULL",
        params![id, at],
    )?;

    Ok(())
}

/// Marks one message acknowledged by the household. `at` is this computer's clock, because the
/// 30-day retention is measured from "the ack is visible to the sender" and not from a stamp
/// another computer wrote (AD-4: clocks disagree).
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn mark_acked(conn: &Connection, id: i64, at: &str) -> Result<(), AppError> {
    conn.execute(
        "UPDATE household_outbox SET acked_at = ?2 WHERE id = ?1 AND acked_at IS NULL",
        params![id, at],
    )?;

    Ok(())
}

/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn forget(conn: &Connection, id: i64) -> Result<(), AppError> {
    conn.execute("DELETE FROM household_outbox WHERE id = ?1", [id])?;

    Ok(())
}

/// Every message this household dataset has already applied, as `(member_sub, seq)` plus whether
/// it has been acknowledged.
///
/// Read whole rather than asked per key: it is one small table, the listing it filters is of the
/// same size, and a per-key query inside the ingest loop would be one statement per object every
/// sync cycle forever.
pub fn applied_messages(conn: &Connection) -> Result<Vec<IngestedRow>, AppError> {
    let mut statement =
        conn.prepare("SELECT member_sub, seq, acked_at FROM household_ingest_log ORDER BY seq")?;
    let rows = statement.query_map([], |row| {
        Ok(IngestedRow {
            member_sub: row.get(0)?,
            seq: row.get(1)?,
            acked: row.get::<_, Option<String>>(2)?.is_some(),
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Records that `acks/<sub>/<seq>` is in the bucket. Only ever called after the store said so.
///
/// Separate from [`record_applied`] because the two happen at different moments and can fail
/// independently: the apply is a local transaction, the ack is a remote PUT, and the whole reason
/// this column exists is that the second one can fail on its own (39.1 review finding).
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::ingest`'s cycle is its only one.
pub fn record_acknowledged(
    conn: &Connection,
    member_sub: &str,
    seq: &str,
    at: &str,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE household_ingest_log SET acked_at = ?3 \
         WHERE member_sub = ?1 AND seq = ?2 AND acked_at IS NULL",
        params![member_sub, seq, at],
    )?;

    Ok(())
}

/// Whether this message has already been applied on this computer.
pub fn is_applied(conn: &Connection, member_sub: &str, seq: &str) -> Result<bool, AppError> {
    let found: i64 = conn.query_row(
        "SELECT COUNT(*) FROM household_ingest_log WHERE member_sub = ?1 AND seq = ?2",
        params![member_sub, seq],
        |row| row.get(0),
    )?;

    Ok(found > 0)
}

/// Records that a message was applied. The row's own identity is derived by the caller
/// (`identity::household_message`), so the member's two computers record ONE row.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn record_applied(
    conn: &Connection,
    member_sub: &str,
    seq: &str,
    kind: &str,
    row_identity: Option<&str>,
    applied_at: &str,
) -> Result<i64, AppError> {
    conn.execute(
        "INSERT OR IGNORE INTO household_ingest_log \
         (member_sub, seq, kind, row_identity, applied_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![member_sub, seq, kind, row_identity, applied_at],
    )?;

    let id: i64 = conn.query_row(
        "SELECT id FROM household_ingest_log WHERE member_sub = ?1 AND seq = ?2",
        params![member_sub, seq],
        |row| row.get(0),
    )?;

    Ok(id)
}

/// Whether a removal of this row identity has been applied with a LATER `seq` than `seq`.
///
/// This is the tombstone rule (HD-8's "tolerant of duplicate and out-of-order delivery"): a remove
/// is recorded even when it deleted nothing, so an `assign_upsert` that arrives afterwards but was
/// produced BEFORE the remove cannot resurrect the copy. A genuine re-add carries a higher `seq`
/// and is unaffected.
pub fn removed_after(
    conn: &Connection,
    row_identity: &str,
    removal_kind: &str,
    seq: &str,
) -> Result<bool, AppError> {
    let found: i64 = conn.query_row(
        "SELECT COUNT(*) FROM household_ingest_log \
         WHERE row_identity = ?1 AND kind = ?2 AND seq > ?3",
        params![row_identity, removal_kind, seq],
        |row| row.get(0),
    )?;

    Ok(found > 0)
}

/// The household budget category a delivered expense names, by identity first and by name second.
///
/// By identity when the sender knew it (two computers agree on a category's uuid, never on its
/// rowid), and by a case-insensitive name match as the fallback the picker's `Same name` chip is
/// built on (Story 39.2). `None` means "not here yet", and the caller DEFERS on it rather than
/// inventing a category.
pub fn household_category(
    conn: &Connection,
    category_uuid: Option<&RowUuid>,
    category_name: Option<&str>,
) -> Result<Option<i64>, AppError> {
    if let Some(uuid) = category_uuid {
        if let Some(row_id) = sync_identity::row_id_for(conn, "budget_categories", uuid)? {
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT id FROM budget_categories WHERE id = ?1",
                    [row_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(id) = exists {
                return Ok(Some(id));
            }
        }
    }

    if let Some(name) = category_name {
        let matched: Option<i64> = conn
            .query_row(
                "SELECT id FROM budget_categories WHERE LOWER(TRIM(name)) = LOWER(TRIM(?1)) \
                 ORDER BY id LIMIT 1",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        if matched.is_some() {
            return Ok(matched);
        }
    }

    Ok(None)
}

/// The household copy of a member's personal expense: an ordinary `expenses` row with NO account
/// and a `from_member_sub` (FR-24, Story 39.2's "From &lt;Name&gt;").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredExpense<'a> {
    pub merchant: &'a str,
    pub amount_cents: i64,
    pub date: &'a str,
    pub budget_category_id: i64,
    pub from_member_sub: &'a str,
}

/// Inserts or updates the household copy, addressed by its derived identity.
///
/// `account_id` is left NULL for ever: the card that paid is the MEMBER's, and a household copy
/// that named it would move a balance the household does not hold (HD-8).
///
/// Returns `true` when the row was created, `false` when an existing one was updated — which is
/// what makes the same message applied twice, or applied on both computers, one row.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn upsert_delivered_expense(
    conn: &Connection,
    identity: &RowUuid,
    expense: &DeliveredExpense<'_>,
    now: &str,
) -> Result<bool, AppError> {
    if let Some(row_id) = sync_identity::row_id_for(conn, "expenses", identity)? {
        let updated = conn.execute(
            "UPDATE expenses SET merchant = ?2, amount_cents = ?3, date = ?4, \
             budget_category_id = ?5, from_member_sub = ?6, account_id = NULL WHERE id = ?1",
            params![
                row_id,
                expense.merchant,
                expense.amount_cents,
                expense.date,
                expense.budget_category_id,
                expense.from_member_sub
            ],
        )?;
        if updated > 0 {
            return Ok(false);
        }
        // The identity is bound to a row that is gone (the copy was deleted locally). Falling
        // through re-creates it under the same identity, which is what an edit of a still-assigned
        // original has to do.
        sync_identity::forget_uuid(conn, "expenses", identity)?;
    }

    conn.execute(
        "INSERT INTO expenses \
         (merchant, amount_cents, budget_category_id, date, source, created_at, account_id, \
          from_member_sub) \
         VALUES (?1, ?2, ?3, ?4, 'household_assignment', ?5, NULL, ?6)",
        params![
            expense.merchant,
            expense.amount_cents,
            expense.budget_category_id,
            expense.date,
            now,
            expense.from_member_sub
        ],
    )?;
    let row_id = conn.last_insert_rowid();

    crate::sync::identity::ensure_derived(conn, "expenses", row_id, identity)?;

    Ok(true)
}

/// One household expense a member added from a personal card (Story 39.3, FR-24).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MemberAddedExpense {
    pub expense_id: i64,
    pub member_sub: String,
}

/// Every household expense that came from a member's own card, by local row id.
///
/// ONE call per LIST rather than per row, the rule `sync_roster::row_attribution` already follows:
/// the budget renders a month of transactions, so a per-row command would be one IPC round trip
/// per expense. A joint row is simply ABSENT from the answer — `from_member_sub` is NULL for every
/// expense paid from an account the household holds — so the caller needs no second query to tell
/// the two apart, and a personal dataset (where nothing ever writes the column) answers empty.
pub fn member_added_expenses(conn: &Connection) -> Result<Vec<MemberAddedExpense>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, from_member_sub FROM expenses \
         WHERE from_member_sub IS NOT NULL ORDER BY id",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok(MemberAddedExpense {
                expense_id: row.get(0)?,
                member_sub: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// Deletes the row one identity names, and answers whether there was one.
///
/// A captured delete, so the other member's computer learns of it the ordinary way. An absent row
/// is NOT a failure: a remove may legitimately arrive before its upsert, and the tombstone the
/// caller records is what keeps it that way.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write` —
/// `household::outbox`'s drain and `household::ingest`'s dispatcher are its only ones.
pub fn delete_delivered_row(
    conn: &Connection,
    table: &'static str,
    identity: &RowUuid,
) -> Result<bool, AppError> {
    let Some(row_id) = sync_identity::row_id_for(conn, table, identity)? else {
        return Ok(false);
    };

    // The table name is one of this build's own `&'static str`s, never input (AD-2).
    let deleted = conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [row_id])?;

    Ok(deleted > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        (dir, conn)
    }

    fn category(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
            [],
        )
        .expect("the group inserts");
        let group = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO budget_categories (group_id, name, target_cents) VALUES (?1, ?2, 0)",
            params![group, name],
        )
        .expect("the category inserts");
        conn.last_insert_rowid()
    }

    /// AC 1's durability, at the SQL level: the row is there after the transaction, with the bytes
    /// the action produced.
    #[test]
    fn a_queued_message_keeps_its_framed_bytes() {
        let (_dir, conn) = dataset();

        let id = enqueue(
            &conn,
            &QueuedMessage {
                household_id: HID,
                member_sub: SUB,
                seq: "0000000001000-abcdefgh-0000",
                kind: "assign_upsert",
                source_uuid: Some("11111111-1111-1111-1111-111111111111"),
                object: b"framed bytes",
                created_at: "2026-12-02T00:00:00Z",
            },
        )
        .expect("it queues");

        let pending = unsent(&conn, HID, SUB).expect("the queue reads");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, id);
        assert_eq!(pending[0].object, b"framed bytes");
        assert!(
            awaiting_ack(&conn, HID, SUB).expect("reads").is_empty(),
            "nothing is awaiting an ack before it is uploaded"
        );
    }

    #[test]
    fn a_message_moves_from_unsent_to_awaiting_to_purgeable() {
        let (_dir, conn) = dataset();
        let id = enqueue(
            &conn,
            &QueuedMessage {
                household_id: HID,
                member_sub: SUB,
                seq: "0000000001000-abcdefgh-0000",
                kind: "assign_upsert",
                source_uuid: None,
                object: b"x",
                created_at: "2026-12-02T00:00:00Z",
            },
        )
        .expect("queues");

        mark_sent(&conn, id, "2026-12-02T00:00:01Z").expect("marked sent");
        assert!(unsent(&conn, HID, SUB).expect("reads").is_empty());
        assert_eq!(awaiting_ack(&conn, HID, SUB).expect("reads").len(), 1);

        mark_acked(&conn, id, "2026-12-02T00:00:02Z").expect("marked acked");
        assert!(awaiting_ack(&conn, HID, SUB).expect("reads").is_empty());
        assert!(
            acked_before(&conn, HID, SUB, "2026-12-02T00:00:01Z")
                .expect("reads")
                .is_empty(),
            "the cutoff is respected"
        );
        assert_eq!(
            acked_before(&conn, HID, SUB, "2027-01-01T00:00:00Z")
                .expect("reads")
                .len(),
            1
        );

        forget(&conn, id).expect("forgotten");
        assert!(acked_before(&conn, HID, SUB, "2027-01-01T00:00:00Z")
            .expect("reads")
            .is_empty());
    }

    #[test]
    fn the_ordinal_counts_only_this_millisecond() {
        let (_dir, conn) = dataset();
        let queued = |seq: &'static str| QueuedMessage {
            household_id: HID,
            member_sub: SUB,
            seq,
            kind: "assign_upsert",
            source_uuid: None,
            object: b"x",
            created_at: "t",
        };
        for seq in ["0000000001000-aaaaaaaa-0000", "0000000001000-aaaaaaaa-0001"] {
            enqueue(&conn, &queued(seq)).expect("queues");
        }
        enqueue(&conn, &queued("0000000002000-aaaaaaaa-0000")).expect("queues");

        assert_eq!(
            ordinal_in_millisecond(&conn, HID, SUB, "0000000001000").expect("reads"),
            2
        );
        assert_eq!(
            ordinal_in_millisecond(&conn, HID, SUB, "0000000003000").expect("reads"),
            0
        );
    }

    #[test]
    fn recording_one_message_twice_records_one_row() {
        let (_dir, conn) = dataset();

        record_applied(&conn, SUB, "seq-1", "assign_upsert", None, "t").expect("recorded");
        record_applied(&conn, SUB, "seq-1", "assign_upsert", None, "t").expect("recorded again");

        assert!(is_applied(&conn, SUB, "seq-1").expect("reads"));
        assert!(!is_applied(&conn, SUB, "seq-2").expect("reads"));
        assert_eq!(applied_messages(&conn).expect("reads").len(), 1);
    }

    /// REVIEW FIX (39.1): the apply and the ACK are recorded separately, so a message whose ack
    /// never reached the bucket is still answerable.
    #[test]
    fn an_applied_message_owes_an_ack_until_one_is_recorded() {
        let (_dir, conn) = dataset();

        record_applied(&conn, SUB, "seq-1", "assign_upsert", None, "t").expect("recorded");
        assert_eq!(
            applied_messages(&conn).expect("reads"),
            vec![IngestedRow {
                member_sub: SUB.to_string(),
                seq: "seq-1".to_string(),
                acked: false,
            }],
            "applied is not acknowledged"
        );

        record_acknowledged(&conn, SUB, "seq-1", "2026-12-02T00:00:09Z").expect("acknowledged");
        assert!(applied_messages(&conn).expect("reads")[0].acked);

        let stamp: Option<String> = conn
            .query_row(
                "SELECT acked_at FROM household_ingest_log WHERE seq = 'seq-1'",
                [],
                |row| row.get(0),
            )
            .expect("reads");
        record_acknowledged(&conn, SUB, "seq-1", "2026-12-09T00:00:00Z").expect("again");
        assert_eq!(
            conn.query_row(
                "SELECT acked_at FROM household_ingest_log WHERE seq = 'seq-1'",
                [],
                |row| row.get::<_, Option<String>>(0)
            )
            .expect("reads"),
            stamp,
            "the first ack's instant stands; a retry does not move it"
        );
    }

    /// The tombstone rule, at the SQL level.
    #[test]
    fn a_removal_is_only_later_than_a_lower_seq() {
        let (_dir, conn) = dataset();
        let identity = "aaaaaaaa-0000-0000-0000-000000000000";

        record_applied(&conn, SUB, "seq-5", "assign_remove", Some(identity), "t")
            .expect("recorded");

        assert!(removed_after(&conn, identity, "assign_remove", "seq-4").expect("reads"));
        assert!(!removed_after(&conn, identity, "assign_remove", "seq-6").expect("reads"));
        assert!(
            !removed_after(
                &conn,
                "bbbbbbbb-0000-0000-0000-000000000000",
                "assign_remove",
                "seq-4"
            )
            .expect("reads"),
            "another row's removal says nothing about this one"
        );
    }

    #[test]
    fn a_delivered_expense_is_created_once_and_then_updated() {
        let (_dir, conn) = dataset();
        let category_id = category(&conn, "Groceries");
        let identity: RowUuid = [0x33; 16];

        let created = upsert_delivered_expense(
            &conn,
            &identity,
            &DeliveredExpense {
                merchant: "Costco",
                amount_cents: 12_884,
                date: "2026-12-01",
                budget_category_id: category_id,
                from_member_sub: SUB,
            },
            "2026-12-02T00:00:00Z",
        )
        .expect("it applies");
        assert!(created);

        let again = upsert_delivered_expense(
            &conn,
            &identity,
            &DeliveredExpense {
                merchant: "Costco Wholesale",
                amount_cents: 13_000,
                date: "2026-12-01",
                budget_category_id: category_id,
                from_member_sub: SUB,
            },
            "2026-12-02T00:00:05Z",
        )
        .expect("it applies");
        assert!(!again, "the same identity is one row");

        let (count, merchant, amount, account, from): (i64, String, i64, Option<i64>, String) =
            conn.query_row(
                "SELECT COUNT(*), MAX(merchant), MAX(amount_cents), MAX(account_id), \
                 MAX(from_member_sub) FROM expenses",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .expect("the row reads");
        assert_eq!(count, 1);
        assert_eq!(merchant, "Costco Wholesale");
        assert_eq!(amount, 13_000);
        assert_eq!(
            account, None,
            "a household copy never names the member's card"
        );
        assert_eq!(from, SUB);
    }

    /// Story 39.3: the budget tells joint spending from what a member added, and counts both.
    #[test]
    fn member_added_expenses_names_only_the_rows_a_member_paid_for_and_the_budget_counts_both() {
        let (_dir, conn) = dataset();
        let category_id = category(&conn, "Groceries");

        upsert_delivered_expense(
            &conn,
            &[0x55; 16],
            &DeliveredExpense {
                merchant: "Costco",
                amount_cents: 12_884,
                date: "2026-12-02",
                budget_category_id: category_id,
                from_member_sub: SUB,
            },
            "2026-12-02T00:00:00Z",
        )
        .expect("it applies");
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, source, \
             created_at, account_id) VALUES ('Metro Plus', 18640, ?1, '2026-11-30', 'manual', \
             '2026-11-30T00:00:00Z', NULL)",
            params![category_id],
        )
        .expect("the joint row inserts");

        let added = member_added_expenses(&conn).expect("it reads");
        assert_eq!(added.len(), 1, "a joint row carries no member");
        assert_eq!(added[0].member_sub, SUB);

        // The one claim the "Spent so far" figure rests on: an expense with NO account is an
        // ordinary row of the month, so `get_budget_status` already counts it.
        let status = crate::db::budget::get_budget_status(&conn, 2026, 12).expect("it reads");
        let groceries = status
            .iter()
            .find(|row| row.id == category_id)
            .expect("the category is in the month");
        assert_eq!(
            groceries.spent_cents, 12_884,
            "an assigned expense with no account is spent money like any other"
        );
    }

    #[test]
    fn deleting_by_identity_answers_whether_there_was_a_row() {
        let (_dir, conn) = dataset();
        let category_id = category(&conn, "Groceries");
        let identity: RowUuid = [0x44; 16];

        assert!(!delete_delivered_row(&conn, "expenses", &identity).expect("reads"));

        upsert_delivered_expense(
            &conn,
            &identity,
            &DeliveredExpense {
                merchant: "Costco",
                amount_cents: 1,
                date: "2026-12-01",
                budget_category_id: category_id,
                from_member_sub: SUB,
            },
            "t",
        )
        .expect("applies");

        assert!(delete_delivered_row(&conn, "expenses", &identity).expect("deletes"));
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM expenses", [], |row| row.get(0))
            .expect("reads");
        assert_eq!(remaining, 0);
    }

    #[test]
    fn a_category_is_matched_by_identity_then_by_name_and_otherwise_not_at_all() {
        let (_dir, conn) = dataset();
        let category_id = category(&conn, "Groceries");
        let uuid: RowUuid = [0x55; 16];
        sync_identity::ensure(&conn, "budget_categories", category_id, &uuid).expect("binds");

        assert_eq!(
            household_category(&conn, Some(&uuid), None).expect("reads"),
            Some(category_id)
        );
        assert_eq!(
            household_category(&conn, None, Some("  groceries ")).expect("reads"),
            Some(category_id),
            "the match is case-insensitive and trimmed"
        );
        assert_eq!(
            household_category(&conn, Some(&[0x66; 16]), Some("Groceries")).expect("reads"),
            Some(category_id),
            "an unknown identity falls back to the name"
        );
        assert_eq!(
            household_category(&conn, None, Some("Restaurants")).expect("reads"),
            None,
            "a category that is not here yet is not invented"
        );
    }
}

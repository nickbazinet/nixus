//! "Add to household budget", and everything that keeps the shared copy in step with the original
//! (HD-8, FR-24, FR-25, FR-26, Story 39.2).
//!
//! Every operation here is ONE transaction, and that is the whole correctness story: the queued
//! message and the `household_links` row commit together or not at all (AD-3 applied to a message
//! that leaves the computer), so there is no state in which the expense shows the
//! `In household budget` chip and nothing was ever delivered, and none in which the household
//! receives a copy of an expense this computer does not believe it assigned.
//!
//! The identity is 39.1's: UUIDv5 over `(member_sub, expense uuid, "assigned_expense")`. The first
//! assignment, every later edit and the eventual removal therefore all address the SAME household
//! row — and both members' computers derive it identically, so the household holds one copy.
//!
//! THE HOUSEHOLD CATEGORY IS THE LINK'S, never the personal expense's. The member chose it in the
//! dialog against the household's own budget, so re-categorizing my own expense afterwards must
//! not silently move the shared copy, and re-categorizing the shared copy in the household must
//! not reach back into my ledger (FR-25). An edit of the original carries the link's stored
//! category forward unchanged.

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use crate::db::household_links::{self as links_db, NewLink};
use crate::error::AppError;
use crate::household::inbox;
use crate::household::ingest::TARGET_ASSIGNED_EXPENSE;
use crate::household::outbox::{self, Message};
use crate::sync::identity;

/// Who is delivering, and from which computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender<'a> {
    pub household_id: &'a str,
    pub member_sub: &'a str,
    /// This computer's install id (`sync::state::ensure_install_on`), the middle field of the
    /// `seq`: it is what keeps the member's two computers from minting the same one.
    pub install: &'a str,
}

/// The household category the member picked in the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenCategory<'a> {
    pub name: &'a str,
    /// The household category's own uuid when the picker had one. Carried as well as the name
    /// because the ingest resolves by uuid FIRST (two computers agree on a uuid, never on a
    /// rowid) and falls back to the case-insensitive name the `Same name` chip is built on.
    pub identity: Option<&'a str>,
}

/// Assigns one personal expense to the household budget: enqueue + link, in the caller's
/// transaction.
pub fn assign(
    conn: &Connection,
    sender: &Sender<'_>,
    expense_id: i64,
    category: &ChosenCategory<'_>,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    let facts = links_db::expense_facts(conn, expense_id)?.ok_or_else(|| AppError::Validation {
        field: Some("expense_id".to_string()),
        message: "that expense no longer exists".to_string(),
    })?;
    let source = source_identity(conn, expense_id)?;

    outbox::enqueue(
        conn,
        now,
        &Message {
            household_id: sender.household_id,
            member_sub: sender.member_sub,
            install: sender.install,
            kind: inbox::KIND_ASSIGN_UPSERT,
            source_uuid: Some(&source),
            body: body(&facts, category),
        },
    )?;

    let row_id = links_db::record(
        conn,
        &NewLink {
            household_id: sender.household_id,
            member_sub: sender.member_sub,
            source_identity: &source,
            source_kind: links_db::SOURCE_EXPENSE,
            household_identity: &household_identity(sender.member_sub, &source),
            category_name: category.name,
            category_identity: category.identity,
        },
        &now.to_rfc3339(),
    )?;

    // AD-2: a `Natural` table's identity is bound at its insert site, so the member's two
    // computers hold ONE link rather than two.
    let derived = identity::household_link(sender.household_id, &source);
    identity::ensure_derived(conn, "household_links", row_id, &derived)?;

    Ok(())
}

/// "Remove from household budget" (FR-26): the copy is deleted in the household (restorable 30
/// days, like any captured delete) and the chip goes.
///
/// `install` is this computer's; everything else is read from the link, so a removal cannot be
/// addressed at a household or a member the link does not name.
pub fn unassign(
    conn: &Connection,
    install: &str,
    expense_id: i64,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    let source = source_identity(conn, expense_id)?;
    let Some(link) = links_db::link_for(conn, links_db::SOURCE_EXPENSE, &source)? else {
        return Ok(false);
    };

    outbox::enqueue(
        conn,
        now,
        &Message {
            household_id: &link.household_id,
            member_sub: &link.member_sub,
            install,
            kind: inbox::KIND_ASSIGN_REMOVE,
            source_uuid: Some(&source),
            // The remove addresses a row by IDENTITY; there is nothing else to say about it.
            body: serde_json::Value::Null,
        },
    )?;
    links_db::drop_link(conn, links_db::SOURCE_EXPENSE, &source)?;

    Ok(true)
}

/// Drops the link WITHOUT telling the household anything: "Keep the household copy".
///
/// The shared copy stays as the household's own row — it no longer tracks anything of mine, which
/// is exactly what the member chose — and because the link is gone, no later edit or delete of
/// mine can reach it.
pub fn forget_link(conn: &Connection, expense_id: i64) -> Result<bool, AppError> {
    let source = source_identity(conn, expense_id)?;

    links_db::drop_link(conn, links_db::SOURCE_EXPENSE, &source)
}

/// The edit hook (FR-25): an assigned original whose amount, date or merchant changed owes the
/// household another `assign_upsert` under the SAME identity.
///
/// Called from the command layer inside the same transaction as the update, and a no-op for an
/// expense that is not assigned — which is every expense in a personal ledger that has never used
/// the feature, and EVERY row of a household dataset (nothing there writes a link, and the overlay
/// keeps the table local), so a household copy can never trigger a personal change.
pub fn reenqueue_after_edit(
    conn: &Connection,
    install: &str,
    expense_id: i64,
    now: DateTime<Utc>,
) -> Result<bool, AppError> {
    let source = source_identity(conn, expense_id)?;
    let Some(link) = links_db::link_for(conn, links_db::SOURCE_EXPENSE, &source)? else {
        return Ok(false);
    };
    let Some(facts) = links_db::expense_facts(conn, expense_id)? else {
        return Ok(false);
    };

    outbox::enqueue(
        conn,
        now,
        &Message {
            household_id: &link.household_id,
            member_sub: &link.member_sub,
            install,
            kind: inbox::KIND_ASSIGN_UPSERT,
            source_uuid: Some(&source),
            body: body(
                &facts,
                &ChosenCategory {
                    name: &link.category_name,
                    identity: link.category_identity.as_deref(),
                },
            ),
        },
    )?;

    Ok(true)
}

/// The `assign_upsert` body: the five facts the household copy is made of, and nothing else.
///
/// No account, by construction rather than by omission — the card that paid is the member's
/// (HD-8) — and no personal category: the household's own is the link's.
fn body(facts: &links_db::ExpenseFacts, category: &ChosenCategory<'_>) -> serde_json::Value {
    serde_json::json!({
        "merchant": facts.merchant,
        "amount_cents": facts.amount_cents,
        "date": facts.date,
        "category_name": category.name,
        "category_uuid": category.identity,
    })
}

/// The household row this expense's copy is, as both members' computers derive it (39.1).
fn household_identity(member_sub: &str, source: &str) -> String {
    let derived = identity::household_delivered_row(member_sub, source, TARGET_ASSIGNED_EXPENSE);

    uuid::Uuid::from_bytes(derived).to_string()
}

/// The expense's own sync identity, hyphenated — minted or adopted if it has none yet.
///
/// `existing_uuid_for` and not a random uuid: the row already exists, so a row that predates sync
/// must get the identity every computer derives for it (AD-2), otherwise the member's two
/// computers would deliver the same expense twice under two identities.
fn source_identity(conn: &Connection, expense_id: i64) -> Result<String, AppError> {
    let uuid = identity::existing_uuid_for(conn, "expenses", expense_id)?;

    Ok(uuid::Uuid::from_bytes(uuid).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::household_delivery as delivery_db;
    use crate::db::test_dataset::migrated_dataset;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const INSTALL: &str = "aaaaaaaabbbbbbbb";

    fn sender() -> Sender<'static> {
        Sender {
            household_id: HID,
            member_sub: SUB,
            install: INSTALL,
        }
    }

    fn groceries() -> ChosenCategory<'static> {
        ChosenCategory {
            name: "Groceries",
            identity: None,
        }
    }

    struct Ledger {
        _dir: tempfile::TempDir,
        conn: Connection,
    }

    impl Ledger {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().expect("temp dir");
            let conn = migrated_dataset(&dir.path().join("nixus.db"));
            conn.execute(
                "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
                [],
            )
            .expect("the group inserts");
            conn.execute(
                "INSERT INTO budget_categories (group_id, name, target_cents) \
                 VALUES (1, 'Groceries', 0)",
                [],
            )
            .expect("the category inserts");

            Self { _dir: dir, conn }
        }

        fn expense(&self, merchant: &str, cents: i64) -> i64 {
            self.conn
                .execute(
                    "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, \
                     source, created_at) VALUES (?1, ?2, 1, '2026-12-01', 'manual', \
                     '2026-12-01T00:00:00Z')",
                    rusqlite::params![merchant, cents],
                )
                .expect("the expense inserts");

            self.conn.last_insert_rowid()
        }

        /// Every queued message, as `(kind, body)`, decoded from the framed bytes the row holds.
        fn queued(&self) -> Vec<(String, serde_json::Value)> {
            delivery_db::unsent(&self.conn, HID, SUB)
                .expect("the queue reads")
                .into_iter()
                .map(|row| {
                    let message = inbox::decode(&row.object).expect("it decodes");
                    (message.kind, message.body)
                })
                .collect()
        }
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).expect("a valid instant")
    }

    /// AC 2: one transaction leaves BOTH an `assign_upsert` and the link, and the message carries
    /// the chosen household category plus the facts the copy is made of — with no account.
    #[test]
    fn assigning_queues_the_message_and_records_the_link_together() {
        let ledger = Ledger::new();
        let expense_id = ledger.expense("IGA #8123", 9_712);

        assign(&ledger.conn, &sender(), expense_id, &groceries(), at(1_000)).expect("it assigns");

        let queued = ledger.queued();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].0, inbox::KIND_ASSIGN_UPSERT);
        assert_eq!(
            queued[0].1,
            serde_json::json!({
                "merchant": "IGA #8123",
                "amount_cents": 9_712,
                "date": "2026-12-01",
                "category_name": "Groceries",
                "category_uuid": null,
            }),
            "the household copy is made of five facts, and an account is not one of them"
        );

        assert_eq!(
            links_db::assigned_expenses(&ledger.conn).expect("it reads"),
            vec![links_db::AssignedExpense {
                expense_id,
                category_name: "Groceries".to_string(),
            }],
            "the expense shows the In household budget chip"
        );
    }

    /// AC 2's atomicity, stated the only way it can be: the whole thing runs in the caller's
    /// transaction, so a rollback leaves neither half.
    #[test]
    fn a_rolled_back_transaction_leaves_neither_the_message_nor_the_link() {
        let mut ledger = Ledger::new();
        let expense_id = ledger.expense("IGA #8123", 9_712);

        let tx = ledger.conn.transaction().expect("a transaction");
        assign(&tx, &sender(), expense_id, &groceries(), at(1_000)).expect("it assigns");
        tx.rollback().expect("it rolls back");

        assert!(ledger.queued().is_empty());
        assert!(links_db::assigned_expenses(&ledger.conn)
            .expect("it reads")
            .is_empty());
    }

    /// AC 3: an edit of an assigned original enqueues another `assign_upsert` with the SAME
    /// identity and the link's household category — not the personal expense's.
    #[test]
    fn editing_an_assigned_original_enqueues_another_upsert_with_the_same_identity() {
        let ledger = Ledger::new();
        let expense_id = ledger.expense("IGA #8123", 9_712);
        assign(&ledger.conn, &sender(), expense_id, &groceries(), at(1_000)).expect("it assigns");

        ledger
            .conn
            .execute(
                "UPDATE expenses SET amount_cents = 10_000, merchant = 'IGA' WHERE id = ?1",
                [expense_id],
            )
            .expect("the edit applies");
        assert!(
            reenqueue_after_edit(&ledger.conn, INSTALL, expense_id, at(2_000))
                .expect("it re-enqueues"),
            "an assigned original owes the household an update"
        );

        let queued = ledger.queued();
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[1].0, inbox::KIND_ASSIGN_UPSERT);
        assert_eq!(queued[1].1["amount_cents"], 10_000);
        assert_eq!(queued[1].1["merchant"], "IGA");
        assert_eq!(
            queued[1].1["category_name"], "Groceries",
            "the household category is the link's"
        );

        let messages = delivery_db::unsent(&ledger.conn, HID, SUB).expect("reads");
        let sources: Vec<Option<String>> = messages
            .iter()
            .map(|row| inbox::decode(&row.object).expect("decodes").source_uuid)
            .collect();
        assert_eq!(
            sources[0], sources[1],
            "both address the same household row"
        );
    }

    /// The other half of AC 3, and the one that keeps a household copy from reaching back: an
    /// expense that is not assigned enqueues nothing when it is edited.
    #[test]
    fn editing_an_unassigned_expense_enqueues_nothing() {
        let ledger = Ledger::new();
        let expense_id = ledger.expense("Shell", 6_410);

        assert!(
            !reenqueue_after_edit(&ledger.conn, INSTALL, expense_id, at(2_000))
                .expect("it answers"),
        );
        assert!(ledger.queued().is_empty());
    }

    /// AC 4: "Remove from household budget" enqueues an `assign_remove` and clears the chip.
    #[test]
    fn removing_enqueues_a_remove_and_clears_the_chip() {
        let ledger = Ledger::new();
        let expense_id = ledger.expense("SAQ", 4_175);
        assign(&ledger.conn, &sender(), expense_id, &groceries(), at(1_000)).expect("it assigns");

        assert!(unassign(&ledger.conn, INSTALL, expense_id, at(2_000)).expect("it removes"));

        let queued = ledger.queued();
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[1].0, inbox::KIND_ASSIGN_REMOVE);
        assert!(links_db::assigned_expenses(&ledger.conn)
            .expect("it reads")
            .is_empty());

        assert!(
            !unassign(&ledger.conn, INSTALL, expense_id, at(2_010)).expect("it answers"),
            "removing twice enqueues nothing the second time"
        );
        assert_eq!(ledger.queued().len(), 2);
    }

    /// AC 5's second choice: "Keep the household copy" drops the link and sends NOTHING, so the
    /// shared copy survives the original's deletion.
    #[test]
    fn keeping_the_household_copy_sends_no_message() {
        let ledger = Ledger::new();
        let expense_id = ledger.expense("Netflix", 2_099);
        assign(&ledger.conn, &sender(), expense_id, &groceries(), at(1_000)).expect("it assigns");

        assert!(forget_link(&ledger.conn, expense_id).expect("it forgets"));

        assert_eq!(
            ledger.queued().len(),
            1,
            "only the original assignment was ever queued"
        );
        assert!(links_db::assigned_expenses(&ledger.conn)
            .expect("it reads")
            .is_empty());
    }
}

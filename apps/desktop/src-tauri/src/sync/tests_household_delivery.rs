//! Story 39.1's delivery guarantees through the REAL pipeline: ingest -> captured write ->
//! `segment::cut` -> `apply`, on TWO household computers sharing one bucket (HD-8, NFR-2).
//!
//! These are the story's simulator cases, and they are deterministic rather than seeded on
//! purpose. The convergence simulator fuzzes the ENGINE over `sim::model::Table::ALL`, which holds
//! none of the delivery tables; the faults this story has to survive are not random edit orders
//! but four specific deliveries:
//!
//! 1. both members' computers ingest the SAME message (whoever is online first, or both at once);
//! 2. one message is delivered TWICE;
//! 3. an `assign_remove` arrives BEFORE the `assign_upsert` it removes;
//! 4. an older `assign_upsert` arrives AFTER that remove.
//!
//! Each is one assertion on what BOTH computers end up with, which is the only claim worth making:
//! the identity is derived, so a fault here would not be an ordering surprise but one household
//! row per computer — a duplicate in the shared budget. Running them through the real engine (and
//! not against `ingest`'s own fake ledger) is what proves the derived identity survives the wire.
//!
//! The transport between the two computers is this file's own vector of batches, exactly as
//! `tests_household_overlay.rs` does it; the bucket is a fake `DeliveryStore`.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use tempfile::TempDir;

use crate::db::household_delivery as delivery_db;
use crate::db::{test_dataset, ActiveDataset, WriteTx};
use crate::error::AppError;
use crate::household::inbox::{self, DeliveryStore, InboxMessageV1, ListedKey};
use crate::household::ingest::{self, Applied, Deferral, HouseholdLedger};

use super::apply;
use super::capture::Capture;
use super::clock::Clock;
use super::scope::ScopedRegistry;
use super::segment::{self, SegmentBatch};
use super::state::ensure_install_on;
use super::store::StoreError;

const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
const SENDER: &str = "66666666-7777-8888-9999-000000000000";
const SOURCE: &str = "11111111-1111-1111-1111-111111111111";

/// One member's computer, running the household engine and the ingest.
struct Computer {
    _dir: TempDir,
    dataset: ActiveDataset,
    apply: Connection,
    clock: Clock,
    install: String,
}

impl Computer {
    fn in_the_household() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let db_path = dir.path().join("nixus.db");
        let conn = test_dataset::migrated_dataset(&db_path);
        let capture =
            Capture::for_scope_registry(ScopedRegistry::HOUSEHOLD, &conn).expect("capture builds");
        capture.attach(&conn).expect("the hook is installed");

        let apply = crate::db::open_configured(&db_path).expect("the second connection opens");
        let install = ensure_install_on(&conn)
            .expect("the install row reads")
            .install_id;

        Self {
            _dir: dir,
            dataset: ActiveDataset {
                read_only: crate::db::ReadOnly::No,
                id: Some(format!("household-{install}")),
                conn: Some(conn),
                capture: Some(capture),
            },
            clock: Clock::new(&install).expect("the clock builds"),
            install,
            apply,
        }
    }

    fn conn(&self) -> &Connection {
        self.dataset.conn.as_ref().expect("a connection")
    }

    fn write<T>(&self, operation: impl FnOnce(&WriteTx<'_>) -> Result<T, AppError>) -> T {
        self.dataset
            .write(operation)
            .expect("the captured write succeeds")
    }

    /// The household budget this member's computer holds, created locally and replicated like any
    /// other household edit — which is what makes the delivered expense's category resolvable on
    /// both computers.
    fn with_a_grocery_category(&self) -> &Self {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
                [],
            )?;
            let group = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO budget_categories (group_id, name, target_cents) VALUES (?1, 'Groceries', 0)",
                [group],
            )?;

            Ok(())
        });

        self
    }

    fn ship(&self) -> Vec<SegmentBatch> {
        let schema_version = u32::try_from(crate::db::latest_schema_version()).unwrap_or(u32::MAX);
        let mut batches = Vec::new();

        while let Some(cut) =
            segment::cut(self.conn(), &self.install, schema_version).expect("the cut reads")
        {
            segment::mark_shipped(self.conn(), &cut).expect("the rows are marked");
            let verified = segment::read_segment(&cut.object, &cut.install, cut.seq)
                .expect("the segment this build wrote is readable");

            batches.push(SegmentBatch {
                install: cut.install,
                seq: cut.seq,
                messages: verified.messages,
            });
        }

        batches
    }

    fn receive(&self, batches: &[SegmentBatch]) {
        for batch in batches {
            apply::apply_batch(&self.apply, &self.clock, batch, ScopedRegistry::HOUSEHOLD)
                .expect("the batch applies");
        }
    }

    fn delivered_expenses(&self) -> Vec<(String, i64, Option<String>)> {
        let mut statement = self
            .conn()
            .prepare("SELECT merchant, amount_cents, from_member_sub FROM expenses ORDER BY id")
            .expect("the query prepares");
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("it reads");

        rows.collect::<Result<Vec<_>, _>>().expect("rows")
    }
}

impl HouseholdLedger for Computer {
    fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError> {
        delivery_db::applied_messages(self.conn())
    }

    fn apply(
        &self,
        message: &InboxMessageV1,
        now: DateTime<Utc>,
    ) -> Result<Result<Applied, Deferral>, AppError> {
        // The ORDINARY captured write HD-8 asks for: the hook is attached, so what the ingest
        // writes is described in `sync_log` and ships to the other member.
        self.dataset.write(|tx| ingest::apply_one(tx, message, now))
    }

    fn acknowledged(
        &self,
        member_sub: &str,
        seq: &str,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.dataset
            .write(|tx| delivery_db::record_acknowledged(tx, member_sub, seq, &now.to_rfc3339()))
    }
}

/// The household's bucket, as the two computers share it.
#[derive(Default)]
struct Bucket {
    objects: Mutex<HashMap<String, Vec<u8>>>,
}

impl Bucket {
    fn holding(messages: &[InboxMessageV1]) -> Self {
        let bucket = Self::default();
        for message in messages {
            bucket.objects.lock().expect("not poisoned").insert(
                inbox::inbox_key(&message.member_sub, &message.seq),
                inbox::encode(message).expect("it encodes"),
            );
        }
        bucket
    }

    fn acks(&self) -> usize {
        self.objects
            .lock()
            .expect("not poisoned")
            .keys()
            .filter(|key| key.starts_with(inbox::ACKS_PREFIX))
            .count()
    }
}

impl DeliveryStore for Bucket {
    async fn list(&self, prefix: &str) -> Result<Vec<ListedKey>, StoreError> {
        Ok(self
            .objects
            .lock()
            .expect("not poisoned")
            .keys()
            .filter(|key| key.starts_with(prefix))
            .map(|key| ListedKey { key: key.clone() })
            .collect())
    }

    async fn get(&self, key: &str) -> Result<Vec<u8>, StoreError> {
        self.objects
            .lock()
            .expect("not poisoned")
            .get(key)
            .cloned()
            .ok_or(StoreError::NotFound)
    }

    async fn put_immutable(&self, key: &str, body: Vec<u8>) -> Result<(), StoreError> {
        let mut objects = self.objects.lock().expect("not poisoned");
        match objects.get(key) {
            Some(stored) if *stored == body => Ok(()),
            // Two computers acknowledging one message stamp different instants. The sender only
            // ever reads that the ack EXISTS, so this is converged and the ingest treats it so.
            Some(_) => Err(StoreError::ContentHashMismatch),
            None => {
                objects.insert(key.to_string(), body);
                Ok(())
            }
        }
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.objects.lock().expect("not poisoned").remove(key);
        Ok(())
    }
}

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).expect("a valid instant")
}

fn assign(seq: &str, amount_cents: i64) -> InboxMessageV1 {
    InboxMessageV1 {
        format_version: 1,
        kind: inbox::KIND_ASSIGN_UPSERT.to_string(),
        household_id: HID.to_string(),
        member_sub: SENDER.to_string(),
        seq: seq.to_string(),
        created_at: "2026-12-02T12:00:00Z".to_string(),
        source_uuid: Some(SOURCE.to_string()),
        body: serde_json::json!({
            "merchant": "Costco",
            "amount_cents": amount_cents,
            "date": "2026-12-01",
            "category_name": "Groceries",
        }),
    }
}

fn remove(seq: &str) -> InboxMessageV1 {
    InboxMessageV1 {
        format_version: 1,
        kind: inbox::KIND_ASSIGN_REMOVE.to_string(),
        household_id: HID.to_string(),
        member_sub: SENDER.to_string(),
        seq: seq.to_string(),
        created_at: "2026-12-02T12:00:00Z".to_string(),
        source_uuid: Some(SOURCE.to_string()),
        body: serde_json::Value::Null,
    }
}

/// Both computers start from the same household budget, which is what a real household has: one
/// member created it and the other received it.
fn two_computers_sharing_a_budget() -> (Computer, Computer) {
    let one = Computer::in_the_household();
    let two = Computer::in_the_household();
    one.with_a_grocery_category();
    two.receive(&one.ship());

    (one, two)
}

/// AC 4, the headline case: BOTH computers ingest the same message, both derive the same identity,
/// and when they exchange segments each holds exactly ONE household expense.
///
/// A surrogate identity would pass every local assertion here and fail this one with two rows —
/// one per computer — which is the duplicate in the shared budget the story exists to prevent.
#[tokio::test]
async fn two_computers_ingesting_one_message_leave_exactly_one_household_row() {
    let (one, two) = two_computers_sharing_a_budget();
    let bucket = Bucket::holding(&[assign("0000000001000-aaaaaaaa-0000", 12_884)]);

    ingest::run(&bucket, &one, HID, at(1_000)).await;
    ingest::run(&bucket, &two, HID, at(1_001)).await;

    assert_eq!(one.delivered_expenses().len(), 1);
    assert_eq!(two.delivered_expenses().len(), 1);

    // ... and then they tell each other about it, which is where a second identity would surface.
    let from_one = one.ship();
    let from_two = two.ship();
    two.receive(&from_one);
    one.receive(&from_two);

    assert_eq!(
        one.delivered_expenses(),
        vec![("Costco".to_string(), 12_884, Some(SENDER.to_string()))],
        "one household copy, carrying who delivered it"
    );
    assert_eq!(two.delivered_expenses(), one.delivered_expenses());
    assert_eq!(
        bucket.acks(),
        1,
        "the second computer's ack converges on the first's rather than failing"
    );
}

/// AC 4, duplicated delivery: the same message read again — by a computer that has forgotten it
/// (its `household_ingest_log` cleared, the strongest form of the claim) — is still one row, on
/// both computers.
#[tokio::test]
async fn a_duplicated_delivery_is_still_one_household_row() {
    let (one, two) = two_computers_sharing_a_budget();
    let bucket = Bucket::holding(&[assign("0000000001000-aaaaaaaa-0000", 12_884)]);

    ingest::run(&bucket, &one, HID, at(1_000)).await;
    one.conn()
        .execute("DELETE FROM household_ingest_log", [])
        .expect("the log clears");
    ingest::run(&bucket, &one, HID, at(1_010)).await;

    two.receive(&one.ship());

    assert_eq!(one.delivered_expenses().len(), 1);
    assert_eq!(two.delivered_expenses().len(), 1);
}

/// AC 4, reordering: the remove arrives first on one computer, the older upsert afterwards, and
/// neither computer ends up with a resurrected copy once they exchange.
#[tokio::test]
async fn a_remove_before_its_upsert_leaves_no_household_row_on_either_computer() {
    let (one, two) = two_computers_sharing_a_budget();

    let out_of_order = Bucket::holding(&[remove("0000000002000-aaaaaaaa-0000")]);
    ingest::run(&out_of_order, &one, HID, at(2_000)).await;
    two.receive(&one.ship());

    let late = Bucket::holding(&[
        remove("0000000002000-aaaaaaaa-0000"),
        assign("0000000001000-aaaaaaaa-0000", 12_884),
    ]);
    ingest::run(&late, &two, HID, at(2_010)).await;
    one.receive(&two.ship());
    two.receive(&one.ship());

    assert!(
        one.delivered_expenses().is_empty(),
        "an upsert produced before the remove must not resurrect the copy"
    );
    assert!(two.delivered_expenses().is_empty());
}

/// The same reordering, the other way round: an upsert applied first and its remove delivered late
/// still ends with no row — and the delete travels, so the member who did not ingest it agrees.
#[tokio::test]
async fn a_late_remove_deletes_the_copy_on_both_computers() {
    let (one, two) = two_computers_sharing_a_budget();

    let bucket = Bucket::holding(&[assign("0000000001000-aaaaaaaa-0000", 12_884)]);
    ingest::run(&bucket, &one, HID, at(1_000)).await;
    two.receive(&one.ship());
    assert_eq!(two.delivered_expenses().len(), 1);

    let removal = Bucket::holding(&[remove("0000000002000-aaaaaaaa-0000")]);
    ingest::run(&removal, &two, HID, at(2_000)).await;
    one.receive(&two.ship());

    assert!(one.delivered_expenses().is_empty());
    assert!(two.delivered_expenses().is_empty());
}

/// An edit of an assigned original, ingested on one computer and replicated: one row, the new
/// amount, on both.
#[tokio::test]
async fn an_edit_updates_the_one_copy_on_both_computers() {
    let (one, two) = two_computers_sharing_a_budget();
    let bucket = Bucket::holding(&[
        assign("0000000001000-aaaaaaaa-0000", 12_884),
        assign("0000000002000-aaaaaaaa-0000", 13_000),
    ]);

    ingest::run(&bucket, &one, HID, at(2_000)).await;
    two.receive(&one.ship());

    assert_eq!(one.delivered_expenses().len(), 1);
    assert_eq!(one.delivered_expenses()[0].1, 13_000);
    assert_eq!(two.delivered_expenses(), one.delivered_expenses());
}

/// The `household_ingest_log` itself converges, which is what keeps the TOMBSTONE history — and
/// therefore the resurrection guard — a household fact rather than a per-computer one.
#[tokio::test]
async fn the_applied_record_converges_between_the_two_computers() {
    let (one, two) = two_computers_sharing_a_budget();
    let bucket = Bucket::holding(&[assign("0000000001000-aaaaaaaa-0000", 12_884)]);

    ingest::run(&bucket, &one, HID, at(1_000)).await;
    ingest::run(&bucket, &two, HID, at(1_001)).await;
    let from_one = one.ship();
    let from_two = two.ship();
    two.receive(&from_one);
    one.receive(&from_two);

    for computer in [&one, &two] {
        let applied = computer.applied().expect("the log reads");
        assert_eq!(applied.len(), 1, "one message, one record");
        assert_eq!(applied[0].member_sub, SENDER);
        assert_eq!(applied[0].seq, "0000000001000-aaaaaaaa-0000");
    }
}

/// The personal outbox never travels, in either direction: it is `LocalOnly`, so a member's queue
/// of messages owed to the household cannot reach the household dataset or the other member.
#[tokio::test]
async fn the_outbox_never_leaves_the_computer_that_queued_it() {
    let (one, two) = two_computers_sharing_a_budget();

    one.write(|tx| {
        delivery_db::enqueue(
            tx,
            &delivery_db::QueuedMessage {
                household_id: HID,
                member_sub: SENDER,
                seq: "0000000001000-aaaaaaaa-0000",
                kind: inbox::KIND_ASSIGN_UPSERT,
                source_uuid: Some(SOURCE),
                object: b"framed",
                created_at: "2026-12-02T00:00:00Z",
            },
        )?;

        Ok(())
    });

    let batches = one.ship();
    assert!(
        batches.iter().all(|batch| batch
            .messages
            .iter()
            .all(|message| message.table_name != "household_outbox")),
        "a LocalOnly table builds no message even in principle"
    );

    two.receive(&batches);
    let on_two: i64 = two
        .conn()
        .query_row("SELECT COUNT(*) FROM household_outbox", [], |row| {
            row.get(0)
        })
        .expect("the table reads");
    assert_eq!(on_two, 0);
}

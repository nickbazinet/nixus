//! Story 39.4's move, end to end, with both phases and both members' computers (HD-8, FR-29..FR-32,
//! NFR-2).
//!
//! The claim under test is NEVER LOSSY, and it is a claim about an ORDER: the sender deletes the
//! personal originals only after it has observed the household's ack. So each case here drives the
//! real pipeline — `move_item::start` → `outbox::drain` → the bucket → `ingest::run` → captured
//! writes → `segment::cut` → `apply::apply_batch` → `move_item::complete_acked_moves` — and
//! asserts at QUIESCENCE: nothing lost, nothing duplicated, and the personal originals still there
//! until the ack.
//!
//! The four faults (the mandatory harness cases):
//!
//! 1. a crash between the phases: the bundle is ingested but the personal originals are not yet
//!    deleted — and then the ACK IS LOST and re-written on a later cycle;
//! 2. duplicate delivery of the same chunk;
//! 3. a double ingest, one chunk ingested by BOTH household computers;
//! 4. the partner edits the moved account while the move is still finishing.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use tempfile::TempDir;

use crate::db::household_delivery as delivery_db;
use crate::db::household_move::ItemKind;
use crate::db::{test_dataset, ActiveDataset};
use crate::error::AppError;
use crate::household::inbox::{self, DeliveryStore, InboxMessageV1, ListedKey};
use crate::household::ingest::{self, Applied, Deferral, HouseholdLedger};
use crate::household::move_item::{self, Sender};
use crate::household::outbox::{self, DatasetQueue};

use super::apply;
use super::capture::Capture;
use super::clock::Clock;
use super::scope::ScopedRegistry;
use super::segment::{self, SegmentBatch};
use super::state::ensure_install_on;
use super::store::StoreError;

const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
const MOVER: &str = "66666666-7777-8888-9999-000000000000";

// ---------------------------------------------------------------------------
// The two kinds of computer
// ---------------------------------------------------------------------------

/// The mover's own ledger: where the account, its history and the outbox live.
struct Personal {
    _dir: TempDir,
    dataset: ActiveDataset,
    install: String,
}

impl Personal {
    fn with_a_joint_account() -> (Self, i64) {
        let dir = TempDir::new().expect("temp dir");
        let db_path = dir.path().join("nixus.db");
        let conn = test_dataset::migrated_dataset(&db_path);
        let install = ensure_install_on(&conn)
            .expect("the install row reads")
            .install_id;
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
        conn.execute(
            "INSERT INTO accounts (name, institution, account_type, currency, balance_cents) \
             VALUES ('Compte conjoint', 'Desjardins', 'chequing', 'CAD', 684_217)",
            [],
        )
        .expect("the account inserts");
        let account_id = conn.last_insert_rowid();
        for merchant in ["IGA", "Mondou"] {
            conn.execute(
                "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, \
                 account_id) VALUES (?1, 9_712, 1, '2026-11-02', ?2)",
                rusqlite::params![merchant, account_id],
            )
            .expect("the expense inserts");
        }

        (
            Self {
                _dir: dir,
                dataset: ActiveDataset {
                    read_only: crate::db::ReadOnly::No,
                    id: Some("personal".to_string()),
                    conn: Some(conn),
                    capture: None,
                },
                install,
            },
            account_id,
        )
    }

    fn conn(&self) -> &Connection {
        self.dataset.conn.as_ref().expect("a connection")
    }

    fn queue(&self) -> DatasetQueue<'_> {
        DatasetQueue {
            dataset: &self.dataset,
            household_id: HID.to_string(),
            member_sub: MOVER.to_string(),
        }
    }

    /// Phase 1: the review, the bundle and the `Moving…` link.
    fn start_moving(&self, account_id: i64, now: DateTime<Utc>) {
        let review =
            move_item::review(self.conn(), ItemKind::Account, account_id, &[]).expect("it reviews");
        self.dataset
            .write(|tx| {
                move_item::start(
                    tx,
                    &Sender {
                        household_id: HID,
                        member_sub: MOVER,
                        install: &self.install,
                    },
                    ItemKind::Account,
                    account_id,
                    &review.categories,
                    now,
                )
            })
            .expect("it starts");
    }

    /// Phase 2's gate: upload whatever is pending, collect acks, and delete the originals of every
    /// move whose EVERY chunk is acknowledged.
    async fn cycle(&self, bucket: &Bucket, now: DateTime<Utc>) -> Vec<move_item::CompletedMove> {
        outbox::drain(bucket, &self.queue(), MOVER, now).await;

        move_item::complete_acked_moves(&self.dataset, HID, MOVER).expect("phase 2 runs")
    }

    fn accounts(&self) -> Vec<String> {
        let mut statement = self
            .conn()
            .prepare("SELECT name FROM accounts ORDER BY id")
            .expect("prepares");
        let rows = statement
            .query_map([], |row| row.get(0))
            .expect("reads")
            .collect::<Result<Vec<String>, _>>()
            .expect("rows");

        rows
    }

    fn expenses(&self) -> i64 {
        self.conn()
            .query_row("SELECT COUNT(*) FROM expenses", [], |row| row.get(0))
            .expect("counts")
    }

    /// Money set aside in the moved account AFTER the bundle was built — 31-5's
    /// `ON DELETE RESTRICT`, which is what review finding 2 is about.
    fn earmark(&self, account_id: i64) {
        self.conn()
            .execute(
                "INSERT INTO projects (name, target_cents, target_date, priority) \
                 VALUES ('Roof', 1_000_000, '2027-06-01', 1)",
                [],
            )
            .expect("the project inserts");
        self.conn()
            .execute(
                "INSERT INTO project_contributions (project_id, account_id, amount_cents, date, \
                 source) VALUES (1, ?1, 50_000, '2026-11-01', 'manual')",
                [account_id],
            )
            .expect("the contribution inserts");
    }

    fn drop_the_earmark(&self) {
        self.conn()
            .execute("DELETE FROM project_contributions", [])
            .expect("the contribution goes");
    }

    fn snapshots(&self) -> i64 {
        self.conn()
            .query_row("SELECT COUNT(*) FROM net_worth_snapshots", [], |row| {
                row.get(0)
            })
            .expect("counts")
    }

    fn moving(&self) -> usize {
        crate::db::household_links::links_of_kinds(
            self.conn(),
            &[move_item::SOURCE_ACCOUNT, move_item::SOURCE_ASSET],
        )
        .expect("reads")
        .len()
    }
}

/// One household computer, running the real engine and the ingest (39.1's harness).
struct Household {
    _dir: TempDir,
    dataset: ActiveDataset,
    apply: Connection,
    clock: Clock,
    install: String,
}

impl Household {
    fn new() -> Self {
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

    fn accounts(&self) -> Vec<(String, i64)> {
        let mut statement = self
            .conn()
            .prepare("SELECT name, balance_cents FROM accounts ORDER BY id")
            .expect("prepares");
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("reads")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows");

        rows
    }

    fn expenses(&self) -> Vec<(String, Option<i64>)> {
        let mut statement = self
            .conn()
            .prepare("SELECT merchant, account_id FROM expenses ORDER BY merchant, id")
            .expect("prepares");
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("reads")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows");

        rows
    }
}

impl HouseholdLedger for Household {
    fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError> {
        delivery_db::applied_messages(self.conn())
    }

    fn apply(
        &self,
        message: &InboxMessageV1,
        now: DateTime<Utc>,
    ) -> Result<Result<Applied, Deferral>, AppError> {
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

/// The household's bucket, shared by every computer in a case.
#[derive(Default)]
struct Bucket {
    objects: Mutex<HashMap<String, Vec<u8>>>,
}

impl Bucket {
    fn keys_under(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .objects
            .lock()
            .expect("not poisoned")
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect();
        keys.sort();

        keys
    }

    /// The crash this story has to survive on the household's side: the ack object never made it,
    /// so the sender observes nothing and must keep its originals.
    ///
    /// The local record goes with it, because that is the only ordering a real crash can produce:
    /// 39.1 writes the record AFTER the store confirms the object, so "no object" implies "no
    /// record". What is left is the applied-but-unacknowledged state, which the next ingest cycle
    /// re-acks with no GET and no re-apply.
    fn lose_the_acks(&self, household: &Household) {
        self.objects
            .lock()
            .expect("not poisoned")
            .retain(|key, _| !key.starts_with(inbox::ACKS_PREFIX));
        household
            .conn()
            .execute("UPDATE household_ingest_log SET acked_at = NULL", [])
            .expect("the crash is simulated on the record too");
    }

    /// Re-delivers an object under a NEW key: a duplicate the sender's retry produced, which the
    /// ingest log cannot filter by seq and which therefore really does run the handler twice.
    fn duplicate(&self, key: &str, new_seq: &str) {
        let mut objects = self.objects.lock().expect("not poisoned");
        let bytes = objects.get(key).expect("the object is there").clone();
        let mut message = inbox::decode(&bytes).expect("it decodes");
        message.seq = new_seq.to_string();
        objects.insert(
            inbox::inbox_key(&message.member_sub, new_seq),
            inbox::encode(&message).expect("it encodes"),
        );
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

// ---------------------------------------------------------------------------
// The cases
// ---------------------------------------------------------------------------

/// CASE 1 — the crash between phases, and the lost ack (AC 4, AC 5).
///
/// The bundle is ingested and the household has everything; the ack is then LOST, so the sender
/// has observed nothing and keeps its originals. That is the temporary duplicate HD-8 accepts.
/// The next ingest cycle re-acks (the message is applied-but-unacked, 39.1's middle state), the
/// sender sees it and only THEN deletes — through ordinary captured deletes.
#[tokio::test]
async fn a_crash_between_the_phases_duplicates_and_then_resolves_but_never_loses() {
    let (personal, account_id) = Personal::with_a_joint_account();
    let household = Household::new();
    let bucket = Bucket::default();

    personal.start_moving(account_id, at(1_000));
    assert_eq!(personal.cycle(&bucket, at(1_001)).await, Vec::new());
    assert_eq!(
        bucket.keys_under(inbox::INBOX_PREFIX).len(),
        1,
        "the bundle is in the bucket"
    );
    assert_eq!(
        personal.accounts(),
        vec!["Compte conjoint".to_string()],
        "phase 1 deleted nothing"
    );

    ingest::run(&bucket, &household, HID, at(2_000)).await;
    assert_eq!(
        household.accounts(),
        vec![("Compte conjoint".to_string(), 684_217)]
    );
    assert_eq!(household.expenses().len(), 2, "the history came with it");

    // THE CRASH: the ack is gone before the sender ever listed it.
    bucket.lose_the_acks(&household);
    assert_eq!(personal.cycle(&bucket, at(2_500)).await, Vec::new());
    assert_eq!(
        personal.accounts(),
        vec!["Compte conjoint".to_string()],
        "no ack observed, so the only other copy stays — a duplicate, never a loss"
    );
    assert_eq!(personal.expenses(), 2);

    // The next household cycle finds the message applied but unacknowledged and re-acks it.
    ingest::run(&bucket, &household, HID, at(3_000)).await;
    assert_eq!(bucket.keys_under(inbox::ACKS_PREFIX).len(), 1);

    let completed = personal.cycle(&bucket, at(3_500)).await;
    assert_eq!(
        completed
            .iter()
            .map(|one| one.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Compte conjoint"],
        "the toast names the item"
    );
    assert!(
        personal.accounts().is_empty(),
        "the originals go, after the ack"
    );
    assert_eq!(personal.expenses(), 0);
    assert_eq!(personal.moving(), 0, "the Moving… chip is gone");

    // Quiescence: one household account, two household expenses, nothing anywhere else.
    assert_eq!(household.accounts().len(), 1);
    assert_eq!(household.expenses().len(), 2);
}

/// CASE 2 — duplicate delivery. The same chunk arrives again under a new `seq`, so the ingest log
/// cannot filter it and the handler really does run twice. The derived identities make that one
/// set of rows.
#[tokio::test]
async fn a_duplicated_delivery_leaves_no_duplicate_household_rows() {
    let (personal, account_id) = Personal::with_a_joint_account();
    let household = Household::new();
    let bucket = Bucket::default();

    personal.start_moving(account_id, at(1_000));
    personal.cycle(&bucket, at(1_001)).await;
    let key = bucket.keys_under(inbox::INBOX_PREFIX)[0].clone();
    bucket.duplicate(&key, "0009999999999-ffffffff-0001");

    ingest::run(&bucket, &household, HID, at(2_000)).await;

    assert_eq!(
        household.accounts(),
        vec![("Compte conjoint".to_string(), 684_217)],
        "one account for two deliveries of one bundle"
    );
    assert_eq!(household.expenses().len(), 2);
}

/// CASE 3 — a double ingest: both household computers ingest the bundle, then tell each other.
/// A surrogate identity would pass on each computer alone and show two of everything here.
#[tokio::test]
async fn two_computers_ingesting_one_bundle_leave_one_of_everything() {
    let (personal, account_id) = Personal::with_a_joint_account();
    let one = Household::new();
    let two = Household::new();
    let bucket = Bucket::default();

    personal.start_moving(account_id, at(1_000));
    personal.cycle(&bucket, at(1_001)).await;

    ingest::run(&bucket, &one, HID, at(2_000)).await;
    ingest::run(&bucket, &two, HID, at(2_001)).await;

    let from_one = one.ship();
    let from_two = two.ship();
    two.receive(&from_one);
    one.receive(&from_two);

    assert_eq!(one.accounts().len(), 1, "0 duplicated household rows");
    assert_eq!(two.accounts(), one.accounts());
    assert_eq!(one.expenses().len(), 2, "0 lost household rows");
    assert_eq!(two.expenses(), one.expenses());
    assert!(
        one.expenses().iter().all(|(_, account)| account.is_some()),
        "every moved transaction hangs off the moved account"
    );
}

/// CASE 4 — the partner edits the moved account while the move is still finishing. The edit is an
/// ordinary household edit of an ordinary household row, so it replicates and survives; the move's
/// second phase touches only the PERSONAL ledger and cannot reach it.
#[tokio::test]
async fn the_partners_edit_of_the_moved_account_survives_the_second_phase() {
    let (personal, account_id) = Personal::with_a_joint_account();
    let one = Household::new();
    let two = Household::new();
    let bucket = Bucket::default();

    personal.start_moving(account_id, at(1_000));
    personal.cycle(&bucket, at(1_001)).await;
    ingest::run(&bucket, &one, HID, at(2_000)).await;
    two.receive(&one.ship());

    // The partner renames it on their own computer, before the sender has finished phase 2.
    two.dataset
        .write(|tx| {
            tx.execute(
                "UPDATE accounts SET name = 'Joint chequing' WHERE id = \
                 (SELECT id FROM accounts ORDER BY id LIMIT 1)",
                [],
            )?;
            Ok(())
        })
        .expect("the partner's edit is an ordinary captured write");
    one.receive(&two.ship());

    let completed = personal.cycle(&bucket, at(3_000)).await;

    assert_eq!(completed.len(), 1, "the move still completes");
    assert!(personal.accounts().is_empty());
    assert_eq!(
        one.accounts(),
        vec![("Joint chequing".to_string(), 684_217)],
        "the partner's edit stands, and there is still exactly one account"
    );
    assert_eq!(two.accounts(), one.accounts());
    assert_eq!(one.expenses().len(), 2);
}

/// REVIEW FINDINGS 2 AND 5 — a project earmark added AFTER the bundle was built.
///
/// The household has everything, so the move must not be undone; the personal delete cannot run,
/// so it must not be attempted silently for ever. The move is PARKED in a state the chip can
/// name (`blocked_moves`), the originals stay intact, and deleting the contribution lets the very
/// next cycle finish the move — at which point a net-worth snapshot is recorded, because the item
/// has just left the ledger.
#[tokio::test]
async fn an_earmark_added_after_the_bundle_parks_the_move_visibly_and_then_resolves() {
    let (personal, account_id) = Personal::with_a_joint_account();
    let household = Household::new();
    let bucket = Bucket::default();

    personal.start_moving(account_id, at(1_000));
    personal.cycle(&bucket, at(1_001)).await;
    ingest::run(&bucket, &household, HID, at(2_000)).await;
    personal.earmark(account_id);

    let parked = personal.cycle(&bucket, at(2_500)).await;

    assert!(parked.is_empty(), "nothing is reported as completed");
    assert_eq!(
        personal.accounts(),
        vec!["Compte conjoint".to_string()],
        "the original is intact, so the move can still finish"
    );
    assert_eq!(personal.moving(), 1, "the chip stays");
    assert_eq!(
        move_item::blocked_moves(personal.conn(), HID, MOVER)
            .expect("it reads")
            .into_iter()
            .map(|blocked| blocked.projects)
            .collect::<Vec<_>>(),
        vec![vec!["Roof".to_string()]],
        "and it can say WHY, rather than spinning"
    );

    personal.drop_the_earmark();
    let completed = personal.cycle(&bucket, at(3_000)).await;

    assert_eq!(completed.len(), 1, "unblocking needs no further action");
    assert!(personal.accounts().is_empty());
    assert_eq!(personal.moving(), 0);
    assert!(
        personal.snapshots() > 0,
        "the item left the ledger, so today's personal net worth was re-recorded (finding 5)"
    );
    assert_eq!(household.accounts().len(), 1, "0 duplicated, 0 lost");
}

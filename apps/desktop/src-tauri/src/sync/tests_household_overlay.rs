//! HD-7's overlay through the REAL ENGINE, end to end: captured write -> segment -> apply.
//!
//! The 36.7 review recorded that the convergence simulator's household case is vacuous *for the
//! overlay* — `sim::model::Table::ALL` holds none of the four tables the overlay actually changes,
//! so `run_household` proves convergence over the same tables the personal run does. The direct
//! tests in `tests_reconcile.rs` close the per-claim gap on the EMIT side (what a reconcile pass
//! writes into `sync_log`), which leaves one thing still untested: what the other member's
//! computer ENDS UP WITH.
//!
//! That is what this file asserts, and it is the stronger claim of the two. A message that is
//! never emitted could still arrive from a peer, a `config` row that is excluded from the log
//! could still be applied from one, and a table that is `Natural` in this scope converges only if
//! the identity survives the wire. So every test here ships a real framed segment from one
//! household computer and applies it on another, and then reads the DATA TABLES back.
//!
//! Two computers, both household-classified, because that is the real topology (FR-2: a household
//! is two members). The transport is this file's own vector of batches, exactly as
//! `tests_reconcile.rs` does it — S3's conditional writes are `tests_segment.rs`'s subject, not
//! the classification's.

use rusqlite::Connection;
use tempfile::TempDir;

use crate::db::sync_capture::{self, StoredMessage};
use crate::db::{test_dataset, ActiveDataset, WriteTx};
use crate::error::AppError;

use super::apply;
use super::capture::Capture;
use super::clock::Clock;
use super::identity;
use super::scope::ScopedRegistry;
use super::segment::{self, SegmentBatch};
use super::state::ensure_install_on;

/// One member's computer, running the engine under a scope's classification.
struct Member {
    _dir: TempDir,
    dataset: ActiveDataset,
    apply: Connection,
    clock: Clock,
    install: String,
    registry: ScopedRegistry,
}

impl Member {
    fn in_a_household() -> Self {
        Self::build(ScopedRegistry::HOUSEHOLD)
    }

    fn personal() -> Self {
        Self::build(ScopedRegistry::PERSONAL)
    }

    fn build(registry: ScopedRegistry) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let db_path = dir.path().join("nixus.db");
        let conn = test_dataset::migrated_dataset(&db_path);
        let capture = Capture::for_scope_registry(registry, &conn).expect("capture is built");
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
            registry,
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

    fn messages(&self) -> Vec<StoredMessage> {
        sync_capture::unshipped_messages(self.conn()).expect("the log reads")
    }

    /// Everything this computer has to ship, cut into real framed segments and verified the way a
    /// receiving computer verifies them.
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
            apply::apply_batch(&self.apply, &self.clock, batch, self.registry)
                .expect("the batch applies");
        }
    }

    fn count(&self, table: &str, sql: &str) -> i64 {
        self.conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table} {sql}"), [], |row| {
                row.get(0)
            })
            .unwrap_or_else(|error| panic!("counting {table} failed: {error}"))
    }

    /// The raw row, so an ABSENT key is distinguishable from a defaulted one: `db::config::get`
    /// answers the compiled-in default, which would make "my partner never heard about it" and "my
    /// partner heard the default" the same assertion.
    fn config_value(&self, key: &str) -> Option<String> {
        self.conn()
            .query_row(
                "SELECT value FROM config WHERE key = ?1",
                rusqlite::params![key],
                |row| row.get(0),
            )
            .ok()
    }
}

/// FR-16, on the WIRE and not only in the log: a member's AI conversation is written in the
/// household dataset (the chat is where the user is) and nothing about it reaches the other
/// member's computer — no message to ship, so nothing to apply.
#[test]
fn a_members_chat_never_leaves_their_own_computer_in_a_household() {
    let one = Member::in_a_household();
    let two = Member::in_a_household();

    one.write(|tx| {
        tx.execute(
            "INSERT INTO chat_conversations (title, agent_id) VALUES ('mine', 'budget-helper')",
            [],
        )?;
        tx.execute(
            "INSERT INTO chat_messages (conversation_id, role, content) \
             VALUES (1, 'user', 'what did I spend on groceries')",
            [],
        )?;

        Ok(())
    });

    assert_eq!(
        one.count("chat_messages", ""),
        1,
        "the chat is still written locally — LocalOnly is about travel, not about storage"
    );
    assert!(
        one.messages().is_empty(),
        "a captured write to a LocalOnly table builds no message even in principle"
    );

    let shipped = one.ship();
    assert!(
        shipped.is_empty(),
        "there is nothing to ship, so no segment carries a chat row"
    );

    two.receive(&shipped);
    assert_eq!(
        two.count("chat_conversations", ""),
        0,
        "the other member's computer holds no part of the conversation"
    );
    assert_eq!(two.count("chat_messages", ""), 0);
}

/// The regression half: the same write on a PERSONAL dataset still travels between the user's own
/// computers, which is what AD-5 classifies the chat as `Synced` for. A household overlay that had
/// narrowed account sync would show up here and nowhere else.
#[test]
fn the_same_chat_still_travels_between_one_persons_own_computers() {
    let one = Member::personal();
    let two = Member::personal();

    one.write(|tx| {
        tx.execute(
            "INSERT INTO chat_conversations (title, agent_id) VALUES ('mine', 'budget-helper')",
            [],
        )?;

        Ok(())
    });

    two.receive(&one.ship());

    assert_eq!(
        two.count("chat_conversations", ""),
        1,
        "an account's own chat replicates, exactly as it always has"
    );
}

/// HD-7's `config` policy is an ALLOW-LIST with default deny, and the test that matters is on the
/// RECEIVING side: `onboarding_completed` is a fact about the shared dataset and must arrive, and
/// `theme` is a fact about this person's computer and must not.
#[test]
fn only_the_allow_listed_setting_reaches_the_other_members_computer() {
    let one = Member::in_a_household();
    let two = Member::in_a_household();

    one.write(|tx| {
        crate::db::config::set(tx, "onboarding_completed", "true")?;
        crate::db::config::set(tx, "theme", "dark")?;

        Ok(())
    });

    two.receive(&one.ship());

    assert_eq!(
        two.config_value("onboarding_completed").as_deref(),
        Some("true"),
        "the second member's computer must not re-run onboarding on a ledger already in use"
    );
    assert_eq!(
        two.config_value("theme"),
        None,
        "a setting of mine must not change on my partner's machine"
    );
}

/// FR-23 + HD-7, through apply: two members' computers each compute net worth for the same day.
/// The identity is UUIDv5 over `(snapshot_date)` in this scope, so the row the partner already has
/// is UPDATED rather than joined by a second one — with the base registry's `Surrogate` identity
/// the household's net worth would have been counted twice.
#[test]
fn two_members_net_worth_for_one_day_converges_on_a_single_row() {
    let one = Member::in_a_household();
    let two = Member::in_a_household();

    // Bound at the insert site, which is what 38.4 does in the product: a `Natural` table with no
    // mapping is refused by capture rather than given a surrogate.
    let insert = |member: &Member, total: i64| {
        member.write(|tx| {
            tx.execute(
                "INSERT INTO net_worth_snapshots (total_cents, snapshot_date, breakdown_json) \
                 VALUES (?1, '2026-12-02', '{}')",
                rusqlite::params![total],
            )?;
            let row_id = tx.last_insert_rowid();
            identity::ensure_derived(
                tx,
                "net_worth_snapshots",
                row_id,
                &identity::net_worth_snapshot("2026-12-02"),
            )?;

            Ok(())
        });
    };

    insert(&one, 100_000);
    insert(&two, 250_000);

    let from_one = one.ship();
    let from_two = two.ship();
    two.receive(&from_one);
    one.receive(&from_two);

    for member in [&one, &two] {
        assert_eq!(
            member.count("net_worth_snapshots", "WHERE snapshot_date = '2026-12-02'"),
            1,
            "one date is one row: the household's net worth is not double-counted"
        );
    }

    // And both computers agree on WHICH total survived, which is the convergence claim rather than
    // merely a de-duplication one.
    let totals: Vec<i64> = [&one, &two]
        .iter()
        .map(|member| {
            member
                .conn()
                .query_row(
                    "SELECT total_cents FROM net_worth_snapshots WHERE snapshot_date = '2026-12-02'",
                    [],
                    |row| row.get(0),
                )
                .expect("the row reads")
        })
        .collect();
    assert_eq!(totals[0], totals[1], "the two members converged");
}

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

/// FR-13 / Story 36.11: both members edit the SAME transaction on two computers while one is
/// offline, and the result is the existing field-level last-change-wins with NO dialog.
///
/// Three claims, and the first is the one a merge dialog would exist for:
///
/// 1. Edits to DIFFERENT fields of one row both survive. That is what "per field" means and it is
///    deterministic whatever the stamps are — two fields never compete — so a lost update here
///    would be a real defect rather than a coin toss.
/// 2. Edits to the SAME field converge: both computers end on one value, and it is one of the two
///    that were typed. Which one is AD-4's `(hlc, install)` order and nothing this test fixes;
///    asserting a winner would be asserting the clock, not the merge.
/// 3. Nothing is parked, pending or quarantined, and nothing asks the user anything. `sync_pending`
///    and `sync_quarantine` are the only two places the engine can put a message it will not
///    apply, so both being empty IS "no dialog" stated in terms the engine has.
///
/// "One member is offline" is modelled the way every other test in this file models the wire: the
/// offline member's batches are held and delivered later. Being offline is exactly that — the
/// writes happen, the segments are cut, and the exchange comes after.
#[test]
fn two_members_editing_one_transaction_merge_per_field_with_nothing_to_ask() {
    use crate::db::capture_fixtures as fixtures;

    let one = Member::in_a_household();
    let two = Member::in_a_household();

    // The row is created on one computer and replicated, so both are editing the SAME transaction
    // rather than two rows that happen to look alike.
    let expense_on_one = one.write(|tx| {
        let group = fixtures::insert_budget_group(tx, "Food", 0)?;
        let category = fixtures::insert_budget_category(tx, group, "Groceries")?;
        tx.execute(
            "INSERT INTO accounts (name, institution, account_type, balance_cents, currency) \
             VALUES ('Joint Visa', 'Desjardins', 'credit_card', -10_000, 'CAD')",
            [],
        )?;
        let account = tx.last_insert_rowid();

        fixtures::insert_expense_row(tx, category, account, 12_884)
    });

    two.receive(&one.ship());
    let expense_on_two: i64 = two
        .conn()
        .query_row("SELECT id FROM expenses", [], |row| row.get(0))
        .expect("the transaction arrived on the other computer");

    // --- Claim 1: different fields, nothing lost ---------------------------------------------
    one.write(|tx| {
        fixtures::rename_expense_merchant(tx, expense_on_one, "Costco Wholesale")?;
        Ok(())
    });
    two.write(|tx| {
        tx.execute(
            "UPDATE expenses SET amount_cents = 9_900 WHERE id = ?1",
            rusqlite::params![expense_on_two],
        )?;
        Ok(())
    });

    let from_one = one.ship();
    let from_two = two.ship();
    two.receive(&from_one);
    one.receive(&from_two);

    for member in [&one, &two] {
        let (merchant, cents): (String, i64) = member
            .conn()
            .query_row("SELECT merchant, amount_cents FROM expenses", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .expect("the merged row reads");
        assert_eq!(
            (merchant.as_str(), cents),
            ("Costco Wholesale", 9_900),
            "each member's field survived the other's write: the merge is per field, not per row"
        );
    }

    // --- Claim 2: the same field, one value, no question -------------------------------------
    one.write(|tx| {
        fixtures::rename_expense_merchant(tx, expense_on_one, "Costco #456")?;
        Ok(())
    });
    two.write(|tx| {
        fixtures::rename_expense_merchant(tx, expense_on_two, "Costco Boisbriand")?;
        Ok(())
    });

    let from_one = one.ship();
    let from_two = two.ship();
    two.receive(&from_one);
    one.receive(&from_two);

    let merchants: Vec<String> = [&one, &two]
        .iter()
        .map(|member| {
            member
                .conn()
                .query_row("SELECT merchant FROM expenses", [], |row| row.get(0))
                .expect("the merged row reads")
        })
        .collect();
    assert_eq!(
        merchants[0], merchants[1],
        "the two computers converged on one merchant"
    );
    assert!(
        ["Costco #456", "Costco Boisbriand"].contains(&merchants[0].as_str()),
        "the surviving value is one of the two that were typed, not a merge of them: {}",
        merchants[0]
    );

    // --- Claim 3: nothing was held back, so there is nothing to ask about --------------------
    for member in [&one, &two] {
        assert_eq!(
            member.count("expenses", ""),
            1,
            "one transaction stayed one transaction"
        );
        assert_eq!(
            member.count("sync_pending", ""),
            0,
            "no message is waiting on a row that never arrived"
        );
        assert_eq!(
            member.count("sync_quarantine", ""),
            0,
            "no message was kept back for a human to resolve (FR-13: no merge dialogs)"
        );
    }
}

/// FR-23 through the PRODUCT's OWN write site, which is the claim 38.4 actually has to make.
///
/// The test above proves the engine converges when the identity is bound; this one proves that
/// `db::net_worth::record_net_worth_snapshot` — the function every money surface reaches when it
/// records a snapshot — is what binds it. The two members compute DIFFERENT joint figures (their
/// datasets are seeded differently, as two computers mid-sync are) and each passes their own
/// members' shares in, exactly as `commands::net_worth::record_snapshot` does in a shared ledger.
///
/// A binding this write site forgot would not be a silent wrong number: capture refuses a
/// `Natural` row with no mapping, so the write would fail loudly. What this test adds is the other
/// half — that the identity it binds is the one the OTHER member's computer derives.
#[test]
fn the_products_own_snapshot_write_converges_on_one_row_for_the_date() {
    let one = Member::in_a_household();
    let two = Member::in_a_household();

    let shares = [crate::models::MemberContribution {
        member_sub: "emilie".to_string(),
        net_cents: 6_802_010,
    }];

    for (member, balance) in [(&one, 2_509_217_i64), (&two, 1_000_000)] {
        member.write(|tx| {
            tx.execute(
                "INSERT INTO accounts (name, institution, account_type, balance_cents) \
                 VALUES ('Joint chequing', 'Bank', 'chequing', ?1)",
                rusqlite::params![balance],
            )?;

            Ok(())
        });
        let recorded = member
            .write(|tx| crate::db::net_worth::record_net_worth_snapshot(tx, Some(&shares[..])));
        assert_eq!(
            recorded.total_cents,
            balance + 6_802_010,
            "each computer records the household's net worth as it sees it"
        );
    }

    let from_one = one.ship();
    let from_two = two.ship();
    assert!(
        !from_one.is_empty() && !from_two.is_empty(),
        "a household snapshot travels, so there is something to exchange"
    );
    two.receive(&from_one);
    one.receive(&from_two);

    for member in [&one, &two] {
        let today: String = member
            .conn()
            .query_row("SELECT date('now')", [], |row| row.get(0))
            .expect("the date reads");
        assert_eq!(
            member.count(
                "net_worth_snapshots",
                &format!("WHERE snapshot_date = '{today}'")
            ),
            1,
            "two members recording the same date hold ONE row, not two"
        );
    }

    // And the surviving row carries the split: the receiving computer can render the three
    // sections of a day it did not record itself (FR-22).
    let (total, breakdown_json): (i64, String) = two
        .conn()
        .query_row(
            "SELECT total_cents, breakdown_json FROM net_worth_snapshots",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the row reads");
    let breakdown: crate::models::NetWorthBreakdown =
        serde_json::from_str(&breakdown_json).expect("the breakdown parses");
    let household = breakdown.household.expect("a household snapshot is split");
    assert_eq!(household.members, shares.to_vec());
    assert_eq!(
        household.joint_cents + household.members[0].net_cents,
        total,
        "the joint and member totals of the row that survived sum to its own total"
    );
}

/// The regression half, and FR-21 restated in engine terms: the SAME product call on a personal
/// dataset binds nothing, so a snapshot of one person's ledger is identified exactly as it has
/// been since the table shipped.
#[test]
fn the_same_snapshot_write_keeps_the_surrogate_identity_on_a_personal_dataset() {
    let alone = Member::personal();

    let recorded = alone.write(|tx| crate::db::net_worth::record_net_worth_snapshot(tx, None));

    // Capture still mints an identity — every synced row has one — and the claim is about WHICH
    // one: a surrogate, not the date's UUIDv5. Binding the derived one here would re-identify the
    // snapshots of every dataset that has already synced.
    let stored: Vec<u8> = alone
        .conn()
        .query_row(
            "SELECT uuid FROM sync_uuid WHERE table_name = 'net_worth_snapshots'",
            [],
            |row| row.get(0),
        )
        .expect("the surrogate identity is there");
    assert_ne!(
        stored.as_slice(),
        &identity::net_worth_snapshot(&recorded.snapshot_date)[..],
        "a personal snapshot keeps the surrogate identity it shipped with"
    );
    assert_eq!(alone.count("net_worth_snapshots", ""), 1);
}

/// Story 38.4's review finding: an incomplete contribution cache records NOTHING.
///
/// `total_cents` and `breakdown_json` are `Lww` on an identity both members derive from the date,
/// and the cache they are computed from is `LocalOnly` — so a computer that has not yet read one
/// member's projection would overwrite the household's complete row with a figure missing that
/// member's share, and no later sync could correct it. The snapshot is skipped instead, and the
/// next complete refresh records the day.
#[test]
fn a_household_snapshot_is_not_recorded_until_the_cache_covers_every_member() {
    let member = Member::in_a_household();

    member.write(|tx| {
        tx.execute(
            "INSERT INTO accounts (name, institution, account_type, balance_cents) \
             VALUES ('Joint chequing', 'Bank', 'chequing', 2_509_217)",
            [],
        )?;

        Ok(())
    });

    // Given a cache that has never been refreshed completely
    let skipped = crate::commands::net_worth::record_snapshot(&member.dataset)
        .expect("the skip is not a failure");
    assert!(skipped.is_none(), "no snapshot is recorded");
    assert_eq!(member.count("net_worth_snapshots", ""), 0);
    assert!(
        member
            .messages()
            .iter()
            .all(|message| message.table_name != "net_worth_snapshots"),
        "and nothing about a snapshot is shipped, so no replica can be overwritten"
    );

    // When the refresh reports that it resolved every member of the household
    member
        .dataset
        .write_uncaptured(|conn| {
            crate::db::household::mark_contributions_complete(
                conn,
                &["sub-me".to_string(), "sub-partner".to_string()],
            )
        })
        .expect("the marker writes");

    // Then the day is recorded, with the identity that makes it the household's one row
    let recorded = crate::commands::net_worth::record_snapshot(&member.dataset)
        .expect("the record succeeds")
        .expect("a snapshot was written");
    assert_eq!(recorded.total_cents, 2_509_217);
    assert_eq!(member.count("net_worth_snapshots", ""), 1);
    assert_eq!(
        member.count(
            "sync_uuid",
            &format!(
                "WHERE table_name = 'net_worth_snapshots' AND uuid = x'{}'",
                identity::net_worth_snapshot(&recorded.snapshot_date)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            )
        ),
        1,
        "the date's UUIDv5 is bound, so the partner's computer updates this row rather than adding one"
    );
}

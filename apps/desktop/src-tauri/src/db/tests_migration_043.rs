//! Migration 043 against a database that already holds 042 rows: `share_with_household` arrives
//! through `ALTER TABLE ... ADD COLUMN` on `accounts` and `passive_assets`.
//!
//! The claim under test is the privacy one (FR-17): an account or an asset that existed before the
//! household feature reads back NOT shared, so forming a household can never retroactively publish
//! something the member never chose. Both directions of the default are checked — the pre-existing
//! row and the row the migrated schema creates next — because a nullable column or a default of 1
//! would each break exactly one of them.

use rusqlite::Connection;
use tempfile::TempDir;

use crate::db::{open_configured, run_migrations_up_to};

/// The schema as it was before this migration: no share flag anywhere.
const SCHEMA_BEFORE_043: i64 = 42;

/// A database at schema 42 holding one account and one asset, closed so the next open is a real
/// launch.
fn seeded_pre_043_database() -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("nixus.db");

    let conn = Connection::open(&path).expect("the database opens");
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
        .expect("the pragmas apply");
    run_migrations_up_to(&conn, SCHEMA_BEFORE_043).expect("the pre-043 schema applies");

    conn.execute_batch(
        "INSERT INTO accounts (id, name, institution, account_type, currency, balance_cents)
             VALUES (1, 'Compte conjoint', 'Desjardins', 'chequing', 'CAD', 684217);
         INSERT INTO accounts (id, name, institution, account_type, currency, balance_cents)
             VALUES (2, 'Visa', 'Desjardins', 'credit_card', 'CAD', 167372);
         INSERT INTO passive_assets (id, name, asset_type, value_cents)
             VALUES (1, 'Maison', 'real_estate', 42000000);",
    )
    .expect("the pre-household seed");

    drop(conn);

    (dir, path)
}

fn flag(conn: &Connection, table: &str, id: i64) -> i64 {
    conn.query_row(
        &format!("SELECT share_with_household FROM {table} WHERE id = ?1"),
        [id],
        |row| row.get(0),
    )
    .expect("the flag reads")
}

/// AC: existing rows default to not shared, on both tables and for a liability account type too
/// (a liability IS an account type, which is why there is no third table).
#[test]
fn every_row_that_predates_the_migration_reads_back_unshared() {
    let (_dir, path) = seeded_pre_043_database();

    let conn = open_configured(&path).expect("the migration runs on open");

    assert_eq!(flag(&conn, "accounts", 1), 0);
    assert_eq!(flag(&conn, "accounts", 2), 0, "a debt is an account too");
    assert_eq!(flag(&conn, "passive_assets", 1), 0);
}

/// The other half of the default: a row the migrated schema creates without naming the column is
/// unshared as well, so nothing has to remember to pass a 0.
#[test]
fn a_row_created_after_the_migration_is_unshared_unless_asked_for() {
    let (_dir, path) = seeded_pre_043_database();
    let conn = open_configured(&path).expect("the migration runs on open");

    conn.execute(
        "INSERT INTO accounts (id, name, institution, account_type, currency)
         VALUES (3, 'Emergency', 'Wealthsimple', 'savings', 'CAD')",
        [],
    )
    .expect("the new account inserts");
    conn.execute(
        "INSERT INTO passive_assets (id, name, asset_type, value_cents)
         VALUES (2, 'Auto', 'vehicle', 1800000)",
        [],
    )
    .expect("the new asset inserts");

    assert_eq!(flag(&conn, "accounts", 3), 0);
    assert_eq!(flag(&conn, "passive_assets", 2), 0);

    // And the column is NOT NULL, so "unshared" is a stored fact rather than a NULL every reader
    // would have to coalesce the same way.
    for table in ["accounts", "passive_assets"] {
        let refused = conn.execute(
            &format!("UPDATE {table} SET share_with_household = NULL WHERE id = 1"),
            [],
        );
        assert!(
            refused.is_err(),
            "{table}.share_with_household must refuse NULL"
        );
    }
}

/// The values the app writes survive the round trip as booleans: rusqlite stores a Rust `bool` as
/// 0/1 and reads it back the same way, which is what lets the model carry a `bool` rather than an
/// integer every surface would have to interpret.
#[test]
fn the_flag_round_trips_as_a_boolean() {
    let (_dir, path) = seeded_pre_043_database();
    let conn = open_configured(&path).expect("the migration runs on open");

    conn.execute(
        "UPDATE accounts SET share_with_household = ?1 WHERE id = 1",
        [true],
    )
    .expect("the flag sets");

    let shared: bool = conn
        .query_row(
            "SELECT share_with_household FROM accounts WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .expect("the flag reads as a bool");
    assert!(shared);
    assert_eq!(flag(&conn, "accounts", 1), 1);
}

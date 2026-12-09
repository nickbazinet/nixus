//! Migration 047 against a database that already holds 046 rows: `ai_memories` arrives empty and
//! nothing else changes.

use rusqlite::Connection;
use tempfile::TempDir;

use crate::db::{open_configured, run_migrations_up_to};

const SCHEMA_BEFORE_047: i64 = 46;

fn seeded_pre_047_database() -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("nixus.db");

    let conn = Connection::open(&path).expect("the database opens");
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
        .expect("the pragmas apply");
    run_migrations_up_to(&conn, SCHEMA_BEFORE_047).expect("the pre-047 schema applies");
    conn.execute_batch(
        "INSERT INTO chat_conversations (id, title, agent_id) VALUES (1, 'Trip', 'budget-helper');
         INSERT INTO chat_messages (conversation_id, role, content) VALUES (1, 'user', 'hello');",
    )
    .expect("the pre-047 seed");
    drop(conn);

    (dir, path)
}

#[test]
fn the_table_arrives_empty_on_a_database_at_046_and_leaves_the_chat_alone() {
    let (_dir, path) = seeded_pre_047_database();

    let conn = open_configured(&path).expect("the migration runs on open");

    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("the count reads")
    };
    assert_eq!(count("ai_memories"), 0);
    assert_eq!(count("chat_messages"), 1);
}

#[test]
fn a_shared_note_with_an_agent_and_an_agent_note_without_one_are_refused() {
    let (_dir, path) = seeded_pre_047_database();
    let conn = open_configured(&path).expect("the migration runs on open");

    for (scope, agent) in [("shared", Some("budget-helper")), ("agent", None)] {
        assert!(
            conn.execute(
                "INSERT INTO ai_memories (scope, agent_id, content) VALUES (?1, ?2, 'x')",
                rusqlite::params![scope, agent],
            )
            .is_err(),
            "{scope} {agent:?}"
        );
    }
    conn.execute(
        "INSERT INTO ai_memories (scope, agent_id, content) VALUES ('agent', 'budget-helper', 'x')",
        [],
    )
    .expect("a note that pairs is stored");
}

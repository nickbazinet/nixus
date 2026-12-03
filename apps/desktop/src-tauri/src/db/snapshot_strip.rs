//! Every statement that shapes a snapshot COPY: what AD-9 keeps out of it, what Story 23 makes it
//! CARRY, and the watermark it ships with.
//!
//! It lives in `db/` because that is where this project keeps SQL; `sync/snapshot.rs` orchestrates
//! the copy and reports the counts. It is separate from `db/projects.rs` because the subject is the
//! snapshot file being prepared, not a project.

use std::collections::BTreeMap;

use rusqlite::{params, Connection};

use crate::error::AppError;

/// The `sync_*` tables a snapshot EMPTIES, named rather than discovered.
///
/// Milestone 1 emptied every `sync\_%` table, and Stories 20 and 22 proved that is wrong: a
/// computer bootstrapped without `sync_uuid` has no identity for the rows the snapshot carried, so
/// every message naming one of them parks forever and the startup reconcile mints fresh identities
/// and republishes the whole dataset. So the list is now a DENY list of the two tables that
/// describe THIS computer rather than the account:
///
/// - `sync_state` holds the install id, the machine fingerprint and the account pin. Carrying it
///   would put two machines in one `(install, seq)` space, which is the hazard AD-4 exists to stop.
/// - `sync_image_blobs` records which full images THIS computer has uploaded (AD-10).
///
/// Everything else travels: `sync_uuid`, `sync_field_state`, `sync_tombstone`,
/// `sync_applied_vector`, `sync_pending` and `sync_quarantine` are the account's merge state, and
/// the watermark below claims the segments that produced them.
pub const STRIPPED_SYNC_TABLES: &[&str] = &["sync_state", "sync_image_blobs"];

/// Message kinds dropped from the carried `sync_log`.
///
/// A `field`'s effect is in the row plus its `sync_field_state` entry and a `tombstone`'s is the
/// `sync_tombstone` row, so neither needs its message once the watermark claims it: nothing at or
/// below the watermark is ever delivered again, so there is no duplicate to recognise.
/// `counter_delta`, `balance_set` and `balance_delta` are NOT dropped — Story 20 made the log the
/// merge state for those two kinds (a counter is the sum of its recorded deltas, a balance is the
/// fold over its recorded messages), so dropping them would make the next re-fold lose every
/// pre-snapshot increment.
const DROPPED_LOG_KINDS: &[&str] = &["field", "tombstone"];

/// How many rows each part of the strip removed, so the caller can report and assert on it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StripCounts {
    pub local_only_tables: Vec<String>,
    pub carried_tables: Vec<String>,
    pub local_only_rows: usize,
    pub log_messages_dropped: usize,
    /// The highest segment the origin install had shipped, which the watermark now claims.
    pub own_head_seq: Option<i64>,
    pub config_keys: usize,
    pub blanked_images: usize,
    /// Rows removed from the DATA tables this dataset's scope makes local-only (HD-7). Counted
    /// apart from `local_only_rows` so "the household snapshot carried no chat" is assertable
    /// without reading the table list.
    pub scoped_local_only_rows: usize,
}

/// LOAD-BEARING, and the reason the strip is not just a `DELETE`: freeing a page does not erase it.
/// Without this, the multi-megabyte image payloads and the local-only rows would still be sitting in
/// the copy's free pages, and the object uploaded to the cloud would carry every byte AD-9 and AD-10
/// say must not travel. `secure_delete` overwrites freed pages with zeros, which also makes them
/// compress away to nothing. It must be set outside a transaction, which is why it is its own call.
///
/// `VACUUM` would reclaim the pages instead, and is deliberately NOT used: it may renumber the
/// rowids of any table without an explicit `INTEGER PRIMARY KEY` (`config`, `sqlite_sequence`),
/// which is the very thing AD-9 forbids.
pub fn enable_secure_delete(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch("PRAGMA secure_delete=ON")?;

    Ok(())
}

/// Empties the two local-only `sync_*` tables, compacts the log, seeds the watermark with the
/// origin's own shipped head, and removes the denied `config` keys and the project image payloads —
/// all in one transaction.
///
/// `scoped_local_only_tables` are the DATA tables this dataset's scope says never travel (HD-7:
/// a household's private chat). They are emptied here because a snapshot is a whole-database copy:
/// classification keeps a row out of a MESSAGE, and only this strip keeps it out of the FILE.
/// Empty in personal scope, so the personal snapshot is byte-identical to the one that shipped.
///
/// `config_key_travels` decides the `config` rows per KEY rather than taking a list, so the
/// allow-list scope (default deny) and the deny-list scope ask the one question their registry
/// answers instead of this file holding a second opinion. `db/` therefore still knows nothing
/// about scopes or datasets.
///
/// `schema_version` is deliberately NOT emptied even though AD-5 classifies it `LocalOnly`. That
/// classification is about which rows become replication messages; a snapshot is a database FILE,
/// and one restored without its version row would have every migration re-applied over populated
/// tables the first time it was opened. For the same reason the scoped list above is explicit:
/// deleting every base-`LocalOnly` table would take `schema_version` and `sqlite_sequence` with it.
pub fn strip_local_only(
    conn: &Connection,
    config_key_travels: &dyn Fn(&str) -> bool,
    scoped_local_only_tables: &[&'static str],
) -> Result<StripCounts, AppError> {
    let tx = conn.unchecked_transaction()?;

    // Claimed BEFORE anything is deleted: dropping the `field` rows below would lower `MAX(seq)`
    // and the watermark would then claim less than the file actually holds.
    let mut counts = StripCounts {
        own_head_seq: claim_own_head(&tx)?,
        log_messages_dropped: tx.execute(
            "DELETE FROM sync_log WHERE seq IS NULL OR kind IN (?1, ?2)",
            params![DROPPED_LOG_KINDS[0], DROPPED_LOG_KINDS[1]],
        )?,
        ..StripCounts::default()
    };

    // Discovered from the copy's own schema rather than listed here, so a later `sync_*` table is
    // classified by the deny list above instead of being silently forgotten (AD-15 names them all
    // `sync_*`).
    let names: Vec<String> = {
        let mut tables = tx.prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name LIKE 'sync\\_%' ESCAPE '\\' ORDER BY name",
        )?;
        let found = tables
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        found
    };

    for name in names {
        if STRIPPED_SYNC_TABLES.contains(&name.as_str()) {
            // The name comes from `sqlite_master`, never from user input, and is quoted regardless.
            counts.local_only_rows += tx.execute(&format!("DELETE FROM \"{name}\""), [])?;
            counts.local_only_tables.push(name);
        } else {
            counts.carried_tables.push(name);
        }
    }

    for table in scoped_local_only_tables {
        // A scope may classify a table a migration has not created yet (38.3's contribution
        // cache). Skipped rather than failed: the strip's job is that no row of it travels, and a
        // table with no rows satisfies that.
        if !table_exists(&tx, table)? {
            continue;
        }

        // Deferred rather than ordered child-first: these tables are emptied WHOLE, so a parent
        // and its children go together whatever order they are visited in, and the check at
        // COMMIT is what makes an inconsistent overlay — a parent made local-only while its
        // children still travel — a loud failure instead of a snapshot carrying orphans.
        tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;

        // `table` is a `&'static str` this build declares (`sync::scope`'s overlay), never user
        // input, and is quoted regardless.
        counts.scoped_local_only_rows += tx.execute(&format!("DELETE FROM \"{table}\""), [])?;
        counts.local_only_tables.push((*table).to_string());
    }

    counts.config_keys = strip_denied_config(&tx, config_key_travels)?;

    counts.blanked_images = crate::db::projects::blank_project_image_bytes(&tx)?;

    tx.commit()?;

    Ok(counts)
}

fn table_exists(tx: &Connection, table: &str) -> Result<bool, AppError> {
    let found: i64 = tx.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |row| row.get(0),
    )?;

    Ok(found > 0)
}

/// Deletes every `config` row the scope does not let travel.
///
/// Driven by the keys the COPY actually holds rather than by a list of denied ones: an allow-list
/// scope (HD-7, default deny) cannot be expressed as a list of keys to delete, because the whole
/// point is that a key nobody has thought of yet stays behind.
fn strip_denied_config(
    tx: &Connection,
    config_key_travels: &dyn Fn(&str) -> bool,
) -> Result<usize, AppError> {
    let keys: Vec<String> = {
        let mut statement = tx.prepare("SELECT key FROM config")?;
        let found = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        found
    };

    let mut deleted = 0;
    for key in keys {
        if config_key_travels(&key) {
            continue;
        }

        deleted += tx.execute("DELETE FROM config WHERE key = ?1", params![key])?;
    }

    Ok(deleted)
}

/// Writes the origin install's own shipped head into `sync_applied_vector`.
///
/// AD-9 says a snapshot's watermark is "the copy's own `sync_applied_vector`, never read
/// separately". That vector records what the origin applied from OTHER installs; its own shipped
/// messages are in the file too and are claimed by nothing. Without this row a bootstrapped
/// computer would re-download the origin's entire log just to recognise every message as a
/// duplicate, and a retention sweep could never drop the origin's own segments.
fn claim_own_head(tx: &Connection) -> Result<Option<i64>, AppError> {
    let install: Option<String> = tx
        .query_row(
            "SELECT install_id FROM sync_state WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .ok();
    let Some(install) = install else {
        return Ok(None);
    };

    let head: Option<i64> = tx.query_row(
        "SELECT MAX(seq) FROM sync_log WHERE install = ?1 AND seq IS NOT NULL",
        params![&install],
        |row| row.get(0),
    )?;
    let Some(head) = head else {
        return Ok(None);
    };

    let offset: i64 = tx.query_row(
        "SELECT COUNT(*) FROM sync_log WHERE install = ?1 AND seq = ?2",
        params![&install, head],
        |row| row.get(0),
    )?;

    tx.execute(
        "INSERT INTO sync_applied_vector (install, seq, applied_offset)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(install) DO UPDATE SET
             seq = MAX(seq, excluded.seq),
             applied_offset = excluded.applied_offset",
        params![&install, head, offset],
    )?;

    Ok(Some(head))
}

/// The watermark a snapshot ships with: every install and the highest segment of it the file holds.
pub fn read_watermark(conn: &Connection) -> Result<BTreeMap<String, i64>, AppError> {
    let mut statement = conn.prepare("SELECT install, seq FROM sync_applied_vector")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<Result<BTreeMap<String, i64>, _>>()?;

    Ok(rows)
}

/// How much of the log is NOT covered by `watermark` — AD-9's "the tail exceeds 2 MB or 5,000
/// messages" trigger, measured locally.
///
/// Story 20 records every applied remote message in `sync_log` under its origin `(install, seq)`,
/// and capture writes every local one, so the local log is a complete statement of the tail and the
/// trigger needs no request to evaluate.
pub fn tail_since_watermark(
    conn: &Connection,
    watermark: &BTreeMap<String, i64>,
) -> Result<(u64, u64), AppError> {
    let mut statement = conn.prepare(
        "SELECT install, COALESCE(seq, -1), COUNT(*), COALESCE(SUM(LENGTH(payload)), 0)
         FROM sync_log GROUP BY install, COALESCE(seq, -1)",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut messages = 0u64;
    let mut bytes = 0u64;
    for (install, seq, count, payload_bytes) in rows {
        let covered = watermark
            .get(&install)
            .is_some_and(|claimed| seq >= 0 && seq <= *claimed);
        if !covered {
            messages += count.max(0) as u64;
            bytes += payload_bytes.max(0) as u64;
        }
    }

    Ok((messages, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use crate::sync::scope::ScopedRegistry;
    use tempfile::TempDir;

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));

        (dir, conn)
    }

    /// A chat the user had and four settings: one allow-listed in a household, one ordinary
    /// (travels on an account, not in a household), and one of AD-5's credential-state keys.
    fn seed_private_and_shared(conn: &Connection) {
        conn.execute(
            "INSERT INTO chat_conversations (title, agent_id) VALUES ('mine', 'budget-helper')",
            [],
        )
        .expect("the conversation seeds");
        conn.execute(
            "INSERT INTO chat_messages (conversation_id, role, content) \
             VALUES (1, 'user', 'what did I spend on groceries')",
            [],
        )
        .expect("the message seeds");

        for (key, value) in [
            ("onboarding_completed", "true"),
            ("theme", "dark"),
            ("ai_provider", "bedrock"),
        ] {
            conn.execute(
                "INSERT INTO config (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
            .expect("the setting seeds");
        }
    }

    fn rows(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
            row.get(0)
        })
        .expect("the count reads")
    }

    fn config_keys(conn: &Connection) -> Vec<String> {
        let mut statement = conn
            .prepare("SELECT key FROM config ORDER BY key")
            .expect("the keys prepare");
        let found = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("the keys read")
            .collect::<Result<Vec<String>, _>>()
            .expect("the keys collect");

        found
    }

    fn strip(conn: &Connection, registry: ScopedRegistry) -> StripCounts {
        strip_local_only(
            conn,
            &|key| registry.config_key_travels(key),
            &registry.scoped_local_only_tables(),
        )
        .expect("the strip runs")
    }

    /// 36.7 review finding 1: a snapshot is a whole-database COPY, so HD-7's classification has to
    /// be applied to the FILE and not only to the messages. A household snapshot that carried the
    /// chat would publish a member's private AI conversation to every other member (FR-16).
    #[test]
    fn a_household_snapshot_carries_no_private_chat_and_no_unshared_setting() {
        let (_dir, conn) = dataset();
        seed_private_and_shared(&conn);

        let counts = strip(&conn, ScopedRegistry::HOUSEHOLD);

        assert_eq!(rows(&conn, "chat_conversations"), 0);
        assert_eq!(rows(&conn, "chat_messages"), 0);
        assert_eq!(
            counts.scoped_local_only_rows, 2,
            "both chat rows were removed, and the count says so"
        );
        assert_eq!(
            config_keys(&conn),
            vec!["onboarding_completed".to_string()],
            "HD-7 is an allow-list with default deny: only the shared-dataset fact survives"
        );
    }

    /// The other half of the same claim, and the regression guard that matters most: the PERSONAL
    /// strip is exactly what shipped — the chat travels on an account and only AD-5's deny-list
    /// keys are removed.
    #[test]
    fn a_personal_snapshot_is_unchanged_by_the_scope_being_threaded_through() {
        let (_dir, conn) = dataset();
        seed_private_and_shared(&conn);

        let counts = strip(&conn, ScopedRegistry::PERSONAL);

        assert_eq!(rows(&conn, "chat_conversations"), 1);
        assert_eq!(rows(&conn, "chat_messages"), 1);
        assert_eq!(counts.scoped_local_only_rows, 0);
        assert_eq!(
            config_keys(&conn),
            vec!["onboarding_completed".to_string(), "theme".to_string()],
            "`ai_provider` is AD-5's credential-state key and is the only one removed"
        );
    }

    /// `schema_version` is `LocalOnly` in both scopes and must SURVIVE: a restored file without its
    /// version row re-runs every migration over populated tables. The scoped list is explicit for
    /// exactly this reason, so the test pins it.
    #[test]
    fn the_strip_never_empties_the_schema_version_row() {
        let (_dir, conn) = dataset();

        for registry in [ScopedRegistry::PERSONAL, ScopedRegistry::HOUSEHOLD] {
            assert!(
                rows(&conn, "schema_version") > 0,
                "the fixture records its migrations"
            );
            strip(&conn, registry);
            assert!(
                rows(&conn, "schema_version") > 0,
                "a snapshot carries the version of the schema it holds"
            );
        }
    }

    /// A scope may classify a table a migration has not created yet. Skipping it is what keeps the
    /// strip from failing on a file that simply does not have it — asserted against an explicitly
    /// NAMED absent table rather than against whatever the overlay happens to be missing, because
    /// 38.3 created the last such table (`household_contribution_cache`) and the claim has to
    /// outlive that: a strip is run against files written by older and newer builds alike.
    #[test]
    fn a_scoped_table_this_schema_does_not_have_yet_is_skipped_rather_than_failed() {
        let (_dir, conn) = dataset();

        assert!(
            !table_exists(&conn, "household_not_invented_yet").expect("the lookup reads"),
            "the table under test must be one this schema does not have"
        );

        strip_local_only(
            &conn,
            &|key| ScopedRegistry::HOUSEHOLD.config_key_travels(key),
            &["household_not_invented_yet", "chat_messages"],
        )
        .expect("a scoped table the file lacks is skipped, not an error");

        assert_eq!(
            rows(&conn, "chat_messages"),
            0,
            "the tables the file DOES have are still emptied"
        );

        // And the real overlay, every table of which this schema now has, still strips cleanly.
        assert!(ScopedRegistry::HOUSEHOLD
            .scoped_local_only_tables()
            .iter()
            .all(|table| table_exists(&conn, table).expect("the lookup reads")));
        strip(&conn, ScopedRegistry::HOUSEHOLD);
    }
}

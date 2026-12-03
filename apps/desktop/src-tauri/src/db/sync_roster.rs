//! HD-6's attribution, stored: the roster's `install -> member_sub` map, and the read a row cue
//! makes against it.
//!
//! WHY the map is stored at all. The roster is a REMOTE object (`hh/<hid>/e<epoch>/roster`), parsed
//! into `sync::segment::Roster` inside the sync actor's own `PullCursor` and nowhere else. A row's
//! "Updated 2 hours ago by Émilie" is rendered by a surface that asks a Tauri command, on a
//! different thread, often with no network at all (NFR-3: household view works offline), so the
//! actor writes the map down each time it changes and the command reads it back.
//!
//! WHY it is a `config` key and not a table of its own. The map is at most two short strings per
//! computer, it is replaced whole, and it is never queried BY its contents — a table would cost a
//! migration, a registry classification, a `WIPE_TABLES` line and a schema version for a value a
//! single row already holds. `config` is already wiped with the dataset and already carried by
//! every whole-dataset operation (migration 029's reason for keeping sync state in the file).
//!
//! WHY it can never travel. The key is in `db::config::LOCAL_ONLY_KEYS`, so AD-5 excludes it in
//! personal scope; HD-7's household allow-list is `["onboarding_completed"]`, so a household
//! dataset excludes everything else by default; and `db::snapshot_strip` empties non-allow-listed
//! `config` rows from a household snapshot. A map of "which computer belongs to whom" is a fact
//! about THIS computer's view of the roster, re-derived on the next poll, and a replicated copy
//! would be a second authority on something the roster object already answers.
//!
//! WHY the write is not captured. This is the sync path's own bookkeeping on the actor's own
//! connection, exactly like `db::sync_segment` and `db::sync_state`: capturing it would emit a
//! message about a row that may not travel.

use std::collections::BTreeMap;

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::db::sync_capture;
use crate::error::AppError;

/// Where this dataset remembers the roster's attribution. Spelled once.
pub const ROSTER_MEMBERS_KEY: &str = "household_roster_members";

/// What one row's last change is attributed to (HD-6), for display and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowAttribution {
    /// The local row id the surface already holds, so the caller needs no uuid.
    pub row_id: i64,
    /// The member whose computer stamped the most recent field of this row, or `None` when the
    /// roster names no member for that install (a computer that has not published yet, a personal
    /// dataset, a pruned entry). `None` leaves the existing metadata alone rather than guessing.
    pub member_sub: Option<String>,
    /// When that field state was last written here, as the stored `datetime('now')` text.
    pub changed_at: String,
}

/// The stored map, or empty when nothing has been recorded (which is every personal dataset).
///
/// A malformed value reads as empty for the same reason `Roster::parse` drops a malformed entry:
/// the only consequence is an unattributed cue, and failing a money surface over a display hint
/// would be the worse answer.
pub fn roster_members(conn: &Connection) -> BTreeMap<String, String> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM config WHERE key = ?1",
            params![ROSTER_MEMBERS_KEY],
            |row| row.get(0),
        )
        .ok();

    stored
        .and_then(|value| serde_json::from_str::<BTreeMap<String, String>>(&value).ok())
        .unwrap_or_default()
}

/// Records the roster's attribution, and reports whether anything changed.
///
/// Idempotent by comparison rather than by an unconditional write: the actor polls the roster on
/// every cycle and the map changes when a computer joins or a member signs in, which is close to
/// never. An EMPTY map is never recorded at all — an account roster carries no attribution by
/// construction (`SyncScope::roster_entry` records no `member_sub` there), so a personal dataset
/// never grows the key, and this file needs no idea of which scope it is running in.
pub fn record_roster_members(
    conn: &Connection,
    members: &BTreeMap<String, String>,
) -> Result<bool, AppError> {
    if members.is_empty() {
        return Ok(false);
    }
    if &roster_members(conn) == members {
        return Ok(false);
    }

    let encoded = serde_json::to_string(members).map_err(|error| AppError::Database {
        message: format!("the roster attribution could not be encoded: {error}"),
    })?;

    conn.execute(
        "INSERT INTO config (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![ROSTER_MEMBERS_KEY, encoded],
    )?;

    Ok(true)
}

/// Every row of `table_name` the sync bookkeeping holds a field state for, with the member its
/// most recent field change is attributed to.
///
/// One statement for the whole table rather than one per row: a surface renders a list, and the
/// join is over the two `WITHOUT ROWID` tables keyed exactly this way (`sync_uuid` by
/// `(table_name, row_id)`, `sync_field_state` by `(table_name, row_uuid)`).
///
/// A row with no field state is simply absent from the answer, which is the honest shape: it has
/// never been through capture (a pre-sync row, or one in a dataset that never synced) and nothing
/// is known about who last touched it.
pub fn row_attribution(
    conn: &Connection,
    table_name: &str,
) -> Result<Vec<RowAttribution>, AppError> {
    let members = roster_members(conn);

    let mut statement = conn.prepare(
        "SELECT u.row_id, s.columns, s.updated_at \
         FROM sync_uuid u \
         JOIN sync_field_state s ON s.table_name = u.table_name AND s.row_uuid = u.uuid \
         WHERE u.table_name = ?1",
    )?;

    let rows = statement.query_map(params![table_name], |row| {
        let row_id: i64 = row.get(0)?;
        let columns: Vec<u8> = row.get(1)?;
        let changed_at: String = row.get(2)?;
        Ok((row_id, columns, changed_at))
    })?;

    let mut attribution = Vec::new();
    for row in rows {
        let (row_id, columns, changed_at) = row?;
        let member_sub = sync_capture::latest_install(&columns)
            .and_then(|install| members.get(install))
            .cloned();

        attribution.push(RowAttribution {
            row_id,
            member_sub,
            changed_at,
        });
    }

    Ok(attribution)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::sync_capture::ColumnState;
    use crate::db::test_dataset;
    use tempfile::TempDir;

    const MINE: &str = "1111111111111111";
    const PARTNERS: &str = "2222222222222222";
    const ME: &str = "member-me";
    const PARTNER: &str = "member-partner";

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = test_dataset::migrated_dataset(&dir.path().join("nixus.db"));
        (dir, conn)
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(install, sub)| ((*install).to_string(), (*sub).to_string()))
            .collect()
    }

    /// Writes one row of `accounts` plus the two bookkeeping rows a captured write would leave.
    fn seed_row(conn: &Connection, row_id: i64, install: &str) {
        conn.execute(
            "INSERT INTO accounts (id, name, institution, account_type, balance_cents, currency) \
             VALUES (?1, 'Joint Chequing', 'Desjardins', 'chequing', 100, 'CAD')",
            params![row_id],
        )
        .expect("the account inserts");

        let uuid = vec![row_id as u8; 16];
        conn.execute(
            "INSERT INTO sync_uuid (table_name, row_id, uuid) VALUES ('accounts', ?1, ?2)",
            params![row_id, uuid],
        )
        .expect("the mapping inserts");

        let state = ColumnState {
            hlc: format!("00000000000000{:02}-{install}", row_id),
            content_hash: [0u8; 32],
        };
        sync_capture::upsert_field_states(conn, "accounts", &uuid, &[("name".to_string(), state)])
            .expect("the field state records");
    }

    #[test]
    fn an_account_roster_records_nothing_so_a_personal_dataset_never_grows_the_key() {
        let (_dir, conn) = dataset();

        assert!(!record_roster_members(&conn, &BTreeMap::new()).expect("the write runs"));
        assert!(roster_members(&conn).is_empty());
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM config WHERE key = ?1",
                params![ROSTER_MEMBERS_KEY],
                |row| row.get::<_, i64>(0)
            )
            .expect("the count reads"),
            0,
            "an empty attribution writes no row at all"
        );
    }

    #[test]
    fn re_recording_the_same_map_is_not_a_write() {
        let (_dir, conn) = dataset();
        let members = map(&[(MINE, ME), (PARTNERS, PARTNER)]);

        assert!(record_roster_members(&conn, &members).expect("the first write runs"));
        assert!(
            !record_roster_members(&conn, &members).expect("the second write runs"),
            "the actor polls the roster every cycle; an unchanged map must not touch the file"
        );
        assert_eq!(roster_members(&conn), members);

        // A member signing in on a computer OVERWRITES that computer's entry (HD-6).
        assert!(record_roster_members(&conn, &map(&[(MINE, PARTNER)])).expect("the write runs"));
        assert_eq!(roster_members(&conn), map(&[(MINE, PARTNER)]));
    }

    #[test]
    fn a_corrupt_map_reads_as_no_attribution_rather_than_failing_the_surface() {
        let (_dir, conn) = dataset();
        conn.execute(
            "INSERT INTO config (key, value) VALUES (?1, 'not json')",
            params![ROSTER_MEMBERS_KEY],
        )
        .expect("the row inserts");

        assert!(roster_members(&conn).is_empty());
    }

    #[test]
    fn a_rows_latest_field_names_the_member_whose_computer_wrote_it() {
        let (_dir, conn) = dataset();
        record_roster_members(&conn, &map(&[(MINE, ME), (PARTNERS, PARTNER)]))
            .expect("the map records");

        seed_row(&conn, 1, MINE);
        seed_row(&conn, 2, PARTNERS);
        // An install the roster does not name: the cue must fall back, never guess.
        seed_row(&conn, 3, "3333333333333333");

        let attribution = row_attribution(&conn, "accounts").expect("the read runs");
        let by_row: BTreeMap<i64, Option<String>> = attribution
            .iter()
            .map(|row| (row.row_id, row.member_sub.clone()))
            .collect();

        assert_eq!(by_row.get(&1), Some(&Some(ME.to_string())));
        assert_eq!(by_row.get(&2), Some(&Some(PARTNER.to_string())));
        assert_eq!(by_row.get(&3), Some(&None));
        assert!(attribution.iter().all(|row| !row.changed_at.is_empty()));
    }

    #[test]
    fn a_row_that_never_went_through_capture_is_absent_rather_than_unattributed() {
        let (_dir, conn) = dataset();
        conn.execute(
            "INSERT INTO accounts (id, name, institution, account_type, balance_cents, currency) \
             VALUES (9, 'Pre-sync', 'EQ Bank', 'savings', 100, 'CAD')",
            [],
        )
        .expect("the account inserts");

        assert_eq!(
            row_attribution(&conn, "accounts").expect("the read runs"),
            []
        );
    }
}

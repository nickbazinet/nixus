use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tracing::info;

use crate::datasets::{self, dataset_db_path, DB_FILE_NAME};
use crate::db::DbState;
use crate::error::AppError;

#[derive(Serialize)]
pub struct BackupResult {
    pub path: String,
}

// A restore source that lives inside the app data root is only safe when it
// belongs to the active dataset: `source == target` makes the copy truncate the
// live database it is reading from, and any other dataset's file drags another
// profile's data into this one. Files picked from outside the root carry neither
// hazard. Every path must already be canonicalized against the same root.
fn is_restorable_source(
    source: &Path,
    target: &Path,
    global_root: &Path,
    active_dataset_dir: &Path,
) -> bool {
    if source == target {
        return false;
    }
    if !source.starts_with(global_root) {
        return true;
    }
    if !source.starts_with(active_dataset_dir) {
        return false;
    }
    // Default's dataset directory *is* the root, so the check above admits the
    // sibling datasets nested beneath it.
    !(active_dataset_dir == global_root && source.starts_with(global_root.join("datasets")))
}

/// Flushes the WAL into the main database file so a copy of that one file is complete.
///
/// `query_row` and not `execute_batch`, and that is the whole point: `PRAGMA
/// wal_checkpoint(TRUNCATE)` does NOT fail on contention — it answers one row, `(busy, log,
/// checkpointed)`, with `busy = 1` when a reader or writer stopped it from completing. Discarding
/// that row reads a blocked checkpoint as a success, and the caller then copies `nixus.db` alone
/// while committed pages are still in `-wal`: a backup (or, before story 37.2 moved the household
/// copy to the SQLite backup API, the private copy that was about to become the only copy) silently
/// missing the newest rows.
///
/// Extracted from `export_backup` purely so the export path is reachable from `cargo test`:
/// that command is `async` and blocks on a native dialog, so nothing can drive it. It stays
/// called from inside the guard block below, which is what preserves the one-guard
/// invariant documented there.
pub(crate) fn checkpoint_for_export(conn: &Connection) -> Result<(), AppError> {
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;

    if busy != 0 {
        return Err(AppError::Database {
            message: "The database was busy and could not be flushed before it was copied."
                .to_string(),
        });
    }

    Ok(())
}

/// The copy itself, extracted for the same reason and called only after the dialog has
/// yielded a destination.
pub(crate) fn copy_db_to_path(db_path: &Path, save_path: &Path) -> Result<(), AppError> {
    std::fs::copy(db_path, save_path).map_err(|e| AppError::File {
        message: format!("Failed to copy database: {}", e),
    })?;

    Ok(())
}

#[tauri::command]
pub async fn export_backup(app_handle: AppHandle) -> Result<Option<BackupResult>, AppError> {
    let db_state = app_handle.state::<DbState>();
    let root = datasets::global_root(&app_handle)?;

    // The WAL checkpoint and the path resolution share one guard on purpose: the
    // id must come from the same `ActiveDataset` as the connection just flushed,
    // or a dataset switch between the two steps would export a sibling's file.
    let db_path = {
        let active = db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        checkpoint_for_export(conn)?;
        let id = active.id.as_deref().ok_or(AppError::NotConfigured)?;
        dataset_db_path(&root, id)
    };

    // Show native save dialog
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let default_name = format!("nixus-backup-{}.db", today);

    let file_path = app_handle
        .dialog()
        .file()
        .set_file_name(&default_name)
        .add_filter("SQLite Database", &["db"])
        .blocking_save_file();

    let save_path = match file_path {
        Some(p) => p.as_path().map(|p| p.to_path_buf()),
        None => return Ok(None), // User cancelled
    };

    let save_path = match save_path {
        Some(p) => p,
        None => return Ok(None),
    };

    // Copy the database file
    copy_db_to_path(&db_path, &save_path)?;

    let path_str = save_path.to_string_lossy().to_string();
    info!("Database backup exported to {}", path_str);

    Ok(Some(BackupResult { path: path_str }))
}

#[tauri::command]
pub async fn import_backup(app_handle: AppHandle) -> Result<bool, AppError> {
    // FR-9, before the file dialog opens: an import REPLACES the dataset's database file, so on a
    // household it would replace a shared history with one member's own file. Export is
    // deliberately not guarded — reading a copy of a ledger you are a member of takes nothing from
    // anyone, and it is what HD-10's local copy is made of.
    crate::commands::household::refuse_on_active_household(&app_handle, "Restoring a backup")?;

    // Show native open dialog
    let file_path = app_handle
        .dialog()
        .file()
        .add_filter("SQLite Database", &["db"])
        .blocking_pick_file();

    let selected_path = match file_path {
        Some(p) => p.as_path().map(|p| p.to_path_buf()),
        None => return Ok(false), // User cancelled
    };

    let selected_path = match selected_path {
        Some(p) => p,
        None => return Ok(false),
    };

    // Validate the backup file
    validate_backup_file(&selected_path)?;

    let root = datasets::global_root(&app_handle)?;
    let root = root.canonicalize().unwrap_or(root);

    let source = selected_path.canonicalize().map_err(|e| AppError::File {
        message: format!("Cannot read backup file: {}", e),
    })?;

    // The sync actor of a cloud-linked dataset holds two connections of its own to this file
    // (AD-11). `restore_from_file` can only close the one in `DbState`, so with the actor still
    // running the copy lands under live connections whose `-wal`/`-shm` describe the previous
    // file, and the restore (or the next sync poll) fails with "database disk image is
    // malformed". Awaited BEFORE the `DbState` guard is taken: the actor's host reads the active
    // dataset through that same lock while it shuts down.
    crate::commands::sync::shutdown(&app_handle).await;

    let restored = restore_into_active_dataset(&app_handle, &root, &source);

    // After the guard is released and on every outcome: the dataset is usable again either way
    // (`restore_from_file` rolls back on failure), and the actor is built from whichever file is
    // there now. `ensure_started` and not `start_for_active_dataset`, which would orphan an actor
    // a concurrent dataset switch had started in the meantime.
    crate::commands::sync::ensure_started(&app_handle);

    restored?;

    info!("Database restored from {}", selected_path.display());

    Ok(true)
}

fn restore_into_active_dataset(
    app_handle: &AppHandle,
    root: &Path,
    source: &Path,
) -> Result<(), AppError> {
    let db_state = app_handle.state::<DbState>();
    let mut active = db_state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    // Same guard as the connection being replaced, for the same reason as
    // `export_backup`: a restore must never be able to overwrite a sibling
    // dataset's database because a switch landed after the path was resolved.
    let active_dir =
        datasets::dataset_dir_from_root(root, active.id.as_deref().ok_or(AppError::NotConfigured)?);
    let db_path = active_dir.join(DB_FILE_NAME);

    if !is_restorable_source(source, &db_path, root, &active_dir) {
        return Err(AppError::File {
            message: "Cannot restore from a file inside another profile's data".to_string(),
        });
    }

    // Field-level borrows: the capture hook has to be re-attached to the connection this call
    // replaces, and both live in the same guard.
    let active = &mut *active;
    let conn = active.conn.as_mut().ok_or(AppError::NotConfigured)?;

    crate::db::backup::restore_from_file(&mut *conn, &db_path, source)?;

    // AD-4/AD-9: the restored file is a copy of this dataset — possibly from another computer,
    // possibly an older copy of this one — so it gets a fresh install identity and is left
    // Unlinked rather than resuming the identity the backup happens to carry. Re-attaching the
    // capture hook is not optional either: `restore_from_file` swapped the connection the previous
    // hook was registered on, so without this the dataset would write nothing to `sync_log` until
    // the next dataset switch. Both steps are behind the capture, which is what makes them
    // CLOUD-LINKED-only: a local-only profile must not acquire an install identity at all
    // (inherited AD-12), and an imported file brings no sync state of its own that could sync.
    if let Some(capture) = &active.capture {
        crate::sync::state::remint_install_on(conn)?;
        // The import is the user's newest word on their data. Written AFTER the raw copy (which
        // brought back the backup's own config) so the next sync publishes it over the account
        // instead of asking CAP-5's question or letting an earlier delete-everything win.
        crate::db::sync_wipe::set_import_pending(
            conn,
            crate::db::sync_wipe::ImportStage::Unregistered,
        )?;
        capture.attach(conn)?;
    }

    Ok(())
}

pub fn validate_backup_file(path: &PathBuf) -> Result<(), AppError> {
    // Check file exists and is readable
    if !path.exists() {
        return Err(AppError::File {
            message: "Invalid backup file".to_string(),
        });
    }

    // Try to open as SQLite database
    let conn = Connection::open(path).map_err(|_| AppError::File {
        message: "Invalid backup file".to_string(),
    })?;

    // Run integrity check
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|_| AppError::File {
            message: "Invalid backup file".to_string(),
        })?;

    if integrity != "ok" {
        return Err(AppError::File {
            message: "Invalid backup file".to_string(),
        });
    }

    // Verify it has expected tables
    let has_budget_groups: bool = conn
        .query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='budget_groups'",
            [],
            |row| row.get(0),
        )
        .map_err(|_| AppError::File {
            message: "Invalid backup file".to_string(),
        })?;

    if !has_budget_groups {
        return Err(AppError::File {
            message: "Invalid backup file".to_string(),
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::{NamedTempFile, TempDir};

    fn create_valid_test_db() -> NamedTempFile {
        let tmp = NamedTempFile::new().unwrap();
        let conn = Connection::open(tmp.path()).unwrap();
        conn.execute_batch(
            "CREATE TABLE budget_groups (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE schema_version (version INTEGER PRIMARY KEY, applied_at TEXT);",
        )
        .unwrap();
        tmp
    }

    #[test]
    fn test_integrity_check_passes_on_valid_sqlite_db() {
        let tmp = create_valid_test_db();
        let result = validate_backup_file(&tmp.path().to_path_buf());
        assert!(result.is_ok());
    }

    #[test]
    fn test_integrity_check_fails_on_non_sqlite_file() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(b"this is not a sqlite database").unwrap();
        let result = validate_backup_file(&tmp.path().to_path_buf());
        assert!(result.is_err());
    }

    #[test]
    fn test_integrity_check_fails_on_truncated_file() {
        let mut tmp = NamedTempFile::new().unwrap();
        // Write partial SQLite header
        tmp.write_all(b"SQLite format 3\0").unwrap();
        tmp.write_all(&[0u8; 50]).unwrap();
        let result = validate_backup_file(&tmp.path().to_path_buf());
        assert!(result.is_err());
    }

    #[test]
    fn test_integrity_check_fails_on_db_without_expected_tables() {
        let tmp = NamedTempFile::new().unwrap();
        let conn = Connection::open(tmp.path()).unwrap();
        conn.execute_batch("CREATE TABLE some_other_table (id INTEGER PRIMARY KEY);")
            .unwrap();
        let result = validate_backup_file(&tmp.path().to_path_buf());
        assert!(result.is_err());
    }

    #[test]
    fn test_backup_copy_produces_identical_file() {
        let tmp = create_valid_test_db();
        let dest = NamedTempFile::new().unwrap();
        std::fs::copy(tmp.path(), dest.path()).unwrap();

        let original = std::fs::read(tmp.path()).unwrap();
        let copied = std::fs::read(dest.path()).unwrap();
        assert_eq!(original, copied);
    }

    #[test]
    fn default_dataset_backs_up_the_database_at_the_root() {
        let root = Path::new("/app-data");

        assert_eq!(dataset_db_path(root, "default"), root.join(DB_FILE_NAME));
    }

    #[test]
    fn non_default_dataset_backs_up_its_own_nested_database() {
        let root = Path::new("/app-data");

        assert_eq!(
            dataset_db_path(root, "profile-b"),
            root.join("datasets").join("profile-b").join(DB_FILE_NAME)
        );
    }

    // Two ids, one root: the paths must not collide, or an export while B is
    // active could hand back A's database.
    #[test]
    fn two_datasets_never_resolve_to_the_same_database_file() {
        let root = Path::new("/app-data");

        assert_ne!(
            dataset_db_path(root, "default"),
            dataset_db_path(root, "profile-b")
        );
        assert_ne!(
            dataset_db_path(root, "profile-a"),
            dataset_db_path(root, "profile-b")
        );
    }

    // Pins the agreement between the shared `DB_FILE_NAME` and the file `init_db`
    // actually creates: if either side moves, the backup target stops existing.
    #[test]
    fn dataset_db_path_matches_the_file_init_db_creates() {
        let root = TempDir::new().unwrap();

        for id in ["default", "profile-b"] {
            let dir = datasets::dataset_dir_from_root(root.path(), id);
            drop(crate::db::init_db(&dir).unwrap());

            assert!(dataset_db_path(root.path(), id).is_file(), "id {}", id);
        }
    }

    #[test]
    fn restoring_a_dataset_over_itself_is_rejected() {
        let root = Path::new("/app-data");
        let active_dir = datasets::dataset_dir_from_root(root, "profile-b");
        let target = active_dir.join(DB_FILE_NAME);

        assert!(!is_restorable_source(&target, &target, root, &active_dir));
    }

    #[test]
    fn restoring_from_a_sibling_dataset_is_rejected() {
        let root = Path::new("/app-data");

        let active_dir = datasets::dataset_dir_from_root(root, "profile-b");
        let sibling = dataset_db_path(root, "profile-a");
        assert!(!is_restorable_source(
            &sibling,
            &active_dir.join(DB_FILE_NAME),
            root,
            &active_dir
        ));
        assert!(!is_restorable_source(
            &dataset_db_path(root, "default"),
            &active_dir.join(DB_FILE_NAME),
            root,
            &active_dir
        ));

        // Default's dataset dir is the root, so its siblings sit *inside* it.
        let default_dir = datasets::dataset_dir_from_root(root, "default");
        assert!(!is_restorable_source(
            &sibling,
            &default_dir.join(DB_FILE_NAME),
            root,
            &default_dir
        ));
    }

    #[test]
    fn restoring_from_a_file_in_the_active_dataset_directory_is_allowed() {
        let root = Path::new("/app-data");
        let active_dir = datasets::dataset_dir_from_root(root, "profile-b");

        assert!(is_restorable_source(
            &active_dir.join("manual-backup.db"),
            &active_dir.join(DB_FILE_NAME),
            root,
            &active_dir
        ));
    }

    #[test]
    fn restoring_from_a_backup_outside_the_app_data_root_is_allowed() {
        let root = Path::new("/app-data");
        let active_dir = datasets::dataset_dir_from_root(root, "profile-b");

        assert!(is_restorable_source(
            Path::new("/Users/someone/Documents/nixus-backup.db"),
            &active_dir.join(DB_FILE_NAME),
            root,
            &active_dir
        ));
    }

    /// A backup exported before the rename carries the old filename forever, and the
    /// user has no way to know the app renamed itself. The restore path must key off
    /// the file's *contents*, never its name.
    #[test]
    fn a_backup_file_exported_under_the_legacy_name_is_still_restorable() {
        let dir = TempDir::new().unwrap();
        // Outside the app data root, exactly where an exported backup lives.
        let legacy_backup = dir.path().join("nkbaz-finance-backup-2026-01-01.db");
        let root = dir.path().join("app-data");

        let source_dir = root.join("source");
        let source = crate::db::init_db(&source_dir).expect("init_db succeeds");
        checkpoint_for_export(&source).expect("checkpoint succeeds");
        copy_db_to_path(&source_dir.join(DB_FILE_NAME), &legacy_backup).expect("copy succeeds");
        drop(source);

        validate_backup_file(&legacy_backup).expect("a legacy-named backup is still valid");

        let target_dir = root.join("target");
        let mut live = crate::db::init_db(&target_dir).expect("init_db succeeds");
        live.execute(
            "INSERT INTO budget_groups (id, name) VALUES (1, 'to be replaced')",
            [],
        )
        .expect("seed");

        let db_path = target_dir.join(DB_FILE_NAME);
        assert!(is_restorable_source(
            &legacy_backup,
            &db_path,
            &root,
            &target_dir
        ));
        crate::db::backup::restore_from_file(&mut live, &db_path, &legacy_backup)
            .expect("a legacy-named backup restores");

        let groups: i64 = live
            .query_row("SELECT COUNT(*) FROM budget_groups", [], |row| row.get(0))
            .expect("count readable");
        assert_eq!(
            groups, 0,
            "the legacy backup's contents must have replaced the live data"
        );
    }

    /// Drives the production export path — `checkpoint_for_export`, then `copy_db_to_path`,
    /// in that order — and proves a stored project image survives the round trip.
    ///
    /// The checkpoint belongs inside the tested path: both this export and dataset migration
    /// copy only the main database file, so a multi-megabyte BLOB left stranded in `-wal` is
    /// exactly the failure this test has to be able to see.
    #[test]
    fn an_exported_backup_restores_a_project_image_byte_identically() {
        let dir = TempDir::new().expect("temp dir");
        let db_path = dir.path().join(DB_FILE_NAME);
        let backup_path = dir.path().join("nixus-backup.db");

        let mut conn = crate::db::init_db(dir.path()).expect("init_db succeeds");
        conn.execute(
            "INSERT INTO projects (id, name, target_cents) VALUES (1, 'Kitchen', 500000)",
            [],
        )
        .expect("seed project");
        // Incompressible, and large enough to span pages the WAL would otherwise hold.
        let payload: Vec<u8> = conn
            .query_row("SELECT randomblob(262144)", [], |row| row.get(0))
            .expect("incompressible payload");
        crate::db::projects::upsert_project_image(
            &conn,
            1,
            &crate::db::projects::ProjectImageWrite {
                mime_type: "image/png",
                original_filename: "cover.png",
                bytes: &payload,
                thumbnail: None,
            },
        )
        .expect("the image is stored");

        checkpoint_for_export(&conn).expect("the checkpoint succeeds");
        copy_db_to_path(&db_path, &backup_path).expect("the copy succeeds");

        conn.execute("DELETE FROM project_images", [])
            .expect("the live image is wiped");
        assert!(
            crate::db::projects::get_project_image(&conn, 1)
                .expect("the image read succeeds")
                .is_none(),
            "the wipe must really remove the image, or the restore below would prove nothing"
        );

        crate::db::backup::restore_from_file(&mut conn, &db_path, &backup_path)
            .expect("the restore succeeds");

        let restored = crate::db::projects::get_project_image(&conn, 1)
            .expect("the image read succeeds")
            .expect("the image survives the backup round trip");
        assert_eq!(
            restored.image_bytes.as_deref(),
            Some(payload.as_slice()),
            "the restored BLOB must be byte-identical"
        );
        assert_eq!(
            restored.byte_size,
            i64::try_from(payload.len()).expect("the payload length fits an i64")
        );
    }

    /// Read-only evidence for the avatar store: a dataset backup is a copy of ONE file, so an
    /// account's profile picture must be absent from it.
    ///
    /// Asserted rather than reasoned about, because the exclusion is structural and therefore
    /// invisible: nothing in `export_backup` mentions avatars, so a later change that reached for
    /// `global_root` instead of the dataset directory — or added the avatar table to the dataset
    /// schema — would start shipping one account's face inside a file the user hands to another
    /// machine, and no existing test would notice.
    #[test]
    fn an_exported_backup_carries_no_avatar_data() {
        let root = TempDir::new().expect("temp dir");
        let db_path = root.path().join(DB_FILE_NAME);
        let backup_path = root.path().join("nixus-backup.db");

        let conn = crate::db::init_db(root.path()).expect("init_db succeeds");

        // A populated avatar store, sitting exactly where the app puts it: beside the dataset,
        // under the global root's `profiles/` directory.
        let profiles = crate::profile_store::profiles_dir(root.path());
        crate::avatar_store::save_avatar(
            &profiles,
            "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
            &crate::projects::image::rendered_test_image(
                64,
                64,
                false,
                crate::projects::image::ProjectImageFormat::Png,
            ),
            "image/png",
        )
        .expect("the avatar is stored");
        assert!(
            crate::avatar_store::avatars_db_path(&profiles).is_file(),
            "the fixture must exist, or the exclusion below proves nothing"
        );

        checkpoint_for_export(&conn).expect("the checkpoint succeeds");
        copy_db_to_path(&db_path, &backup_path).expect("the copy succeeds");

        let exported = Connection::open(&backup_path).expect("the backup opens");
        let avatar_tables: i64 = exported
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'user_avatars'",
                [],
                |row| row.get(0),
            )
            .expect("the schema read succeeds");
        assert_eq!(
            avatar_tables, 0,
            "the dataset schema must never carry the avatar table"
        );

        // The backup is the dataset file itself, never the avatar database.
        assert_ne!(backup_path, crate::avatar_store::avatars_db_path(&profiles));
        assert!(
            crate::avatar_store::avatars_db_path(&profiles).is_file(),
            "an export must leave the avatar store untouched"
        );
    }

    /// REVIEW FIX (story 37.2): `PRAGMA wal_checkpoint(TRUNCATE)` reports contention in the row it
    /// RETURNS, never as an error, so `execute_batch` read a blocked checkpoint as a success and
    /// the caller then copied `nixus.db` while committed pages were still in `-wal`.
    #[test]
    fn a_checkpoint_blocked_by_another_reader_is_a_failure_and_not_a_silent_success() {
        let dir = TempDir::new().expect("temp dir");
        let db = dir.path().join("nixus.db");

        let writer = Connection::open(&db).expect("open");
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE t (id INTEGER PRIMARY KEY);
                 INSERT INTO t (id) VALUES (1);",
            )
            .expect("a committed row in the WAL");

        // An uncontended checkpoint succeeds and empties the log.
        checkpoint_for_export(&writer).expect("an uncontended checkpoint succeeds");

        // A second connection holding a read transaction blocks the truncation.
        writer
            .execute_batch("INSERT INTO t (id) VALUES (2);")
            .expect("another committed row");
        let reader = Connection::open(&db).expect("open");
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM t;")
            .expect("a read transaction is open");

        let blocked = checkpoint_for_export(&writer)
            .expect_err("a checkpoint another connection blocks must not read as success");
        assert!(matches!(blocked, AppError::Database { .. }), "{blocked:?}");

        reader
            .execute_batch("COMMIT;")
            .expect("the reader releases");
        checkpoint_for_export(&writer).expect("and then it succeeds again");
    }
}

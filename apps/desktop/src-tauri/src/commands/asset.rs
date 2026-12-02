use tauri::State;

use crate::db::asset as asset_db;
use crate::db::audit as audit_db;
use crate::db::net_worth as net_worth_db;
use crate::db::{ActiveDataset, DbState};
use crate::error::AppError;
use crate::models::{CreateAssetInput, PassiveAsset, UpdateAssetInput};

#[tauri::command(rename_all = "snake_case")]
pub fn create_asset(
    state: State<DbState>,
    name: String,
    asset_type: String,
    value_cents: i64,
) -> Result<PassiveAsset, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let input = CreateAssetInput {
        name,
        asset_type,
        value_cents,
    };
    let result = active.write(|tx| asset_db::insert_asset(tx, &input))?;

    let details = serde_json::to_string(&result).unwrap_or_default();
    audit_db::record(
        &active,
        "passive_asset",
        result.id,
        "create",
        None,
        Some(&details),
    );

    if let Err(e) = active.write(|tx| net_worth_db::record_net_worth_snapshot(tx)) {
        tracing::error!("Failed to record snapshot: {}", e);
    }
    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_assets(state: State<DbState>) -> Result<Vec<PassiveAsset>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    asset_db::get_all_assets(conn)
}

#[tauri::command(rename_all = "snake_case")]
pub fn update_asset_value(
    state: State<DbState>,
    id: i64,
    value_cents: i64,
) -> Result<PassiveAsset, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let (old_value, asset) =
        active.write(|tx| asset_db::update_asset_value(tx, id, value_cents))?;

    audit_db::record(
        &active,
        "passive_asset",
        id,
        "value_update",
        Some(&old_value.to_string()),
        Some(&value_cents.to_string()),
    );

    if let Err(e) = active.write(|tx| net_worth_db::record_net_worth_snapshot(tx)) {
        tracing::error!("Failed to record snapshot: {}", e);
    }

    Ok(asset)
}

#[tauri::command(rename_all = "snake_case")]
pub fn update_asset(
    state: State<DbState>,
    id: i64,
    name: String,
    asset_type: String,
) -> Result<PassiveAsset, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let old_json = get_asset_json(conn, id);

    let input = UpdateAssetInput { name, asset_type };
    let result = active.write(|tx| asset_db::update_asset(tx, id, &input))?;

    let new_json = serde_json::to_string(&result).unwrap_or_default();
    audit_db::record(
        &active,
        "passive_asset",
        id,
        "update",
        old_json.as_deref(),
        Some(&new_json),
    );

    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub fn set_asset_share_with_household(
    state: State<DbState>,
    id: i64,
    share_with_household: bool,
) -> Result<PassiveAsset, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    share_asset_with_household(&active, id, share_with_household)
}

/// The body of the command above, taking the dataset rather than the lock so the audit claim is
/// assertable without a Tauri runtime.
fn share_asset_with_household(
    active: &ActiveDataset,
    id: i64,
    share_with_household: bool,
) -> Result<PassiveAsset, AppError> {
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let before = asset_db::get_asset_by_id(conn, id)?.share_with_household;
    let result =
        active.write(|tx| asset_db::set_share_with_household(tx, id, share_with_household))?;

    // The flag alone, for the same reason as on an account: a sharing decision must not persist a
    // second copy of the value, and a toggle that changed nothing writes no entry.
    if before != result.share_with_household {
        audit_db::record(
            active,
            "passive_asset",
            id,
            "share_with_household",
            Some(&before.to_string()),
            Some(&result.share_with_household.to_string()),
        );
    }

    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub fn delete_asset(state: State<DbState>, id: i64) -> Result<(), AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let old_json = get_asset_json(conn, id);

    active.write(|tx| asset_db::delete_asset(tx, id))?;

    audit_db::record(
        &active,
        "passive_asset",
        id,
        "delete",
        old_json.as_deref(),
        None,
    );

    if let Err(e) = active.write(|tx| net_worth_db::record_net_worth_snapshot(tx)) {
        tracing::error!("Failed to record snapshot: {}", e);
    }
    Ok(())
}

fn get_asset_json(conn: &rusqlite::Connection, id: i64) -> Option<String> {
    asset_db::get_asset_by_id(conn, id)
        .ok()
        .and_then(|asset| serde_json::to_string(&asset).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    fn dataset() -> (TempDir, ActiveDataset) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        (
            dir,
            ActiveDataset {
                read_only: crate::db::ReadOnly::No,
                id: Some("share-test".to_string()),
                conn: Some(conn),
                capture: None,
            },
        )
    }

    fn row_without_the_flag(asset: &PassiveAsset) -> serde_json::Value {
        let mut json = serde_json::to_value(asset).expect("the row serializes");
        json.as_object_mut()
            .expect("an object")
            .remove("share_with_household");

        json
    }

    /// AC: the same claim for an asset — an audit entry, and nothing but the flag moves.
    #[test]
    fn sharing_an_asset_writes_an_audit_entry_and_moves_nothing_else() {
        let (_dir, active) = dataset();
        let input = CreateAssetInput {
            name: "Maison".to_string(),
            asset_type: "real_estate".to_string(),
            value_cents: 42_000_000,
        };
        let before = active
            .write(|tx| asset_db::insert_asset(tx, &input))
            .expect("the asset seeds");
        assert!(
            !before.share_with_household,
            "FR-17: an asset starts unshared"
        );

        let after =
            share_asset_with_household(&active, before.id, true).expect("the member shares it");

        assert!(after.share_with_household);
        assert_eq!(
            row_without_the_flag(&after),
            row_without_the_flag(&before),
            "nothing but the flag may move — not the name, not the value, not updated_at"
        );

        let conn = active.conn.as_ref().expect("a connection");
        let entry: (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT action, old_value, new_value FROM audit_log \
                 WHERE entity_type = 'passive_asset' AND entity_id = ?1 ORDER BY id DESC LIMIT 1",
                [before.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("the audit entry reads");
        assert_eq!(
            (entry.0.as_str(), entry.1.as_deref(), entry.2.as_deref()),
            ("share_with_household", Some("false"), Some("true"))
        );
    }
}

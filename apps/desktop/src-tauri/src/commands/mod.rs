pub mod account;
pub mod ai_memory;
pub mod asset;
pub mod auth;
pub mod auth_listener;
pub mod backup;
pub mod billing;
pub mod budget;
pub mod budget_template;
pub mod capability_gate;
pub mod car_module_gate;
pub mod chat;
pub mod chat_proposal;
pub mod chat_transcript;
pub mod cloud_ai;
pub mod cloud_link;
pub mod danger_zone;
pub mod dashboard;
pub mod datasets;
pub mod expense;
pub mod financial_health;
pub mod home;
pub mod household;
pub mod household_admin;
pub mod household_budget;
pub mod household_duplicates;
pub mod household_ledger;
pub mod household_move;
pub mod household_summary;
pub mod import;
pub mod income;
pub mod insights_gate;
pub mod maintenance;
pub mod net_worth;
pub mod onboarding;
pub mod profile;
pub mod projection;
pub mod projects;
pub mod recurring;
pub mod recurring_income;
pub mod recurring_transfer;
pub mod retirement;
pub mod settings;
pub mod spending_trends;
pub mod stock;
pub mod sync;
pub mod yearly_summary;

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::datasets::active_dataset_dir;
use crate::db::DbState;
use crate::error::AppError;

#[derive(Serialize)]
pub struct DbStatus {
    pub db_path: String,
    pub wal_mode: bool,
    pub schema_version: i64,
    pub migrations_applied: i64,
}

#[tauri::command]
pub fn get_db_status(app: AppHandle, state: State<DbState>) -> Result<DbStatus, AppError> {
    let db_path = active_dataset_dir(&app)?.join(crate::datasets::DB_FILE_NAME);

    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;

    let schema_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |row| row.get(0),
    )?;

    let migrations_applied: i64 =
        conn.query_row("SELECT COUNT(*) FROM schema_version", [], |row| row.get(0))?;

    Ok(DbStatus {
        db_path: db_path.to_string_lossy().to_string(),
        wal_mode: journal_mode == "wal",
        schema_version,
        migrations_applied,
    })
}

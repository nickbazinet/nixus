use tauri::State;

use crate::commands::insights_gate;
use crate::db::projection as projection_db;
use crate::db::DbState;
use crate::error::AppError;
use crate::models::ProjectionInput;

#[tauri::command(rename_all = "snake_case")]
pub async fn get_projection_input(state: State<'_, DbState>) -> Result<ProjectionInput, AppError> {
    insights_gate::require_insights().await?;
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    projection_db::get_projection_input(conn)
}

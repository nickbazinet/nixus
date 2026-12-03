use tauri::State;

use crate::db::yearly_summary as yearly_summary_db;
use crate::db::DbState;
use crate::error::AppError;
use crate::models::YearlySummaryData;

// Deliberately NOT capability-gated (Insights IG-8): Today's year-to-date card, Home's greeting and
// Net worth read this same command and stay free. The Year summary page is gated at the destination.
#[tauri::command(rename_all = "snake_case")]
pub fn get_yearly_summary(state: State<DbState>, year: i32) -> Result<YearlySummaryData, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let shares = crate::commands::net_worth::contributions(&active)?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    yearly_summary_db::get_yearly_summary(conn, year, shares.as_deref())
}

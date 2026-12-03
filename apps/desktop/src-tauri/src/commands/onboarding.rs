use serde::Serialize;
use tauri::{AppHandle, State};

use crate::commands::datasets::find_registered;
use crate::datasets;
use crate::db::onboarding as onboarding_db;
use crate::db::DbState;
use crate::error::AppError;

#[derive(Serialize)]
pub struct OnboardingStatus {
    pub needs_onboarding: bool,
    pub setup_incomplete: bool,
}

/// A household ledger has no first-run: it is created empty on purpose ("Nothing — start empty")
/// or from what its members moved in, and its empty budget has its own "Add group" state. The
/// personal starter template is never offered there, so the gate never sends a household to it.
fn status_for(has_data: bool, completed: bool, household: bool) -> OnboardingStatus {
    if household {
        return OnboardingStatus {
            needs_onboarding: false,
            setup_incomplete: false,
        };
    }
    OnboardingStatus {
        needs_onboarding: !has_data && !completed,
        setup_incomplete: completed && !has_data,
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn check_onboarding_status(
    app: AppHandle,
    state: State<DbState>,
) -> Result<OnboardingStatus, AppError> {
    let active_id = datasets::active_dataset_id(&state)?;
    // An unreadable registry degrades to the personal answer rather than blocking the dashboard.
    let household = datasets::load_registry(&app)
        .ok()
        .and_then(|entries| find_registered(entries, &active_id).ok())
        .is_some_and(|entry| entry.kind.is_household());

    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let has_data = onboarding_db::has_budget_data(conn)?;
    let completed = onboarding_db::is_completed(conn);

    Ok(status_for(has_data, completed, household))
}

#[tauri::command(rename_all = "snake_case")]
pub fn complete_onboarding(state: State<DbState>) -> Result<(), AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    active.write(|tx| onboarding_db::set_completed(tx))
}

#[cfg(test)]
mod tests {
    use super::status_for;

    #[test]
    fn an_empty_household_never_needs_onboarding() {
        let status = status_for(false, false, true);
        assert!(!status.needs_onboarding);
        assert!(!status.setup_incomplete);
    }

    #[test]
    fn an_empty_personal_profile_still_does() {
        assert!(status_for(false, false, false).needs_onboarding);
        assert!(status_for(false, true, false).setup_incomplete);
    }
}

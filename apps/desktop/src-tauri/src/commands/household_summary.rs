//! The household glance on a member's PERSONAL Today (FR-37, UX-DR14, mockup `07-p-today`).
//!
//! Two commands and nothing else:
//!
//! - `household_cache_summary` runs while the SHARED ledger is still open — the swap calls it
//!   before it switches — because one dataset is open at a time (AD-6) and the personal view can
//!   therefore never read the household's balances itself.
//! - `household_summary` answers from the cache with no dataset read and no network call, which is
//!   what lets Today render the card on the first frame (NFR-8).
//!
//! Where the figures are kept and why it is not a dataset table is argued in
//! `household::summary`.

use tauri::{AppHandle, Manager};

use crate::datasets;
use crate::db::{dashboard as dashboard_db, net_worth as net_worth_db, DbState};
use crate::error::AppError;
use crate::household::{state as household_state, summary as household_summary};

/// `household::summary`'s file, flattened for the card: it adds the one DERIVED answer
/// (`partner_changed`) and drops the markers that answer is made of, so no surface can grow its
/// own opinion about what "since then" means.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HouseholdSummaryView {
    pub household_id: String,
    pub household_name: String,
    pub net_worth_cents: i64,
    pub budget_left_cents: i64,
    /// RFC 3339, rendered as "As of <time>".
    pub as_of: String,
    /// FR-37: a head seen since the figures were taken. False when nothing has polled — the line
    /// is then absent rather than wrong.
    pub partner_changed: bool,
    pub partner_name: Option<String>,
}

/// What the household's sync had applied from the OTHER members when the figures were read.
///
/// This install's own segments are excluded: a member's own changes are already in the figures,
/// and counting them would make the card claim the partner had edited whenever the member had.
/// `None` when the dataset has no sync state yet (nothing has ever been applied), which reads as
/// "no marker" and never as "nothing changed".
fn applied_head(conn: &rusqlite::Connection) -> Option<String> {
    let install: Option<String> = conn
        .query_row(
            "SELECT install_id FROM sync_state WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .ok();

    conn.query_row(
        "SELECT group_concat(marker, ',') FROM (
             SELECT install || ':' || seq || ':' || applied_offset AS marker
             FROM sync_applied_vector
             WHERE install IS NOT ?1
             ORDER BY install
         )",
        rusqlite::params![install],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// Takes the glance, if the shared ledger is the one open. Answers whether it did.
///
/// A no-op everywhere else — in personal view, with nothing open, for a non-member — so the swap
/// may call it unconditionally and the decision of WHEN there is something to cache stays in one
/// place. Its failures are the caller's to ignore: a glance that could not be computed must never
/// stop a member from leaving the household view.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_cache_summary(app: AppHandle) -> Result<bool, AppError> {
    let root = datasets::global_root(&app)?;
    let Some(subject) = crate::commands::auth::current_subject().await.ok() else {
        return Ok(false);
    };
    let Some(known) = household_state::load(&root, &subject) else {
        return Ok(false);
    };
    let Some(household_dataset_id) = known.dataset_id.clone() else {
        return Ok(false);
    };

    let state = app.state::<DbState>();
    if datasets::active_dataset_id(&state).ok().as_deref() != Some(household_dataset_id.as_str()) {
        return Ok(false);
    }

    let (net_worth_cents, budget_left_cents, head_seen) = {
        let active = state.0.lock().map_err(|error| AppError::Database {
            message: error.to_string(),
        })?;
        let shares = crate::commands::net_worth::contributions(&active)?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

        let now = chrono::Local::now();
        let net_worth = net_worth_db::get_current_net_worth(conn, shares.as_deref())?;
        let budget = dashboard_db::get_budget_summary(
            conn,
            now.format("%Y").to_string().parse::<i32>().unwrap_or(0),
            now.format("%m").to_string().parse::<i32>().unwrap_or(1),
        )?;

        (
            net_worth.total_cents,
            budget.remaining_cents,
            applied_head(conn),
        )
    };

    household_summary::save(
        &root,
        &household_summary::HouseholdSummary {
            household_id: known.household_id.clone(),
            household_name: known.household_name.clone(),
            member_sub: subject,
            net_worth_cents,
            budget_left_cents,
            as_of: chrono::Utc::now().to_rfc3339(),
            partner_name: known.partner.as_ref().map(|p| p.display_name.clone()),
            head_seen,
            partner_head: None,
        },
    )?;

    // Story 40.1 / FR-14: this call IS the moment the member leaves household view (the swap makes
    // it while the shared ledger is still open), so it is also where "you last looked" is recorded
    // — in the household dataset's own `config`, in SQLite's clock, which is the only clock the
    // field states the feed reads are stamped in.
    {
        let active = state.0.lock().map_err(|error| AppError::Database {
            message: error.to_string(),
        })?;
        active.write_uncaptured(crate::db::household::mark_household_view_left)?;
    }

    Ok(true)
}

/// The cached glance, or `None` for a member who has never opened the household on this computer
/// (and for everybody who is not a member).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_summary(app: AppHandle) -> Result<Option<HouseholdSummaryView>, AppError> {
    let root = datasets::global_root(&app)?;
    let Some(subject) = crate::commands::auth::current_subject().await.ok() else {
        return Ok(None);
    };

    Ok(
        household_summary::load(&root, &subject).map(|cached| HouseholdSummaryView {
            household_id: cached.household_id.clone(),
            household_name: cached.household_name.clone(),
            net_worth_cents: cached.net_worth_cents,
            budget_left_cents: cached.budget_left_cents,
            as_of: cached.as_of.clone(),
            partner_changed: cached.partner_changed(),
            partner_name: cached.partner_name.clone(),
        }),
    )
}

//! "Add to household budget" over IPC (FR-24, FR-25, FR-26, Story 39.2).
//!
//! Separate from `commands::household` (the lifecycle) and `commands::household_admin` (the
//! service) for the reason `household_ledger` is: nothing here asks anything of the network. The
//! member may be offline — the promise of the dialog's last line is exactly that — so every
//! command is a local transaction plus a queued message that leaves when the computer next can.
//!
//! WHO MAY: an `active` member, in their PERSONAL view. `grace` may not (HD-9: a read-only
//! session's messages could never be published), a `removed` member has no household, and the
//! household view refuses outright — assigning a household expense to the household is not a
//! thing, and the queue lives in the personal dataset anyway.

use tauri::{AppHandle, State};

use crate::db::household_links::{self as links_db, AssignedExpense};
use crate::db::{audit as audit_db, expense as expense_db, DbState};
use crate::error::AppError;
use crate::household::assign::{self, ChosenCategory, Sender};
use crate::household::categories::{self, HouseholdCategory};
use crate::household::state as household_state;

/// The member's last-known household categories, for the dialog's picker (FR-24).
///
/// Read from this computer's cache rather than from the household dataset: the dialog opens in the
/// PERSONAL view, and this process holds one dataset open at a time. The cache is refreshed
/// whenever the household view is open (`household::publisher`'s cycle), so "last known" is
/// honest — and an empty answer is not an error, it is a member who has not opened the shared
/// ledger on this computer yet.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_budget_categories(
    app: AppHandle,
) -> Result<Vec<HouseholdCategory>, AppError> {
    let root = crate::datasets::global_root(&app)?;
    let Some(state) = member(&app).await else {
        return Ok(Vec::new());
    };

    Ok(categories::load(&root, &state.household_id))
}

/// Which expenses of the open dataset are in the household budget, for the chip.
///
/// One call per LIST, not per row (`household_row_attribution`'s shape): a month of transactions
/// is one IPC round trip.
#[tauri::command(rename_all = "snake_case")]
pub fn household_assigned_expenses(
    state: State<DbState>,
) -> Result<Vec<AssignedExpense>, AppError> {
    let active = lock(&state)?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    links_db::assigned_expenses(conn)
}

/// Adds one or more personal expenses to the household budget (FR-24).
///
/// Each expense is its own transaction — the queued message and the link commit together (AC 2) —
/// so a bulk selection that fails half way has delivered exactly the half that succeeded, with no
/// expense left showing a chip for a message that was never queued.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_assign_expenses(
    app: AppHandle,
    state: State<'_, DbState>,
    expense_ids: Vec<i64>,
    category_name: String,
    category_identity: Option<String>,
) -> Result<usize, AppError> {
    let sender_state = active_member(&app).await?;
    let now = chrono::Utc::now();

    let active = lock(&state)?;
    let install = install_of(&active)?;

    let mut assigned = 0;
    for expense_id in &expense_ids {
        active.write(|tx| {
            assign::assign(
                tx,
                &Sender {
                    household_id: &sender_state.household_id,
                    member_sub: &sender_state.member_sub,
                    install: &install,
                },
                *expense_id,
                &ChosenCategory {
                    name: &category_name,
                    identity: category_identity.as_deref(),
                },
                now,
            )
        })?;
        audit_db::record(
            &active,
            "expense",
            *expense_id,
            "household_assign",
            None,
            Some(&category_name),
        );
        assigned += 1;
    }

    Ok(assigned)
}

/// "Remove from household budget" (FR-26): the shared copy goes, the original stays.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_remove_from_budget(
    app: AppHandle,
    state: State<'_, DbState>,
    expense_ids: Vec<i64>,
) -> Result<usize, AppError> {
    active_member(&app).await?;
    let now = chrono::Utc::now();

    let active = lock(&state)?;
    let install = install_of(&active)?;

    let mut removed = 0;
    for expense_id in &expense_ids {
        if active.write(|tx| assign::unassign(tx, &install, *expense_id, now))? {
            audit_db::record(
                &active,
                "expense",
                *expense_id,
                "household_unassign",
                None,
                None,
            );
            removed += 1;
        }
    }

    Ok(removed)
}

/// Deleting an assigned original, with the member's answer to "Remove both / Keep the household
/// copy" (AC 5).
///
/// ONE transaction for both halves, which is why this is a command of its own rather than two
/// calls from the surface: the alternative order can delete the original and then fail to tell the
/// household, leaving a shared copy nothing can ever remove.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_delete_assigned_expense(
    app: AppHandle,
    state: State<'_, DbState>,
    expense_id: i64,
    keep_household_copy: bool,
) -> Result<(), AppError> {
    active_member(&app).await?;
    let now = chrono::Utc::now();

    let active = lock(&state)?;
    let install = install_of(&active)?;

    active.write(|tx| {
        if keep_household_copy {
            // No message at all: the copy becomes the household's own row, and with the link gone
            // nothing of mine can reach it again.
            assign::forget_link(tx, expense_id)?;
        } else {
            assign::unassign(tx, &install, expense_id, now)?;
        }

        expense_db::delete_expense(tx, expense_id)?;

        Ok(())
    })?;

    audit_db::record(&active, "expense", expense_id, "delete", None, None);

    Ok(())
}

fn lock<'a>(
    state: &'a State<'_, DbState>,
) -> Result<std::sync::MutexGuard<'a, crate::db::ActiveDataset>, AppError> {
    state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })
}

/// This computer's install id, which is the middle field of every `seq` (39.1).
fn install_of(active: &crate::db::ActiveDataset) -> Result<String, AppError> {
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    Ok(crate::sync::state::ensure_install_on(conn)?.install_id)
}

/// What this computer knows about the signed-in member's household, or `None`.
async fn member(app: &AppHandle) -> Option<household_state::HouseholdState> {
    let root = crate::datasets::global_root(app).ok()?;
    let subject = crate::commands::auth::current_subject().await.ok()?;

    household_state::load(&root, &subject)
}

/// The membership an assignment needs, or the refusal that states why there is none.
async fn active_member(app: &AppHandle) -> Result<household_state::HouseholdState, AppError> {
    // The household view is refused first: it is the one case where the member IS active and the
    // operation still makes no sense.
    crate::commands::household::refuse_on_active_household(app, "add to the household budget")?;

    let Some(state) = member(app).await else {
        return Err(crate::commands::household::unsupported_operation(
            "add to the household budget without a household",
        ));
    };
    if state.status != "active" {
        return Err(AppError::Household {
            code: crate::db::HOUSEHOLD_READ_ONLY_CODE.to_string(),
            message: "This household is read-only right now.".to_string(),
            recoverable: false,
        });
    }

    Ok(state)
}

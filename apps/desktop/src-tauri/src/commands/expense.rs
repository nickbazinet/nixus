use tauri::State;

use crate::db::account::BalanceChange;
use crate::db::audit as audit_db;
use crate::db::expense as expense_db;
use crate::db::{ActiveDataset, DbState};
use crate::error::AppError;
use crate::models::{CreateExpenseInput, Expense, UpdateExpenseInput};

#[tauri::command(rename_all = "snake_case")]
pub fn create_expense(
    state: State<DbState>,
    merchant: String,
    amount_cents: i64,
    budget_category_id: i64,
    date: String,
    account_id: Option<i64>,
) -> Result<Expense, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let input = CreateExpenseInput {
        merchant,
        amount_cents,
        budget_category_id,
        date,
        account_id,
    };
    let result = active.write(|tx| expense_db::insert_expense_with_balance_changes(tx, &input))?;
    let expense = result.expense;

    let details = serde_json::to_string(&expense).unwrap_or_default();
    audit_db::record(
        &active,
        "expense",
        expense.id,
        "create",
        None,
        Some(&details),
    );
    record_account_balance_changes(&active, &result.balance_changes);

    Ok(expense)
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_expenses(
    state: State<DbState>,
    year: i32,
    month: u32,
) -> Result<Vec<Expense>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    expense_db::get_expenses_by_month(conn, year, month)
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_latest_expense(state: State<DbState>) -> Result<Option<Expense>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    expense_db::get_latest_expense(conn)
}

#[tauri::command(rename_all = "snake_case")]
pub fn update_expense(
    state: State<DbState>,
    id: i64,
    merchant: String,
    amount_cents: i64,
    budget_category_id: i64,
    date: String,
    account_id: Option<i64>,
) -> Result<Expense, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    // Fetch old value before update
    let old_json = get_expense_json(conn, id);

    let input = UpdateExpenseInput {
        merchant,
        amount_cents,
        budget_category_id,
        date,
        account_id,
    };
    // FR-25, Story 39.2: an expense that is in the household budget owes the household another
    // `assign_upsert` for its new amount, date or merchant — in the SAME transaction as the edit,
    // so a committed change can never be missing its message. A no-op for every unassigned
    // expense, and for every row of a household dataset (nothing there holds a link), so a
    // household copy cannot trigger a personal change.
    let result = active.write(|tx| {
        let updated = expense_db::update_expense(tx, id, &input)?;
        let install = crate::sync::state::ensure_install_on(tx)?.install_id;
        crate::household::assign::reenqueue_after_edit(tx, &install, id, chrono::Utc::now())?;

        Ok(updated)
    })?;
    let expense = result.expense;

    let new_json = serde_json::to_string(&expense).unwrap_or_default();
    audit_db::record(
        &active,
        "expense",
        id,
        "update",
        old_json.as_deref(),
        Some(&new_json),
    );
    record_account_balance_changes(&active, &result.balance_changes);

    Ok(expense)
}

#[tauri::command(rename_all = "snake_case")]
pub fn delete_expense(state: State<DbState>, id: i64) -> Result<(), AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    // Fetch old value before delete
    let old_json = get_expense_json(conn, id);

    let balance_changes = active.write(|tx| expense_db::delete_expense(tx, id))?;

    audit_db::record(&active, "expense", id, "delete", old_json.as_deref(), None);
    record_account_balance_changes(&active, &balance_changes);

    Ok(())
}

fn get_expense_json(conn: &rusqlite::Connection, id: i64) -> Option<String> {
    conn.query_row(
        "SELECT id, merchant, amount_cents, budget_category_id, account_id, date, source, created_at FROM expenses WHERE id = ?1",
        rusqlite::params![id],
        |row| {
            Ok(Expense {
                id: row.get(0)?,
                merchant: row.get(1)?,
                amount_cents: row.get(2)?,
                budget_category_id: row.get(3)?,
                account_id: row.get(4)?,
                date: row.get(5)?,
                source: row.get(6)?,
                created_at: row.get(7)?,
            })
        },
    )
    .ok()
    .and_then(|e| serde_json::to_string(&e).ok())
}

fn record_account_balance_changes(active: &ActiveDataset, changes: &[BalanceChange]) {
    let mut summaries: Vec<(i64, i64, i64)> = Vec::new();
    for change in changes {
        if change.old_balance_cents == change.new_balance_cents {
            continue;
        }

        if let Some((_, _, new_balance_cents)) = summaries
            .iter_mut()
            .find(|(account_id, _, _)| *account_id == change.account_id)
        {
            *new_balance_cents = change.new_balance_cents;
        } else {
            summaries.push((
                change.account_id,
                change.old_balance_cents,
                change.new_balance_cents,
            ));
        }
    }

    if summaries.is_empty() {
        return;
    }

    for (account_id, old_balance_cents, new_balance_cents) in &summaries {
        audit_db::record(
            active,
            "account",
            *account_id,
            "balance_update",
            Some(&old_balance_cents.to_string()),
            Some(&new_balance_cents.to_string()),
        );
    }

    if let Err(e) = crate::commands::net_worth::record_snapshot(active) {
        tracing::error!("Failed to record snapshot: {}", e);
    }
}

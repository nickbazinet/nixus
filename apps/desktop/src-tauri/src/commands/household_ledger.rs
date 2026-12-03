//! HD-6 / FR-14 on the surface: which member last changed a row of the shared ledger.
//!
//! Separate from `commands::household` (the LIFECYCLE, whose sequences carry the safety argument)
//! and from `commands::household_admin` (the service's roster and invitations) because this one
//! asks nothing of the network and nothing of a membership: it is a read of the open dataset's own
//! sync bookkeeping, and it must answer while offline.
//!
//! DISPLAY ONLY, which the shape enforces as far as a shape can: the answer carries a `member_sub`
//! and a timestamp and nothing a decision could be made from. Every member can write every roster
//! entry of their own household, so an attribution could only ever name someone already inside
//! the household — which is why it is fine for a cue and would not be fine for an authorization
//! input (HD-6).

use tauri::State;

use crate::db::sync_roster::{self, RowAttribution};
use crate::db::DbState;
use crate::error::AppError;

/// The tables whose rows carry an attributed cue (FR-11's money surfaces: Accounts, Assets,
/// Transactions, Income, Recurring).
///
/// An allow-list rather than any table name the caller sends: the parameter reaches a SQL join on
/// `table_name`, and a surface asking about `sync_state` or `chat_messages` would be answering a
/// question nobody asked with bookkeeping about a private table. Unknown names answer EMPTY rather
/// than erroring — a cue is not worth a toast, and a surface that gained a table before this list
/// did should render without attribution, not break.
const ATTRIBUTED_TABLES: &[&str] = &[
    "accounts",
    "passive_assets",
    "expenses",
    "income_entries",
    "income_sources",
    "recurring_expense_templates",
    "recurring_income_templates",
    "recurring_transfer_templates",
];

/// Every row of `table` the open dataset can attribute to a member, newest field state first.
///
/// One call per TABLE rather than per row: a surface renders a list, so a per-row command would be
/// one IPC round trip per account. The answer is empty in a personal dataset by construction —
/// nothing records a roster attribution there (`SyncScope::roster_entry` carries no `member_sub`
/// in account scope), so the caller needs no scope argument and cannot be told the wrong thing by
/// passing one.
#[tauri::command(rename_all = "snake_case")]
pub fn household_row_attribution(
    state: State<DbState>,
    table: String,
) -> Result<Vec<RowAttribution>, AppError> {
    if !ATTRIBUTED_TABLES.contains(&table.as_str()) {
        return Ok(Vec::new());
    }

    let active = state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    sync_roster::row_attribution(conn, &table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_attributed_table_is_a_money_surface_fr_11_names() {
        // The guard that matters is the inverse one: a table that is not a money surface must not
        // be reachable through this command's `table` parameter.
        for table in ATTRIBUTED_TABLES {
            assert!(
                crate::sync::registry::TABLES
                    .iter()
                    .any(|rule| rule.table == *table),
                "{table} is not a classified synced table"
            );
        }

        for private in [
            "chat_messages",
            "chat_conversations",
            "config",
            "sync_state",
        ] {
            assert!(
                !ATTRIBUTED_TABLES.contains(&private),
                "{private} must not be reachable through a display cue"
            );
        }
    }
}

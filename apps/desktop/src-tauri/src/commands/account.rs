use tauri::State;

use crate::db::account as account_db;
use crate::db::audit as audit_db;
use crate::db::net_worth as net_worth_db;
use crate::db::projects as projects_db;
use crate::db::{ActiveDataset, DbState};
use crate::error::AppError;
use crate::models::{Account, CreateAccountInput, UpdateAccountInput};

#[tauri::command(rename_all = "snake_case")]
pub fn create_account(
    state: State<DbState>,
    name: String,
    institution: String,
    account_type: String,
    currency: String,
) -> Result<Account, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let input = CreateAccountInput {
        name,
        institution,
        account_type,
        currency,
    };
    let result = active.write(|tx| account_db::insert_account(tx, &input))?;

    let details = serde_json::to_string(&result).unwrap_or_default();
    audit_db::record(
        &active,
        "account",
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
pub fn get_accounts(state: State<DbState>) -> Result<Vec<Account>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    account_db::get_all_accounts(conn)
}

#[tauri::command(rename_all = "snake_case")]
pub fn update_account_balance(
    state: State<DbState>,
    id: i64,
    balance_cents: i64,
) -> Result<Account, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let (old_balance, account) =
        active.write(|tx| account_db::update_account_balance(tx, id, balance_cents))?;

    audit_db::record(
        &active,
        "account",
        id,
        "balance_update",
        Some(&old_balance.to_string()),
        Some(&balance_cents.to_string()),
    );

    if let Err(e) = active.write(|tx| net_worth_db::record_net_worth_snapshot(tx)) {
        tracing::error!("Failed to record snapshot: {}", e);
    }

    Ok(account)
}

#[tauri::command(rename_all = "snake_case")]
pub fn update_account(
    state: State<DbState>,
    id: i64,
    name: String,
    institution: String,
    account_type: String,
    currency: String,
) -> Result<Account, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let old_json = get_account_json(conn, id);

    let input = UpdateAccountInput {
        name,
        institution,
        account_type,
        currency,
    };
    let result = active.write(|tx| account_db::update_account(tx, id, &input))?;

    let new_json = serde_json::to_string(&result).unwrap_or_default();
    audit_db::record(
        &active,
        "account",
        id,
        "update",
        old_json.as_deref(),
        Some(&new_json),
    );

    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub fn set_account_share_with_household(
    state: State<DbState>,
    id: i64,
    share_with_household: bool,
) -> Result<Account, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    share_account_with_household(&active, id, share_with_household)
}

/// The body of the command above, taking the dataset rather than the lock so the audit claim
/// (an entry is written, and nothing but the flag moved) is assertable without a Tauri runtime.
fn share_account_with_household(
    active: &ActiveDataset,
    id: i64,
    share_with_household: bool,
) -> Result<Account, AppError> {
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let before = account_db::get_account_by_id(conn, id)?.share_with_household;
    let result =
        active.write(|tx| account_db::set_share_with_household(tx, id, share_with_household))?;

    // The recorded values are the FLAG and not the row: an audit entry for a sharing decision must
    // not persist a second copy of the balance, and a reader of the log sees exactly what the
    // member changed. A toggle that changed nothing writes no entry — the log is a record of
    // decisions taken, not of buttons pressed.
    if before != result.share_with_household {
        audit_db::record(
            active,
            "account",
            id,
            "share_with_household",
            Some(&before.to_string()),
            Some(&result.share_with_household.to_string()),
        );
    }

    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub fn delete_account(state: State<DbState>, id: i64) -> Result<(), AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let old_json = get_account_json(conn, id);

    // Two layers, one behaviour: `project_contributions.account_id ON DELETE RESTRICT` is the
    // invariant, this guard is its voice. Their predicates must stay identical — the guard is not
    // filtered to active projects — or an unguarded case reaches the user as a raw
    // "FOREIGN KEY constraint failed" from the global `From<rusqlite::Error>` impl.
    let funded_projects = projects_db::get_project_names_funded_by_account(conn, id)?;
    if !funded_projects.is_empty() {
        return Err(AppError::Validation {
            message: format!(
                "This account still holds money set aside for: {}. Delete those contributions first.",
                funded_projects.join(", ")
            ),
            field: Some("id".to_string()),
        });
    }

    active.write(|tx| account_db::delete_account(tx, id))?;

    audit_db::record(&active, "account", id, "delete", old_json.as_deref(), None);

    if let Err(e) = active.write(|tx| net_worth_db::record_net_worth_snapshot(tx)) {
        tracing::error!("Failed to record snapshot: {}", e);
    }
    Ok(())
}

fn get_account_json(conn: &rusqlite::Connection, id: i64) -> Option<String> {
    account_db::get_account_by_id(conn, id)
        .ok()
        .and_then(|a| serde_json::to_string(&a).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use crate::models::CreateAccountInput;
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

    fn seeded(active: &ActiveDataset) -> Account {
        let input = CreateAccountInput {
            name: "Compte conjoint".to_string(),
            institution: "Desjardins".to_string(),
            account_type: "chequing".to_string(),
            currency: "CAD".to_string(),
        };
        let account = active
            .write(|tx| account_db::insert_account(tx, &input))
            .expect("the account seeds");
        active
            .write(|tx| account_db::update_account_balance(tx, account.id, 684_217))
            .expect("the balance seeds");

        account_db::get_account_by_id(active.conn.as_ref().expect("a connection"), account.id)
            .expect("the seeded account reads")
    }

    /// `(action, old_value, new_value)` for one entity, in the order the log holds them.
    fn audit_actions(
        active: &ActiveDataset,
        id: i64,
    ) -> Vec<(String, Option<String>, Option<String>)> {
        let conn = active.conn.as_ref().expect("a connection");
        let mut statement = conn
            .prepare(
                "SELECT action, old_value, new_value FROM audit_log \
                 WHERE entity_type = 'account' AND entity_id = ?1 ORDER BY id",
            )
            .expect("the audit query prepares");
        statement
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("the audit query reads")
            .collect::<Result<_, _>>()
            .expect("the audit rows collect")
    }

    /// The row as everything EXCEPT the share flag, so a field added later is covered without
    /// anyone remembering to extend this test.
    fn row_without_the_flag(account: &Account) -> serde_json::Value {
        let mut json = serde_json::to_value(account).expect("the row serializes");
        json.as_object_mut()
            .expect("an object")
            .remove("share_with_household");

        json
    }

    /// AC: a toggle change writes an audit entry, and ONLY `share_with_household` changes.
    #[test]
    fn sharing_an_account_writes_an_audit_entry_and_moves_nothing_else() {
        let (_dir, active) = dataset();
        let before = seeded(&active);
        assert!(
            !before.share_with_household,
            "FR-17: an account starts unshared"
        );
        let audit_before = audit_actions(&active, before.id).len();

        let after = share_account_with_household(&active, before.id, true)
            .expect("the member shares the account");

        assert!(after.share_with_household);
        assert_eq!(
            row_without_the_flag(&after),
            row_without_the_flag(&before),
            "nothing but the flag may move — not the name, not the balance, not updated_at"
        );

        let entries = audit_actions(&active, before.id);
        assert_eq!(entries.len(), audit_before + 1, "exactly one new entry");
        let (action, old, new) = entries.last().expect("the new entry");
        assert_eq!(
            (action.as_str(), old.as_deref(), new.as_deref()),
            ("share_with_household", Some("false"), Some("true")),
            "the entry records the decision and not a second copy of the balance"
        );
        for value in [old, new] {
            assert!(
                !value.as_deref().unwrap_or_default().contains("684217"),
                "a sharing entry must not carry the balance"
            );
        }
    }

    /// Un-sharing is the same path back, and a toggle that changes nothing is silent: the log is a
    /// record of decisions, not of clicks.
    #[test]
    fn unsharing_is_recorded_and_a_no_op_toggle_is_not() {
        let (_dir, active) = dataset();
        let account = seeded(&active);

        share_account_with_household(&active, account.id, true).expect("shared");
        let repeated = share_account_with_household(&active, account.id, true).expect("again");
        assert!(repeated.share_with_household);
        assert_eq!(
            audit_actions(&active, account.id).len(),
            1,
            "the second toggle decided nothing, so it recorded nothing"
        );

        let unshared = share_account_with_household(&active, account.id, false).expect("unshared");
        assert!(!unshared.share_with_household);
        let entries = audit_actions(&active, account.id);
        let (action, old, new) = entries.last().expect("the new entry");
        assert_eq!(
            (action.as_str(), old.as_deref(), new.as_deref()),
            ("share_with_household", Some("true"), Some("false"))
        );
    }
}

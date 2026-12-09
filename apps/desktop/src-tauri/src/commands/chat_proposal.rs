//! Checking a chat action before it is shown, with the same reading and the same checks the
//! confirmed write uses.
//!
//! A model-proposed action used to be judged only when the user pressed Confirm, so a card for an
//! unknown category or a missing account was drawn, approved and then refused. Now the proposal is
//! checked when it is made: the `plan_*` functions here are what both the write (`commands::chat`)
//! and the preview call, so the two cannot disagree about what is acceptable, and an invalid
//! proposal goes back to the model as an error instead of reaching the user.
//!
//! Everything here is read-only. The preview carries the names the action will touch, looked up in
//! the database, and never an id or a word the model wrote.

use rusqlite::Connection;
use serde_json::Value;

use crate::ai::action_preview::{
    ActionPreview, PreviewField, PreviewItem, PreviewRow, PreviewValue,
};
use crate::ai::tools::{self, Params};
use crate::commands::chat::{
    invalid_category_name, invalid_group_name, resolve_action_category_id, unknown_action,
    DEFAULT_CATEGORY_TARGET_CENTS,
};
use crate::db::account as account_db;
use crate::db::asset as asset_db;
use crate::db::budget as budget_db;
use crate::error::AppError;
use crate::models::{CreateAccountInput, CreateBudgetCategory, CreateExpenseInput};

fn invalid(message: impl Into<String>, field: &str) -> AppError {
    AppError::Validation {
        message: message.into(),
        field: Some(field.to_string()),
    }
}

/// An expense ready to insert, plus the stored name of its category for the card.
pub(super) struct ExpensePlan {
    pub input: CreateExpenseInput,
    pub category_name: String,
}

pub(super) fn plan_expense(conn: &Connection, params: &Value) -> Result<ExpensePlan, AppError> {
    let parsed = tools::parse_create_expense(&Params::new(params))?;
    let budget_category_id = resolve_action_category_id(conn, params)?;
    let category_name = budget_db::active_category_name(conn, budget_category_id)?
        .unwrap_or_else(|| parsed.category_name.clone());

    Ok(ExpensePlan {
        input: CreateExpenseInput {
            merchant: parsed.merchant,
            amount_cents: parsed.amount_cents,
            budget_category_id,
            date: parsed.date,
            account_id: None,
        },
        category_name,
    })
}

pub(super) enum CategoryPlan {
    /// Already in the budget: a repeat confirm is a no-op success, and a proposal is refused.
    Exists(String),
    Create {
        input: CreateBudgetCategory,
        group_name: String,
        placeholder: bool,
    },
}

/// Resolved in the order the write always did: the name first, so a repeat confirm is a no-op even
/// when the model dropped or changed the group on the second card.
pub(super) fn plan_category(conn: &Connection, params: &Value) -> Result<CategoryPlan, AppError> {
    let parsed = tools::parse_create_budget_category(&Params::new(params));

    let name = parsed
        .category_name
        .clone()
        .ok_or_else(|| invalid_category_name("category_name is required"))?;

    match budget_db::resolve_active_category_id_by_name(conn, &name)? {
        budget_db::CategoryNameMatch::Unique(_) => return Ok(CategoryPlan::Exists(name)),
        budget_db::CategoryNameMatch::Ambiguous => {
            return Err(invalid_category_name(format!(
                "More than one budget category is already named \"{}\"",
                name
            )))
        }
        budget_db::CategoryNameMatch::Missing => {}
    }

    let group_label = parsed.group_name.clone().ok_or_else(|| {
        invalid_group_name("group_name is required — ask which budget group to use")
    })?;
    let group_id = match budget_db::resolve_group_id_by_name(conn, &group_label)? {
        budget_db::GroupNameMatch::Unique(id) => id,
        budget_db::GroupNameMatch::Missing => {
            return Err(invalid_group_name(format!(
                "No budget group named \"{}\" — ask the user which existing group to use",
                group_label
            )))
        }
        budget_db::GroupNameMatch::Ambiguous => {
            return Err(invalid_group_name(format!(
                "More than one budget group is named \"{}\" — ask for a more specific group",
                group_label
            )))
        }
    };

    let target_cents = parsed.target_cents(DEFAULT_CATEGORY_TARGET_CENTS)?;
    let group_name = budget_db::active_group_name(conn, group_id)?.unwrap_or(group_label);

    Ok(CategoryPlan::Create {
        input: CreateBudgetCategory {
            group_id,
            name,
            target_cents,
        },
        group_name,
        placeholder: !parsed.has_target(),
    })
}

fn account_input(params: &Value) -> CreateAccountInput {
    let parsed = tools::parse_create_account(&Params::new(params));
    CreateAccountInput {
        name: parsed.name,
        institution: parsed.institution,
        account_type: parsed.account_type,
        currency: parsed.currency,
    }
}

pub(super) fn plan_account(params: &Value) -> Result<CreateAccountInput, AppError> {
    let input = account_input(params);
    account_db::validate_new_account(&input)?;
    Ok(input)
}

/// One non-batch action's card rows. Nothing is written.
fn single_rows(
    conn: &Connection,
    action_type: &str,
    params: &Value,
) -> Result<Vec<PreviewRow>, AppError> {
    match action_type {
        "create_expense" => {
            let plan = plan_expense(conn, params)?;
            Ok(vec![
                PreviewRow::text(PreviewField::Merchant, plan.input.merchant.trim()),
                PreviewRow::cents(PreviewField::Amount, plan.input.amount_cents),
                PreviewRow::new(
                    PreviewField::Category,
                    PreviewValue::Category(plan.category_name),
                ),
                PreviewRow::new(PreviewField::Date, PreviewValue::Date(plan.input.date)),
            ])
        }
        "create_budget_category" => match plan_category(conn, params)? {
            CategoryPlan::Exists(name) => Err(invalid_category_name(format!(
                "\"{}\" already exists in the budget, so there is nothing to add",
                name
            ))),
            CategoryPlan::Create {
                input,
                group_name,
                placeholder,
            } => Ok(vec![
                PreviewRow::text(PreviewField::Category, input.name),
                PreviewRow::text(PreviewField::Group, group_name),
                PreviewRow::cents(
                    if placeholder {
                        PreviewField::TargetPlaceholder
                    } else {
                        PreviewField::Target
                    },
                    input.target_cents,
                ),
            ]),
        },
        "update_balance" => {
            let parsed = tools::parse_update_balance(&Params::new(params))?;
            let account = account_db::get_account_by_id(conn, parsed.account_id)
                .map_err(|_| invalid("No account has that id", "account_id"))?;
            Ok(vec![
                PreviewRow::new(PreviewField::Account, PreviewValue::Account(account.name)),
                PreviewRow::cents(PreviewField::Balance, parsed.balance_cents),
            ])
        }
        "create_account" => {
            let input = plan_account(params)?;
            Ok(vec![
                PreviewRow::text(PreviewField::Name, input.name.trim()),
                PreviewRow::text(PreviewField::Institution, input.institution.trim()),
                PreviewRow::text(PreviewField::AccountType, input.account_type),
                PreviewRow::text(PreviewField::Currency, input.currency),
            ])
        }
        "update_asset_value" => {
            let parsed = tools::parse_update_asset_value(&Params::new(params))?;
            let asset = asset_db::get_asset_by_id(conn, parsed.asset_id)
                .map_err(|_| invalid("No asset has that id", "asset_id"))?;
            asset_db::ensure_value_editable(conn, parsed.asset_id)?;
            Ok(vec![
                PreviewRow::text(PreviewField::Asset, asset.name),
                PreviewRow::cents(PreviewField::Value, parsed.value_cents),
            ])
        }
        other => Err(unknown_action(other)),
    }
}

fn batch_preview(
    conn: &Connection,
    allowed: &[&str],
    params: &Value,
) -> Result<ActionPreview, AppError> {
    let items = tools::parse_batch(&Params::new(params))?;

    let mut previews: Vec<PreviewItem> = Vec::with_capacity(items.len());
    let mut failed: Vec<String> = Vec::new();

    for (index, item) in items.iter().enumerate() {
        let position = index + 1;
        let action_type = item.action_type.as_str();

        let rows = if action_type.is_empty() {
            Err(invalid("action_type is required", "action_type"))
        } else if action_type == "batch_actions" {
            Err(invalid("a batch cannot contain another batch", "actions"))
        } else if !allowed.contains(&action_type) {
            Err(invalid(
                format!("{action_type} is not available to this agent"),
                "action_type",
            ))
        } else {
            single_rows(conn, action_type, &item.params)
        };

        match rows {
            Ok(rows) => previews.push(PreviewItem {
                action_type: action_type.to_string(),
                rows,
            }),
            Err(error) => failed.push(format!("#{position} ({action_type}): {error}")),
        }
    }

    if !failed.is_empty() {
        return Err(invalid(failed.join("; "), "actions"));
    }
    Ok(ActionPreview::batch(previews))
}

/// The card for a proposed action, or the reason it cannot be shown. `allowed` is the agent's own
/// action allowlist, which a batch's items are held to as well.
pub(super) fn preview_action(
    conn: &Connection,
    allowed: &[&str],
    action_type: &str,
    params: &Value,
) -> Result<ActionPreview, AppError> {
    match action_type {
        "batch_actions" => batch_preview(conn, allowed, params),
        other => Ok(ActionPreview::single(single_rows(conn, other, params)?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::run_migrations;
    use serde_json::json;

    /// A migrated in-memory ledger with one group, two categories, one account and one asset.
    fn ledger() -> Connection {
        let conn = Connection::open_in_memory().expect("database");
        run_migrations(&conn).expect("migrate");
        conn.execute_batch(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (1, 'Needs', 1);
             INSERT INTO budget_categories (id, group_id, name, target_cents) VALUES (11, 1, 'Groceries', 50000);
             INSERT INTO accounts (id, name, institution, account_type, currency, balance_cents)
                VALUES (7, 'Everyday', 'Bank', 'chequing', 'CAD', 120000);
             INSERT INTO passive_assets (id, name, asset_type, value_cents) VALUES (3, 'Condo', 'real_estate', 40000000);",
        )
        .expect("seed");
        conn
    }

    const ALL: &[&str] = &[
        "create_expense",
        "create_budget_category",
        "batch_actions",
        "update_balance",
        "create_account",
        "update_asset_value",
    ];

    fn preview(conn: &Connection, action: &str, params: Value) -> Result<ActionPreview, AppError> {
        preview_action(conn, ALL, action, &params)
    }

    #[test]
    fn an_expense_card_shows_the_stored_category_name_and_the_validated_values() {
        let conn = ledger();

        let card = preview(
            &conn,
            "create_expense",
            json!({ "merchant": " Costco ", "amount_cents": 4500, "category_name": "groceries", "date": "2026-03-14" }),
        )
        .unwrap();

        assert_eq!(
            card.rows,
            vec![
                PreviewRow::text(PreviewField::Merchant, "Costco"),
                PreviewRow::cents(PreviewField::Amount, 4500),
                PreviewRow::new(
                    PreviewField::Category,
                    PreviewValue::Category("Groceries".to_string())
                ),
                PreviewRow::new(
                    PreviewField::Date,
                    PreviewValue::Date("2026-03-14".to_string())
                ),
            ]
        );
    }

    #[test]
    fn an_unknown_category_is_refused_when_proposed_not_when_confirmed() {
        let conn = ledger();

        let error = preview(
            &conn,
            "create_expense",
            json!({ "merchant": "x", "amount_cents": 100, "category_name": "Nope", "date": "2026-03-14" }),
        )
        .unwrap_err();

        assert!(
            matches!(error, AppError::Validation { field: Some(ref f), .. } if f == "category_name")
        );
    }

    #[test]
    fn a_balance_card_names_the_account_and_never_shows_its_id() {
        let conn = ledger();

        let card = preview(
            &conn,
            "update_balance",
            json!({ "account_id": 7, "balance_cents": 99900 }),
        )
        .unwrap();

        assert_eq!(
            card.rows[0],
            PreviewRow::new(
                PreviewField::Account,
                PreviewValue::Account("Everyday".to_string())
            )
        );
        assert!(!serde_json::to_string(&card).unwrap().contains("\"7\""));
        assert!(preview(
            &conn,
            "update_balance",
            json!({ "account_id": 99, "balance_cents": 1 })
        )
        .is_err());
    }

    #[test]
    fn a_category_card_resolves_the_group_and_says_when_the_target_is_a_placeholder() {
        let conn = ledger();

        let placeholder = preview(
            &conn,
            "create_budget_category",
            json!({ "category_name": "House", "group_name": "needs" }),
        )
        .unwrap();
        assert_eq!(
            placeholder.rows[1],
            PreviewRow::text(PreviewField::Group, "Needs")
        );
        assert_eq!(
            placeholder.rows[2],
            PreviewRow::cents(
                PreviewField::TargetPlaceholder,
                DEFAULT_CATEGORY_TARGET_CENTS
            )
        );

        let explicit = preview(
            &conn,
            "create_budget_category",
            json!({ "category_name": "House", "group_name": "Needs", "target_cents": 250000 }),
        )
        .unwrap();
        assert_eq!(
            explicit.rows[2],
            PreviewRow::cents(PreviewField::Target, 250000)
        );
    }

    #[test]
    fn a_category_that_already_exists_or_a_group_that_does_not_is_refused() {
        let conn = ledger();

        assert!(preview(
            &conn,
            "create_budget_category",
            json!({ "category_name": "Groceries", "group_name": "Needs" })
        )
        .is_err());
        assert!(preview(
            &conn,
            "create_budget_category",
            json!({ "category_name": "House", "group_name": "Wants" })
        )
        .is_err());
    }

    #[test]
    fn an_account_is_checked_with_the_write_s_own_rules() {
        let conn = ledger();

        assert!(preview(
            &conn,
            "create_account",
            json!({ "name": "Rainy day", "institution": "Bank", "account_type": "savings", "currency": "CAD" })
        )
        .is_ok());
        assert!(preview(
            &conn,
            "create_account",
            json!({ "name": "Rainy day", "institution": "Bank", "account_type": "piggy_bank", "currency": "CAD" })
        )
        .is_err());
    }

    #[test]
    fn an_asset_card_names_the_asset_and_a_missing_one_is_refused() {
        let conn = ledger();

        let card = preview(
            &conn,
            "update_asset_value",
            json!({ "asset_id": 3, "value_cents": 41000000 }),
        )
        .unwrap();
        assert_eq!(card.rows[0], PreviewRow::text(PreviewField::Asset, "Condo"));
        assert!(preview(
            &conn,
            "update_asset_value",
            json!({ "asset_id": 404, "value_cents": 1 })
        )
        .is_err());
    }

    #[test]
    fn a_batch_card_lists_every_item_and_one_bad_item_refuses_the_whole_proposal() {
        let conn = ledger();

        let card = preview(
            &conn,
            "batch_actions",
            json!({ "actions": [
                { "action_type": "create_budget_category", "params": { "category_name": "House", "group_name": "Needs" } },
                { "action_type": "update_balance", "params": { "account_id": 7, "balance_cents": 5 } },
            ]}),
        )
        .unwrap();
        assert!(card.rows.is_empty());
        assert_eq!(card.items.len(), 2);
        assert_eq!(card.items[1].action_type, "update_balance");

        let error = preview(
            &conn,
            "batch_actions",
            json!({ "actions": [
                { "action_type": "create_budget_category", "params": { "category_name": "House", "group_name": "Needs" } },
                { "action_type": "update_balance", "params": { "account_id": 404, "balance_cents": 5 } },
                { "action_type": "batch_actions", "params": {} },
            ]}),
        )
        .unwrap_err();
        let AppError::Validation { message, .. } = error else {
            panic!("a validation error");
        };
        assert!(message.contains("#2 (update_balance)"));
        assert!(message.contains("#3 (batch_actions)"));
        assert!(!message.contains("#1"));
    }

    #[test]
    fn a_batch_item_outside_the_agents_allowlist_is_refused() {
        let conn = ledger();

        let error = preview_action(
            &conn,
            &["batch_actions", "create_expense"],
            "batch_actions",
            &json!({ "actions": [
                { "action_type": "update_balance", "params": { "account_id": 7, "balance_cents": 5 } },
            ]}),
        )
        .unwrap_err();

        assert!(error.to_string().contains("not available"));
    }

    #[test]
    fn checking_a_proposal_writes_nothing() {
        let conn = ledger();
        let before: i64 = conn
            .query_row("SELECT COUNT(*) FROM expenses", [], |row| row.get(0))
            .unwrap();

        let _ = preview(
            &conn,
            "create_expense",
            json!({ "merchant": "x", "amount_cents": 100, "category_name": "Groceries", "date": "2026-03-14" }),
        );
        let _ = preview(
            &conn,
            "create_account",
            json!({ "name": "A", "institution": "B", "account_type": "savings", "currency": "CAD" }),
        );

        let after: i64 = conn
            .query_row("SELECT COUNT(*) FROM expenses", [], |row| row.get(0))
            .unwrap();
        let accounts: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |row| row.get(0))
            .unwrap();
        assert_eq!((before, after, accounts), (0, 0, 1));
    }
}

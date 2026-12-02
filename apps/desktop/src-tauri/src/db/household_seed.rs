//! Seeding a brand-new household ledger (FR-3's `starting_budget`).
//!
//! It lives in `db/` because that is where this project keeps SQL, and it is `db/`-shaped in the
//! stronger sense too: it knows nothing about households, datasets or scopes (38.4's rule). It
//! copies a budget STRUCTURE from one connection into another, and the caller is what decides that
//! the destination is a household.
//!
//! What a copy carries, and the one thing it must not: groups, categories and their monthly
//! TARGETS travel, and no transaction, expense, income entry or balance does. A household's first
//! month starts from the plan both members recognise — not from one member's spending history,
//! which is theirs and was never shared (FR-15, NFR-5).
//!
//! Deliberately NOT `build_budget_template_export_json` + apply: that path nulls every target by
//! construction (FR96, a template is a shareable document and a budgeted amount is private), and
//! "copy mine" is the one case where the targets are exactly what the member asked to bring.

use rusqlite::Connection;

use crate::db::budget as budget_db;
use crate::error::AppError;
use crate::models::{CreateBudgetCategory, CreateBudgetGroup};

/// What a seeding produced, so the caller can report and assert on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeedCounts {
    pub groups: usize,
    pub categories: usize,
}

/// Copies every live group and category — names, order and `target_cents` — from `source` into
/// `destination`, and nothing else.
///
/// NOT captured, and that is correct here (AD-3): the destination is a dataset that has just been
/// created and is not the open one, so there is no hook on this connection. The seeded rows reach
/// the other member through the household's FIRST SNAPSHOT, which is a copy of the whole file, and
/// they acquire their sync identities from the settle pass the first time the dataset syncs — the
/// same path every row that predates a dataset's link takes. Emitting a message per seeded row
/// instead would ship the plan twice: once as the snapshot and once as a segment.
///
/// A savings-project line is SKIPPED: `budget_categories.project_id` points at a project this
/// household does not have, and a line that commits money to a goal nobody shared would be a
/// dangling reference rather than a budget line.
pub fn copy_budget_structure(
    source: &Connection,
    destination: &Connection,
) -> Result<SeedCounts, AppError> {
    let mut counts = SeedCounts::default();

    for group in budget_db::get_budget_groups(source)? {
        let created = budget_db::create_budget_group(
            destination,
            &CreateBudgetGroup {
                name: group.name.clone(),
            },
        )?;
        counts.groups += 1;

        for category in budget_db::get_budget_categories_by_group(source, group.id)? {
            if category.project_id.is_some() {
                continue;
            }

            budget_db::create_budget_category_allowing_zero_target(
                destination,
                &CreateBudgetCategory {
                    group_id: created.id,
                    name: category.name.clone(),
                    target_cents: category.target_cents,
                },
            )?;
            counts.categories += 1;
        }
    }

    Ok(counts)
}

/// The tables a seeded household must be EMPTY of, named so the test below is a statement about
/// the schema rather than about this function's body.
///
/// Every one of them holds a fact about what somebody actually did with money. The copy is a plan,
/// so none of them may gain a row.
#[cfg(test)]
pub(crate) const NEVER_COPIED: &[&str] = &[
    "expenses",
    "income_entries",
    "accounts",
    "account_transfers",
    "passive_assets",
    "projects",
    "project_contributions",
    "net_worth_snapshots",
    "recurring_expense_templates",
    "recurring_income_templates",
    "recurring_transfer_templates",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    fn dataset(dir: &TempDir, name: &str) -> Connection {
        migrated_dataset(&dir.path().join(name))
    }

    /// A member's own budget: two groups, three categories with real targets, one of them linked to
    /// a savings project, plus money actually spent.
    fn seed_mine(conn: &Connection) {
        let essentials = budget_db::create_budget_group(
            conn,
            &CreateBudgetGroup {
                name: "Essentials".to_string(),
            },
        )
        .expect("the group writes");
        let goals = budget_db::create_budget_group(
            conn,
            &CreateBudgetGroup {
                name: "Goals".to_string(),
            },
        )
        .expect("the group writes");

        for (group_id, name, target_cents) in [
            (essentials.id, "Groceries", 80_000_i64),
            (essentials.id, "Rent", 210_000),
            (goals.id, "Trip", 25_000),
        ] {
            budget_db::create_budget_category_allowing_zero_target(
                conn,
                &CreateBudgetCategory {
                    group_id,
                    name: name.to_string(),
                    target_cents,
                },
            )
            .expect("the category writes");
        }

        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, date, budget_category_id) \
             VALUES ('corner store', 4512, '2026-11-02', 1)",
            [],
        )
        .expect("the expense writes");
    }

    fn categories(conn: &Connection) -> Vec<(String, String, i64)> {
        let mut found = Vec::new();
        for group in budget_db::get_budget_groups(conn).expect("the groups read") {
            for category in
                budget_db::get_budget_categories_by_group(conn, group.id).expect("the lines read")
            {
                found.push((group.name.clone(), category.name, category.target_cents));
            }
        }

        found
    }

    /// AC: `copy_mine` carries categories, groups and targets — and NO transactions.
    #[test]
    fn a_copy_carries_the_plan_with_its_targets() {
        let dir = TempDir::new().expect("temp dir");
        let mine = dataset(&dir, "mine.db");
        let household = dataset(&dir, "household.db");
        seed_mine(&mine);

        let counts = copy_budget_structure(&mine, &household).expect("the copy runs");

        assert_eq!(
            counts,
            SeedCounts {
                groups: 2,
                categories: 3
            }
        );
        assert_eq!(
            categories(&household),
            vec![
                ("Essentials".to_string(), "Groceries".to_string(), 80_000),
                ("Essentials".to_string(), "Rent".to_string(), 210_000),
                ("Goals".to_string(), "Trip".to_string(), 25_000),
            ],
            "the names, the order and the budgeted amounts all travel"
        );
    }

    /// The half that matters for FR-15 and NFR-5: nothing about what anyone SPENT is copied.
    #[test]
    fn a_copy_carries_no_record_of_what_anyone_actually_did_with_money() {
        let dir = TempDir::new().expect("temp dir");
        let mine = dataset(&dir, "mine.db");
        let household = dataset(&dir, "household.db");
        seed_mine(&mine);

        copy_budget_structure(&mine, &household).expect("the copy runs");

        for table in NEVER_COPIED {
            let rows: i64 = household
                .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
                    row.get(0)
                })
                .expect("the count reads");
            assert_eq!(rows, 0, "{table} describes money that was never shared");
        }
    }

    /// A savings-project line points at a project the household does not have, so copying it would
    /// leave a budget line committed to a goal that does not exist here.
    #[test]
    fn a_savings_project_line_is_left_behind_rather_than_copied_dangling() {
        let dir = TempDir::new().expect("temp dir");
        let mine = dataset(&dir, "mine.db");
        let household = dataset(&dir, "household.db");
        seed_mine(&mine);

        mine.execute(
            "INSERT INTO projects (name, target_cents) VALUES ('Van', 100)",
            [],
        )
        .expect("the project writes");
        mine.execute(
            "UPDATE budget_categories SET project_id = 1 WHERE name = 'Trip'",
            [],
        )
        .expect("the link writes");

        let counts = copy_budget_structure(&mine, &household).expect("the copy runs");

        assert_eq!(counts.categories, 2);
        assert!(
            !categories(&household)
                .iter()
                .any(|(_, name, _)| name == "Trip"),
            "the linked line is skipped"
        );
    }

    /// An empty budget copies to an empty budget, which is what `empty` and a first-time member's
    /// `copy_mine` have in common — neither is an error.
    #[test]
    fn copying_an_empty_budget_produces_an_empty_budget() {
        let dir = TempDir::new().expect("temp dir");
        let mine = dataset(&dir, "mine.db");
        let household = dataset(&dir, "household.db");

        assert_eq!(
            copy_budget_structure(&mine, &household).expect("the copy runs"),
            SeedCounts::default()
        );
    }
}

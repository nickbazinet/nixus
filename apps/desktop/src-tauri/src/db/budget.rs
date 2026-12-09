use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppError;
use crate::models::{
    BudgetCategory, BudgetCategoryStatus, BudgetGroup, CreateBudgetCategory, CreateBudgetGroup,
};
use crate::projects::budget_link::is_dated;

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`, so its writes are
/// recorded in `sync_log` by the pre-update hook in the same transaction.
pub fn create_budget_group(
    conn: &Connection,
    input: &CreateBudgetGroup,
) -> Result<BudgetGroup, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation {
            message: "Group name is required".to_string(),
            field: Some("name".to_string()),
        });
    }

    let sort_order: i32 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM budget_groups",
        [],
        |row| row.get(0),
    )?;

    conn.execute(
        "INSERT INTO budget_groups (name, sort_order) VALUES (?1, ?2)",
        params![name, sort_order],
    )?;

    let id = conn.last_insert_rowid();

    conn.query_row(
        "SELECT id, name, sort_order, created_at FROM budget_groups WHERE id = ?1",
        params![id],
        |row| {
            Ok(BudgetGroup {
                id: row.get(0)?,
                name: row.get(1)?,
                sort_order: row.get(2)?,
                created_at: row.get(3)?,
                is_deleted: false,
            })
        },
    )
    .map_err(AppError::from)
}

pub fn get_budget_groups(conn: &Connection) -> Result<Vec<BudgetGroup>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, sort_order, created_at FROM budget_groups WHERE deleted_at IS NULL ORDER BY sort_order",
    )?;

    let groups = stmt
        .query_map([], |row| {
            Ok(BudgetGroup {
                id: row.get(0)?,
                name: row.get(1)?,
                sort_order: row.get(2)?,
                created_at: row.get(3)?,
                is_deleted: false,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(groups)
}

/// The group counterpart of `get_budget_status`: an archived group whose
/// categories have expenses in this month must still render (with its name),
/// the same way an archived category still renders under a live group.
pub fn get_budget_groups_for_month(
    conn: &Connection,
    year: i32,
    month: i32,
) -> Result<Vec<BudgetGroup>, AppError> {
    let year_str = format!("{:04}", year);
    let month_str = format!("{:02}", month);

    let mut stmt = conn.prepare(
        "SELECT bg.id, bg.name, bg.sort_order, bg.created_at,
                CASE WHEN bg.deleted_at IS NOT NULL THEN 1 ELSE 0 END AS is_deleted
         FROM budget_groups bg
         WHERE bg.deleted_at IS NULL
            OR EXISTS (
                SELECT 1 FROM budget_categories bc
                JOIN expenses e ON e.budget_category_id = bc.id
                WHERE bc.group_id = bg.id
                  AND strftime('%Y', e.date) = ?1
                  AND strftime('%m', e.date) = ?2
            )
            OR EXISTS (
                SELECT 1 FROM budget_categories bc
                JOIN project_contributions pc ON pc.project_id = bc.project_id
                WHERE bc.group_id = bg.id
                  AND strftime('%Y', pc.date) = ?1
                  AND strftime('%m', pc.date) = ?2
            )
         ORDER BY bg.sort_order",
    )?;

    let groups = stmt
        .query_map(params![year_str, month_str], |row| {
            Ok(BudgetGroup {
                id: row.get(0)?,
                name: row.get(1)?,
                sort_order: row.get(2)?,
                created_at: row.get(3)?,
                is_deleted: row.get::<_, i32>(4)? != 0,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(groups)
}

/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`, the AI chat
/// action path included since Story 18 put `commands/chat.rs` on one captured transaction.
pub fn create_budget_category(
    conn: &Connection,
    input: &CreateBudgetCategory,
) -> Result<BudgetCategory, AppError> {
    insert_budget_category(conn, input, false, None)
}

/// Same as [`create_budget_category`] but accepts a zero target. Only the quick-add path in the
/// expense panel uses it: a category created mid-expense has no budget yet.
///
/// CAPTURE-SANCTIONED (AD-3): its one caller, `commands::budget`, reaches it through
/// `ActiveDataset::write`.
pub fn create_budget_category_allowing_zero_target(
    conn: &Connection,
    input: &CreateBudgetCategory,
) -> Result<BudgetCategory, AppError> {
    insert_budget_category(conn, input, true, None)
}

/// The budget line of a savings project. A zero target is allowed: a dated project whose goal is
/// already met commits nothing this month.
///
/// CAPTURE-SANCTIONED (AD-3): its one caller, `commands::projects`, reaches it through
/// `ActiveDataset::write`.
pub fn create_linked_budget_category(
    conn: &Connection,
    input: &CreateBudgetCategory,
    project_id: i64,
) -> Result<BudgetCategory, AppError> {
    insert_budget_category(conn, input, true, Some(project_id))
}

/// CAPTURE-SANCTIONED (AD-3): private, reached only through the `create_*budget_category*`
/// wrappers above, all of which are only called through `ActiveDataset::write`.
fn insert_budget_category(
    conn: &Connection,
    input: &CreateBudgetCategory,
    allow_zero_target: bool,
    project_id: Option<i64>,
) -> Result<BudgetCategory, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation {
            message: "Category name is required".to_string(),
            field: Some("name".to_string()),
        });
    }

    let min_target = if allow_zero_target { 0 } else { 1 };
    if input.target_cents < min_target {
        return Err(AppError::Validation {
            message: "Target must be greater than 0".to_string(),
            field: Some("target_cents".to_string()),
        });
    }

    let sort_order: i32 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM budget_categories WHERE group_id = ?1 AND deleted_at IS NULL",
        params![input.group_id],
        |row| row.get(0),
    )?;

    conn.execute(
        "INSERT INTO budget_categories (group_id, name, target_cents, sort_order, project_id) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![input.group_id, name, input.target_cents, sort_order, project_id],
    )?;

    let id = conn.last_insert_rowid();

    conn.query_row(
        "SELECT id, group_id, name, target_cents, sort_order, created_at, project_id FROM budget_categories WHERE id = ?1",
        params![id],
        |row| {
            Ok(BudgetCategory {
                id: row.get(0)?,
                group_id: row.get(1)?,
                name: row.get(2)?,
                target_cents: row.get(3)?,
                sort_order: row.get(4)?,
                created_at: row.get(5)?,
                project_id: row.get(6)?,
            })
        },
    )
    .map_err(AppError::from)
}

pub fn get_budget_categories_by_group(
    conn: &Connection,
    group_id: i64,
) -> Result<Vec<BudgetCategory>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, group_id, name, target_cents, sort_order, created_at, project_id FROM budget_categories WHERE group_id = ?1 AND deleted_at IS NULL ORDER BY sort_order",
    )?;

    let categories = stmt
        .query_map(params![group_id], |row| {
            Ok(BudgetCategory {
                id: row.get(0)?,
                group_id: row.get(1)?,
                name: row.get(2)?,
                target_cents: row.get(3)?,
                sort_order: row.get(4)?,
                created_at: row.get(5)?,
                project_id: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(categories)
}

pub(crate) fn is_project_linked_category(conn: &Connection, id: i64) -> Result<bool, AppError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM budget_categories WHERE id = ?1 AND project_id IS NOT NULL)",
        params![id],
        |row| row.get(0),
    )?)
}

pub(crate) fn project_linked_category_rejected() -> AppError {
    AppError::Validation {
        message: "This category tracks a savings project and cannot hold expenses".to_string(),
        field: Some("budget_category_id".to_string()),
    }
}

/// Active categories linked to `project_id`, lowest id first: the first is "the" link, and any
/// further ones exist only because two computers linked the same project concurrently.
pub fn get_active_linked_category_ids(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<i64>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id FROM budget_categories
         WHERE project_id = ?1 AND deleted_at IS NULL
         ORDER BY id",
    )?;
    let ids = stmt
        .query_map(params![project_id], |row| row.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;

    Ok(ids)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn rename_linked_categories(
    conn: &Connection,
    project_id: i64,
    name: &str,
) -> Result<usize, AppError> {
    Ok(conn.execute(
        "UPDATE budget_categories SET name = ?1
         WHERE project_id = ?2 AND deleted_at IS NULL AND name != ?1",
        params![name, project_id],
    )?)
}

fn invalid_category_ids(message: &str) -> AppError {
    AppError::Validation {
        message: message.to_string(),
        field: Some("category_ids".to_string()),
    }
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
// The submitted list must be a permutation of the group's active categories, and the whole
// rewrite is one transaction: a partially applied order would leave sort_order inconsistent with
// what the UI just showed the user. Every check runs before the transaction opens, so a
// rejection writes nothing. Modeled on projects.rs::reorder_projects.
pub fn reorder_budget_categories(
    conn: &Connection,
    group_id: i64,
    category_ids: &[i64],
) -> Result<Vec<i64>, AppError> {
    if category_ids.is_empty() {
        return Err(invalid_category_ids("At least one category is required"));
    }

    let active = get_budget_categories_by_group(conn, group_id)?;

    if category_ids.len() != active.len() {
        return Err(invalid_category_ids(
            "The submitted order must contain every category in the group exactly once",
        ));
    }

    let mut seen = std::collections::HashSet::with_capacity(category_ids.len());
    let mut ordered = Vec::with_capacity(category_ids.len());
    for (index, id) in category_ids.iter().enumerate() {
        if !seen.insert(*id) {
            return Err(invalid_category_ids(&format!(
                "Category {id} appears more than once in the submitted order"
            )));
        }
        let previous = active
            .iter()
            .find(|category| category.id == *id)
            .ok_or_else(|| {
                invalid_category_ids(&format!(
                    "Category {id} is not an active category in this group"
                ))
            })?;
        let sort_order = i32::try_from(index).map_err(|_| {
            invalid_category_ids("The submitted order contains more categories than supported")
        })?;
        ordered.push((previous, sort_order));
    }

    let tx = super::grouped(conn)?;

    let mut changed_ids = Vec::new();
    for (previous, sort_order) in ordered {
        tx.execute(
            "UPDATE budget_categories SET sort_order = ?1 WHERE id = ?2 AND deleted_at IS NULL",
            params![sort_order, previous.id],
        )?;

        if previous.sort_order != sort_order {
            changed_ids.push(previous.id);
        }
    }

    tx.commit()?;

    Ok(changed_ids)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`, so its writes are
/// recorded in `sync_log` by the pre-update hook in the same transaction.
///
/// Moves an active category into another active group at `position` (clamped to the end), and
/// renumbers `sort_order` in both groups so neither is left with a gap. Only `group_id` and
/// `sort_order` change: expenses, recurring templates and merchant hints reference the category's
/// own id, so they follow it with no rewrite. Rows whose values do not change are not written, so
/// sync carries only what actually moved.
pub fn move_budget_category(
    conn: &Connection,
    id: i64,
    target_group_id: i64,
    position: usize,
) -> Result<BudgetCategory, AppError> {
    let source_group_id: i64 = conn
        .query_row(
            "SELECT group_id FROM budget_categories WHERE id = ?1 AND deleted_at IS NULL",
            params![id],
            |row| row.get(0),
        )
        .map_err(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => AppError::Database {
                message: "Budget category not found".to_string(),
            },
            other => AppError::from(other),
        })?;

    let target_is_active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM budget_groups WHERE id = ?1 AND deleted_at IS NULL)",
        params![target_group_id],
        |row| row.get(0),
    )?;
    if !target_is_active {
        return Err(AppError::Database {
            message: "Budget group not found".to_string(),
        });
    }

    let mut target_ids: Vec<i64> = get_budget_categories_by_group(conn, target_group_id)?
        .into_iter()
        .map(|category| category.id)
        .filter(|category_id| *category_id != id)
        .collect();
    target_ids.insert(position.min(target_ids.len()), id);

    let source_ids: Vec<i64> = if source_group_id == target_group_id {
        Vec::new()
    } else {
        get_budget_categories_by_group(conn, source_group_id)?
            .into_iter()
            .map(|category| category.id)
            .filter(|category_id| *category_id != id)
            .collect()
    };

    let tx = super::grouped(conn)?;

    for (group_id, ids) in [
        (target_group_id, &target_ids),
        (source_group_id, &source_ids),
    ] {
        for (index, category_id) in ids.iter().enumerate() {
            let sort_order = i32::try_from(index).map_err(|_| {
                invalid_category_ids("The group contains more categories than supported")
            })?;
            tx.execute(
                "UPDATE budget_categories SET group_id = ?1, sort_order = ?2
                 WHERE id = ?3 AND (group_id != ?1 OR sort_order != ?2)",
                params![group_id, sort_order, category_id],
            )?;
        }
    }

    tx.commit()?;

    conn.query_row(
        "SELECT id, group_id, name, target_cents, sort_order, created_at, project_id FROM budget_categories WHERE id = ?1",
        params![id],
        |row| {
            Ok(BudgetCategory {
                id: row.get(0)?,
                group_id: row.get(1)?,
                name: row.get(2)?,
                target_cents: row.get(3)?,
                sort_order: row.get(4)?,
                created_at: row.get(5)?,
                project_id: row.get(6)?,
            })
        },
    )
    .map_err(AppError::from)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`, so its writes are
/// recorded in `sync_log` by the pre-update hook in the same transaction.
pub fn update_budget_group(
    conn: &Connection,
    id: i64,
    name: String,
) -> Result<BudgetGroup, AppError> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Validation {
            message: "Group name is required".to_string(),
            field: Some("name".to_string()),
        });
    }

    let rows = conn.execute(
        "UPDATE budget_groups SET name = ?1 WHERE id = ?2",
        params![name, id],
    )?;

    if rows == 0 {
        return Err(AppError::Database {
            message: "Budget group not found".to_string(),
        });
    }

    conn.query_row(
        "SELECT id, name, sort_order, created_at FROM budget_groups WHERE id = ?1",
        params![id],
        |row| {
            Ok(BudgetGroup {
                id: row.get(0)?,
                name: row.get(1)?,
                sort_order: row.get(2)?,
                created_at: row.get(3)?,
                is_deleted: false,
            })
        },
    )
    .map_err(AppError::from)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn update_budget_category(
    conn: &Connection,
    id: i64,
    name: Option<String>,
    target_cents: Option<i64>,
) -> Result<BudgetCategory, AppError> {
    if let Some(ref n) = name {
        let trimmed = n.trim();
        if trimmed.is_empty() {
            return Err(AppError::Validation {
                message: "Category name is required".to_string(),
                field: Some("name".to_string()),
            });
        }
    }

    if let Some(tc) = target_cents {
        if tc <= 0 {
            return Err(AppError::Validation {
                message: "Target must be greater than 0".to_string(),
                field: Some("target_cents".to_string()),
            });
        }
    }

    let is_active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM budget_categories WHERE id = ?1 AND deleted_at IS NULL)",
        params![id],
        |row| row.get(0),
    )?;

    if !is_active {
        return Err(AppError::Database {
            message: "Budget category not found".to_string(),
        });
    }

    // `Some(target_date)` when the category is a savings-project line. Its name follows the
    // project, and a dated project's target is computed, so neither can be set here.
    let linked_project_date: Option<Option<String>> = conn
        .query_row(
            "SELECT p.target_date FROM budget_categories bc
             JOIN projects p ON p.id = bc.project_id
             WHERE bc.id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(target_date) = &linked_project_date {
        if name.is_some() {
            return Err(AppError::Validation {
                message: "A savings project's budget line is named after the project".to_string(),
                field: Some("name".to_string()),
            });
        }
        if target_cents.is_some() && is_dated(target_date.as_ref()) {
            return Err(AppError::Validation {
                message: "This target is calculated from the project's target date".to_string(),
                field: Some("target_cents".to_string()),
            });
        }
    }

    if let Some(ref n) = name {
        conn.execute(
            "UPDATE budget_categories SET name = ?1 WHERE id = ?2",
            params![n.trim(), id],
        )?;
    }

    if let Some(tc) = target_cents {
        conn.execute(
            "UPDATE budget_categories SET target_cents = ?1 WHERE id = ?2",
            params![tc, id],
        )?;
    }

    conn.query_row(
        "SELECT id, group_id, name, target_cents, sort_order, created_at, project_id FROM budget_categories WHERE id = ?1",
        params![id],
        |row| {
            Ok(BudgetCategory {
                id: row.get(0)?,
                group_id: row.get(1)?,
                name: row.get(2)?,
                target_cents: row.get(3)?,
                sort_order: row.get(4)?,
                created_at: row.get(5)?,
                project_id: row.get(6)?,
            })
        },
    )
    .map_err(AppError::from)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn delete_budget_category(conn: &Connection, id: i64) -> Result<(), AppError> {
    let is_active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM budget_categories WHERE id = ?1 AND deleted_at IS NULL)",
        params![id],
        |row| row.get(0),
    )?;

    if !is_active {
        return Err(AppError::Database {
            message: "Budget category not found".to_string(),
        });
    }

    let recurring_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM recurring_expense_templates WHERE budget_category_id = ?1",
        params![id],
        |row| row.get(0),
    )?;

    if recurring_count > 0 {
        return Err(AppError::Validation {
            message:
                "Cannot delete category used by a recurring expense. Remove the template first."
                    .to_string(),
            field: None,
        });
    }

    let tx = super::grouped(conn)?;
    tx.execute(
        "DELETE FROM merchant_category_hints WHERE budget_category_id = ?1",
        params![id],
    )?;
    let rows = tx.execute(
        "UPDATE budget_categories SET deleted_at = datetime('now') WHERE id = ?1 AND deleted_at IS NULL",
        params![id],
    )?;
    tx.commit()?;

    if rows == 0 {
        return Err(AppError::Database {
            message: "Budget category not found".to_string(),
        });
    }

    Ok(())
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`, so its writes are
/// recorded in `sync_log` by the pre-update hook in the same transaction.
pub fn delete_budget_group(conn: &Connection, id: i64) -> Result<(), AppError> {
    let is_active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM budget_groups WHERE id = ?1 AND deleted_at IS NULL)",
        params![id],
        |row| row.get(0),
    )?;

    if !is_active {
        return Err(AppError::Database {
            message: "Budget group not found".to_string(),
        });
    }

    let active_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM budget_categories WHERE group_id = ?1 AND deleted_at IS NULL",
        params![id],
        |row| row.get(0),
    )?;

    if active_count > 0 {
        return Err(AppError::Validation {
            message: "Remove all categories first".to_string(),
            field: None,
        });
    }

    // Soft-deleted categories keep their row (migration 022) so past expenses
    // still resolve a name, and that row still references this group_id — no
    // `ON DELETE CASCADE` exists. Hard-deleting the group here would violate
    // that foreign key. Archive the group instead, matching the same
    // soft-delete precedent as categories and projects.
    let total_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM budget_categories WHERE group_id = ?1",
        params![id],
        |row| row.get(0),
    )?;

    if total_count > 0 {
        let rows = conn.execute(
            "UPDATE budget_groups SET deleted_at = datetime('now') WHERE id = ?1 AND deleted_at IS NULL",
            params![id],
        )?;
        if rows == 0 {
            return Err(AppError::Database {
                message: "Budget group not found".to_string(),
            });
        }
        return Ok(());
    }

    let rows = conn.execute("DELETE FROM budget_groups WHERE id = ?1", params![id])?;
    if rows == 0 {
        return Err(AppError::Database {
            message: "Budget group not found".to_string(),
        });
    }
    Ok(())
}

pub fn get_budget_status(
    conn: &Connection,
    year: i32,
    month: i32,
) -> Result<Vec<BudgetCategoryStatus>, AppError> {
    let year_str = format!("{:04}", year);
    let month_str = format!("{:02}", month);

    // A removed line still renders for a month that has activity on it: expenses for a spending
    // category, project contributions for a line linked to a savings project.
    let mut stmt = conn.prepare(
        "SELECT bc.id, bc.group_id, bc.name, bc.target_cents,
                COALESCE(SUM(e.amount_cents), 0) AS spent_cents,
                CASE WHEN bc.deleted_at IS NOT NULL THEN 1 ELSE 0 END AS is_deleted,
                bc.project_id
         FROM budget_categories bc
         LEFT JOIN expenses e ON e.budget_category_id = bc.id
           AND strftime('%Y', e.date) = ?1
           AND strftime('%m', e.date) = ?2
         WHERE bc.deleted_at IS NULL
            OR EXISTS (
                SELECT 1 FROM expenses ex
                WHERE ex.budget_category_id = bc.id
                  AND strftime('%Y', ex.date) = ?1
                  AND strftime('%m', ex.date) = ?2
            )
            OR (bc.project_id IS NOT NULL AND EXISTS (
                SELECT 1 FROM project_contributions pc
                WHERE pc.project_id = bc.project_id
                  AND strftime('%Y', pc.date) = ?1
                  AND strftime('%m', pc.date) = ?2
            ))
         GROUP BY bc.id
         ORDER BY bc.group_id, bc.sort_order",
    )?;

    let mut statuses = stmt
        .query_map(params![year_str, month_str], |row| {
            Ok(BudgetCategoryStatus {
                id: row.get(0)?,
                group_id: row.get(1)?,
                name: row.get(2)?,
                target_cents: row.get(3)?,
                spent_cents: row.get(4)?,
                is_deleted: row.get::<_, i32>(5)? != 0,
                project_id: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    if statuses.iter().any(|status| status.project_id.is_some()) {
        let figures = super::projects::get_linked_category_figures(conn, year, month)?;
        for status in statuses
            .iter_mut()
            .filter(|status| status.project_id.is_some())
        {
            let linked = figures.get(&status.id);
            status.target_cents = linked.map_or(0, |figures| figures.month_target_cents);
            status.spent_cents = linked.map_or(0, |figures| figures.set_aside_cents);
        }
    }

    Ok(statuses)
}

pub fn get_all_budget_categories(conn: &Connection) -> Result<Vec<BudgetCategory>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, group_id, name, target_cents, sort_order, created_at, project_id FROM budget_categories WHERE deleted_at IS NULL ORDER BY group_id, sort_order",
    )?;

    let categories = stmt
        .query_map([], |row| {
            Ok(BudgetCategory {
                id: row.get(0)?,
                group_id: row.get(1)?,
                name: row.get(2)?,
                target_cents: row.get(3)?,
                sort_order: row.get(4)?,
                created_at: row.get(5)?,
                project_id: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(categories)
}

/// Write actions store a single foreign key, so ambiguity is a validation outcome
/// rather than a reason to pick the first row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CategoryNameMatch {
    Unique(i64),
    Missing,
    Ambiguous,
}

// SQLite `LOWER` folds ASCII only: accented or non-Latin names must match stored case.
// Savings-project lines are not expense categories, so a chat action can never resolve to one.
pub fn resolve_active_category_id_by_name(
    conn: &Connection,
    name: &str,
) -> Result<CategoryNameMatch, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Ok(CategoryNameMatch::Missing);
    }

    let mut stmt = conn.prepare(
        "SELECT id FROM budget_categories
         WHERE deleted_at IS NULL AND project_id IS NULL AND LOWER(TRIM(name)) = LOWER(?1)
         ORDER BY id ASC
         LIMIT 2",
    )?;
    let ids = stmt
        .query_map(params![trimmed], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;

    match ids.as_slice() {
        [] => Ok(CategoryNameMatch::Missing),
        [id] => Ok(CategoryNameMatch::Unique(*id)),
        _ => Ok(CategoryNameMatch::Ambiguous),
    }
}

/// Write actions store a single foreign key, so ambiguity is a validation outcome
/// rather than a reason to pick the first row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupNameMatch {
    Unique(i64),
    Missing,
    Ambiguous,
}

/// The stored name of an active category, for a chat card that shows names and never ids.
pub fn active_category_name(conn: &Connection, id: i64) -> Result<Option<String>, AppError> {
    Ok(conn
        .query_row(
            "SELECT name FROM budget_categories WHERE id = ?1 AND deleted_at IS NULL",
            params![id],
            |row| row.get(0),
        )
        .optional()?)
}

/// The stored name of an active budget group.
pub fn active_group_name(conn: &Connection, id: i64) -> Result<Option<String>, AppError> {
    Ok(conn
        .query_row(
            "SELECT name FROM budget_groups WHERE id = ?1 AND deleted_at IS NULL",
            params![id],
            |row| row.get(0),
        )
        .optional()?)
}

/// The group counterpart of `resolve_active_category_id_by_name`.
// SQLite `LOWER` folds ASCII only: accented or non-Latin names must match stored case.
pub fn resolve_group_id_by_name(conn: &Connection, name: &str) -> Result<GroupNameMatch, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Ok(GroupNameMatch::Missing);
    }

    let mut stmt = conn.prepare(
        "SELECT id FROM budget_groups
         WHERE deleted_at IS NULL AND LOWER(TRIM(name)) = LOWER(?1)
         ORDER BY id ASC
         LIMIT 2",
    )?;
    let ids = stmt
        .query_map(params![trimmed], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;

    match ids.as_slice() {
        [] => Ok(GroupNameMatch::Missing),
        [id] => Ok(GroupNameMatch::Unique(*id)),
        _ => Ok(GroupNameMatch::Ambiguous),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn budget_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        conn.execute_batch(
            "CREATE TABLE budget_groups (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                deleted_at TEXT
            );
            CREATE TABLE projects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                target_cents INTEGER NOT NULL,
                target_date TEXT,
                archived_at TEXT
            );
            CREATE TABLE project_contributions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES projects(id),
                amount_cents INTEGER NOT NULL,
                date TEXT NOT NULL
            );
            CREATE TABLE budget_categories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                group_id INTEGER NOT NULL REFERENCES budget_groups(id),
                name TEXT NOT NULL,
                target_cents INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                deleted_at TEXT,
                project_id INTEGER REFERENCES projects(id)
            );
            CREATE TABLE expenses (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                merchant TEXT NOT NULL,
                amount_cents INTEGER NOT NULL CHECK(amount_cents > 0),
                budget_category_id INTEGER NOT NULL REFERENCES budget_categories(id),
                account_id INTEGER,
                date TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT 'manual',
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE recurring_expense_templates (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                merchant TEXT NOT NULL,
                amount_cents INTEGER NOT NULL CHECK(amount_cents > 0),
                budget_category_id INTEGER NOT NULL REFERENCES budget_categories(id),
                day_of_month INTEGER NOT NULL CHECK(day_of_month BETWEEN 1 AND 31),
                is_active INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE merchant_category_hints (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                merchant TEXT NOT NULL,
                budget_category_id INTEGER NOT NULL REFERENCES budget_categories(id),
                confidence_score REAL NOT NULL DEFAULT 1.0,
                usage_count INTEGER NOT NULL DEFAULT 1,
                last_updated TEXT NOT NULL DEFAULT (datetime('now')),
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            INSERT INTO budget_groups (id, name, sort_order) VALUES (1, 'Needs', 1);
            INSERT INTO budget_categories (id, group_id, name, target_cents, sort_order)
            VALUES (1, 1, 'Groceries', 50000, 1);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn delete_budget_category_soft_deletes_when_unreferenced() {
        let conn = budget_test_db();
        delete_budget_category(&conn, 1).unwrap();
        let deleted_at: Option<String> = conn
            .query_row(
                "SELECT deleted_at FROM budget_categories WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(deleted_at.is_some());
    }

    #[test]
    fn delete_budget_category_soft_deletes_when_expenses_exist() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date)
             VALUES ('Store', 1500, 1, '2026-06-10')",
            [],
        )
        .unwrap();

        delete_budget_category(&conn, 1).unwrap();

        let deleted_at: Option<String> = conn
            .query_row(
                "SELECT deleted_at FROM budget_categories WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(deleted_at.is_some());
    }

    #[test]
    fn get_budget_status_includes_archived_category_only_in_months_with_spending() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date)
             VALUES ('Store', 1500, 1, '2026-06-10')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE budget_categories SET deleted_at = datetime('now') WHERE id = 1",
            [],
        )
        .unwrap();

        let june_status = get_budget_status(&conn, 2026, 6).unwrap();
        assert_eq!(june_status.len(), 1);
        assert!(june_status[0].is_deleted);
        assert_eq!(june_status[0].spent_cents, 1500);

        let july_status = get_budget_status(&conn, 2026, 7).unwrap();
        assert!(july_status.is_empty());
    }

    #[test]
    fn delete_budget_category_blocked_when_recurring_template_exists() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO recurring_expense_templates
             (merchant, amount_cents, budget_category_id, day_of_month)
             VALUES ('Rent', 120000, 1, 1)",
            [],
        )
        .unwrap();

        let err = delete_budget_category(&conn, 1).unwrap_err();
        match err {
            AppError::Validation { message, .. } => {
                assert!(message.contains("recurring"));
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn delete_budget_category_cleans_merchant_hints() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO merchant_category_hints (merchant, budget_category_id)
             VALUES ('Costco', 1)",
            [],
        )
        .unwrap();

        delete_budget_category(&conn, 1).unwrap();

        let deleted_at: Option<String> = conn
            .query_row(
                "SELECT deleted_at FROM budget_categories WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let hint_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM merchant_category_hints", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(deleted_at.is_some());
        assert_eq!(hint_count, 0);
    }

    #[test]
    fn delete_budget_group_hard_deletes_when_it_never_had_categories() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (2, 'Empty', 2)",
            [],
        )
        .unwrap();

        delete_budget_group(&conn, 2).unwrap();

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM budget_groups WHERE id = 2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn delete_budget_group_blocked_when_active_category_exists() {
        let conn = budget_test_db();

        let err = delete_budget_group(&conn, 1).unwrap_err();
        match err {
            AppError::Validation { message, .. } => {
                assert!(message.contains("Remove all categories first"));
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn delete_budget_group_soft_deletes_when_only_archived_categories_with_expenses_remain() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date)
             VALUES ('Store', 1500, 1, '2026-06-10')",
            [],
        )
        .unwrap();

        // Category has a past expense, so its own delete only archives the row
        // (budget.rs:delete_budget_category) rather than removing it.
        delete_budget_category(&conn, 1).unwrap();

        delete_budget_group(&conn, 1).unwrap();

        let deleted_at: Option<String> = conn
            .query_row(
                "SELECT deleted_at FROM budget_groups WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(deleted_at.is_some());

        // The archived category row must survive so the expense still resolves
        // a category/group name — this is the exact FK relationship that a
        // hard DELETE on budget_groups would have violated.
        let category_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM budget_categories WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(category_count, 1);
    }

    #[test]
    fn delete_budget_group_excludes_soft_deleted_group_from_get_budget_groups() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date)
             VALUES ('Store', 1500, 1, '2026-06-10')",
            [],
        )
        .unwrap();
        delete_budget_category(&conn, 1).unwrap();

        delete_budget_group(&conn, 1).unwrap();

        let groups = get_budget_groups(&conn).unwrap();
        assert!(groups.is_empty());
    }

    #[test]
    fn get_budget_groups_for_month_includes_archived_group_only_in_months_with_spending() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date)
             VALUES ('Store', 1500, 1, '2026-06-10')",
            [],
        )
        .unwrap();
        delete_budget_category(&conn, 1).unwrap();
        delete_budget_group(&conn, 1).unwrap();

        let june_groups = get_budget_groups_for_month(&conn, 2026, 6).unwrap();
        assert_eq!(june_groups.len(), 1);
        assert!(june_groups[0].is_deleted);

        let july_groups = get_budget_groups_for_month(&conn, 2026, 7).unwrap();
        assert!(july_groups.is_empty());
    }

    #[test]
    fn get_budget_groups_for_month_includes_active_groups_regardless_of_spending() {
        let conn = budget_test_db();

        let groups = get_budget_groups_for_month(&conn, 2026, 6).unwrap();
        assert_eq!(groups.len(), 1);
        assert!(!groups[0].is_deleted);
    }

    fn insert_category(conn: &Connection, id: i64, name: &str) {
        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name, target_cents, sort_order)
             VALUES (?1, 1, ?2, 0, 9)",
            params![id, name],
        )
        .unwrap();
    }

    #[test]
    fn resolve_active_category_id_by_name_returns_unique_id_for_exact_name() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "Vacation").unwrap(),
            CategoryNameMatch::Unique(42)
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_is_case_insensitive_and_trims_input() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "  vAcAtIoN  ").unwrap(),
            CategoryNameMatch::Unique(42)
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_reports_missing_for_unknown_name() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "Cloud").unwrap(),
            CategoryNameMatch::Missing
        );
    }

    fn insert_group(conn: &Connection, id: i64, name: &str) {
        conn.execute(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (?1, ?2, ?1)",
            params![id, name],
        )
        .unwrap();
    }

    /* The group resolver's full three-way matrix. A category action stores one group_id, so
     * guessing on a duplicate name would file the category under an arbitrary group. */

    #[test]
    fn resolve_group_id_by_name_returns_unique_id_for_exact_name() {
        let conn = budget_test_db();

        assert_eq!(
            resolve_group_id_by_name(&conn, "Needs").unwrap(),
            GroupNameMatch::Unique(1)
        );
    }

    #[test]
    fn resolve_group_id_by_name_is_case_insensitive_and_trims_input() {
        let conn = budget_test_db();

        assert_eq!(
            resolve_group_id_by_name(&conn, "  nEeDs  ").unwrap(),
            GroupNameMatch::Unique(1)
        );
    }

    #[test]
    fn resolve_group_id_by_name_matches_a_stored_name_with_surrounding_whitespace() {
        let conn = budget_test_db();
        insert_group(&conn, 7, "  Wants  ");

        assert_eq!(
            resolve_group_id_by_name(&conn, "Wants").unwrap(),
            GroupNameMatch::Unique(7)
        );
    }

    #[test]
    fn resolve_group_id_by_name_reports_missing_for_unknown_name() {
        let conn = budget_test_db();

        assert_eq!(
            resolve_group_id_by_name(&conn, "House").unwrap(),
            GroupNameMatch::Missing
        );
    }

    #[test]
    fn resolve_group_id_by_name_reports_missing_for_blank_name() {
        let conn = budget_test_db();

        assert_eq!(
            resolve_group_id_by_name(&conn, "   ").unwrap(),
            GroupNameMatch::Missing
        );
    }

    /// A fragment must not resolve: "Need" is not "Needs", and matching it would file a
    /// category under a group the user never named.
    #[test]
    fn resolve_group_id_by_name_rejects_partial_matches() {
        let conn = budget_test_db();

        assert_eq!(
            resolve_group_id_by_name(&conn, "Need").unwrap(),
            GroupNameMatch::Missing
        );
        assert_eq!(
            resolve_group_id_by_name(&conn, "Needs and wants").unwrap(),
            GroupNameMatch::Missing
        );
    }

    #[test]
    fn resolve_group_id_by_name_reports_ambiguous_for_duplicate_names() {
        let conn = budget_test_db();
        insert_group(&conn, 8, "needs");

        assert_eq!(
            resolve_group_id_by_name(&conn, "Needs").unwrap(),
            GroupNameMatch::Ambiguous
        );
    }

    #[test]
    fn resolve_group_id_by_name_returns_unique_id_for_a_newly_inserted_group() {
        let conn = budget_test_db();
        insert_group(&conn, 9, "Wants");

        assert_eq!(
            resolve_group_id_by_name(&conn, "Wants").unwrap(),
            GroupNameMatch::Unique(9)
        );
    }

    #[test]
    fn resolve_group_id_by_name_ignores_soft_deleted_groups() {
        let conn = budget_test_db();
        insert_group(&conn, 9, "Wants");
        conn.execute(
            "UPDATE budget_groups SET deleted_at = datetime('now') WHERE id = 9",
            [],
        )
        .unwrap();

        assert_eq!(
            resolve_group_id_by_name(&conn, "Wants").unwrap(),
            GroupNameMatch::Missing
        );
    }

    /// The resolver answers about groups only: a category sharing the name must not satisfy it.
    #[test]
    fn resolve_group_id_by_name_never_matches_a_category_name() {
        let conn = budget_test_db();

        assert_eq!(
            resolve_group_id_by_name(&conn, "Groceries").unwrap(),
            GroupNameMatch::Missing
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_rejects_partial_matches() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "Vac").unwrap(),
            CategoryNameMatch::Missing
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_reports_missing_for_blank_name() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "   ").unwrap(),
            CategoryNameMatch::Missing
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_reports_ambiguous_for_duplicate_active_names() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");
        insert_category(&conn, 43, "vacation");

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "Vacation").unwrap(),
            CategoryNameMatch::Ambiguous
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_ignores_soft_deleted_duplicates() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");
        insert_category(&conn, 43, "Vacation");
        conn.execute(
            "UPDATE budget_categories SET deleted_at = datetime('now') WHERE id = 43",
            [],
        )
        .unwrap();

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "Vacation").unwrap(),
            CategoryNameMatch::Unique(42)
        );
    }

    #[test]
    fn resolve_active_category_id_by_name_reports_missing_when_only_match_is_soft_deleted() {
        let conn = budget_test_db();
        insert_category(&conn, 42, "Vacation");
        conn.execute(
            "UPDATE budget_categories SET deleted_at = datetime('now') WHERE id = 42",
            [],
        )
        .unwrap();

        assert_eq!(
            resolve_active_category_id_by_name(&conn, "Vacation").unwrap(),
            CategoryNameMatch::Missing
        );
    }

    #[test]
    fn reorder_budget_categories_rewrites_sort_order_to_submitted_positions() {
        let conn = budget_test_db();
        insert_category(&conn, 2, "Rent");
        insert_category(&conn, 3, "Utilities");

        let changes = reorder_budget_categories(&conn, 1, &[3, 1, 2]).unwrap();

        let order: Vec<i64> = conn
            .prepare("SELECT id FROM budget_categories WHERE group_id = 1 ORDER BY sort_order")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(order, vec![3, 1, 2]);
        assert!(!changes.is_empty());
    }

    #[test]
    fn reorder_budget_categories_reports_no_changes_when_order_is_already_normalized() {
        let conn = budget_test_db();
        insert_category(&conn, 2, "Rent");
        reorder_budget_categories(&conn, 1, &[1, 2]).unwrap();

        let changes = reorder_budget_categories(&conn, 1, &[1, 2]).unwrap();

        assert!(changes.is_empty());
    }

    #[test]
    fn reorder_budget_categories_rejects_missing_category() {
        let conn = budget_test_db();
        insert_category(&conn, 2, "Rent");

        let err = reorder_budget_categories(&conn, 1, &[1]).unwrap_err();
        match err {
            AppError::Validation { message, .. } => {
                assert!(message.contains("exactly once"));
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn reorder_budget_categories_rejects_duplicate_id() {
        let conn = budget_test_db();
        insert_category(&conn, 2, "Rent");

        let err = reorder_budget_categories(&conn, 1, &[1, 1]).unwrap_err();
        match err {
            AppError::Validation { message, .. } => {
                assert!(message.contains("more than once"));
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn reorder_budget_categories_rejects_id_from_another_group() {
        let conn = budget_test_db();
        conn.execute(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (2, 'Wants', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name, target_cents, sort_order)
             VALUES (99, 2, 'Dining', 10000, 1)",
            [],
        )
        .unwrap();

        let err = reorder_budget_categories(&conn, 1, &[99]).unwrap_err();
        match err {
            AppError::Validation { message, .. } => {
                assert!(message.contains("not an active category"));
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    fn two_group_db() -> Connection {
        let conn = budget_test_db();
        insert_category(&conn, 2, "Rent");
        conn.execute(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (2, 'Wants', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name, target_cents, sort_order)
             VALUES (10, 2, 'Dining', 10000, 0), (11, 2, 'Movies', 5000, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE budget_categories SET sort_order = id - 1 WHERE id IN (1, 2)",
            [],
        )
        .unwrap();
        conn
    }

    fn ids_in_group(conn: &Connection, group_id: i64) -> Vec<i64> {
        conn.prepare(
            "SELECT id FROM budget_categories WHERE group_id = ?1 AND deleted_at IS NULL ORDER BY sort_order",
        )
        .unwrap()
        .query_map(params![group_id], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    }

    #[test]
    fn move_budget_category_inserts_at_position_and_renumbers_both_groups() {
        let conn = two_group_db();

        let moved = move_budget_category(&conn, 1, 2, 1).unwrap();

        assert_eq!(moved.group_id, 2);
        assert_eq!(moved.sort_order, 1);
        assert_eq!(ids_in_group(&conn, 2), vec![10, 1, 11]);
        assert_eq!(ids_in_group(&conn, 1), vec![2]);
        let source_orders: Vec<i32> = conn
            .prepare("SELECT sort_order FROM budget_categories WHERE group_id = 1")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            source_orders,
            vec![0],
            "the source group has no gap left behind"
        );
    }

    #[test]
    fn move_budget_category_clamps_position_to_the_end() {
        let conn = two_group_db();

        move_budget_category(&conn, 1, 2, 99).unwrap();

        assert_eq!(ids_in_group(&conn, 2), vec![10, 11, 1]);
    }

    #[test]
    fn move_budget_category_into_an_empty_group() {
        let conn = two_group_db();
        conn.execute(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (3, 'Savings', 3)",
            [],
        )
        .unwrap();

        let moved = move_budget_category(&conn, 1, 3, 0).unwrap();

        assert_eq!((moved.group_id, moved.sort_order), (3, 0));
        assert_eq!(ids_in_group(&conn, 3), vec![1]);
    }

    #[test]
    fn move_budget_category_keeps_expenses_recurring_templates_and_hints_attached() {
        let conn = two_group_db();
        conn.execute_batch(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date)
                 VALUES ('Store', 1200, 1, '2026-11-01');
             INSERT INTO recurring_expense_templates (merchant, amount_cents, budget_category_id, day_of_month)
                 VALUES ('Store', 1200, 1, 1);
             INSERT INTO merchant_category_hints (merchant, budget_category_id) VALUES ('Store', 1);",
        )
        .unwrap();
        let before: (String, i64) = conn
            .query_row(
                "SELECT name, target_cents FROM budget_categories WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();

        move_budget_category(&conn, 1, 2, 0).unwrap();

        for table in [
            "expenses",
            "recurring_expense_templates",
            "merchant_category_hints",
        ] {
            let count: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE budget_category_id = 1"),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "{table} still points at the moved category");
        }
        let after: (String, i64) = conn
            .query_row(
                "SELECT name, target_cents FROM budget_categories WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(before, after, "name and target are untouched");
    }

    #[test]
    fn move_budget_category_within_the_same_group_repositions_it() {
        let conn = two_group_db();

        let moved = move_budget_category(&conn, 1, 1, 1).unwrap();

        assert_eq!(moved.group_id, 1);
        assert_eq!(ids_in_group(&conn, 1), vec![2, 1]);
    }

    #[test]
    fn move_budget_category_rejects_unknown_soft_deleted_or_archived_targets() {
        let conn = two_group_db();
        conn.execute(
            "UPDATE budget_groups SET deleted_at = datetime('now') WHERE id = 2",
            [],
        )
        .unwrap();

        assert!(matches!(
            move_budget_category(&conn, 1, 2, 0),
            Err(AppError::Database { .. })
        ));
        assert!(matches!(
            move_budget_category(&conn, 1, 404, 0),
            Err(AppError::Database { .. })
        ));
        assert!(matches!(
            move_budget_category(&conn, 404, 1, 0),
            Err(AppError::Database { .. })
        ));
        assert_eq!(
            ids_in_group(&conn, 1),
            vec![1, 2],
            "a rejected move changes nothing"
        );

        conn.execute(
            "UPDATE budget_groups SET deleted_at = NULL WHERE id = 2",
            [],
        )
        .unwrap();
        delete_budget_category(&conn, 1).unwrap();
        assert!(matches!(
            move_budget_category(&conn, 1, 2, 0),
            Err(AppError::Database { .. })
        ));
    }

    #[test]
    fn reorder_budget_categories_rejects_soft_deleted_category() {
        let conn = budget_test_db();
        delete_budget_category(&conn, 1).unwrap();

        let err = reorder_budget_categories(&conn, 1, &[1]).unwrap_err();
        match err {
            AppError::Validation { .. } => {}
            other => panic!("expected validation error, got {other:?}"),
        }
    }
}

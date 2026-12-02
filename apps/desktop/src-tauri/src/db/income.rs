use rusqlite::{params, Connection, OptionalExtension};

use crate::db::account::{self as account_db, BalanceCauseRow, BalanceChange, CashFlowKind};
use crate::error::AppError;
use crate::models::{
    CreateIncomeEntryInput, CreateIncomeSourceInput, IncomeEntry, IncomeSource,
    IncomeSourceWithLastEntry, IncomeSourceYearTotal, IncomeTotal, UpdateIncomeEntryInput,
    UpdateIncomeSourceInput,
};
use crate::sync::capture::BalanceCause;

const VALID_INCOME_TYPES: &[&str] = &["employment", "freelance", "investment", "other"];

#[derive(Debug, Clone)]
pub struct LinkedIncomeEntryMutation {
    pub entry: IncomeEntry,
    pub balance_changes: Vec<BalanceChange>,
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn insert_income_source(
    conn: &Connection,
    input: &CreateIncomeSourceInput,
) -> Result<IncomeSource, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation {
            message: "Income source name is required".to_string(),
            field: Some("name".to_string()),
        });
    }

    if !VALID_INCOME_TYPES.contains(&input.income_type.as_str()) {
        return Err(AppError::Validation {
            message: format!("Invalid income type: {}", input.income_type),
            field: Some("income_type".to_string()),
        });
    }

    conn.execute(
        "INSERT INTO income_sources (name, income_type) VALUES (?1, ?2)",
        params![name, input.income_type],
    )?;

    let id = conn.last_insert_rowid();
    get_income_source_by_id(conn, id)
}

pub fn get_all_income_sources(
    conn: &Connection,
) -> Result<Vec<IncomeSourceWithLastEntry>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.income_type, s.created_at, s.updated_at,
                latest.total_cents, latest.month
         FROM income_sources s
         LEFT JOIN (
           SELECT source_id, month, SUM(amount_cents) AS total_cents
           FROM income_entries
           GROUP BY source_id, month
           HAVING month = (SELECT MAX(e2.month) FROM income_entries e2 WHERE e2.source_id = income_entries.source_id)
         ) latest ON latest.source_id = s.id
         ORDER BY s.name",
    )?;

    let sources = stmt
        .query_map([], |row| {
            Ok(IncomeSourceWithLastEntry {
                id: row.get(0)?,
                name: row.get(1)?,
                income_type: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
                last_amount_cents: row.get(5)?,
                last_month: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(sources)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn update_income_source(
    conn: &Connection,
    id: i64,
    input: &UpdateIncomeSourceInput,
) -> Result<IncomeSource, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation {
            message: "Income source name is required".to_string(),
            field: Some("name".to_string()),
        });
    }

    if !VALID_INCOME_TYPES.contains(&input.income_type.as_str()) {
        return Err(AppError::Validation {
            message: format!("Invalid income type: {}", input.income_type),
            field: Some("income_type".to_string()),
        });
    }

    let rows = conn.execute(
        "UPDATE income_sources SET name = ?1, income_type = ?2, updated_at = datetime('now') WHERE id = ?3",
        params![name, input.income_type, id],
    )?;

    if rows == 0 {
        return Err(AppError::Database {
            message: "Income source not found".to_string(),
        });
    }

    get_income_source_by_id(conn, id)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn delete_income_source(conn: &Connection, id: i64) -> Result<(), AppError> {
    let rows = conn.execute("DELETE FROM income_sources WHERE id = ?1", params![id])?;
    if rows == 0 {
        return Err(AppError::Database {
            message: "Income source not found".to_string(),
        });
    }
    Ok(())
}

pub fn insert_income_entry(
    conn: &Connection,
    input: &CreateIncomeEntryInput,
) -> Result<LinkedIncomeEntryMutation, AppError> {
    insert_income_entry_from_template(conn, input, None)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
/// `recurring_income_template_id` stamps which template produced the row, so a later backfill can
/// recognise the occurrence as already applied even if the template's amount or day has changed.
pub(crate) fn insert_income_entry_from_template(
    conn: &Connection,
    input: &CreateIncomeEntryInput,
    recurring_income_template_id: Option<i64>,
) -> Result<LinkedIncomeEntryMutation, AppError> {
    if input.amount_cents <= 0 {
        return Err(AppError::Validation {
            message: "Amount must be greater than $0".to_string(),
            field: Some("amount_cents".to_string()),
        });
    }

    if input.date.is_empty() {
        return Err(AppError::Validation {
            message: "Date is required".to_string(),
            field: Some("date".to_string()),
        });
    }

    // Verify source exists
    conn.query_row(
        "SELECT id FROM income_sources WHERE id = ?1",
        params![input.source_id],
        |_| Ok(()),
    )
    .map_err(|_| AppError::Database {
        message: "Income source not found".to_string(),
    })?;

    // Derive month from date (first 7 chars: "2026-03")
    let month = &input.date[..7];

    let tx = super::grouped(conn)?;
    validate_account_id(&tx, input.account_id)?;
    tx.execute(
        "INSERT INTO income_entries (source_id, amount_cents, date, month, account_id, recurring_income_template_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            input.source_id,
            input.amount_cents,
            input.date,
            month,
            input.account_id,
            recurring_income_template_id
        ],
    )?;

    let id = tx.last_insert_rowid();
    let mut balance_changes = Vec::new();
    if let Some(account_id) = input.account_id {
        balance_changes.push(account_db::adjust_account_balance(
            &tx,
            account_id,
            CashFlowKind::Income,
            input.amount_cents,
            BalanceCauseRow::new("income_entries", id, BalanceCause::Created),
        )?);
    }

    let entry = get_income_entry_by_id(&tx, id)?;
    tx.commit()?;

    Ok(LinkedIncomeEntryMutation {
        entry,
        balance_changes,
    })
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn update_income_entry(
    conn: &Connection,
    id: i64,
    input: &UpdateIncomeEntryInput,
) -> Result<LinkedIncomeEntryMutation, AppError> {
    if input.amount_cents <= 0 {
        return Err(AppError::Validation {
            message: "Amount must be greater than $0".to_string(),
            field: Some("amount_cents".to_string()),
        });
    }

    if input.date.is_empty() {
        return Err(AppError::Validation {
            message: "Date is required".to_string(),
            field: Some("date".to_string()),
        });
    }

    let month = &input.date[..7];
    let tx = super::grouped(conn)?;
    let old_entry = get_income_entry_by_id(&tx, id)?;
    validate_account_id(&tx, input.account_id)?;
    let mut balance_changes = Vec::new();

    if let Some(account_id) = old_entry.account_id {
        balance_changes.push(account_db::reverse_adjustment(
            &tx,
            account_id,
            CashFlowKind::Income,
            old_entry.amount_cents,
            BalanceCauseRow::new("income_entries", id, BalanceCause::Edited),
        )?);
    }

    let rows = tx.execute(
        "UPDATE income_entries
         SET source_id = ?1, amount_cents = ?2, date = ?3, month = ?4, account_id = ?5, updated_at = datetime('now')
         WHERE id = ?6",
        params![input.source_id, input.amount_cents, input.date, month, input.account_id, id],
    )?;

    if rows == 0 {
        return Err(AppError::Database {
            message: "Income entry not found".to_string(),
        });
    }

    if let Some(account_id) = input.account_id {
        balance_changes.push(account_db::adjust_account_balance(
            &tx,
            account_id,
            CashFlowKind::Income,
            input.amount_cents,
            BalanceCauseRow::new("income_entries", id, BalanceCause::Edited),
        )?);
    }

    let entry = get_income_entry_by_id(&tx, id)?;
    tx.commit()?;

    Ok(LinkedIncomeEntryMutation {
        entry,
        balance_changes,
    })
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
pub fn delete_income_entry(conn: &Connection, id: i64) -> Result<Vec<BalanceChange>, AppError> {
    let tx = super::grouped(conn)?;
    let entry = get_income_entry_by_id(&tx, id)?;
    let mut balance_changes = Vec::new();

    if let Some(account_id) = entry.account_id {
        balance_changes.push(account_db::reverse_adjustment(
            &tx,
            account_id,
            CashFlowKind::Income,
            entry.amount_cents,
            BalanceCauseRow::new("income_entries", id, BalanceCause::Deleted),
        )?);
    }

    let rows = tx.execute("DELETE FROM income_entries WHERE id = ?1", params![id])?;
    if rows == 0 {
        return Err(AppError::Database {
            message: "Income entry not found".to_string(),
        });
    }
    tx.commit()?;
    Ok(balance_changes)
}

pub fn get_income_entries(
    conn: &Connection,
    source_id: Option<i64>,
) -> Result<Vec<IncomeEntry>, AppError> {
    let row_mapper =
        |row: &rusqlite::Row| -> rusqlite::Result<IncomeEntry> { row_to_income_entry(row) };

    let entries = if let Some(sid) = source_id {
        let mut stmt = conn.prepare(
            "SELECT e.id, e.source_id, s.name, s.income_type, e.amount_cents, e.date, e.month, e.account_id, e.created_at, e.updated_at
             FROM income_entries e
             JOIN income_sources s ON s.id = e.source_id
             WHERE e.source_id = ?1
             ORDER BY e.date DESC, e.id DESC",
        )?;
        let result = stmt
            .query_map(params![sid], row_mapper)?
            .collect::<Result<Vec<_>, _>>()?;
        result
    } else {
        let mut stmt = conn.prepare(
            "SELECT e.id, e.source_id, s.name, s.income_type, e.amount_cents, e.date, e.month, e.account_id, e.created_at, e.updated_at
             FROM income_entries e
             JOIN income_sources s ON s.id = e.source_id
             ORDER BY e.date DESC, e.id DESC",
        )?;
        let result = stmt
            .query_map([], row_mapper)?
            .collect::<Result<Vec<_>, _>>()?;
        result
    };

    Ok(entries)
}

pub fn get_income_entries_by_month(
    conn: &Connection,
    year: i32,
    month: u32,
) -> Result<Vec<IncomeEntry>, AppError> {
    let start_date = format!("{:04}-{:02}-01", year, month);
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end_date = format!("{:04}-{:02}-01", next_year, next_month);

    let mut stmt = conn.prepare(
        "SELECT e.id, e.source_id, s.name, s.income_type, e.amount_cents, e.date, e.month, e.account_id, e.created_at, e.updated_at
         FROM income_entries e
         JOIN income_sources s ON s.id = e.source_id
         WHERE e.date >= ?1 AND e.date < ?2
         ORDER BY e.date DESC, e.id DESC",
    )?;

    let entries = stmt
        .query_map(params![start_date, end_date], |row| {
            row_to_income_entry(row)
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(entries)
}

pub fn get_income_total(conn: &Connection, year: i32, month: u32) -> Result<IncomeTotal, AppError> {
    let start_date = format!("{:04}-{:02}-01", year, month);
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end_date = format!("{:04}-{:02}-01", next_year, next_month);

    let total: i64 = conn.query_row(
        "SELECT COALESCE(SUM(amount_cents), 0) FROM income_entries WHERE date >= ?1 AND date < ?2",
        params![start_date, end_date],
        |row| row.get(0),
    )?;

    Ok(IncomeTotal {
        total_cents: total,
        month: format!("{:04}-{:02}", year, month),
    })
}

pub fn get_income_source_year_totals(
    conn: &Connection,
    year: i32,
) -> Result<Vec<IncomeSourceYearTotal>, AppError> {
    let start_date = format!("{:04}-01-01", year);
    let end_date = format!("{:04}-01-01", year + 1);

    let mut stmt = conn.prepare(
        "SELECT source_id, SUM(amount_cents)
         FROM income_entries
         WHERE date >= ?1 AND date < ?2
         GROUP BY source_id",
    )?;

    let totals = stmt
        .query_map(params![start_date, end_date], |row| {
            Ok(IncomeSourceYearTotal {
                source_id: row.get(0)?,
                year,
                total_cents: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(totals)
}

fn get_income_source_by_id(conn: &Connection, id: i64) -> Result<IncomeSource, AppError> {
    conn.query_row(
        "SELECT id, name, income_type, created_at, updated_at FROM income_sources WHERE id = ?1",
        params![id],
        |row| {
            Ok(IncomeSource {
                id: row.get(0)?,
                name: row.get(1)?,
                income_type: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        },
    )
    .map_err(AppError::from)
}

pub fn get_income_entry_by_id(conn: &Connection, id: i64) -> Result<IncomeEntry, AppError> {
    conn.query_row(
        "SELECT e.id, e.source_id, s.name, s.income_type, e.amount_cents, e.date, e.month, e.account_id, e.created_at, e.updated_at
         FROM income_entries e
         JOIN income_sources s ON s.id = e.source_id
         WHERE e.id = ?1",
        params![id],
        row_to_income_entry,
    )
    .map_err(AppError::from)
}

fn row_to_income_entry(row: &rusqlite::Row) -> rusqlite::Result<IncomeEntry> {
    Ok(IncomeEntry {
        id: row.get(0)?,
        source_id: row.get(1)?,
        source_name: row.get(2)?,
        income_type: row.get(3)?,
        amount_cents: row.get(4)?,
        date: row.get(5)?,
        month: row.get(6)?,
        account_id: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub(crate) fn validate_account_id(
    conn: &Connection,
    account_id: Option<i64>,
) -> Result<(), AppError> {
    let Some(account_id) = account_id else {
        return Ok(());
    };

    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1)",
        params![account_id],
        |row| row.get(0),
    )?;

    if !exists {
        return Err(AppError::Validation {
            message: "Account not found".to_string(),
            field: Some("account_id".to_string()),
        });
    }

    Ok(())
}

/// Income has no merchant column, so this matches on date and amount alone.
pub fn find_duplicate_income_indices(
    conn: &Connection,
    entries: &[(String, i64)],
) -> Result<Vec<usize>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT EXISTS(SELECT 1 FROM income_entries WHERE date = ?1 AND amount_cents = ?2)",
    )?;
    let mut duplicates = Vec::new();
    for (i, (date, amount_cents)) in entries.iter().enumerate() {
        let exists: bool = stmt.query_row(params![date, amount_cents], |row| row.get(0))?;
        if exists {
            duplicates.push(i);
        }
    }
    Ok(duplicates)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `ActiveDataset::write`.
/// Matches case-insensitively; a created source is typed `other`. The flag is `true` when created.
pub fn find_or_create_income_source_by_name(
    conn: &Connection,
    name: &str,
) -> Result<(IncomeSource, bool), AppError> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM income_sources WHERE LOWER(TRIM(name)) = LOWER(TRIM(?1)) ORDER BY id LIMIT 1",
            params![name],
            |row| row.get(0),
        )
        .optional()?;

    match existing {
        Some(id) => Ok((get_income_source_by_id(conn, id)?, false)),
        None => {
            let input = CreateIncomeSourceInput {
                name: name.to_string(),
                income_type: "other".to_string(),
            };
            Ok((insert_income_source(conn, &input)?, true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn find_or_create_income_source_reuses_a_case_insensitive_match() {
        let conn = income_test_db();

        let (source, created) = find_or_create_income_source_by_name(&conn, " salary ").unwrap();
        assert_eq!(source.id, 1);
        assert!(!created);

        let (source, created) = find_or_create_income_source_by_name(&conn, "Interest").unwrap();
        assert!(created);
        assert_eq!(source.name, "Interest");
        assert_eq!(source.income_type, "other");
    }

    #[test]
    fn find_duplicate_income_indices_matches_date_and_amount() {
        let conn = income_test_db();
        insert_income_entry(&conn, &income_input(None, 2_500)).unwrap();

        let duplicates = find_duplicate_income_indices(
            &conn,
            &[
                ("2026-06-10".to_string(), 2_500),
                ("2026-06-10".to_string(), 2_501),
                ("2026-06-11".to_string(), 2_500),
            ],
        )
        .unwrap();

        assert_eq!(duplicates, vec![0]);
    }

    #[test]
    fn insert_income_entry_with_account_increases_asset_balance() {
        let conn = income_test_db();
        let input = income_input(Some(1), 2_500);

        let result = insert_income_entry(&conn, &input).unwrap();

        assert_eq!(result.entry.account_id, Some(1));
        assert_eq!(result.balance_changes[0].old_balance_cents, 10_000);
        assert_eq!(result.balance_changes[0].new_balance_cents, 12_500);
        assert_eq!(account_balance(&conn, 1), 12_500);
    }

    #[test]
    fn insert_income_entry_payment_reduces_credit_card_owed_balance() {
        let conn = income_test_db();
        let input = income_input(Some(2), 2_500);

        insert_income_entry(&conn, &input).unwrap();

        assert_eq!(account_balance(&conn, 2), 7_500);
    }

    #[test]
    fn update_income_entry_reverses_old_account_before_applying_new_account() {
        let conn = income_test_db();
        let created = insert_income_entry(&conn, &income_input(Some(1), 1_000))
            .unwrap()
            .entry;
        let input = UpdateIncomeEntryInput {
            source_id: 1,
            amount_cents: 2_500,
            date: "2026-06-11".to_string(),
            account_id: Some(3),
        };

        let result = update_income_entry(&conn, created.id, &input).unwrap();

        assert_eq!(result.entry.account_id, Some(3));
        assert_eq!(account_balance(&conn, 1), 10_000);
        assert_eq!(account_balance(&conn, 3), 22_500);
    }

    #[test]
    fn delete_income_entry_reverses_linked_account_balance() {
        let conn = income_test_db();
        let created = insert_income_entry(&conn, &income_input(Some(1), 1_500))
            .unwrap()
            .entry;

        let changes = delete_income_entry(&conn, created.id).unwrap();

        assert_eq!(changes.len(), 1);
        assert_eq!(account_balance(&conn, 1), 10_000);
        assert_eq!(income_entry_count(&conn), 0);
    }

    #[test]
    fn year_totals_sum_every_selected_year_entry_and_exclude_other_years() {
        let conn = income_test_db();
        insert_dated_entry(&conn, 1, 520_000, "2026-03-15");
        insert_dated_entry(&conn, 1, 200_000, "2026-03-31");
        insert_dated_entry(&conn, 1, 90_000, "2025-11-02");

        let totals = get_income_source_year_totals(&conn, 2026).unwrap();

        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].source_id, 1);
        assert_eq!(totals[0].year, 2026);
        assert_eq!(totals[0].total_cents, 720_000);
    }

    #[test]
    fn year_totals_omit_a_source_with_no_entries_in_the_selected_year() {
        let conn = income_test_db();
        insert_dated_entry(&conn, 1, 520_000, "2026-03-15");
        insert_dated_entry(&conn, 2, 90_000, "2025-11-02");

        let totals = get_income_source_year_totals(&conn, 2026).unwrap();

        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].source_id, 1);
    }

    #[test]
    fn year_totals_are_aggregated_per_source() {
        let conn = income_test_db();
        insert_dated_entry(&conn, 1, 520_000, "2026-03-15");
        insert_dated_entry(&conn, 2, 125_000, "2026-07-01");
        insert_dated_entry(&conn, 2, 75_000, "2026-08-01");

        let mut totals = get_income_source_year_totals(&conn, 2026).unwrap();
        totals.sort_by_key(|total| total.source_id);

        assert_eq!(totals.len(), 2);
        assert_eq!(totals[0].total_cents, 520_000);
        assert_eq!(totals[1].total_cents, 200_000);
    }

    #[test]
    fn year_totals_use_a_half_open_range_at_both_year_boundaries() {
        let conn = income_test_db();
        insert_dated_entry(&conn, 1, 100_000, "2025-12-31");
        insert_dated_entry(&conn, 1, 200_000, "2026-01-01");
        insert_dated_entry(&conn, 1, 400_000, "2026-12-31");
        insert_dated_entry(&conn, 1, 800_000, "2027-01-01");

        let totals = get_income_source_year_totals(&conn, 2026).unwrap();

        assert_eq!(totals[0].total_cents, 600_000);
    }

    #[test]
    fn year_totals_are_empty_when_the_selected_year_has_no_entries() {
        let conn = income_test_db();
        insert_dated_entry(&conn, 1, 520_000, "2025-03-15");

        let totals = get_income_source_year_totals(&conn, 2026).unwrap();

        assert!(totals.is_empty());
    }

    fn insert_dated_entry(conn: &Connection, source_id: i64, amount_cents: i64, date: &str) {
        let input = CreateIncomeEntryInput {
            source_id,
            amount_cents,
            date: date.to_string(),
            account_id: None,
        };
        insert_income_entry(conn, &input).unwrap();
    }

    fn income_input(account_id: Option<i64>, amount_cents: i64) -> CreateIncomeEntryInput {
        CreateIncomeEntryInput {
            source_id: 1,
            amount_cents,
            date: "2026-06-10".to_string(),
            account_id,
        }
    }

    fn income_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys=ON;
            CREATE TABLE accounts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                institution TEXT NOT NULL,
                account_type TEXT NOT NULL,
                currency TEXT NOT NULL DEFAULT 'CAD',
                balance_cents INTEGER NOT NULL DEFAULT 0,
                share_with_household INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE income_sources (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                income_type TEXT NOT NULL CHECK(income_type IN ('employment', 'freelance', 'investment', 'other')),
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE income_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source_id INTEGER NOT NULL REFERENCES income_sources(id) ON DELETE CASCADE,
                amount_cents INTEGER NOT NULL CHECK(amount_cents > 0),
                date TEXT NOT NULL,
                month TEXT NOT NULL,
                account_id INTEGER REFERENCES accounts(id) ON DELETE SET NULL,
                recurring_income_template_id INTEGER,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            INSERT INTO accounts (id, name, institution, account_type, currency, balance_cents)
            VALUES (1, 'Chequing', 'Bank', 'chequing', 'CAD', 10000),
                   (2, 'Credit Card', 'Bank', 'credit_card', 'CAD', 10000),
                   (3, 'Savings', 'Bank', 'savings', 'CAD', 20000);
            INSERT INTO income_sources (id, name, income_type)
            VALUES (1, 'Salary', 'employment'), (2, 'Consulting', 'freelance');",
        )
        .unwrap();
        conn
    }

    fn account_balance(conn: &Connection, account_id: i64) -> i64 {
        conn.query_row(
            "SELECT balance_cents FROM accounts WHERE id = ?1",
            params![account_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn income_entry_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM income_entries", [], |row| row.get(0))
            .unwrap()
    }
}

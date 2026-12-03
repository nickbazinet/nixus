//! Every statement behind "this personal expense is in the household budget" (HD-8, FR-24, FR-25,
//! FR-26, Story 39.2).
//!
//! `household_links` lives in the PERSONAL dataset and travels between the member's own computers,
//! because the `In household budget` chip and the edit hook are both facts about the member's own
//! expense. The household's copy of the table is always empty: nothing in household scope writes
//! it, and `scope::HOUSEHOLD_TABLE_OVERRIDES` makes it `LocalOnly` there so a household snapshot
//! carries none of it.
//!
//! Rows are addressed by the expense's sync IDENTITY and never by its rowid: the member's two
//! computers hold one expense under two rowids, and the only name both have for it is its uuid
//! (AD-2).

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppError;

/// What kind of personal row a link is about. One value today — 39.4's move is a different
/// mechanism (a bundle), not a link.
pub const SOURCE_EXPENSE: &str = "expense";

/// One link, as the command writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLink<'a> {
    pub household_id: &'a str,
    pub member_sub: &'a str,
    pub source_identity: &'a str,
    pub source_kind: &'a str,
    pub household_identity: &'a str,
    pub category_name: &'a str,
    pub category_identity: Option<&'a str>,
}

/// One link, as a reader gets it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub household_id: String,
    pub member_sub: String,
    pub source_identity: String,
    pub household_identity: String,
    pub category_name: String,
    pub category_identity: Option<String>,
}

/// Records (or re-records) the link, in the CALLER's transaction.
///
/// `ON CONFLICT` updates rather than inserting a second row: assigning an expense that is already
/// assigned is a re-categorization of the shared copy, which is one link with a new category and
/// not two links.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
pub fn record(conn: &Connection, link: &NewLink<'_>, now: &str) -> Result<i64, AppError> {
    conn.execute(
        "INSERT INTO household_links \
         (household_id, member_sub, source_identity, source_kind, household_identity, \
          category_name, category_identity, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8) \
         ON CONFLICT (household_id, source_kind, source_identity) DO UPDATE SET \
          member_sub = excluded.member_sub, \
          household_identity = excluded.household_identity, \
          category_name = excluded.category_name, \
          category_identity = excluded.category_identity, \
          updated_at = excluded.updated_at",
        params![
            link.household_id,
            link.member_sub,
            link.source_identity,
            link.source_kind,
            link.household_identity,
            link.category_name,
            link.category_identity,
            now
        ],
    )?;

    let id: i64 = conn.query_row(
        "SELECT id FROM household_links \
         WHERE household_id = ?1 AND source_kind = ?2 AND source_identity = ?3",
        params![link.household_id, link.source_kind, link.source_identity],
        |row| row.get(0),
    )?;

    Ok(id)
}

/// Drops the link. Answers whether there was one, so a caller can tell "unlinked" from "there was
/// nothing to unlink" without a second query.
/// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
pub fn drop_link(
    conn: &Connection,
    source_kind: &str,
    source_identity: &str,
) -> Result<bool, AppError> {
    let dropped = conn.execute(
        "DELETE FROM household_links WHERE source_kind = ?1 AND source_identity = ?2",
        params![source_kind, source_identity],
    )?;

    Ok(dropped > 0)
}

/// The link for one personal row, by its identity.
pub fn link_for(
    conn: &Connection,
    source_kind: &str,
    source_identity: &str,
) -> Result<Option<Link>, AppError> {
    let link = conn
        .query_row(
            "SELECT household_id, member_sub, source_identity, household_identity, \
             category_name, category_identity FROM household_links \
             WHERE source_kind = ?1 AND source_identity = ?2",
            params![source_kind, source_identity],
            |row| {
                Ok(Link {
                    household_id: row.get(0)?,
                    member_sub: row.get(1)?,
                    source_identity: row.get(2)?,
                    household_identity: row.get(3)?,
                    category_name: row.get(4)?,
                    category_identity: row.get(5)?,
                })
            },
        )
        .optional()?;

    Ok(link)
}

/// A link plus the kind of row it is about, for a surface that reads several kinds at once
/// (Story 39.4's moving items — `Link` alone cannot tell an account from an asset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindedLink {
    pub household_id: String,
    pub member_sub: String,
    pub source_identity: String,
    pub source_kind: String,
    pub household_identity: String,
    pub category_name: String,
}

/// Every link whose `source_kind` is one of `kinds`, oldest first.
///
/// `kinds` is a slice of this build's own `&'static str`s, expanded into placeholders rather than
/// interpolated: the values still bind as parameters (AD-2's no-input-in-SQL rule).
pub fn links_of_kinds(conn: &Connection, kinds: &[&str]) -> Result<Vec<KindedLink>, AppError> {
    if kinds.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = (1..=kinds.len())
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut statement = conn.prepare(&format!(
        "SELECT household_id, member_sub, source_identity, source_kind, household_identity, \
         category_name FROM household_links WHERE source_kind IN ({placeholders}) ORDER BY id"
    ))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(kinds.iter()), |row| {
            Ok(KindedLink {
                household_id: row.get(0)?,
                member_sub: row.get(1)?,
                source_identity: row.get(2)?,
                source_kind: row.get(3)?,
                household_identity: row.get(4)?,
                category_name: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// One assigned expense, as a list surface needs it: the LOCAL id it is drawn under, plus the
/// household category the member chose.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AssignedExpense {
    pub expense_id: i64,
    pub category_name: String,
}

/// Every expense of this dataset that is in the household budget.
///
/// Resolved through `sync_uuid` in one join rather than one query per row: a surface renders a
/// whole month, and the chip must cost one read for the list (the shape `household_row_attribution`
/// already established). A link whose expense has no identity row cannot be drawn and is simply
/// absent — that is a link to a row this computer does not hold.
pub fn assigned_expenses(conn: &Connection) -> Result<Vec<AssignedExpense>, AppError> {
    let mut statement = conn.prepare(
        "SELECT expenses.id, links.category_name \
         FROM household_links AS links \
         JOIN sync_uuid AS identity \
           ON identity.table_name = 'expenses' \
          AND LOWER(HEX(identity.uuid)) = LOWER(REPLACE(links.source_identity, '-', '')) \
         JOIN expenses ON expenses.id = identity.row_id \
         WHERE links.source_kind = ?1 \
         ORDER BY expenses.id",
    )?;
    let rows = statement.query_map([SOURCE_EXPENSE], |row| {
        Ok(AssignedExpense {
            expense_id: row.get(0)?,
            category_name: row.get(1)?,
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// The facts a household copy is made of, read from the personal expense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpenseFacts {
    pub merchant: String,
    pub amount_cents: i64,
    pub date: String,
}

/// One expense's facts, or `None` when there is no such row.
pub fn expense_facts(conn: &Connection, expense_id: i64) -> Result<Option<ExpenseFacts>, AppError> {
    let facts = conn
        .query_row(
            "SELECT merchant, amount_cents, date FROM expenses WHERE id = ?1",
            [expense_id],
            |row| {
                Ok(ExpenseFacts {
                    merchant: row.get(0)?,
                    amount_cents: row.get(1)?,
                    date: row.get(2)?,
                })
            },
        )
        .optional()?;

    Ok(facts)
}

/// Every live household budget category with its group and its sync identity, for the cache the
/// personal-side picker reads (Story 39.2's `household::categories`).
///
/// Soft-deleted categories and groups are left out: a member must not be offered a category the
/// household has retired, and the ingest would resolve it to a row nothing shows.
pub fn budget_categories_for_cache(
    conn: &Connection,
) -> Result<Vec<(String, String, Option<String>)>, AppError> {
    let mut statement = conn.prepare(
        "SELECT categories.name, groups.name, identity.uuid \
         FROM budget_categories AS categories \
         JOIN budget_groups AS groups ON groups.id = categories.group_id \
         LEFT JOIN sync_uuid AS identity \
           ON identity.table_name = 'budget_categories' AND identity.row_id = categories.id \
         WHERE categories.deleted_at IS NULL AND groups.deleted_at IS NULL \
         ORDER BY groups.sort_order, categories.sort_order, categories.id",
    )?;
    let rows = statement.query_map([], |row| {
        let identity: Option<Vec<u8>> = row.get(2)?;
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            identity
                .and_then(|bytes| <[u8; 16]>::try_from(bytes.as_slice()).ok())
                .map(|bytes| uuid::Uuid::from_bytes(bytes).to_string()),
        ))
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const SOURCE: &str = "11111111-1111-1111-1111-111111111111";

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        (dir, conn)
    }

    fn link<'a>(category: &'a str) -> NewLink<'a> {
        NewLink {
            household_id: HID,
            member_sub: SUB,
            source_identity: SOURCE,
            source_kind: SOURCE_EXPENSE,
            household_identity: "22222222-2222-2222-2222-222222222222",
            category_name: category,
            category_identity: None,
        }
    }

    #[test]
    fn one_expense_has_at_most_one_link_and_a_second_assignment_recategorizes_it() {
        let (_dir, conn) = dataset();

        record(&conn, &link("Groceries"), "2026-12-02T00:00:00Z").expect("it records");
        record(&conn, &link("Restaurants"), "2026-12-02T00:01:00Z").expect("it re-records");

        let stored = link_for(&conn, SOURCE_EXPENSE, SOURCE)
            .expect("it reads")
            .expect("there is a link");
        assert_eq!(stored.category_name, "Restaurants");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM household_links", [], |row| row.get(0))
            .expect("it counts");
        assert_eq!(count, 1);

        assert!(drop_link(&conn, SOURCE_EXPENSE, SOURCE).expect("it drops"));
        assert!(!drop_link(&conn, SOURCE_EXPENSE, SOURCE).expect("it drops again"));
        assert_eq!(
            link_for(&conn, SOURCE_EXPENSE, SOURCE).expect("reads"),
            None
        );
    }

    #[test]
    fn an_assigned_expense_is_listed_by_its_local_id() {
        let (_dir, conn) = dataset();
        conn.execute(
            "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
            [],
        )
        .expect("the group inserts");
        conn.execute(
            "INSERT INTO budget_categories (group_id, name, target_cents) VALUES (1, 'Groceries', 0)",
            [],
        )
        .expect("the category inserts");
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, source, created_at) \
             VALUES ('IGA', 9712, 1, '2026-12-01', 'manual', '2026-12-01T00:00:00Z')",
            [],
        )
        .expect("the expense inserts");
        let expense_id = conn.last_insert_rowid();
        let identity = uuid::Uuid::parse_str(SOURCE).expect("a uuid");
        crate::db::sync_identity::ensure(&conn, "expenses", expense_id, identity.as_bytes())
            .expect("the identity binds");

        record(&conn, &link("Groceries"), "2026-12-02T00:00:00Z").expect("it records");

        assert_eq!(
            assigned_expenses(&conn).expect("it reads"),
            vec![AssignedExpense {
                expense_id,
                category_name: "Groceries".to_string(),
            }]
        );
    }

    /// A link whose expense this computer does not hold is absent rather than an error: the chip
    /// is drawn per row, and there is no row to draw it on.
    #[test]
    fn a_link_to_an_unknown_row_is_not_listed() {
        let (_dir, conn) = dataset();

        record(&conn, &link("Groceries"), "2026-12-02T00:00:00Z").expect("it records");

        assert!(assigned_expenses(&conn).expect("it reads").is_empty());
    }
}

//! The SQL of a move (HD-8, FR-29..FR-32, Story 39.4): what leaves a personal ledger, and what
//! arrives in the household.
//!
//! Two halves of one story, in one file, because they are each other's only reader: every row the
//! PERSONAL side reads out carries its own `source_uuid`, and every row the HOUSEHOLD side writes
//! is addressed by `UUIDv5(member_sub, that source uuid, its target kind)`. That is the whole of
//! the convergence claim — two computers ingesting the same bundle, or the same bundle delivered
//! twice, derive the same identities and the household ends with ONE of each row.
//!
//! The DELETE half ([`delete_moved_item`]) runs in phase 2 only, after the ack has been observed,
//! and only through `ActiveDataset::write`: ordinary captured deletes, restorable for 30 days like
//! any other. `account_transfers` rows are deliberately NOT deleted — both ends are
//! `ON DELETE SET NULL`, so the personal history line survives with one end blank while the
//! household receives the real entry (FR-31).

use rusqlite::Connection;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::sync_identity::{self, RowUuid};
use crate::error::AppError;
use crate::sync::identity;

/// Which kind of personal item is being moved. The two have different children and different
/// money members, and nothing else about the move differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Account,
    Asset,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Account => "account",
            ItemKind::Asset => "asset",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "account" => Some(ItemKind::Account),
            "asset" => Some(ItemKind::Asset),
            _ => None,
        }
    }

    /// The personal table the item itself lives in.
    pub fn table(self) -> &'static str {
        match self {
            ItemKind::Account => "accounts",
            ItemKind::Asset => "passive_assets",
        }
    }
}

/// The item as the review dialog's summary row and the bundle both need it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemFacts {
    pub kind: ItemKind,
    pub name: String,
    /// An account's institution. An asset has none.
    pub institution: Option<String>,
    /// `account_type` or `asset_type`.
    pub item_type: String,
    pub currency: String,
    /// `balance_cents` or `value_cents` — the one money member the item has (HD-8's projection
    /// carries exactly one too).
    pub amount_cents: i64,
}

/// The three (for an asset, four) count tiles of mockup `15-move-review`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveCounts {
    pub transactions: i64,
    pub income_entries: i64,
    pub recurring_items: i64,
    pub holdings: i64,
}

/// One row of the dialog's `Categories` table, on the personal side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryUse {
    pub name: String,
    pub transactions: i64,
}

/// A staying account this moved account has transfers with (FR-31's fact line).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferPartner {
    pub account_name: String,
    pub transfers: i64,
}

pub fn item_facts(
    conn: &Connection,
    kind: ItemKind,
    id: i64,
) -> Result<Option<ItemFacts>, AppError> {
    let found = match kind {
        ItemKind::Account => conn
            .query_row(
                "SELECT name, institution, account_type, currency, balance_cents \
                 FROM accounts WHERE id = ?1",
                [id],
                |row| {
                    Ok(ItemFacts {
                        kind,
                        name: row.get(0)?,
                        institution: Some(row.get(1)?),
                        item_type: row.get(2)?,
                        currency: row.get(3)?,
                        amount_cents: row.get(4)?,
                    })
                },
            )
            .optional()?,
        ItemKind::Asset => conn
            .query_row(
                "SELECT name, asset_type, value_cents FROM passive_assets WHERE id = ?1",
                [id],
                |row| {
                    Ok(ItemFacts {
                        kind,
                        name: row.get(0)?,
                        institution: None,
                        item_type: row.get(1)?,
                        currency: "CAD".to_string(),
                        amount_cents: row.get(2)?,
                    })
                },
            )
            .optional()?,
    };

    Ok(found)
}

/// The count tiles. One query per tile, and each one counts exactly the rows the bundle will
/// carry, so the dialog's numbers cannot disagree with what is delivered.
pub fn counts(conn: &Connection, kind: ItemKind, id: i64) -> Result<MoveCounts, AppError> {
    match kind {
        ItemKind::Account => Ok(MoveCounts {
            transactions: one(
                conn,
                "SELECT COUNT(*) FROM expenses WHERE account_id = ?1",
                id,
            )?,
            income_entries: one(
                conn,
                "SELECT COUNT(*) FROM income_entries WHERE account_id = ?1",
                id,
            )?,
            // Recurring INCOME templates point at an account; recurring EXPENSE templates carry
            // no account at all in this schema, so they are not an account's children. A recurring
            // transfer with either end here is one, and it is converted (FR-31).
            recurring_items: one(
                conn,
                "SELECT COUNT(*) FROM recurring_income_templates WHERE account_id = ?1",
                id,
            )? + one(
                conn,
                "SELECT COUNT(*) FROM recurring_transfer_templates \
                 WHERE from_account_id = ?1 OR to_account_id = ?1",
                id,
            )?,
            holdings: 0,
        }),
        ItemKind::Asset => Ok(MoveCounts {
            transactions: 0,
            income_entries: 0,
            recurring_items: 0,
            holdings: one(
                conn,
                "SELECT COUNT(*) FROM stock_holdings WHERE passive_asset_id = ?1",
                id,
            )?,
        }),
    }
}

/// Which personal categories the moved account's transactions use, with their counts.
///
/// Ordered by count then name, so the dialog's table is stable across two computers reviewing the
/// same move.
pub fn category_use(conn: &Connection, id: i64) -> Result<Vec<CategoryUse>, AppError> {
    let mut statement = conn.prepare(
        "SELECT c.name, COUNT(*) FROM expenses e \
         JOIN budget_categories c ON c.id = e.budget_category_id \
         WHERE e.account_id = ?1 GROUP BY c.name ORDER BY COUNT(*) DESC, c.name",
    )?;
    let rows = statement
        .query_map([id], |row| {
            Ok(CategoryUse {
                name: row.get(0)?,
                transactions: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// The staying accounts this one has one-off or recurring transfers with (FR-31).
pub fn transfer_partners(conn: &Connection, id: i64) -> Result<Vec<TransferPartner>, AppError> {
    let mut statement = conn.prepare(
        "SELECT a.name, COUNT(*) FROM account_transfers t \
         JOIN accounts a ON a.id = CASE WHEN t.from_account_id = ?1 THEN t.to_account_id \
                                        ELSE t.from_account_id END \
         WHERE (t.from_account_id = ?1 OR t.to_account_id = ?1) AND a.id <> ?1 \
         GROUP BY a.name ORDER BY COUNT(*) DESC, a.name",
    )?;
    let rows = statement
        .query_map([id], |row| {
            Ok(TransferPartner {
                account_name: row.get(0)?,
                transfers: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// Everything that travels with the item, each row carrying its OWN source uuid.
///
/// `existing_uuid_for` and never a fresh uuid: these rows already exist, so a row that predates
/// sync must get the identity every computer derives for it (AD-2) — otherwise the member's two
/// computers would deliver the same expense under two identities and the household would hold two
/// copies of it.
pub fn children(
    conn: &Connection,
    kind: ItemKind,
    id: i64,
) -> Result<Vec<serde_json::Value>, AppError> {
    match kind {
        ItemKind::Account => account_children(conn, id),
        ItemKind::Asset => asset_children(conn, id),
    }
}

fn account_children(conn: &Connection, id: i64) -> Result<Vec<serde_json::Value>, AppError> {
    let mut children = Vec::new();

    let mut expenses = conn.prepare(
        "SELECT e.id, e.merchant, e.amount_cents, e.date, c.name FROM expenses e \
         JOIN budget_categories c ON c.id = e.budget_category_id \
         WHERE e.account_id = ?1 ORDER BY e.id",
    )?;
    let rows = expenses
        .query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (row_id, merchant, amount_cents, date, category) in rows {
        children.push(serde_json::json!({
            "kind": "expense",
            "source_uuid": uuid_of(conn, "expenses", row_id)?,
            "merchant": merchant,
            "amount_cents": amount_cents,
            "date": date,
            "category_name": category,
        }));
    }

    let mut income = conn.prepare(
        "SELECT i.id, s.id, s.name, s.income_type, i.amount_cents, i.date, i.month \
         FROM income_entries i JOIN income_sources s ON s.id = i.source_id \
         WHERE i.account_id = ?1 ORDER BY i.id",
    )?;
    let rows = income
        .query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (entry_id, source_id, source_name, income_type, amount_cents, date, month) in rows {
        children.push(serde_json::json!({
            "kind": "income_entry",
            "source_uuid": uuid_of(conn, "income_entries", entry_id)?,
            "source_source_uuid": uuid_of(conn, "income_sources", source_id)?,
            "source_name": source_name,
            "income_type": income_type,
            "amount_cents": amount_cents,
            "date": date,
            "month": month,
        }));
    }

    let mut recurring = conn.prepare(
        "SELECT t.id, s.id, s.name, s.income_type, t.amount_cents, t.day_of_month, t.frequency, \
         t.start_date, t.is_active FROM recurring_income_templates t \
         JOIN income_sources s ON s.id = t.source_id WHERE t.account_id = ?1 ORDER BY t.id",
    )?;
    let rows = recurring
        .query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (
        template_id,
        source_id,
        source_name,
        income_type,
        amount_cents,
        day_of_month,
        frequency,
        start_date,
        is_active,
    ) in rows
    {
        children.push(serde_json::json!({
            "kind": "recurring_income",
            "source_uuid": uuid_of(conn, "recurring_income_templates", template_id)?,
            "source_source_uuid": uuid_of(conn, "income_sources", source_id)?,
            "source_name": source_name,
            "income_type": income_type,
            "amount_cents": amount_cents,
            "day_of_month": day_of_month,
            "frequency": frequency,
            "start_date": start_date,
            "is_active": is_active,
        }));
    }

    children.extend(converted_transfers(conn, id)?);

    Ok(children)
}

/// FR-31: a transfer whose other end stays personal cannot survive as a transfer, so the household
/// receives the half that belongs to it — an EXPENSE when the money left the moved account, an
/// INCOME entry when it arrived.
///
/// The personal `account_transfers` row is never deleted (its two ends are `ON DELETE SET NULL`),
/// so this is a conversion and not a migration: the member keeps the history line, the household
/// gets the entry that makes the moved balance add up.
fn converted_transfers(conn: &Connection, id: i64) -> Result<Vec<serde_json::Value>, AppError> {
    let mut converted = Vec::new();

    let mut statement = conn.prepare(
        "SELECT t.id, t.amount_cents, t.date, t.from_account_id = ?1 AS outgoing, a.name \
         FROM account_transfers t \
         LEFT JOIN accounts a ON a.id = CASE WHEN t.from_account_id = ?1 THEN t.to_account_id \
                                             ELSE t.from_account_id END \
         WHERE t.from_account_id = ?1 OR t.to_account_id = ?1 ORDER BY t.id",
    )?;
    let rows = statement
        .query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)? == 1,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (row_id, amount_cents, date, outgoing, partner) in rows {
        let partner = partner.unwrap_or_else(|| "another account".to_string());
        let source_uuid = uuid_of(conn, "account_transfers", row_id)?;
        converted.push(if outgoing {
            serde_json::json!({
                "kind": "expense",
                "source_uuid": source_uuid,
                "merchant": format!("Transfer to {partner}"),
                "amount_cents": amount_cents,
                "date": date,
                "category_name": TRANSFER_CATEGORY,
                "converted_transfer": true,
            })
        } else {
            serde_json::json!({
                "kind": "income_entry",
                "source_uuid": source_uuid,
                "source_source_uuid": serde_json::Value::Null,
                "source_name": format!("Transfer from {partner}"),
                "income_type": "other",
                "amount_cents": amount_cents,
                "date": date.clone(),
                "month": date.chars().take(7).collect::<String>(),
                "converted_transfer": true,
            })
        });
    }

    let mut templates = conn.prepare(
        "SELECT t.id, t.amount_cents, t.day_of_month, t.frequency, t.start_date, t.is_active, \
         t.from_account_id = ?1 AS outgoing, a.name FROM recurring_transfer_templates t \
         LEFT JOIN accounts a ON a.id = CASE WHEN t.from_account_id = ?1 THEN t.to_account_id \
                                             ELSE t.from_account_id END \
         WHERE t.from_account_id = ?1 OR t.to_account_id = ?1 ORDER BY t.id",
    )?;
    let rows = templates
        .query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)? == 1,
                row.get::<_, Option<String>>(7)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (row_id, amount_cents, day_of_month, frequency, start_date, is_active, outgoing, partner) in
        rows
    {
        let partner = partner.unwrap_or_else(|| "another account".to_string());
        let source_uuid = uuid_of(conn, "recurring_transfer_templates", row_id)?;
        converted.push(if outgoing {
            serde_json::json!({
                "kind": "recurring_expense",
                "source_uuid": source_uuid,
                "merchant": format!("Transfer to {partner}"),
                "amount_cents": amount_cents,
                "category_name": TRANSFER_CATEGORY,
                "day_of_month": day_of_month,
                "frequency": frequency,
                "start_date": start_date,
                "is_active": is_active,
                "converted_transfer": true,
            })
        } else {
            serde_json::json!({
                "kind": "recurring_income",
                "source_uuid": source_uuid,
                "source_source_uuid": serde_json::Value::Null,
                "source_name": format!("Transfer from {partner}"),
                "income_type": "other",
                "amount_cents": amount_cents,
                "day_of_month": day_of_month,
                "frequency": frequency,
                "start_date": start_date,
                "is_active": is_active,
                "converted_transfer": true,
            })
        });
    }

    Ok(converted)
}

/// The household category a converted transfer lands in. Created in the household if it is not
/// there, like any other category the mapping names.
pub const TRANSFER_CATEGORY: &str = "Transfers";

fn asset_children(conn: &Connection, id: i64) -> Result<Vec<serde_json::Value>, AppError> {
    let holding = conn
        .query_row(
            "SELECT symbol, exchange, currency, quantity_micros, last_price_cents, last_price_at, \
             fx_rate_to_base_micros FROM stock_holdings WHERE passive_asset_id = ?1",
            [id],
            |row| {
                Ok(serde_json::json!({
                    "kind": "stock_holding",
                    "symbol": row.get::<_, String>(0)?,
                    "exchange": row.get::<_, String>(1)?,
                    "currency": row.get::<_, Option<String>>(2)?,
                    "quantity_micros": row.get::<_, i64>(3)?,
                    "last_price_cents": row.get::<_, Option<i64>>(4)?,
                    "last_price_at": row.get::<_, Option<String>>(5)?,
                    "fx_rate_to_base_micros": row.get::<_, Option<i64>>(6)?,
                }))
            },
        )
        .optional()?;

    let Some(mut holding) = holding else {
        return Ok(Vec::new());
    };
    // The holding's primary key IS its asset, so it has no identity of its own to carry: it is
    // addressed in the household by the moved asset's source uuid, filled in by the caller.
    holding["source_uuid"] = serde_json::Value::Null;

    Ok(vec![holding])
}

/// The item's own sync identity, hyphenated — minted or adopted if it has none yet.
pub fn source_identity(conn: &Connection, kind: ItemKind, id: i64) -> Result<String, AppError> {
    uuid_of(conn, kind.table(), id)
}

fn uuid_of(conn: &Connection, table: &str, row_id: i64) -> Result<String, AppError> {
    let uuid = identity::existing_uuid_for(conn, table, row_id)?;

    Ok(uuid::Uuid::from_bytes(uuid).to_string())
}

fn one(conn: &Connection, sql: &str, id: i64) -> Result<i64, AppError> {
    Ok(conn.query_row(sql, [id], |row| row.get(0))?)
}

/// `(chunks, acked)` for one move: how many `move_bundle` messages it was queued as, and how many
/// of them the household has acknowledged.
///
/// This is phase 2's whole gate. A move is finished only when the two are equal and non-zero:
/// anything less means part of the bundle may not be in the household yet, and the personal
/// originals are the only other copy.
pub fn chunk_acks(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
    kind: &str,
    source_identity: &str,
) -> Result<(i64, i64), AppError> {
    Ok(conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN acked_at IS NOT NULL THEN 1 ELSE 0 END), 0) \
         FROM household_outbox \
         WHERE household_id = ?1 AND member_sub = ?2 AND kind = ?3 AND source_identity = ?4",
        params![household_id, member_sub, kind, source_identity],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

// ---------------------------------------------------------------------------
// Phase 2: the personal originals, deleted only after the ack
// ---------------------------------------------------------------------------

/// Deletes the moved item and the rows that went with it (HD-8's second phase).
///
/// Called ONLY after every chunk of the bundle has been acknowledged, and only inside
/// `ActiveDataset::write`, so each statement is an ordinary captured delete — the other computer
/// of this member learns of it the usual way and the member can restore any of it for 30 days.
///
/// The ORDER is children before the item, so a crash between statements inside one transaction is
/// impossible and a crash between transactions cannot happen: there is one.
///
/// WHAT "RESTORABLE FOR 30 DAYS" MEANS HERE, exactly (FR-32). Every statement below is a captured
/// delete, so every row gets its own tombstone and every row is restorable for 30 days — but the
/// children are NOT GROUPED UNDER THE ITEM in the restore view. `sync::restore::cascaded_children`
/// groups a parent's children only across `FkPolicy::Cascade` edges, and
/// `expenses.account_id` / `income_entries.account_id` / `recurring_income_templates.account_id`
/// are `SetNull` (deleting an account ordinarily KEEPS its transactions, pointing at nothing — a
/// deliberate behaviour this story must not change). So a member restoring a moved account gets
/// the account, and each moved transaction is its own restorable entry beside it. Nothing is lost
/// in either ledger — the household has the whole history, which is the point of the ack-first
/// ordering — but the copy's restore is per row rather than one click. Recorded as OPEN; the UI
/// copy promises exactly this and no more.
///
/// CAPTURE-SANCTIONED (AD-3): the only caller is `household::move_item::complete_acked_moves`,
/// which reaches it through `ActiveDataset::write`.
pub fn delete_moved_item(conn: &Connection, kind: ItemKind, id: i64) -> Result<(), AppError> {
    // 31-5's invariant, re-stated at the one site that can hit it long after the review passed:
    // `project_contributions.account_id` is `ON DELETE RESTRICT`, so a contribution added while the
    // bundle was in flight makes this DELETE fail. The caller checks first and parks the move in a
    // visible blocked state; this guard is here so a future caller cannot turn that into a raw
    // "FOREIGN KEY constraint failed" from the global `From<rusqlite::Error>` impl.
    if kind == ItemKind::Account {
        let funded = crate::db::projects::get_project_names_funded_by_account(conn, id)?;
        if !funded.is_empty() {
            return Err(AppError::Validation {
                field: Some("item_id".to_string()),
                message: format!(
                    "This account still holds money set aside for: {}.",
                    funded.join(", ")
                ),
            });
        }
    }

    match kind {
        ItemKind::Account => {
            conn.execute("DELETE FROM expenses WHERE account_id = ?1", [id])?;
            conn.execute("DELETE FROM income_entries WHERE account_id = ?1", [id])?;
            conn.execute(
                "DELETE FROM recurring_income_templates WHERE account_id = ?1",
                [id],
            )?;
            // `account_transfers` is deliberately untouched: its ends are ON DELETE SET NULL, so
            // the personal history line survives the account (FR-31). The recurring transfer
            // templates cascade, and the household has the converted copies.
            conn.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        }
        ItemKind::Asset => {
            // `stock_holdings.passive_asset_id` cascades.
            conn.execute("DELETE FROM passive_assets WHERE id = ?1", [id])?;
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// The household side: every row addressed by its derived identity
// ---------------------------------------------------------------------------

/// A household budget category by case-insensitive name, created if the household has none.
///
/// Created rather than deferred, which is the ONE place a move differs from 39.2's assignment: the
/// category mapping was computed at move time and carried in the bundle (HD-8), so a name the
/// household does not have is a `New in <household>` the member already approved in the dialog.
///
/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
///
/// LIVE rows only, on both halves. An ARCHIVED category (migration 022's `deleted_at`) is one the
/// household deliberately retired: reusing it would file a moved history under a category no
/// surface lists and no budget counts, which reads as lost money. The same for an archived GROUP —
/// a live category inside a retired group is invisible too. This is the same predicate
/// `household_links::budget_categories_for_cache` publishes the picker from and
/// `move_item::match_known` maps against, so the dialog's `Same name` chip, the cache and the
/// household's own resolution cannot disagree.
pub fn ensure_category(conn: &Connection, name: &str, now: &str) -> Result<i64, AppError> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT categories.id FROM budget_categories AS categories \
             JOIN budget_groups AS groups ON groups.id = categories.group_id \
             WHERE LOWER(TRIM(categories.name)) = LOWER(TRIM(?1)) \
               AND categories.deleted_at IS NULL AND groups.deleted_at IS NULL \
             ORDER BY categories.id LIMIT 1",
            [name],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }

    let group: Option<i64> = conn
        .query_row(
            "SELECT id FROM budget_groups WHERE deleted_at IS NULL ORDER BY sort_order, id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let group_id = match group {
        Some(id) => id,
        None => {
            conn.execute(
                "INSERT INTO budget_groups (name, sort_order) VALUES ('Moved in', 0)",
                [],
            )?;
            conn.last_insert_rowid()
        }
    };

    conn.execute(
        "INSERT INTO budget_categories (group_id, name, target_cents) VALUES (?1, ?2, 0)",
        params![group_id, name.trim()],
    )?;
    let row_id = conn.last_insert_rowid();
    let _ = now;

    Ok(row_id)
}

/// The moved account, as the household holds it.
///
/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
pub fn upsert_moved_account(
    conn: &Connection,
    identity: &RowUuid,
    facts: &ItemFacts,
    now: &str,
) -> Result<i64, AppError> {
    if let Some(row_id) = existing_row(conn, "accounts", identity)? {
        conn.execute(
            "UPDATE accounts SET name = ?2, institution = ?3, account_type = ?4, currency = ?5, \
             balance_cents = ?6, updated_at = ?7 WHERE id = ?1",
            params![
                row_id,
                facts.name,
                facts.institution.as_deref().unwrap_or(""),
                facts.item_type,
                facts.currency,
                facts.amount_cents,
                now
            ],
        )?;
        // AD-5: `balance_cents` is never generically captured, so a moved account's balance would
        // reach the other member as zero without this. An absolute SET and not a delta: the figure
        // in the bundle is the whole balance, and the moved transactions that explain it are
        // already inside it.
        crate::sync::capture::emit_balance_set(row_id, facts.amount_cents);

        return Ok(row_id);
    }

    conn.execute(
        "INSERT INTO accounts (name, institution, account_type, currency, balance_cents, \
         created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![
            facts.name,
            facts.institution.as_deref().unwrap_or(""),
            facts.item_type,
            facts.currency,
            facts.amount_cents,
            now
        ],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "accounts", row_id, identity)?;
    crate::sync::capture::emit_balance_set(row_id, facts.amount_cents);

    Ok(row_id)
}

/// The moved asset, as the household holds it.
///
/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
pub fn upsert_moved_asset(
    conn: &Connection,
    identity: &RowUuid,
    facts: &ItemFacts,
    now: &str,
) -> Result<i64, AppError> {
    if let Some(row_id) = existing_row(conn, "passive_assets", identity)? {
        conn.execute(
            "UPDATE passive_assets SET name = ?2, asset_type = ?3, value_cents = ?4, \
             updated_at = ?5 WHERE id = ?1",
            params![row_id, facts.name, facts.item_type, facts.amount_cents, now],
        )?;
        return Ok(row_id);
    }

    conn.execute(
        "INSERT INTO passive_assets (name, asset_type, value_cents, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![facts.name, facts.item_type, facts.amount_cents, now],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "passive_assets", row_id, identity)?;

    Ok(row_id)
}

/// A moved expense: an ordinary household `expenses` row IN the moved account, with
/// `from_member_sub` so the household can name who brought it.
///
/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
#[allow(clippy::too_many_arguments)]
pub fn upsert_moved_expense(
    conn: &Connection,
    identity: &RowUuid,
    account_id: Option<i64>,
    category_id: i64,
    merchant: &str,
    amount_cents: i64,
    date: &str,
    member_sub: &str,
    now: &str,
) -> Result<bool, AppError> {
    if let Some(row_id) = existing_row(conn, "expenses", identity)? {
        conn.execute(
            "UPDATE expenses SET merchant = ?2, amount_cents = ?3, date = ?4, \
             budget_category_id = ?5, account_id = ?6, from_member_sub = ?7 WHERE id = ?1",
            params![
                row_id,
                merchant,
                amount_cents,
                date,
                category_id,
                account_id,
                member_sub
            ],
        )?;
        return Ok(false);
    }

    conn.execute(
        "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, source, \
         created_at, account_id, from_member_sub) \
         VALUES (?1, ?2, ?3, ?4, 'household_move', ?5, ?6, ?7)",
        params![
            merchant,
            amount_cents,
            category_id,
            date,
            now,
            account_id,
            member_sub
        ],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "expenses", row_id, identity)?;

    Ok(true)
}

/// The income source a moved income entry or recurring template belongs to, by identity.
///
/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
pub fn upsert_moved_income_source(
    conn: &Connection,
    identity: &RowUuid,
    name: &str,
    income_type: &str,
) -> Result<i64, AppError> {
    if let Some(row_id) = existing_row(conn, "income_sources", identity)? {
        return Ok(row_id);
    }

    conn.execute(
        "INSERT INTO income_sources (name, income_type) VALUES (?1, ?2)",
        params![name, income_type],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "income_sources", row_id, identity)?;

    Ok(row_id)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
pub fn upsert_moved_income_entry(
    conn: &Connection,
    identity: &RowUuid,
    source_id: i64,
    account_id: Option<i64>,
    amount_cents: i64,
    date: &str,
    month: &str,
) -> Result<bool, AppError> {
    if let Some(row_id) = existing_row(conn, "income_entries", identity)? {
        conn.execute(
            "UPDATE income_entries SET source_id = ?2, amount_cents = ?3, date = ?4, month = ?5, \
             account_id = ?6 WHERE id = ?1",
            params![row_id, source_id, amount_cents, date, month, account_id],
        )?;
        return Ok(false);
    }

    conn.execute(
        "INSERT INTO income_entries (source_id, amount_cents, date, month, account_id) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![source_id, amount_cents, date, month, account_id],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "income_entries", row_id, identity)?;

    Ok(true)
}

/// One moved recurring template's schedule, the same three columns for both kinds (migration 040).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule<'a> {
    pub day_of_month: i64,
    pub frequency: &'a str,
    pub start_date: Option<&'a str>,
    pub is_active: i64,
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
pub fn upsert_moved_recurring_expense(
    conn: &Connection,
    identity: &RowUuid,
    category_id: i64,
    merchant: &str,
    amount_cents: i64,
    schedule: &Schedule<'_>,
    now: &str,
) -> Result<bool, AppError> {
    if let Some(row_id) = existing_row(conn, "recurring_expense_templates", identity)? {
        conn.execute(
            "UPDATE recurring_expense_templates SET merchant = ?2, amount_cents = ?3, \
             budget_category_id = ?4, day_of_month = ?5, frequency = ?6, start_date = ?7, \
             is_active = ?8, updated_at = ?9 WHERE id = ?1",
            params![
                row_id,
                merchant,
                amount_cents,
                category_id,
                schedule.day_of_month,
                schedule.frequency,
                schedule.start_date,
                schedule.is_active,
                now
            ],
        )?;
        return Ok(false);
    }

    conn.execute(
        "INSERT INTO recurring_expense_templates (merchant, amount_cents, budget_category_id, \
         day_of_month, frequency, start_date, is_active, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            merchant,
            amount_cents,
            category_id,
            schedule.day_of_month,
            schedule.frequency,
            schedule.start_date,
            schedule.is_active,
            now
        ],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "recurring_expense_templates", row_id, identity)?;

    Ok(true)
}

/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
pub fn upsert_moved_recurring_income(
    conn: &Connection,
    identity: &RowUuid,
    source_id: i64,
    account_id: Option<i64>,
    amount_cents: i64,
    schedule: &Schedule<'_>,
    now: &str,
) -> Result<bool, AppError> {
    if let Some(row_id) = existing_row(conn, "recurring_income_templates", identity)? {
        conn.execute(
            "UPDATE recurring_income_templates SET source_id = ?2, amount_cents = ?3, \
             day_of_month = ?4, frequency = ?5, start_date = ?6, is_active = ?7, account_id = ?8, \
             updated_at = ?9 WHERE id = ?1",
            params![
                row_id,
                source_id,
                amount_cents,
                schedule.day_of_month,
                schedule.frequency,
                schedule.start_date,
                schedule.is_active,
                account_id,
                now
            ],
        )?;
        return Ok(false);
    }

    conn.execute(
        "INSERT INTO recurring_income_templates (source_id, amount_cents, day_of_month, \
         frequency, start_date, is_active, account_id, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            source_id,
            amount_cents,
            schedule.day_of_month,
            schedule.frequency,
            schedule.start_date,
            schedule.is_active,
            account_id,
            now
        ],
    )?;
    let row_id = conn.last_insert_rowid();
    identity::ensure_derived(conn, "recurring_income_templates", row_id, identity)?;

    Ok(true)
}

/// The moved asset's holding. Its primary key IS the asset, so it needs no identity of its own:
/// one asset, one holding, in either ledger.
///
/// CAPTURE-SANCTIONED (AD-3): reached only through `household::ingest`, inside
/// `ActiveDataset::write`.
#[allow(clippy::too_many_arguments)]
pub fn upsert_moved_holding(
    conn: &Connection,
    asset_id: i64,
    symbol: &str,
    exchange: &str,
    currency: Option<&str>,
    quantity_micros: i64,
    last_price_cents: Option<i64>,
    last_price_at: Option<&str>,
    fx_rate_to_base_micros: Option<i64>,
    now: &str,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO stock_holdings (passive_asset_id, symbol, exchange, currency, \
         quantity_micros, last_price_cents, last_price_at, fx_rate_to_base_micros, created_at, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9) \
         ON CONFLICT(passive_asset_id) DO UPDATE SET symbol = ?2, exchange = ?3, currency = ?4, \
         quantity_micros = ?5, last_price_cents = ?6, last_price_at = ?7, \
         fx_rate_to_base_micros = ?8, updated_at = ?9",
        params![
            asset_id,
            symbol,
            exchange,
            currency,
            quantity_micros,
            last_price_cents,
            last_price_at,
            fx_rate_to_base_micros,
            now
        ],
    )?;

    Ok(())
}

/// The row an identity names, if it is still there. A mapping whose row is gone is forgotten, so
/// the caller re-creates it under the same identity rather than updating nothing.
fn existing_row(
    conn: &Connection,
    table: &'static str,
    identity_uuid: &RowUuid,
) -> Result<Option<i64>, AppError> {
    let Some(row_id) = sync_identity::row_id_for(conn, table, identity_uuid)? else {
        return Ok(None);
    };
    // The table name is one of this build's own `&'static str`s, never input (AD-2).
    let exists: Option<i64> = conn
        .query_row(
            &format!("SELECT id FROM {table} WHERE id = ?1"),
            [row_id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        sync_identity::forget_uuid(conn, table, identity_uuid)?;
    }

    Ok(exists)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        conn.execute(
            "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
            [],
        )
        .expect("the group inserts");
        conn.execute(
            "INSERT INTO budget_categories (group_id, name, target_cents) \
             VALUES (1, 'Groceries', 0)",
            [],
        )
        .expect("the category inserts");

        (dir, conn)
    }

    fn account(conn: &Connection, name: &str, cents: i64) -> i64 {
        conn.execute(
            "INSERT INTO accounts (name, institution, account_type, currency, balance_cents) \
             VALUES (?1, 'Desjardins', 'chequing', 'CAD', ?2)",
            params![name, cents],
        )
        .expect("the account inserts");

        conn.last_insert_rowid()
    }

    /// AC 1: the counts the dialog shows are the rows the bundle carries.
    #[test]
    fn the_counts_are_the_rows_that_travel() {
        let (_dir, conn) = dataset();
        let id = account(&conn, "Compte conjoint", 684_217);
        let staying = account(&conn, "Main Chequing", 100_000);
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, account_id) \
             VALUES ('IGA', 1_000, 1, '2026-11-02', ?1)",
            [id],
        )
        .expect("the expense inserts");
        conn.execute(
            "INSERT INTO income_sources (name, income_type) VALUES ('Paie', 'employment')",
            [],
        )
        .expect("the source inserts");
        conn.execute(
            "INSERT INTO income_entries (source_id, amount_cents, date, month, account_id) \
             VALUES (1, 250_000, '2026-11-15', '2026-11', ?1)",
            [id],
        )
        .expect("the entry inserts");
        conn.execute(
            "INSERT INTO recurring_income_templates (source_id, amount_cents, day_of_month, \
             account_id) VALUES (1, 250_000, 15, ?1)",
            [id],
        )
        .expect("the template inserts");
        conn.execute(
            "INSERT INTO account_transfers (from_account_id, to_account_id, amount_cents, date) \
             VALUES (?1, ?2, 20_000, '2026-11-20')",
            params![staying, id],
        )
        .expect("the transfer inserts");

        let counted = counts(&conn, ItemKind::Account, id).expect("it counts");
        assert_eq!(counted.transactions, 1);
        assert_eq!(counted.income_entries, 1);
        assert_eq!(counted.recurring_items, 1);

        let children = children(&conn, ItemKind::Account, id).expect("it reads");
        let kinds: Vec<&str> = children
            .iter()
            .map(|child| child["kind"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            kinds,
            vec![
                "expense",
                "income_entry",
                "recurring_income",
                "income_entry"
            ],
            "the converted transfer arrives as an income entry (FR-31)"
        );
        assert!(
            children
                .iter()
                .all(|child| child["source_uuid"].is_string()),
            "every row carries its own source uuid"
        );

        let partners = transfer_partners(&conn, id).expect("it reads");
        assert_eq!(partners.len(), 1);
        assert_eq!(partners[0].account_name, "Main Chequing");
        assert_eq!(partners[0].transfers, 1);
    }

    /// FR-32 / "Nothing is lost": the personal delete takes the item and its children, and leaves
    /// the transfer history line standing with one end blank.
    #[test]
    fn deleting_the_originals_keeps_the_transfer_history() {
        let (_dir, conn) = dataset();
        let id = account(&conn, "Compte conjoint", 684_217);
        let staying = account(&conn, "Main Chequing", 100_000);
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, account_id) \
             VALUES ('IGA', 1_000, 1, '2026-11-02', ?1)",
            [id],
        )
        .expect("the expense inserts");
        conn.execute(
            "INSERT INTO account_transfers (from_account_id, to_account_id, amount_cents, date) \
             VALUES (?1, ?2, 20_000, '2026-11-20')",
            params![staying, id],
        )
        .expect("the transfer inserts");

        delete_moved_item(&conn, ItemKind::Account, id).expect("it deletes");

        assert_eq!(
            one(&conn, "SELECT COUNT(*) FROM accounts WHERE id = ?1", id).expect("counts"),
            0
        );
        assert_eq!(
            one(
                &conn,
                "SELECT COUNT(*) FROM expenses WHERE account_id = ?1",
                id
            )
            .expect("counts"),
            0
        );
        assert_eq!(
            one(
                &conn,
                "SELECT COUNT(*) FROM account_transfers WHERE id > ?1",
                0
            )
            .expect("counts"),
            1,
            "the personal transfer line survives with one end blank (FR-31)"
        );
    }

    /// The household side's idempotence, which is what a double ingest relies on.
    #[test]
    fn upserting_the_same_identity_twice_leaves_one_row() {
        let (_dir, conn) = dataset();
        let facts = ItemFacts {
            kind: ItemKind::Account,
            name: "Compte conjoint".to_string(),
            institution: Some("Desjardins".to_string()),
            item_type: "chequing".to_string(),
            currency: "CAD".to_string(),
            amount_cents: 684_217,
        };
        let uuid = identity::household_delivered_row("sub", "source", "moved_account");

        let first =
            upsert_moved_account(&conn, &uuid, &facts, "2026-12-02T00:00:00Z").expect("it inserts");
        let second =
            upsert_moved_account(&conn, &uuid, &facts, "2026-12-02T00:00:01Z").expect("it updates");

        assert_eq!(first, second);
        assert_eq!(
            one(&conn, "SELECT COUNT(*) FROM accounts WHERE id > ?1", 0).expect("counts"),
            1
        );
    }

    /// REVIEW FINDING 1: an ARCHIVED category is not reused. Filing a moved history under a
    /// category the household retired would put it where no surface lists it and no budget counts
    /// it — which reads as lost money — so a live category is created beside it instead.
    #[test]
    fn an_archived_category_or_group_is_never_reused() {
        let (_dir, conn) = dataset();
        conn.execute(
            "UPDATE budget_categories SET deleted_at = '2026-11-01T00:00:00Z' WHERE id = 1",
            [],
        )
        .expect("the category is archived");

        let created =
            ensure_category(&conn, "Groceries", "2026-12-02T00:00:00Z").expect("it creates");

        assert_ne!(created, 1, "the archived category is not reused");
        let live: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM budget_categories WHERE deleted_at IS NULL \
                 AND LOWER(name) = 'groceries'",
                [],
                |row| row.get(0),
            )
            .expect("counts");
        assert_eq!(live, 1, "exactly one LIVE Groceries, the new one");

        // ... and the GROUP half: a live category inside a retired group is invisible too, so a
        // retired group must not be the one a new category is filed under.
        conn.execute(
            "UPDATE budget_groups SET deleted_at = '2026-11-01T00:00:00Z' WHERE id = 1",
            [],
        )
        .expect("the group is archived");
        let elsewhere =
            ensure_category(&conn, "Chien", "2026-12-02T00:00:01Z").expect("it creates");
        let group_of: i64 = conn
            .query_row(
                "SELECT group_id FROM budget_categories WHERE id = ?1",
                [elsewhere],
                |row| row.get(0),
            )
            .expect("reads");
        assert_ne!(group_of, 1, "a new category never lands in a retired group");
    }

    /// REVIEW FINDING 2, at the statement that would otherwise raise a raw FK error: an account
    /// that funds a project refuses the phase-2 delete with the reason, not a constraint failure.
    #[test]
    fn deleting_a_moved_account_that_funds_a_project_is_refused_with_the_reason() {
        let (_dir, conn) = dataset();
        let id = account(&conn, "Compte conjoint", 684_217);
        conn.execute(
            "INSERT INTO projects (name, target_cents, target_date, priority) \
             VALUES ('Roof', 1_000_000, '2027-06-01', 1)",
            [],
        )
        .expect("the project inserts");
        conn.execute(
            "INSERT INTO project_contributions (project_id, account_id, amount_cents, date, \
             source) VALUES (1, ?1, 50_000, '2026-11-01', 'manual')",
            [id],
        )
        .expect("the contribution inserts");

        let refused = delete_moved_item(&conn, ItemKind::Account, id);

        assert!(matches!(
            refused,
            Err(AppError::Validation { ref message, .. }) if message.contains("Roof")
        ));
        assert_eq!(
            one(&conn, "SELECT COUNT(*) FROM accounts WHERE id = ?1", id).expect("counts"),
            1,
            "nothing of the original is gone, so the move can finish later"
        );
    }

    /// A category the household does not have is CREATED (the dialog's `New in <household>`),
    /// never deferred: the mapping was approved at move time.
    #[test]
    fn a_new_category_is_created_and_then_reused() {
        let (_dir, conn) = dataset();

        let created = ensure_category(&conn, "Chien", "2026-12-02T00:00:00Z").expect("it creates");
        let again = ensure_category(&conn, "  chien ", "2026-12-02T00:00:01Z").expect("it reuses");

        assert_eq!(created, again, "the match is case-insensitive and trimmed");
        assert_eq!(
            ensure_category(&conn, "GROCERIES", "2026-12-02T00:00:02Z").expect("it matches"),
            1,
            "an existing household category is reused, never duplicated"
        );
    }
}

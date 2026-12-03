//! The ingest: how a delivered message becomes a household row (HD-8, FR-27, FR-32, NFR-2).
//!
//! Runs in the HOUSEHOLD context, once per sync cycle, and does four things per message: read it,
//! decide whether it has already been applied, apply it through an ORDINARY CAPTURED WRITE (so the
//! rows replicate to the other member exactly like any other household edit), and write the
//! immutable `acks/<sub>/<seq>` that tells the sender it may stop delivering.
//!
//! IDENTITY IS THE WHOLE CONVERGENCE STORY. Every row a message writes is identified by UUIDv5
//! over `(member_sub, source_uuid, target kind)`, bound at the insert site (AD-2's natural-key
//! rule). Both members' computers may ingest the same message — whoever is online first — and
//! because they derive the same identity from the same three facts, the household ends up with
//! ONE row rather than one per computer. The `household_ingest_log` row is derived the same way
//! from `(member_sub, seq)`, so the two computers also agree on WHAT has been applied.
//!
//! OUT-OF-ORDER AND DUPLICATE DELIVERY. S3 lists lexicographically and `seq` is time-ordered, so
//! the normal case is in order; the guarantees do not rely on it:
//!
//! - a message applied twice writes the same row twice, which is one row;
//! - an `assign_remove` is applied even when it finds no row, and is RECORDED as a tombstone;
//! - an `assign_upsert` whose `seq` is below a recorded removal's is skipped — otherwise a message
//!   produced before the remove, but delivered after it, would resurrect the copy. A genuine
//!   re-add carries a higher `seq` and applies normally.
//!
//! MOVES (Story 39.4). `move_bundle` is a CHUNK of one moved account or asset: chunk 0 carries the
//! item and the category mapping, every chunk carries children. Each row in it is identified from
//! its OWN source uuid, so the chunks are independent and idempotent and may arrive in any order;
//! a chunk whose item has not been applied here yet defers rather than writing a history with
//! nothing holding it. The sender deletes its originals only once every chunk is acked (HD-8).

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use tracing::warn;

use crate::db::household_delivery::{self as delivery_db, DeliveredExpense};
use crate::db::household_move::{self as move_db, ItemKind};
use crate::db::sync_identity::RowUuid;
use crate::error::AppError;
use crate::household::inbox::{self, DeliveryStore, InboxAckV1, InboxMessageV1};
use crate::household::move_item;
use crate::sync::identity;
use crate::sync::store::StoreError;

/// The kind of THING a handler writes, which is the third part of a delivered row's identity.
///
/// Distinct from the message kind on purpose: `assign_upsert` and `assign_remove` both address an
/// `assigned_expense`, so they derive the same identity and a remove deletes what an upsert wrote.
pub const TARGET_ASSIGNED_EXPENSE: &str = "assigned_expense";
pub const TARGET_MOVED_BUNDLE: &str = "moved_bundle";

/// The household table a handler writes, named once so a remove and an upsert cannot disagree.
const TABLE_EXPENSES: &str = "expenses";

/// What applying one message did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// A row was created or updated under its derived identity.
    Row { created: bool },
    /// The row this message names is gone, or was never here. Still a success: the tombstone is
    /// recorded, which is what makes a late older upsert stay dead.
    Tombstone { deleted: bool },
    /// The message was read and deliberately not applied, and it may be acknowledged: the sender
    /// has nothing more to do about it.
    Skipped { reason: &'static str },
}

/// Why a message was left alone, to be retried on a later cycle. NEVER acknowledged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deferral {
    /// The household data this message refers to has not arrived yet (a category the other member
    /// created moments ago). Waiting is right: the household converges through sync.
    NotYetResolvable,
    /// No handler is implemented for this kind in this build (`move_bundle`, Story 39.4).
    NoHandler,
    /// The payload is not what the kind says it is.
    Malformed,
}

impl Deferral {
    /// A FIXED label, never the payload and never a value (AD-16).
    pub fn label(&self) -> &'static str {
        match self {
            Deferral::NotYetResolvable => "not_yet_resolvable",
            Deferral::NoHandler => "no_handler",
            Deferral::Malformed => "malformed",
        }
    }
}

/// One kind's handler: what it writes, and the table it writes into.
///
/// A table of function pointers rather than a trait object, for the reason the registry itself is
/// a table: the set of kinds is closed by the contract (`client::INBOX_MESSAGE_KINDS`), and a test
/// below fails if the two ever disagree.
///
/// The doubled `Result` is the distinction the whole story turns on: the OUTER error is a real
/// failure (the database), the INNER one is "this message is not applicable yet or not applicable
/// here" — and only the inner one leaves the object unacknowledged and intact.
type Handle = fn(&Connection, &Context<'_>) -> Result<Result<Applied, Deferral>, AppError>;

/// Everything a handler is given: the message, the identity its row must have, and the clock.
pub struct Context<'a> {
    pub message: &'a InboxMessageV1,
    pub identity: RowUuid,
    pub now: &'a str,
}

/// One entry of the dispatcher.
pub struct Registered {
    /// The message kind, from the contract.
    pub kind: &'static str,
    /// The kind of thing the handler writes — the third part of the row identity.
    pub target: &'static str,
    /// `None` for a kind whose body no shipped story has fixed yet: the message is deferred, never
    /// guessed at and never acknowledged.
    pub handle: Option<Handle>,
}

/// Every kind the contract declares, with the handler that applies it.
pub const HANDLERS: &[Registered] = &[
    Registered {
        kind: inbox::KIND_ASSIGN_UPSERT,
        target: TARGET_ASSIGNED_EXPENSE,
        handle: Some(apply_assign_upsert),
    },
    Registered {
        kind: inbox::KIND_ASSIGN_REMOVE,
        target: TARGET_ASSIGNED_EXPENSE,
        handle: Some(apply_assign_remove),
    },
    Registered {
        kind: inbox::KIND_MOVE_BUNDLE,
        target: TARGET_MOVED_BUNDLE,
        handle: Some(apply_move_bundle),
    },
];

pub fn handler_for(kind: &str) -> Option<&'static Registered> {
    HANDLERS.iter().find(|entry| entry.kind == kind)
}

/// The generic, idempotent apply: one message, one captured transaction.
///
/// The ORDER inside the transaction is the guarantee. The row is written and the
/// `household_ingest_log` entry is written with it, so there is no state in which a row exists
/// that nothing remembers applying, and none in which the log says a message was applied but its
/// row was rolled back.
pub fn apply_one(
    conn: &Connection,
    message: &InboxMessageV1,
    now: DateTime<Utc>,
) -> Result<Result<Applied, Deferral>, AppError> {
    let Some(registered) = handler_for(&message.kind) else {
        // A kind from a later build. Left alone and NOT acknowledged: a build that understands it
        // will apply it, and acking it here would let the sender delete it first.
        return Ok(Err(Deferral::NoHandler));
    };
    let Some(handle) = registered.handle else {
        return Ok(Err(Deferral::NoHandler));
    };

    if delivery_db::is_applied(conn, &message.member_sub, &message.seq)? {
        return Ok(Ok(Applied::Skipped {
            reason: "already_applied",
        }));
    }

    let Some(source_uuid) = message.source_uuid.as_deref() else {
        // Every kind this build applies is about one personal row. A message without one cannot be
        // given an identity, and an identity is what makes it converge.
        return Ok(Err(Deferral::Malformed));
    };

    let row_identity =
        identity::household_delivered_row(&message.member_sub, source_uuid, registered.target);
    let hyphenated = uuid::Uuid::from_bytes(row_identity).to_string();
    let stamp = now.to_rfc3339();

    // The tombstone rule. Checked BEFORE the handler, so a resurrection is never written and then
    // deleted — the household must not show a copy the other member removed, even briefly.
    if message.kind != inbox::KIND_ASSIGN_REMOVE
        && delivery_db::removed_after(conn, &hyphenated, inbox::KIND_ASSIGN_REMOVE, &message.seq)?
    {
        record(conn, message, Some(&hyphenated), &stamp)?;
        return Ok(Ok(Applied::Skipped {
            reason: "removed_later",
        }));
    }

    let context = Context {
        message,
        identity: row_identity,
        now: &stamp,
    };

    match handle(conn, &context)? {
        Ok(applied) => {
            record(conn, message, Some(&hyphenated), &stamp)?;
            Ok(Ok(applied))
        }
        Err(deferral) => Ok(Err(deferral)),
    }
}

fn record(
    conn: &Connection,
    message: &InboxMessageV1,
    row_identity: Option<&str>,
    at: &str,
) -> Result<(), AppError> {
    let id = delivery_db::record_applied(
        conn,
        &message.member_sub,
        &message.seq,
        &message.kind,
        row_identity,
        at,
    )?;

    // AD-2: a `Natural` table's identity is mapped at its insert site, so the member's two
    // computers record one row rather than two.
    let derived = identity::household_ingest_log(&message.member_sub, &message.seq);
    identity::ensure_derived(conn, "household_ingest_log", id, &derived)?;

    Ok(())
}

/// `assign_upsert` (FR-24, Story 39.2's write): the household copy of a personal expense.
///
/// An ordinary `expenses` row with NO account — the card that paid is the member's — carrying
/// `from_member_sub` so the household can tell joint spending from what a member added.
fn apply_assign_upsert(
    conn: &Connection,
    context: &Context<'_>,
) -> Result<Result<Applied, Deferral>, AppError> {
    let body = &context.message.body;
    let Some(merchant) = text(body, "merchant") else {
        return Ok(Err(Deferral::Malformed));
    };
    let Some(date) = text(body, "date") else {
        return Ok(Err(Deferral::Malformed));
    };
    // A real calendar date, not just a non-empty string: every surface that reads an expense
    // parses `date` as `YYYY-MM-DD`, so a message carrying anything else would write a row the
    // household's own budget could not place in a month.
    if chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err() {
        return Ok(Err(Deferral::Malformed));
    }
    let Some(amount_cents) = body
        .get("amount_cents")
        .and_then(serde_json::Value::as_i64)
        .filter(|amount| *amount > 0)
    else {
        return Ok(Err(Deferral::Malformed));
    };

    let category_uuid = body
        .get("category_uuid")
        .and_then(serde_json::Value::as_str)
        .and_then(|text| uuid::Uuid::parse_str(text).ok())
        .map(|uuid| *uuid.as_bytes());
    let category_name = body
        .get("category_name")
        .and_then(serde_json::Value::as_str);

    // "Not here yet" is a DEFERRAL and not a failure: the household budget converges through
    // sync, so the right answer is to wait rather than to invent a category or drop the expense.
    let Some(category_id) =
        delivery_db::household_category(conn, category_uuid.as_ref(), category_name)?
    else {
        return Ok(Err(Deferral::NotYetResolvable));
    };

    let created = delivery_db::upsert_delivered_expense(
        conn,
        &context.identity,
        &DeliveredExpense {
            merchant: &merchant,
            amount_cents,
            date: &date,
            budget_category_id: category_id,
            from_member_sub: &context.message.member_sub,
        },
        context.now,
    )?;

    Ok(Ok(Applied::Row { created }))
}

/// `assign_remove` (FR-26): the household copy goes, restorable for 30 days like any captured
/// delete. Applied even when there is nothing to delete — see the module header.
fn apply_assign_remove(
    conn: &Connection,
    context: &Context<'_>,
) -> Result<Result<Applied, Deferral>, AppError> {
    let deleted = delivery_db::delete_delivered_row(conn, TABLE_EXPENSES, &context.identity)?;

    Ok(Ok(Applied::Tombstone { deleted }))
}

/// `move_bundle` (FR-29..FR-32, Story 39.4): one chunk of a moved account or asset, with its
/// history.
///
/// IDENTITY PER ROW, not per message. The chunk's own `source_uuid` is the moved ITEM's, which is
/// how every chunk of one move names the same item; each CHILD carries its own source uuid and is
/// written under `UUIDv5(member_sub, that uuid, its target kind)`. So a chunk applied twice, or
/// applied on both computers, writes the same rows — and the chunks of one move may arrive in any
/// order, because only chunk 0 carries the item and a child whose parent has not arrived yet
/// defers rather than inventing one.
///
/// Categories are CREATED as needed, which is the one place this differs from an assignment: the
/// mapping was computed at move time and shown to the member as `Same name` / `New in <household>`
/// (HD-8), so a name the household lacks is one they already approved.
fn apply_move_bundle(
    conn: &Connection,
    context: &Context<'_>,
) -> Result<Result<Applied, Deferral>, AppError> {
    let body = &context.message.body;
    let member_sub = &context.message.member_sub;
    let Some(move_id) = text(body, "move_id") else {
        return Ok(Err(Deferral::Malformed));
    };

    // The item, from chunk 0. A later chunk names the item it belongs to and finds the row the
    // first chunk created; if that chunk has not arrived yet, the children wait for it.
    let item_kind = body
        .get("item")
        .and_then(|item| item.get("kind"))
        .and_then(serde_json::Value::as_str)
        .and_then(ItemKind::parse);

    let item_row = match item_kind {
        Some(kind) => {
            let Some(facts) = item_facts(body.get("item"), kind) else {
                return Ok(Err(Deferral::Malformed));
            };
            let item_identity =
                identity::household_delivered_row(member_sub, &move_id, move_item::target_of(kind));
            let row_id = match kind {
                ItemKind::Account => {
                    move_db::upsert_moved_account(conn, &item_identity, &facts, context.now)?
                }
                ItemKind::Asset => {
                    move_db::upsert_moved_asset(conn, &item_identity, &facts, context.now)?
                }
            };
            Some((kind, row_id))
        }
        None => {
            // A later chunk: find the item either kind of move may have created.
            let account = identity::household_delivered_row(
                member_sub,
                &move_id,
                move_item::target_of(ItemKind::Account),
            );
            let asset = identity::household_delivered_row(
                member_sub,
                &move_id,
                move_item::target_of(ItemKind::Asset),
            );
            match crate::db::sync_identity::row_id_for(conn, "accounts", &account)? {
                Some(row_id) => Some((ItemKind::Account, row_id)),
                None => crate::db::sync_identity::row_id_for(conn, "passive_assets", &asset)?
                    .map(|row_id| (ItemKind::Asset, row_id)),
            }
        }
    };

    let children = body
        .get("children")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();

    let Some((item_kind, item_row_id)) = item_row else {
        if children.is_empty() {
            return Ok(Err(Deferral::Malformed));
        }
        // Chunk 0 has not been applied here yet. Waiting is right: writing the children against no
        // account would put the history in the household with nothing holding it.
        return Ok(Err(Deferral::NotYetResolvable));
    };

    let account_id = match item_kind {
        ItemKind::Account => Some(item_row_id),
        ItemKind::Asset => None,
    };

    for child in &children {
        let Some(kind) = child.get("kind").and_then(serde_json::Value::as_str) else {
            return Ok(Err(Deferral::Malformed));
        };
        let Some(source_uuid) = text(child, "source_uuid") else {
            return Ok(Err(Deferral::Malformed));
        };
        let child_identity =
            |target: &str| identity::household_delivered_row(member_sub, &source_uuid, target);

        match kind {
            "expense" => {
                let Some(facts) = money_and_date(child) else {
                    return Ok(Err(Deferral::Malformed));
                };
                let Some(merchant) = text(child, "merchant") else {
                    return Ok(Err(Deferral::Malformed));
                };
                let category = move_db::ensure_category(
                    conn,
                    &text(child, "category_name").unwrap_or_else(|| "Uncategorized".to_string()),
                    context.now,
                )?;
                move_db::upsert_moved_expense(
                    conn,
                    &child_identity("moved_expense"),
                    account_id,
                    category,
                    &merchant,
                    facts.0,
                    &facts.1,
                    member_sub,
                    context.now,
                )?;
            }
            "income_entry" => {
                let Some(facts) = money_and_date(child) else {
                    return Ok(Err(Deferral::Malformed));
                };
                let source_id = moved_income_source(conn, member_sub, child, &source_uuid)?;
                let month = text(child, "month")
                    .unwrap_or_else(|| facts.1.chars().take(7).collect::<String>());
                move_db::upsert_moved_income_entry(
                    conn,
                    &child_identity("moved_income_entry"),
                    source_id,
                    account_id,
                    facts.0,
                    &facts.1,
                    &month,
                )?;
            }
            "recurring_expense" => {
                let Some(amount_cents) = amount(child) else {
                    return Ok(Err(Deferral::Malformed));
                };
                let Some(merchant) = text(child, "merchant") else {
                    return Ok(Err(Deferral::Malformed));
                };
                let category = move_db::ensure_category(
                    conn,
                    &text(child, "category_name").unwrap_or_else(|| "Uncategorized".to_string()),
                    context.now,
                )?;
                move_db::upsert_moved_recurring_expense(
                    conn,
                    &child_identity("moved_recurring_expense"),
                    category,
                    &merchant,
                    amount_cents,
                    &schedule_of(child),
                    context.now,
                )?;
            }
            "recurring_income" => {
                let Some(amount_cents) = amount(child) else {
                    return Ok(Err(Deferral::Malformed));
                };
                let source_id = moved_income_source(conn, member_sub, child, &source_uuid)?;
                move_db::upsert_moved_recurring_income(
                    conn,
                    &child_identity("moved_recurring_income"),
                    source_id,
                    account_id,
                    amount_cents,
                    &schedule_of(child),
                    context.now,
                )?;
            }
            "stock_holding" => {
                let Some(symbol) = text(child, "symbol") else {
                    return Ok(Err(Deferral::Malformed));
                };
                let Some(quantity_micros) = child
                    .get("quantity_micros")
                    .and_then(serde_json::Value::as_i64)
                    .filter(|quantity| *quantity > 0)
                else {
                    return Ok(Err(Deferral::Malformed));
                };
                move_db::upsert_moved_holding(
                    conn,
                    item_row_id,
                    &symbol,
                    &text(child, "exchange").unwrap_or_default(),
                    text(child, "currency").as_deref(),
                    quantity_micros,
                    child
                        .get("last_price_cents")
                        .and_then(serde_json::Value::as_i64),
                    text(child, "last_price_at").as_deref(),
                    child
                        .get("fx_rate_to_base_micros")
                        .and_then(serde_json::Value::as_i64),
                    context.now,
                )?;
            }
            // A child kind from a later build. Deferring the whole chunk is right: acking it would
            // let the sender delete an original this build cannot carry.
            _ => return Ok(Err(Deferral::NoHandler)),
        }
    }

    Ok(Ok(Applied::Row { created: true }))
}

/// The income source a moved entry or template hangs off, created under its own derived identity.
///
/// A converted transfer carries no source of its own (there was none), so the entry's own uuid
/// names it: one source per converted transfer, which is what keeps the household's income list
/// honest about where the money came from.
fn moved_income_source(
    conn: &Connection,
    member_sub: &str,
    child: &serde_json::Value,
    source_uuid: &str,
) -> Result<i64, AppError> {
    let naming = text(child, "source_source_uuid").unwrap_or_else(|| source_uuid.to_string());
    let identity_uuid =
        identity::household_delivered_row(member_sub, &naming, "moved_income_source");
    let name = text(child, "source_name").unwrap_or_else(|| "Income".to_string());
    let income_type = text(child, "income_type").unwrap_or_else(|| "other".to_string());

    move_db::upsert_moved_income_source(conn, &identity_uuid, &name, &income_type)
}

fn item_facts(item: Option<&serde_json::Value>, kind: ItemKind) -> Option<move_db::ItemFacts> {
    let item = item?;

    Some(move_db::ItemFacts {
        kind,
        name: text(item, "name")?,
        institution: text(item, "institution"),
        item_type: text(item, "item_type")?,
        currency: text(item, "currency").unwrap_or_else(|| "CAD".to_string()),
        amount_cents: item
            .get("amount_cents")
            .and_then(serde_json::Value::as_i64)?,
    })
}

fn amount(child: &serde_json::Value) -> Option<i64> {
    child
        .get("amount_cents")
        .and_then(serde_json::Value::as_i64)
        .filter(|amount| *amount > 0)
}

/// `(amount_cents, date)`, with `date` validated as a real calendar date — every surface that
/// reads an expense or an income entry parses it as one.
fn money_and_date(child: &serde_json::Value) -> Option<(i64, String)> {
    let amount_cents = amount(child)?;
    let date = text(child, "date")?;
    chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok()?;

    Some((amount_cents, date))
}

fn schedule_of(child: &serde_json::Value) -> move_db::Schedule<'_> {
    move_db::Schedule {
        day_of_month: child
            .get("day_of_month")
            .and_then(serde_json::Value::as_i64)
            .filter(|day| (1..=31).contains(day))
            .unwrap_or(1),
        frequency: child
            .get("frequency")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("monthly"),
        start_date: child.get("start_date").and_then(serde_json::Value::as_str),
        is_active: child
            .get("is_active")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(1),
    }
}

fn text(body: &serde_json::Value, member: &str) -> Option<String> {
    body.get(member)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// The cycle
// ---------------------------------------------------------------------------

/// The household ledger, as the cycle needs it. A port, so the cycle's decisions are testable
/// without Tauri and so the production writer is the only thing that knows about `DbState`.
pub trait HouseholdLedger {
    /// `(member_sub, seq, acked)` for everything already applied here, so a listing is filtered
    /// without one GET per object — and so a message that was applied but never acknowledged can
    /// be told apart from one that is finished with.
    fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError>;

    /// One message, in ONE ordinary captured write.
    fn apply(
        &self,
        message: &InboxMessageV1,
        now: DateTime<Utc>,
    ) -> Result<Result<Applied, Deferral>, AppError>;

    /// Records that this message's ack object is in the bucket. Called only after the store said
    /// so, which is what makes an unrecorded ack a retry rather than a loss.
    fn acknowledged(&self, member_sub: &str, seq: &str, now: DateTime<Utc>)
        -> Result<(), AppError>;
}

/// What one cycle did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Idle,
    Ingested {
        applied: usize,
        acked: usize,
        deferred: usize,
        rejected: usize,
    },
    /// The store or the local ledger failed. The objects are immutable and still there, so the
    /// next cycle retries from exactly the same state.
    Deferred {
        reason: String,
    },
}

/// One pass over every member's inbox.
///
/// Every member's, including this member's own: a copy of my expense in the household budget is
/// made by whichever computer ingests the message, and mine is as entitled to do it as my
/// partner's. The identity is what keeps that from being two copies.
pub async fn run<S: DeliveryStore, L: HouseholdLedger>(
    store: &S,
    ledger: &L,
    household_id: &str,
    now: DateTime<Utc>,
) -> Outcome {
    let listed = match store.list(inbox::INBOX_PREFIX).await {
        Ok(listed) => listed,
        Err(error) => return deferred_store(&error),
    };

    let applied = match ledger.applied() {
        Ok(rows) => rows,
        Err(error) => return deferred_local(&error),
    };
    // Three states, not two, and the middle one is the fix for a real hole: APPLIED AND ACKED is
    // finished with, APPLIED BUT NOT ACKED still owes the sender an answer, and anything else is
    // new. Filtering purely on "applied" (as this did) made a failed ack unrecoverable — the apply
    // is committed, so the key is filtered out for ever and the sender keeps the message alive
    // until its own retention gives up on it.
    let mut finished: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    let mut owed_an_ack: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    for row in applied {
        let key = (row.member_sub, row.seq);
        if row.acked {
            finished.insert(key);
        } else {
            owed_an_ack.insert(key);
        }
    }

    // Sorted, so one member's stream is applied in the order it was produced. The guarantees do
    // not depend on it (see the module header) — it is what keeps the common case free of
    // deferrals.
    let mut keys: Vec<(String, String)> = listed
        .into_iter()
        .filter_map(|entry| inbox::parse_key(inbox::INBOX_PREFIX, &entry.key))
        .filter(|key| !finished.contains(key))
        .collect();
    keys.sort_by(|left, right| left.1.cmp(&right.1));

    if keys.is_empty() {
        return Outcome::Idle;
    }

    let mut counts = (0_usize, 0_usize, 0_usize, 0_usize);

    for (member_sub, seq) in keys {
        // The retry pass: applied already, so NOTHING is read and nothing is applied — only the
        // ack is attempted again.
        if owed_an_ack.contains(&(member_sub.clone(), seq.clone())) {
            match acknowledge(store, ledger, &member_sub, &seq, now).await {
                Ok(()) => counts.1 += 1,
                Err(outcome) => return outcome,
            }
            continue;
        }

        let key = inbox::inbox_key(&member_sub, &seq);
        let bytes = match store.get(&key).await {
            Ok(bytes) => bytes,
            Err(StoreError::NotFound) => continue,
            // An object the store itself refuses to hand over whole (over the AD-18 cap). A retry
            // would read the same bytes, so it is counted like an unreadable one rather than
            // stalling every later message behind it.
            Err(StoreError::MalformedObject { .. }) => {
                warn!("a household inbox object is larger than the cap, or malformed");
                counts.3 += 1;
                continue;
            }
            Err(error) => return deferred_store(&error),
        };

        let message = match inbox::decode(&bytes) {
            Ok(message) => message,
            Err(error) => {
                // An object that is not a message this build can read. Counted and left alone: it
                // is immutable, so there is nothing to repair, and acking it would let the sender
                // delete the one copy a later build could read.
                warn!("a household inbox object is unreadable ({error})");
                counts.3 += 1;
                continue;
            }
        };

        // HD-3 makes `inbox/<sub>/` writable by `<sub>` alone, so a payload claiming another
        // member is either a bug or a forgery. Refused, never attributed: the identity of every
        // row this message would write is derived from `member_sub`.
        if message.member_sub != member_sub
            || message.seq != seq
            || message.household_id != household_id
        {
            warn!("a household inbox object does not match the key it was found under");
            counts.3 += 1;
            continue;
        }

        match ledger.apply(&message, now) {
            Ok(Ok(_)) => {
                counts.0 += 1;
                match acknowledge(store, ledger, &member_sub, &seq, now).await {
                    Ok(()) => counts.1 += 1,
                    Err(outcome) => return outcome,
                }
            }
            Ok(Err(_deferral)) => counts.2 += 1,
            Err(error) => return deferred_local(&error),
        }
    }

    Outcome::Ingested {
        applied: counts.0,
        acked: counts.1,
        deferred: counts.2,
        rejected: counts.3,
    }
}

/// Writes `acks/<sub>/<seq>`, immutably, and records locally that it is there.
///
/// An ack another computer already wrote is a success: both members ingest, and the first one
/// there is the one that answers. The LOCAL record comes second on purpose — a recorded ack whose
/// object is missing would be the one state nothing recovers from, while an object whose record
/// did not commit is simply acknowledged again next cycle (the put is idempotent).
async fn acknowledge<S: DeliveryStore, L: HouseholdLedger>(
    store: &S,
    ledger: &L,
    member_sub: &str,
    seq: &str,
    now: DateTime<Utc>,
) -> Result<(), Outcome> {
    let ack = InboxAckV1 {
        format_version: crate::household::client::INBOX_FORMAT_VERSION,
        member_sub: member_sub.to_string(),
        seq: seq.to_string(),
        ingested_at: now.to_rfc3339(),
    };
    let body = inbox::encode_ack(&ack).map_err(|error| deferred_local(&error))?;

    match store
        .put_immutable(&inbox::ack_key(member_sub, seq), body)
        .await
    {
        // Byte-different because the other computer stamped its own `ingested_at`: the sender only
        // ever reads that the ack EXISTS, so this is converged, not a conflict.
        Ok(()) | Err(StoreError::ContentHashMismatch) | Err(StoreError::PreconditionFailed) => {
            ledger
                .acknowledged(member_sub, seq, now)
                .map_err(|error| deferred_local(&error))
        }
        Err(error) => Err(deferred_store(&error)),
    }
}

fn deferred_local(_error: &AppError) -> Outcome {
    Outcome::Deferred {
        reason: "local_ledger".to_string(),
    }
}

fn deferred_store(error: &StoreError) -> Outcome {
    Outcome::Deferred {
        reason: match error {
            StoreError::NotFound => "not_found",
            StoreError::PreconditionFailed | StoreError::ConditionalConflict => "conflict",
            StoreError::ContentHashMismatch => "content_mismatch",
            StoreError::Forbidden => "forbidden",
            StoreError::CredentialsExpired => "credentials_expired",
            StoreError::MalformedObject { .. } => "malformed_object",
            StoreError::InvalidKey { .. } => "invalid_key",
            StoreError::Transport { .. } => "transport",
        }
        .to_string(),
    }
}

/// The ledger of whichever dataset the caller hands over: one ordinary captured write per message.
pub struct DatasetLedger<'a> {
    pub dataset: &'a crate::db::ActiveDataset,
}

impl HouseholdLedger for DatasetLedger<'_> {
    fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError> {
        let conn = self.dataset.conn.as_ref().ok_or(AppError::NotConfigured)?;

        delivery_db::applied_messages(conn)
    }

    fn apply(
        &self,
        message: &InboxMessageV1,
        now: DateTime<Utc>,
    ) -> Result<Result<Applied, Deferral>, AppError> {
        // ORDINARY CAPTURED WRITE (HD-8): the rows this writes replicate to the other member
        // through the same log, segment and apply path as any household edit.
        self.dataset.write(|tx| apply_one(tx, message, now))
    }

    fn acknowledged(
        &self,
        member_sub: &str,
        seq: &str,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.dataset
            .write(|tx| delivery_db::record_acknowledged(tx, member_sub, seq, &now.to_rfc3339()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::inbox::ListedKey;
    use std::collections::HashMap;
    use std::sync::Mutex;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const OTHER: &str = "77777777-8888-9999-aaaa-000000000000";

    #[derive(Default)]
    struct FakeStore {
        objects: Mutex<HashMap<String, Vec<u8>>>,
        /// Every `get`, so a test can prove the retry pass reads nothing.
        gets: std::sync::atomic::AtomicUsize,
        /// Refuses every `put_immutable`, which is how an ack that never reached the bucket is
        /// reproduced.
        refuse_puts: Mutex<bool>,
    }

    impl FakeStore {
        fn holding(messages: &[InboxMessageV1]) -> Self {
            let store = Self::default();
            for message in messages {
                store.objects.lock().expect("not poisoned").insert(
                    inbox::inbox_key(&message.member_sub, &message.seq),
                    inbox::encode(message).expect("it encodes"),
                );
            }
            store
        }

        fn put(&self, key: &str, body: Vec<u8>) {
            self.objects
                .lock()
                .expect("not poisoned")
                .insert(key.to_string(), body);
        }

        fn has(&self, key: &str) -> bool {
            self.objects.lock().expect("not poisoned").contains_key(key)
        }

        fn refuse_puts(&self, refuse: bool) {
            *self.refuse_puts.lock().expect("not poisoned") = refuse;
        }

        fn gets_since_last_call(&self) -> usize {
            self.gets.swap(0, std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl DeliveryStore for FakeStore {
        async fn list(&self, prefix: &str) -> Result<Vec<ListedKey>, StoreError> {
            Ok(self
                .objects
                .lock()
                .expect("not poisoned")
                .keys()
                .filter(|key| key.starts_with(prefix))
                .map(|key| ListedKey { key: key.clone() })
                .collect())
        }

        async fn get(&self, key: &str) -> Result<Vec<u8>, StoreError> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.objects
                .lock()
                .expect("not poisoned")
                .get(key)
                .cloned()
                .ok_or(StoreError::NotFound)
        }

        async fn put_immutable(&self, key: &str, body: Vec<u8>) -> Result<(), StoreError> {
            if *self.refuse_puts.lock().expect("not poisoned") {
                return Err(StoreError::Forbidden);
            }

            let mut objects = self.objects.lock().expect("not poisoned");
            match objects.get(key) {
                Some(stored) if *stored == body => Ok(()),
                Some(_) => Err(StoreError::ContentHashMismatch),
                None => {
                    objects.insert(key.to_string(), body);
                    Ok(())
                }
            }
        }

        async fn delete(&self, key: &str) -> Result<(), StoreError> {
            self.objects.lock().expect("not poisoned").remove(key);
            Ok(())
        }
    }

    /// A household dataset with a category, and nothing else.
    struct Household {
        _dir: tempfile::TempDir,
        conn: Connection,
        category_name: String,
    }

    impl Household {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().expect("temp dir");
            let conn = crate::db::test_dataset::migrated_dataset(&dir.path().join("nixus.db"));
            conn.execute(
                "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
                [],
            )
            .expect("the group inserts");
            let group = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO budget_categories (group_id, name, target_cents) VALUES (?1, 'Groceries', 0)",
                [group],
            )
            .expect("the category inserts");

            Self {
                _dir: dir,
                conn,
                category_name: "Groceries".to_string(),
            }
        }

        fn expenses(&self) -> Vec<(String, i64, Option<i64>, Option<String>)> {
            let mut statement = self
                .conn
                .prepare("SELECT merchant, amount_cents, account_id, from_member_sub FROM expenses")
                .expect("the query prepares");
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .expect("it reads");

            rows.collect::<Result<Vec<_>, _>>().expect("rows")
        }
    }

    impl HouseholdLedger for Household {
        fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError> {
            delivery_db::applied_messages(&self.conn)
        }

        fn apply(
            &self,
            message: &InboxMessageV1,
            now: DateTime<Utc>,
        ) -> Result<Result<Applied, Deferral>, AppError> {
            apply_one(&self.conn, message, now)
        }

        fn acknowledged(
            &self,
            member_sub: &str,
            seq: &str,
            now: DateTime<Utc>,
        ) -> Result<(), AppError> {
            delivery_db::record_acknowledged(&self.conn, member_sub, seq, &now.to_rfc3339())
        }
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).expect("a valid instant")
    }

    fn assign(seq: &str, source: &str, amount_cents: i64, category: &str) -> InboxMessageV1 {
        InboxMessageV1 {
            format_version: 1,
            kind: inbox::KIND_ASSIGN_UPSERT.to_string(),
            household_id: HID.to_string(),
            member_sub: SUB.to_string(),
            seq: seq.to_string(),
            created_at: "2026-12-02T12:00:00Z".to_string(),
            source_uuid: Some(source.to_string()),
            body: serde_json::json!({
                "merchant": "Costco",
                "amount_cents": amount_cents,
                "date": "2026-12-01",
                "category_name": category,
            }),
        }
    }

    fn remove(seq: &str, source: &str) -> InboxMessageV1 {
        InboxMessageV1 {
            format_version: 1,
            kind: inbox::KIND_ASSIGN_REMOVE.to_string(),
            household_id: HID.to_string(),
            member_sub: SUB.to_string(),
            seq: seq.to_string(),
            created_at: "2026-12-02T12:00:00Z".to_string(),
            source_uuid: Some(source.to_string()),
            body: serde_json::Value::Null,
        }
    }

    const SOURCE: &str = "11111111-1111-1111-1111-111111111111";

    /// AC 3: a new message is applied and acknowledged, and the copy is an expense with no account
    /// carrying who delivered it.
    #[tokio::test]
    async fn a_new_message_is_applied_and_acknowledged() {
        let message = assign("0000000001000-aaaaaaaa-0000", SOURCE, 12_884, "Groceries");
        let store = FakeStore::holding(std::slice::from_ref(&message));
        let household = Household::new();

        assert_eq!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Ingested {
                applied: 1,
                acked: 1,
                deferred: 0,
                rejected: 0
            }
        );
        assert_eq!(
            household.expenses(),
            vec![("Costco".to_string(), 12_884, None, Some(SUB.to_string()))]
        );
        assert!(store.has(&inbox::ack_key(SUB, &message.seq)));

        assert_eq!(
            run(&store, &household, HID, at(1_010)).await,
            Outcome::Idle,
            "an applied message is not read again"
        );
    }

    /// AC 4, duplicate delivery: the same message read twice is one row.
    #[tokio::test]
    async fn the_same_message_applied_twice_is_one_row() {
        let message = assign("0000000001000-aaaaaaaa-0000", SOURCE, 12_884, "Groceries");
        let household = Household::new();

        for _ in 0..2 {
            let store = FakeStore::holding(std::slice::from_ref(&message));
            run(&store, &household, HID, at(1_000)).await;
        }
        // And once more with the log cleared, which is the strongest form of the claim: even a
        // computer that has forgotten it applied the message writes the same row.
        household
            .conn
            .execute("DELETE FROM household_ingest_log", [])
            .expect("the log clears");
        let store = FakeStore::holding(&[message]);
        run(&store, &household, HID, at(1_000)).await;

        assert_eq!(household.expenses().len(), 1);
    }

    /// AC 4, reordering + the tombstone rule: a remove delivered BEFORE its upsert leaves no row,
    /// and the older upsert does not resurrect it.
    #[tokio::test]
    async fn a_remove_delivered_before_its_upsert_leaves_no_row() {
        let household = Household::new();

        let store = FakeStore::holding(&[remove("0000000002000-aaaaaaaa-0000", SOURCE)]);
        assert!(matches!(
            run(&store, &household, HID, at(2_000)).await,
            Outcome::Ingested { applied: 1, .. }
        ));
        assert!(household.expenses().is_empty());

        let store = FakeStore::holding(&[assign(
            "0000000001000-aaaaaaaa-0000",
            SOURCE,
            12_884,
            "Groceries",
        )]);
        assert!(matches!(
            run(&store, &household, HID, at(2_010)).await,
            Outcome::Ingested { applied: 1, .. }
        ));
        assert!(
            household.expenses().is_empty(),
            "an upsert produced before the remove must not resurrect the copy"
        );
    }

    /// The other half of the same rule: a genuine re-add, produced AFTER the remove, applies.
    #[tokio::test]
    async fn a_later_upsert_after_a_remove_applies() {
        let household = Household::new();

        let store = FakeStore::holding(&[
            remove("0000000002000-aaaaaaaa-0000", SOURCE),
            assign("0000000003000-aaaaaaaa-0000", SOURCE, 500, "Groceries"),
        ]);
        run(&store, &household, HID, at(3_000)).await;

        assert_eq!(household.expenses().len(), 1);
        assert_eq!(household.expenses()[0].1, 500);
    }

    /// An edit of an assigned original updates the same copy rather than adding a second one.
    #[tokio::test]
    async fn an_edit_updates_the_same_copy() {
        let household = Household::new();
        let store = FakeStore::holding(&[
            assign("0000000001000-aaaaaaaa-0000", SOURCE, 12_884, "Groceries"),
            assign("0000000002000-aaaaaaaa-0000", SOURCE, 13_000, "Groceries"),
        ]);

        run(&store, &household, HID, at(2_000)).await;

        assert_eq!(household.expenses().len(), 1);
        assert_eq!(household.expenses()[0].1, 13_000);
    }

    /// A category that has not replicated yet DEFERS: nothing is applied, nothing is acked, and
    /// the next cycle tries again.
    #[tokio::test]
    async fn a_category_that_is_not_here_yet_defers_without_acknowledging() {
        let household = Household::new();
        let message = assign("0000000001000-aaaaaaaa-0000", SOURCE, 100, "Restaurants");
        let store = FakeStore::holding(std::slice::from_ref(&message));

        assert_eq!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Ingested {
                applied: 0,
                acked: 0,
                deferred: 1,
                rejected: 0
            }
        );
        assert!(household.expenses().is_empty());
        assert!(
            !store.has(&inbox::ack_key(SUB, &message.seq)),
            "an unapplied message is never acknowledged — the sender must not delete it"
        );

        household
            .conn
            .execute(
                "INSERT INTO budget_categories (group_id, name, target_cents) VALUES (1, 'Restaurants', 0)",
                [],
            )
            .expect("the category arrives");

        assert!(matches!(
            run(&store, &household, HID, at(1_010)).await,
            Outcome::Ingested { applied: 1, .. }
        ));
        assert_eq!(household.expenses().len(), 1);
    }

    /// Story 39.4 implemented `move_bundle`, so the deferral this asserts is now the MALFORMED
    /// one: a bundle with no manifest (`move_id`) is not applied, not acknowledged and not
    /// deleted — exactly what a body this build cannot read must cost.
    #[tokio::test]
    async fn a_move_bundle_with_no_manifest_is_deferred_rather_than_guessed_at() {
        let household = Household::new();
        let mut bundle = assign("0000000001000-aaaaaaaa-0000", SOURCE, 1, "Groceries");
        bundle.kind = inbox::KIND_MOVE_BUNDLE.to_string();
        let store = FakeStore::holding(&[bundle.clone()]);

        assert_eq!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Ingested {
                applied: 0,
                acked: 0,
                deferred: 1,
                rejected: 0
            }
        );
        assert!(household.expenses().is_empty());
        assert!(!store.has(&inbox::ack_key(SUB, &bundle.seq)));
    }

    /// HD-3's single-writer rule, read from this side: a payload claiming a member other than the
    /// prefix it was found under is refused, never attributed.
    #[tokio::test]
    async fn a_payload_claiming_another_member_is_refused() {
        let household = Household::new();
        let mut forged = assign("0000000001000-aaaaaaaa-0000", SOURCE, 100, "Groceries");
        forged.member_sub = OTHER.to_string();
        let store = FakeStore::default();
        store.put(
            &inbox::inbox_key(SUB, &forged.seq),
            inbox::encode(&forged).expect("encodes"),
        );

        assert_eq!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Ingested {
                applied: 0,
                acked: 0,
                deferred: 0,
                rejected: 1
            }
        );
        assert!(household.expenses().is_empty());
    }

    /// A message addressed at another household is refused even if it somehow appears here.
    #[tokio::test]
    async fn a_message_for_another_household_is_refused() {
        let household = Household::new();
        let mut stray = assign("0000000001000-aaaaaaaa-0000", SOURCE, 100, "Groceries");
        stray.household_id = "00000000-0000-0000-0000-000000000000".to_string();
        let store = FakeStore::holding(&[stray]);

        assert!(matches!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Ingested { rejected: 1, .. }
        ));
    }

    /// An unreadable object is counted and left alone, never acked: it is immutable, so a later
    /// build is the only thing that can read it.
    #[tokio::test]
    async fn an_unreadable_object_is_left_alone() {
        let household = Household::new();
        let store = FakeStore::default();
        store.put(
            &inbox::inbox_key(SUB, "0000000001000-aaaaaaaa-0000"),
            b"not an object".to_vec(),
        );

        assert!(matches!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Ingested { rejected: 1, .. }
        ));
        assert!(!store.has(&inbox::ack_key(SUB, "0000000001000-aaaaaaaa-0000")));
    }

    /// REVIEW FIX (39.1): an ack the store refused is retried on a later cycle — and the retry
    /// reads nothing and applies nothing.
    ///
    /// Before the fix this was unrecoverable: the apply had committed its `household_ingest_log`
    /// row, the next cycle filtered the key out as "already applied", and the sender kept
    /// delivering a message that had in fact been applied until its own retention gave up.
    #[tokio::test]
    async fn an_ack_the_store_refused_is_retried_without_reapplying_the_message() {
        let message = assign("0000000001000-aaaaaaaa-0000", SOURCE, 12_884, "Groceries");
        let store = FakeStore::holding(std::slice::from_ref(&message));
        let household = Household::new();
        let ack = inbox::ack_key(SUB, &message.seq);

        store.refuse_puts(true);
        assert_eq!(
            run(&store, &household, HID, at(1_000)).await,
            Outcome::Deferred {
                reason: "forbidden".to_string()
            }
        );
        assert_eq!(household.expenses().len(), 1, "the apply committed");
        assert!(!store.has(&ack), "the ack never reached the bucket");

        store.refuse_puts(false);
        store.gets_since_last_call();

        assert_eq!(
            run(&store, &household, HID, at(1_010)).await,
            Outcome::Ingested {
                applied: 0,
                acked: 1,
                deferred: 0,
                rejected: 0
            },
            "the second cycle acknowledges and applies nothing"
        );
        assert!(store.has(&ack));
        assert_eq!(
            store.gets_since_last_call(),
            0,
            "the message is never read again — the apply is already committed"
        );
        assert_eq!(household.expenses().len(), 1);

        assert_eq!(
            run(&store, &household, HID, at(1_020)).await,
            Outcome::Idle,
            "an applied and acknowledged message is finished with"
        );
    }

    /// REVIEW FIX (39.1): a ledger that refuses mid-run — which is what the dataset guard in
    /// `household::publisher` does when the open dataset is no longer the household one — applies
    /// nothing and acknowledges nothing.
    ///
    /// The hole this closes: the cycle checks which dataset is open ONCE and then awaits the
    /// store, so a switch to the member's personal profile during those awaits used to write the
    /// delivered expense into the PERSONAL ledger (where it would replicate) and ack the message.
    #[tokio::test]
    async fn a_ledger_that_stops_being_the_household_applies_nothing_and_acknowledges_nothing() {
        struct Switched;

        impl HouseholdLedger for Switched {
            fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError> {
                Ok(Vec::new())
            }

            fn apply(
                &self,
                _message: &InboxMessageV1,
                _now: DateTime<Utc>,
            ) -> Result<Result<Applied, Deferral>, AppError> {
                // What `ActiveHouseholdLedger::with` now answers once the open dataset is not the
                // one this cycle was started for.
                Err(AppError::NotConfigured)
            }

            fn acknowledged(
                &self,
                _member_sub: &str,
                _seq: &str,
                _now: DateTime<Utc>,
            ) -> Result<(), AppError> {
                Err(AppError::NotConfigured)
            }
        }

        let message = assign("0000000001000-aaaaaaaa-0000", SOURCE, 12_884, "Groceries");
        let store = FakeStore::holding(std::slice::from_ref(&message));

        assert_eq!(
            run(&store, &Switched, HID, at(1_000)).await,
            Outcome::Deferred {
                reason: "local_ledger".to_string()
            }
        );
        assert!(
            !store.has(&inbox::ack_key(SUB, &message.seq)),
            "a message that was not applied is never acknowledged, so the next cycle retries it"
        );
    }

    /// The dispatcher covers exactly the contract's closed set of kinds, so a kind added to
    /// `packages/shared` cannot be silently unhandled.
    #[test]
    fn every_contract_kind_is_registered_exactly_once() {
        let registered: Vec<&str> = HANDLERS.iter().map(|entry| entry.kind).collect();

        assert_eq!(
            registered,
            crate::household::client::INBOX_MESSAGE_KINDS.to_vec()
        );
        assert!(handler_for("settle_up").is_none());
    }

    /// The identity rule the whole story rests on: the same three facts, the same uuid — and the
    /// remove's identity is the upsert's.
    #[test]
    fn a_removes_identity_is_its_upserts() {
        let upsert = identity::household_delivered_row(SUB, SOURCE, TARGET_ASSIGNED_EXPENSE);

        assert_eq!(
            upsert,
            identity::household_delivered_row(SUB, SOURCE, TARGET_ASSIGNED_EXPENSE),
            "two computers derive one identity"
        );
        assert_ne!(
            upsert,
            identity::household_delivered_row(OTHER, SOURCE, TARGET_ASSIGNED_EXPENSE),
            "the same personal row delivered by two members is two household rows"
        );
        assert_ne!(
            upsert,
            identity::household_delivered_row(SUB, SOURCE, TARGET_MOVED_BUNDLE),
            "an assignment and a move of one row are different things"
        );
    }
}

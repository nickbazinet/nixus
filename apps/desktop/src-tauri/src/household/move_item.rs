//! "Move to household…": the two-phase move of an account, a liability or an asset, with its
//! history (HD-8, FR-29..FR-32, UX-DR21, Story 39.4).
//!
//! TWO PHASES, AND THE ORDER IS THE WHOLE SAFETY ARGUMENT.
//!
//! 1. [`start`] builds the bundle from the personal rows and enqueues it, in ONE transaction with
//!    the `household_links` row that makes the personal item show `Moving…`. Nothing personal is
//!    deleted.
//! 2. [`complete_acked_moves`] runs on the publisher loop, in the personal ledger, and deletes the
//!    originals — ordinary captured deletes, restorable for 30 days — but ONLY once every chunk of
//!    that bundle has been acknowledged by the household.
//!
//! A crash, a quit or an offline week between the two leaves a TEMPORARY DUPLICATE: the household
//! has the item and the member still has their copy. That is the one failure HD-8 accepts, because
//! the alternative ordering (delete, then deliver) can lose the only copy. Duplicate delivery and
//! a double ingest cost nothing either: every delivered row is addressed by
//! `UUIDv5(member_sub, source uuid, target kind)`, so applying the same bundle twice — or on both
//! computers — writes the same rows.
//!
//! CHUNKED, because 39.1 capped an inbox object at 4 MiB and a long history exceeds it. Every
//! chunk is an ordinary `move_bundle` carrying the same manifest (`move_id`, `chunk_index`,
//! `chunk_count`); chunk 0 also carries the item itself and the category mapping. Chunks are
//! independent and idempotent, so they may be applied in any order and a half-delivered move is a
//! half-populated household with the personal originals untouched. Phase 2 waits for ALL of them.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::db::household_links::{self as links_db, NewLink};
use crate::db::household_move::{self as move_db, ItemKind, MoveCounts, TransferPartner};
use crate::error::AppError;
use crate::household::categories::HouseholdCategory;
use crate::household::inbox;
use crate::household::outbox::{self, Message};
use crate::sync::identity;

/// The `source_kind` a move's `household_links` row carries, so a moving item cannot be confused
/// with 39.2's assigned expense.
pub const SOURCE_ACCOUNT: &str = "account";
pub const SOURCE_ASSET: &str = "asset";

/// How many children travel in one `move_bundle`.
///
/// 400 expense-sized rows frame to well under 39.1's 4 MiB cap even before zstd, which leaves the
/// bound comfortable rather than exact: an object that still came out too large would be refused
/// by `put_immutable` and retried for ever, so the margin is the point.
pub const CHUNK_CHILDREN: usize = 400;

pub fn source_kind(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Account => SOURCE_ACCOUNT,
        ItemKind::Asset => SOURCE_ASSET,
    }
}

/// One row of the review dialog's `Categories` table (mockup `15-move-review`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryMapping {
    /// The personal category's name, under `Yours`.
    pub personal_name: String,
    /// What it will be called in the household — the same name, always: the mapping is BY name.
    pub household_name: String,
    /// The household category's uuid when this computer's cache knew one.
    pub household_identity: Option<String>,
    /// `false` → the `Same name` chip; `true` → `New in <household>`.
    pub creates_category: bool,
    pub transactions: i64,
}

/// Everything mockup `15-move-review` shows, computed in the personal ledger before anything is
/// sent (FR-29, FR-30).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveReview {
    pub kind: ItemKind,
    pub item_id: i64,
    pub name: String,
    pub institution: Option<String>,
    pub item_type: String,
    pub currency: String,
    /// The caution banner's figure: the member's personal net worth goes down by exactly this.
    pub amount_cents: i64,
    pub counts: MoveCounts,
    pub categories: Vec<CategoryMapping>,
    /// FR-31's fact line, empty when there is nothing to convert.
    pub transfer_partners: Vec<TransferPartner>,
    /// 31-5's block, mirrored (AC 2): the projects this account still funds. Non-empty disables
    /// the action and is the reason shown.
    pub blocked_by_projects: Vec<String>,
    /// Already in flight (the `Moving…` chip), so the dialog does not offer it twice.
    pub already_moving: bool,
}

/// Computes the review. Pure over the connection plus this computer's last-known household
/// categories, so the dialog and the bundle cannot disagree about the mapping.
pub fn review(
    conn: &Connection,
    kind: ItemKind,
    item_id: i64,
    known_categories: &[HouseholdCategory],
) -> Result<MoveReview, AppError> {
    let facts = move_db::item_facts(conn, kind, item_id)?.ok_or_else(|| AppError::Validation {
        field: Some("item_id".to_string()),
        message: "that item no longer exists".to_string(),
    })?;
    let counts = move_db::counts(conn, kind, item_id)?;

    let mut categories = Vec::new();
    let mut transfer_partners = Vec::new();
    let mut blocked_by_projects = Vec::new();
    if kind == ItemKind::Account {
        for used in move_db::category_use(conn, item_id)? {
            let matched = match_known(known_categories, &used.name);
            categories.push(CategoryMapping {
                household_name: used.name.clone(),
                household_identity: matched.and_then(|found| found.identity.clone()),
                creates_category: matched.is_none(),
                personal_name: used.name,
                transactions: used.transactions,
            });
        }
        transfer_partners = move_db::transfer_partners(conn, item_id)?;
        if !transfer_partners.is_empty() {
            // The category every converted transfer lands in is part of the mapping the member
            // approves, so it is shown like any other (FR-31).
            let matched = match_known(known_categories, move_db::TRANSFER_CATEGORY);
            categories.push(CategoryMapping {
                personal_name: move_db::TRANSFER_CATEGORY.to_string(),
                household_name: move_db::TRANSFER_CATEGORY.to_string(),
                household_identity: matched.and_then(|found| found.identity.clone()),
                creates_category: matched.is_none(),
                transactions: transfer_partners.iter().map(|one| one.transfers).sum(),
            });
        }
        // The SAME predicate as `commands::account::delete_account`'s (31-5): two voices for one
        // invariant (`project_contributions.account_id ON DELETE RESTRICT`) must not drift.
        blocked_by_projects =
            crate::db::projects::get_project_names_funded_by_account(conn, item_id)?;
    }

    let source = move_db::source_identity(conn, kind, item_id)?;
    let already_moving = links_db::link_for(conn, source_kind(kind), &source)?.is_some();

    Ok(MoveReview {
        kind,
        item_id,
        name: facts.name,
        institution: facts.institution,
        item_type: facts.item_type,
        currency: facts.currency,
        amount_cents: facts.amount_cents,
        counts,
        categories,
        transfer_partners,
        blocked_by_projects,
        already_moving,
    })
}

/// The case-insensitive, trimmed name match the ingest and the `Same name` chip both use (39.1).
///
/// The candidates come from `household_links::budget_categories_for_cache`, which already excludes
/// an archived category and an archived group — the SAME predicate
/// `db::household_move::ensure_category` resolves by. So a retired household category reads as
/// `New in <household>` here and is CREATED there, rather than one of them silently filing the
/// moved history under a category no surface lists.
fn match_known<'a>(known: &'a [HouseholdCategory], name: &str) -> Option<&'a HouseholdCategory> {
    let needle = name.trim().to_lowercase();

    known
        .iter()
        .find(|candidate| candidate.name.trim().to_lowercase() == needle)
}

/// Who is moving the item, and from which computer (39.1's `seq` needs the install).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender<'a> {
    pub household_id: &'a str,
    pub member_sub: &'a str,
    pub install: &'a str,
}

/// What [`start`] did, for the audit entry and the `Moving…` chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub source_identity: String,
    pub chunks: usize,
    pub children: usize,
}

/// Phase 1 (AC 3): bundle, enqueue every chunk and record the `Moving…` link — all in the
/// CALLER's transaction, so a failure half way leaves neither a queued chunk nor a chip.
///
/// Nothing personal is deleted here, and that is not an omission: see the module header.
pub fn start(
    conn: &Connection,
    sender: &Sender<'_>,
    kind: ItemKind,
    item_id: i64,
    categories: &[CategoryMapping],
    now: DateTime<Utc>,
) -> Result<Started, AppError> {
    let facts = move_db::item_facts(conn, kind, item_id)?.ok_or_else(|| AppError::Validation {
        field: Some("item_id".to_string()),
        message: "that item no longer exists".to_string(),
    })?;
    let source = move_db::source_identity(conn, kind, item_id)?;

    let mut children = move_db::children(conn, kind, item_id)?;
    for child in &mut children {
        // The asset's single holding is addressed by the asset itself (one asset, one holding), so
        // it is the only child with no identity of its own.
        if child["source_uuid"].is_null() {
            child["source_uuid"] = serde_json::Value::String(source.clone());
        }
    }

    let batches: Vec<&[serde_json::Value]> = if children.is_empty() {
        vec![&[]]
    } else {
        children.chunks(CHUNK_CHILDREN).collect()
    };
    let chunk_count = batches.len();

    for (index, batch) in batches.iter().enumerate() {
        let mut body = serde_json::json!({
            "move_id": source,
            "chunk_index": index,
            "chunk_count": chunk_count,
            "children": batch,
        });
        if index == 0 {
            body["item"] = serde_json::json!({
                "kind": kind.as_str(),
                "name": facts.name,
                "institution": facts.institution,
                "item_type": facts.item_type,
                "currency": facts.currency,
                "amount_cents": facts.amount_cents,
            });
            body["categories"] =
                serde_json::to_value(categories).map_err(|error| AppError::Database {
                    message: error.to_string(),
                })?;
        }

        outbox::enqueue(
            conn,
            now,
            &Message {
                household_id: sender.household_id,
                member_sub: sender.member_sub,
                install: sender.install,
                kind: inbox::KIND_MOVE_BUNDLE,
                source_uuid: Some(&source),
                body,
            },
        )?;
    }

    // The chip. `category_name` carries the item's DISPLAY NAME rather than a category: a move
    // has no single chosen category (the mapping is per-category and travels in the bundle), and
    // the toast that confirms the move has to be able to name the item after its row is gone.
    let row_id = links_db::record(
        conn,
        &NewLink {
            household_id: sender.household_id,
            member_sub: sender.member_sub,
            source_identity: &source,
            source_kind: source_kind(kind),
            household_identity: &household_identity(sender.member_sub, &source, kind),
            category_name: &facts.name,
            category_identity: None,
        },
        &now.to_rfc3339(),
    )?;
    // AD-2: a `Natural` table's identity is bound at its insert site, so the member's two
    // computers hold ONE link for one moving item.
    let derived = identity::household_link(sender.household_id, &source);
    identity::ensure_derived(conn, "household_links", row_id, &derived)?;

    Ok(Started {
        source_identity: source,
        chunks: chunk_count,
        children: children.len(),
    })
}

/// The household row the moved item becomes, as both members' computers derive it.
fn household_identity(member_sub: &str, source: &str, kind: ItemKind) -> String {
    let derived = identity::household_delivered_row(member_sub, source, target_of(kind));

    uuid::Uuid::from_bytes(derived).to_string()
}

/// The `target` of the moved item itself — the third part of its household row's identity.
pub fn target_of(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Account => "moved_account",
        ItemKind::Asset => "moved_asset",
    }
}

/// A move whose originals have just been deleted, for the toast (AC 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedMove {
    pub name: String,
    pub source_kind: String,
}

/// Why a fully delivered move cannot finish its second phase, carried to the `Moving…` chip so the
/// member can act on it (review finding 2).
///
/// The ONE case: `project_contributions.account_id` is `ON DELETE RESTRICT` (31-5), and a
/// contribution added AFTER the bundle was built makes the personal delete fail. Retrying silently
/// for ever would leave a permanent `Moving…` chip over a permanent duplicate with nothing on
/// screen saying why, so the reason is published and the loop keeps re-checking: deleting the
/// contribution unblocks the move on the next cycle with no further action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedMove {
    pub source_identity: String,
    pub projects: Vec<String>,
}

/// Which fully-acked moves are parked, by `source_identity`.
///
/// Recomputed from the ledger on every call rather than stored: the block is a fact about the
/// account's contributions right now, and a stored flag would outlive the contribution that caused
/// it.
pub fn blocked_moves(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
) -> Result<Vec<BlockedMove>, AppError> {
    let mut blocked = Vec::new();
    for (link, kind) in moving_links(conn, household_id, member_sub)? {
        if kind != ItemKind::Account {
            continue;
        }
        let Some(item_id) = item_row_id(conn, kind, &link.source_identity)? else {
            continue;
        };
        let projects = crate::db::projects::get_project_names_funded_by_account(conn, item_id)?;
        if !projects.is_empty() {
            blocked.push(BlockedMove {
                source_identity: link.source_identity,
                projects,
            });
        }
    }

    Ok(blocked)
}

/// This member's in-flight links of either movable kind, with the kind parsed.
fn moving_links(
    conn: &Connection,
    household_id: &str,
    member_sub: &str,
) -> Result<Vec<(links_db::KindedLink, ItemKind)>, AppError> {
    let mut found = Vec::new();
    for link in links_db::links_of_kinds(conn, &[SOURCE_ACCOUNT, SOURCE_ASSET])? {
        if link.household_id != household_id || link.member_sub != member_sub {
            continue;
        }
        if let Some(kind) = ItemKind::parse(&link.source_kind) {
            found.push((link, kind));
        }
    }

    Ok(found)
}

fn item_row_id(
    conn: &Connection,
    kind: ItemKind,
    source_identity: &str,
) -> Result<Option<i64>, AppError> {
    crate::db::sync_identity::row_id_for(conn, kind.table(), &parse_uuid(source_identity)?)
}

/// Whether this personal item has a move in flight, for the guards that must refuse to attach new
/// money to it (review finding 2).
pub fn is_moving(conn: &Connection, kind: ItemKind, item_id: i64) -> Result<bool, AppError> {
    let source = move_db::source_identity(conn, kind, item_id)?;

    Ok(links_db::link_for(conn, source_kind(kind), &source)?.is_some())
}

/// Phase 2 (AC 4): for every move whose EVERY chunk has been acknowledged, delete the personal
/// originals and drop the chip — one transaction per move.
///
/// Runs on the publisher loop, in the personal ledger, guarded on the open dataset by the caller.
/// A move with one chunk still unacknowledged is left exactly as it is; so is one whose item has
/// already gone (the other computer got there first), which only drops the link.
pub fn complete_acked_moves(
    dataset: &crate::db::ActiveDataset,
    household_id: &str,
    member_sub: &str,
) -> Result<Vec<CompletedMove>, AppError> {
    let conn = dataset.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let mut completed = Vec::new();
    for (link, kind) in moving_links(conn, household_id, member_sub)? {
        let (chunks, acked) = move_db::chunk_acks(
            conn,
            household_id,
            member_sub,
            inbox::KIND_MOVE_BUNDLE,
            &link.source_identity,
        )?;
        // Nothing acked and nothing queued would mean a link with no bundle, which `start`'s one
        // transaction makes impossible — but reading it as "finished" would delete the originals
        // of a move that was never delivered, so it is explicitly not that.
        if chunks == 0 || acked < chunks {
            continue;
        }

        let item_id = item_row_id(conn, kind, &link.source_identity)?;

        // 31-5's block, RE-CHECKED here and not only in the dialog: a contribution added while the
        // bundle was in flight makes the delete below fail (`ON DELETE RESTRICT`), and a silent
        // retry would park the item under `Moving…` for ever with nothing saying why. The link is
        // kept deliberately — the chip stays, now carrying the reason (`blocked_moves`) — and the
        // next cycle completes the move by itself once the contribution is gone.
        if let Some(item_id) = item_id {
            if kind == ItemKind::Account
                && !crate::db::projects::get_project_names_funded_by_account(conn, item_id)?
                    .is_empty()
            {
                continue;
            }
        }

        let name = link.category_name.clone();
        dataset.write(|tx| {
            if let Some(item_id) = item_id {
                move_db::delete_moved_item(tx, kind, item_id)?;
            }
            links_db::drop_link(tx, &link.source_kind, &link.source_identity)?;

            Ok(())
        })?;

        // The item left the ledger, so today's personal net worth is no longer what the last
        // snapshot says — the same call `commands::account::delete_account` makes after a delete,
        // and the figure the dialog's caution banner promised would drop.
        if let Err(error) = crate::commands::net_worth::record_snapshot(dataset) {
            tracing::error!("failed to record a snapshot after a move: {error}");
        }

        completed.push(CompletedMove {
            name,
            source_kind: link.source_kind,
        });
    }

    Ok(completed)
}

fn parse_uuid(hyphenated: &str) -> Result<crate::db::sync_identity::RowUuid, AppError> {
    let parsed = uuid::Uuid::parse_str(hyphenated).map_err(|_| AppError::Validation {
        field: Some("source_identity".to_string()),
        message: "that item's identity is unreadable".to_string(),
    })?;

    Ok(*parsed.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::household_delivery as delivery_db;
    use crate::db::test_dataset::migrated_dataset;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const INSTALL: &str = "aaaaaaaabbbbbbbb";

    fn sender() -> Sender<'static> {
        Sender {
            household_id: HID,
            member_sub: SUB,
            install: INSTALL,
        }
    }

    struct Ledger {
        _dir: tempfile::TempDir,
        conn: Connection,
    }

    impl Ledger {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().expect("temp dir");
            let conn = migrated_dataset(&dir.path().join("nixus.db"));
            conn.execute(
                "INSERT INTO budget_groups (name, sort_order) VALUES ('Food', 0)",
                [],
            )
            .expect("the group inserts");
            for name in ["Groceries", "Chien"] {
                conn.execute(
                    "INSERT INTO budget_categories (group_id, name, target_cents) \
                     VALUES (1, ?1, 0)",
                    [name],
                )
                .expect("the category inserts");
            }

            Self { _dir: dir, conn }
        }

        fn account(&self, name: &str, cents: i64) -> i64 {
            self.conn
                .execute(
                    "INSERT INTO accounts (name, institution, account_type, currency, \
                     balance_cents) VALUES (?1, 'Desjardins', 'chequing', 'CAD', ?2)",
                    rusqlite::params![name, cents],
                )
                .expect("the account inserts");

            self.conn.last_insert_rowid()
        }

        fn expense(&self, account_id: i64, category_id: i64, merchant: &str) {
            self.conn
                .execute(
                    "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, \
                     account_id) VALUES (?1, 1_000, ?2, '2026-11-02', ?3)",
                    rusqlite::params![merchant, category_id, account_id],
                )
                .expect("the expense inserts");
        }

        fn queued(&self) -> Vec<(String, serde_json::Value)> {
            delivery_db::unsent(&self.conn, HID, SUB)
                .expect("the queue reads")
                .into_iter()
                .map(|row| {
                    let message = inbox::decode(&row.object).expect("it decodes");
                    (message.kind, message.body)
                })
                .collect()
        }
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).expect("a valid instant")
    }

    fn known() -> Vec<HouseholdCategory> {
        vec![HouseholdCategory {
            name: "Groceries".to_string(),
            group_name: "Food".to_string(),
            identity: Some("11111111-2222-3333-4444-555555555555".to_string()),
        }]
    }

    /// AC 1: the review carries the counts, the mapping with its two chips, the caution figure and
    /// the transfer-conversion fact.
    #[test]
    fn the_review_maps_categories_by_name_and_states_the_net_worth_drop() {
        let ledger = Ledger::new();
        let id = ledger.account("Compte conjoint", 684_217);
        ledger.expense(id, 1, "IGA");
        ledger.expense(id, 2, "Mondou");
        let staying = ledger.account("Main Chequing", 100_000);
        ledger
            .conn
            .execute(
                "INSERT INTO account_transfers (from_account_id, to_account_id, amount_cents, \
                 date) VALUES (?1, ?2, 20_000, '2026-11-20')",
                rusqlite::params![staying, id],
            )
            .expect("the transfer inserts");

        let review = review(&ledger.conn, ItemKind::Account, id, &known()).expect("it reviews");

        assert_eq!(review.amount_cents, 684_217, "the caution banner's figure");
        assert_eq!(review.counts.transactions, 2);
        let chips: Vec<(&str, bool)> = review
            .categories
            .iter()
            .map(|row| (row.personal_name.as_str(), row.creates_category))
            .collect();
        assert_eq!(
            chips,
            vec![("Chien", true), ("Groceries", false), ("Transfers", true)],
            "a known name is `Same name`, an unknown one is `New in <household>`"
        );
        assert_eq!(review.transfer_partners.len(), 1, "FR-31's fact line");
        assert!(review.blocked_by_projects.is_empty());
        assert!(!review.already_moving);
    }

    /// AC 2: an account that funds a project reports the reason, exactly like 31-5's delete block.
    #[test]
    fn an_account_that_funds_a_project_reports_the_block() {
        let ledger = Ledger::new();
        let id = ledger.account("Compte conjoint", 684_217);
        ledger
            .conn
            .execute(
                "INSERT INTO projects (name, target_cents, target_date, priority) \
                 VALUES ('Roof', 1_000_000, '2027-06-01', 1)",
                [],
            )
            .expect("the project inserts");
        ledger
            .conn
            .execute(
                "INSERT INTO project_contributions (project_id, account_id, amount_cents, date, \
                 source) VALUES (1, ?1, 50_000, '2026-11-01', 'manual')",
                [id],
            )
            .expect("the contribution inserts");

        let review = review(&ledger.conn, ItemKind::Account, id, &known()).expect("it reviews");

        assert_eq!(review.blocked_by_projects, vec!["Roof".to_string()]);
    }

    /// AC 3: one transaction leaves the chunked bundle AND the `Moving…` link, and nothing
    /// personal is deleted yet.
    #[test]
    fn starting_a_move_queues_the_bundle_and_shows_moving_without_deleting_anything() {
        let ledger = Ledger::new();
        let id = ledger.account("Compte conjoint", 684_217);
        ledger.expense(id, 1, "IGA");

        let review = review(&ledger.conn, ItemKind::Account, id, &known()).expect("it reviews");
        let started = start(
            &ledger.conn,
            &sender(),
            ItemKind::Account,
            id,
            &review.categories,
            at(1_000),
        )
        .expect("it starts");

        assert_eq!(started.chunks, 1);
        let queued = ledger.queued();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].0, inbox::KIND_MOVE_BUNDLE);
        assert_eq!(queued[0].1["item"]["name"], "Compte conjoint");
        assert_eq!(queued[0].1["chunk_count"], 1);
        assert_eq!(queued[0].1["children"][0]["kind"], "expense");
        assert!(queued[0].1["children"][0]["source_uuid"].is_string());
        assert!(
            !queued[0].1["categories"]
                .as_array()
                .expect("an array")
                .is_empty(),
            "the mapping is computed at move time and carried in the bundle (HD-8)"
        );

        assert!(
            review2(&ledger).already_moving,
            "the personal row shows the Moving… chip"
        );
        assert_eq!(
            ledger
                .conn
                .query_row::<i64, _, _>(
                    "SELECT COUNT(*) FROM accounts WHERE id = ?1",
                    [id],
                    |row| row.get(0)
                )
                .expect("it counts"),
            1,
            "phase 1 deletes NOTHING"
        );
    }

    /// REVIEW FINDING 2's guard predicate: the one question
    /// `commands::projects::refuse_while_moving` asks before letting new money be set aside in an
    /// account — so an earmark cannot be attached to an item whose move is already in flight.
    #[test]
    fn an_item_is_only_moving_once_its_bundle_is_queued() {
        let ledger = Ledger::new();
        let id = ledger.account("Compte conjoint", 684_217);

        assert!(!is_moving(&ledger.conn, ItemKind::Account, id).expect("it answers"));

        start(
            &ledger.conn,
            &sender(),
            ItemKind::Account,
            id,
            &[],
            at(1_000),
        )
        .expect("it starts");

        assert!(is_moving(&ledger.conn, ItemKind::Account, id).expect("it answers"));
        assert!(
            !is_moving(&ledger.conn, ItemKind::Asset, id).expect("it answers"),
            "the kind is part of the question: an asset with the same row id is not moving"
        );
    }

    fn review2(ledger: &Ledger) -> MoveReview {
        let id: i64 = ledger
            .conn
            .query_row("SELECT id FROM accounts ORDER BY id LIMIT 1", [], |row| {
                row.get(0)
            })
            .expect("an account");

        review(&ledger.conn, ItemKind::Account, id, &known()).expect("it reviews")
    }

    /// A history too long for one 4 MiB object is split, and EVERY chunk carries the manifest.
    #[test]
    fn a_long_history_is_split_into_chunks_that_all_name_the_same_move() {
        let ledger = Ledger::new();
        let id = ledger.account("Compte conjoint", 684_217);
        for index in 0..(CHUNK_CHILDREN + 5) {
            ledger.expense(id, 1, &format!("IGA #{index}"));
        }

        let started = start(
            &ledger.conn,
            &sender(),
            ItemKind::Account,
            id,
            &[],
            at(1_000),
        )
        .expect("it starts");

        assert_eq!(started.chunks, 2);
        let queued = ledger.queued();
        assert_eq!(queued.len(), 2);
        assert!(
            queued
                .iter()
                .all(|(_, body)| body["move_id"] == queued[0].1["move_id"]
                    && body["chunk_count"] == 2),
            "every chunk names the same move and the same count"
        );
        assert!(
            queued[1].1["item"].is_null(),
            "only chunk 0 carries the item and the mapping"
        );
        assert_eq!(
            queued[0].1["children"].as_array().expect("an array").len()
                + queued[1].1["children"].as_array().expect("an array").len(),
            CHUNK_CHILDREN + 5
        );
    }
}

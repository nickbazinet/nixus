//! "Move to household…" over IPC (FR-29..FR-32, Story 39.4).
//!
//! Three questions and one action, all local: what would the move look like (the review dialog),
//! which items are in flight (the `Moving…` chip), which moves just finished (the toast), and
//! "do it". Nothing here reaches the network — the bundle is queued and leaves when the computer
//! next can (39.1) — so a member can move an account while offline.
//!
//! WHO MAY: an `active` member in their PERSONAL view, exactly as 39.2's assignment. The household
//! view is refused first (moving a household item into the household is not a thing), `grace` is
//! `household_read_only` because HD-9's session could never publish the bundle, and a member with
//! no household gets `household_unsupported_operation`.

use tauri::{AppHandle, State};

use crate::db::household_move::ItemKind;
use crate::db::{audit as audit_db, DbState};
use crate::error::AppError;
use crate::household::move_item::{self, CompletedMove, MoveReview, Sender};

/// Everything mockup `15-move-review` needs, for one item (AC 1, AC 2).
///
/// The category mapping is computed against this computer's last-known household categories
/// (39.2's cache): the dialog opens in the PERSONAL view and one dataset is open at a time, so
/// "last known" is the honest answer. A stale cache costs a `New in <household>` chip for a
/// category that turns out to exist, and the ingest's case-insensitive match then reuses it —
/// never a duplicate.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_move_review(
    app: AppHandle,
    state: State<'_, DbState>,
    item_kind: String,
    item_id: i64,
) -> Result<MoveReview, AppError> {
    let kind = parse_kind(&item_kind)?;
    let member = active_member(&app).await?;
    let root = crate::datasets::global_root(&app)?;
    let known = crate::household::categories::load(&root, &member.household_id);

    let active = lock(&state)?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    move_item::review(conn, kind, item_id, &known)
}

/// Confirmation (AC 3): the bundle and the `Moving…` link, in ONE transaction. Nothing personal is
/// deleted here — that is phase 2, after the household's ack (HD-8).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_move_item(
    app: AppHandle,
    state: State<'_, DbState>,
    item_kind: String,
    item_id: i64,
) -> Result<usize, AppError> {
    let kind = parse_kind(&item_kind)?;
    let member = active_member(&app).await?;
    let root = crate::datasets::global_root(&app)?;
    let known = crate::household::categories::load(&root, &member.household_id);
    let now = chrono::Utc::now();

    let active = lock(&state)?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
    let install = crate::sync::state::ensure_install_on(conn)?.install_id;

    // The review is recomputed here rather than taken from the caller: the block and the mapping
    // are facts about the ledger, and a dialog that was open while a project contribution was
    // added must not be able to talk the backend past 31-5's guard.
    let review = move_item::review(conn, kind, item_id, &known)?;
    if !review.blocked_by_projects.is_empty() {
        return Err(AppError::Validation {
            field: Some("item_id".to_string()),
            message: format!(
                "This account still holds money set aside for: {}. Delete those contributions first.",
                review.blocked_by_projects.join(", ")
            ),
        });
    }
    if review.already_moving {
        return Ok(0);
    }

    let started = active.write(|tx| {
        move_item::start(
            tx,
            &Sender {
                household_id: &member.household_id,
                member_sub: &member.member_sub,
                install: &install,
            },
            kind,
            item_id,
            &review.categories,
            now,
        )
    })?;

    audit_db::record(
        &active,
        kind.as_str(),
        item_id,
        "household_move",
        None,
        Some(&review.name),
    );

    Ok(started.chunks)
}

/// The items of this ledger that are in flight, as `(kind, local id)` pairs for the chip.
#[tauri::command(rename_all = "snake_case")]
pub fn household_moving_items(state: State<DbState>) -> Result<Vec<MovingItem>, AppError> {
    let active = lock(&state)?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let mut moving = Vec::new();
    for link in crate::db::household_links::links_of_kinds(
        conn,
        &[move_item::SOURCE_ACCOUNT, move_item::SOURCE_ASSET],
    )? {
        let Some(kind) = ItemKind::parse(&link.source_kind) else {
            continue;
        };
        let Ok(uuid) = uuid::Uuid::parse_str(&link.source_identity) else {
            continue;
        };
        if let Some(item_id) =
            crate::db::sync_identity::row_id_for(conn, kind.table(), uuid.as_bytes())?
        {
            // The move is delivered but parked by 31-5's block (a contribution added after the
            // bundle was built). Published so the chip can say so instead of spinning for ever;
            // the publisher's next cycle finishes the move by itself once it is unblocked.
            let blocked_by_projects = if kind == ItemKind::Account {
                crate::db::projects::get_project_names_funded_by_account(conn, item_id)?
            } else {
                Vec::new()
            };
            moving.push(MovingItem {
                item_kind: link.source_kind,
                item_id,
                name: link.category_name,
                blocked_by_projects,
            });
        }
    }

    Ok(moving)
}

/// One personal item that is being moved, for the `Moving…` chip.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MovingItem {
    pub item_kind: String,
    pub item_id: i64,
    pub name: String,
    /// Non-empty => the bundle is delivered but the originals cannot go yet, and this is why.
    pub blocked_by_projects: Vec<String>,
}

/// The moves whose originals were deleted since the last call, for the toast (AC 4).
///
/// Draining, not polling a flag: the toast is shown once, and a second surface asking is told
/// nothing rather than being given the same move again.
#[tauri::command(rename_all = "snake_case")]
pub fn household_completed_moves() -> Result<Vec<CompletedMove>, AppError> {
    Ok(crate::household::publisher::drain_completed_moves())
}

fn parse_kind(raw: &str) -> Result<ItemKind, AppError> {
    ItemKind::parse(raw).ok_or_else(|| AppError::Validation {
        field: Some("item_kind".to_string()),
        message: "an item is either an account or an asset".to_string(),
    })
}

fn lock<'a>(
    state: &'a State<'_, DbState>,
) -> Result<std::sync::MutexGuard<'a, crate::db::ActiveDataset>, AppError> {
    state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })
}

async fn member(app: &AppHandle) -> Option<crate::household::state::HouseholdState> {
    let root = crate::datasets::global_root(app).ok()?;
    let subject = crate::commands::auth::current_subject().await.ok()?;

    crate::household::state::load(&root, &subject)
}

async fn active_member(
    app: &AppHandle,
) -> Result<crate::household::state::HouseholdState, AppError> {
    crate::commands::household::refuse_on_active_household(app, "move an item to the household")?;

    let Some(state) = member(app).await else {
        return Err(crate::commands::household::unsupported_operation(
            "move an item to a household you are not in",
        ));
    };
    if state.status != "active" {
        return Err(AppError::Household {
            code: crate::db::HOUSEHOLD_READ_ONLY_CODE.to_string(),
            message: "This household is read-only right now.".to_string(),
            recoverable: false,
        });
    }

    Ok(state)
}

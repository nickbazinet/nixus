//! FR-33 / UX-DR22 on the surface: "Is this the same account you track personally?"
//! (mockup `16-duplicate`, Story 39.5).
//!
//! Three commands, and the split between them is the AD-6 constraint made visible:
//!
//! - `household_cache_personal_accounts` runs while the member's OWN ledger is still open — the
//!   swap calls it before `select_dataset`, the mirror of 38.5's glance — because the household
//!   view can never read the personal accounts it has to compare against.
//! - `household_duplicate_prompts` answers in household view from that cache plus the open
//!   household ledger's own accounts and roster attribution, with no network call at all.
//! - `household_resolve_duplicate` writes the member's answer down. Carrying a `Yes` out needs the
//!   PERSONAL dataset, so it happens on the next personal activation
//!   (`household::duplicates::apply_pending`, on the publisher loop).
//!
//! The matching itself lives in `household::duplicates` and is tested there: a second opinion
//! about what makes two accounts "the same" is the one thing this feature cannot afford.

use tauri::{AppHandle, Manager, State};

use crate::datasets;
use crate::db::{account as account_db, sync_identity, sync_roster, DbState};
use crate::error::AppError;
use crate::household::{duplicates, state as household_state};

/// What the callout needs, plus the blocks a previous apply ran into.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DuplicateState {
    pub prompts: Vec<duplicates::DuplicatePrompt>,
    /// A `Yes` whose delete 31-5's project guard refused, with its own message. The decision is
    /// still pending, so clearing the contributions is all the member has to do.
    pub blocked: Vec<BlockedRemoval>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BlockedRemoval {
    pub personal_name: String,
    pub reason: String,
}

/// The member whose household this computer knows about, and that household.
async fn membership(app: &AppHandle) -> Option<(String, household_state::HouseholdState)> {
    let root = datasets::global_root(app).ok()?;
    let subject = crate::commands::auth::current_subject().await.ok()?;
    let known = household_state::load(&root, &subject)?;

    Some((subject, known))
}

/// Writes down the personal accounts a moved-in household account could be a duplicate of.
///
/// A no-op unless the open dataset is this member's OWN cloud-linked profile — so the swap may
/// call it unconditionally, exactly like `household_cache_summary`, and the "is there anything to
/// take?" decision stays in Rust. Answers whether it took anything.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_cache_personal_accounts(app: AppHandle) -> Result<bool, AppError> {
    let Some((subject, known)) = membership(&app).await else {
        return Ok(false);
    };
    if !known.may_open() {
        return Ok(false);
    }

    let state = app.state::<DbState>();
    let active_id = datasets::active_dataset_id(&state)?;
    let entry =
        crate::commands::datasets::find_registered(datasets::load_registry(&app)?, &active_id)?;
    // The member's OWN personal profile and no other: another person's ledger on a shared computer
    // must never be cached under this subject, and the household's own accounts are the other side
    // of the comparison rather than candidates for it.
    if entry.kind.household_id().is_some() || entry.cognito_sub.as_deref() != Some(subject.as_str())
    {
        return Ok(false);
    }

    let accounts = {
        let active = state.0.lock().map_err(|error| AppError::Database {
            message: error.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

        let mut cached = Vec::new();
        for account in account_db::get_all_accounts(conn)? {
            // An account with no identity yet has never been captured, so no decision could name
            // it on the member's other computer: skipped rather than cached under its rowid.
            let Some(uuid) = sync_identity::lookup(conn, "accounts", account.id)? else {
                continue;
            };
            cached.push(duplicates::PersonalAccount {
                uuid: uuid::Uuid::from_bytes(uuid).to_string(),
                name: account.name,
                institution: account.institution,
                account_type: account.account_type,
                balance_cents: account.balance_cents,
                currency: account.currency,
            });
        }

        cached
    };

    duplicates::record_candidates(
        &datasets::global_root(&app)?,
        &subject,
        &known.household_id,
        &chrono::Utc::now().to_rfc3339(),
        accounts,
    )?;

    Ok(true)
}

/// The callouts to draw on household Accounts, and nothing outside household view.
///
/// Every input is local: the cached personal side, the open household ledger's `accounts`, and
/// 36.11's roster attribution (the same map that draws "Moved in by <Name>"), narrowed to rows the
/// OTHER member wrote. An account this member moved in themselves is not a duplicate of their own
/// ledger — the move already deleted the original.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_duplicate_prompts(
    app: AppHandle,
    state: State<'_, DbState>,
) -> Result<DuplicateState, AppError> {
    let empty = DuplicateState {
        prompts: Vec::new(),
        blocked: Vec::new(),
    };

    let Some((subject, known)) = membership(&app).await else {
        return Ok(empty);
    };
    let Some(household_dataset_id) = known.dataset_id.clone() else {
        return Ok(empty);
    };
    if datasets::active_dataset_id(&state).ok().as_deref() != Some(household_dataset_id.as_str()) {
        return Ok(empty);
    }
    let Some(cache) = duplicates::load(&datasets::global_root(&app)?, &subject) else {
        return Ok(empty);
    };

    let blocked = cache
        .decisions
        .iter()
        .filter_map(|decision| {
            decision
                .blocked_reason
                .as_ref()
                .map(|reason| BlockedRemoval {
                    personal_name: decision.personal_name.clone(),
                    reason: reason.clone(),
                })
        })
        .collect();

    let (accounts, attribution) = {
        let active = state.0.lock().map_err(|error| AppError::Database {
            message: error.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

        let mut accounts = Vec::new();
        for account in account_db::get_all_accounts(conn)? {
            let Some(uuid) = sync_identity::lookup(conn, "accounts", account.id)? else {
                continue;
            };
            accounts.push(duplicates::HouseholdAccount {
                id: account.id,
                identity: uuid::Uuid::from_bytes(uuid).to_string(),
                name: account.name,
                institution: account.institution,
                account_type: account.account_type,
                balance_cents: account.balance_cents,
            });
        }

        (accounts, sync_roster::row_attribution(conn, "accounts")?)
    };

    let moved_by = |row_id: i64| -> Option<String> {
        attribution
            .iter()
            .find(|row| row.row_id == row_id)
            .and_then(|row| row.member_sub.clone())
            .filter(|member_sub| member_sub != &subject)
    };

    Ok(DuplicateState {
        prompts: duplicates::prompts(&cache, &accounts, &moved_by),
        blocked,
    })
}

/// Records the member's answer about one pair.
///
/// It only writes the answer down: the personal account cannot be touched from here (the household
/// dataset is the open one), so a `Yes` is carried out on the next personal activation. "No" is
/// permanent for the pair and "Decide later" lasts for this launch — the difference is entirely in
/// `duplicates::Decision::suppresses`.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_resolve_duplicate(
    app: AppHandle,
    household_identity: String,
    personal_identity: String,
    personal_name: String,
    verdict: String,
) -> Result<(), AppError> {
    if ![
        duplicates::VERDICT_YES,
        duplicates::VERDICT_NO,
        duplicates::VERDICT_LATER,
    ]
    .contains(&verdict.as_str())
    {
        return Err(AppError::Validation {
            message: "That is not one of the three answers.".to_string(),
            field: Some("verdict".to_string()),
        });
    }

    let Some((subject, _known)) = membership(&app).await else {
        return Ok(());
    };

    duplicates::record_decision(
        &datasets::global_root(&app)?,
        &subject,
        duplicates::Decision {
            household_identity,
            personal_identity,
            session: (verdict == duplicates::VERDICT_LATER)
                .then(|| duplicates::session_id().to_string()),
            verdict,
            personal_name,
            applied: false,
            blocked_reason: None,
        },
    )
}

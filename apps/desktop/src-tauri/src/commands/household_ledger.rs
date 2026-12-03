//! HD-6 / FR-14 on the surface: which member last changed a row of the shared ledger.
//!
//! Separate from `commands::household` (the LIFECYCLE, whose sequences carry the safety argument)
//! and from `commands::household_admin` (the service's roster and invitations) because this one
//! asks nothing of the network and nothing of a membership: it is a read of the open dataset's own
//! sync bookkeeping, and it must answer while offline.
//!
//! DISPLAY ONLY, which the shape enforces as far as a shape can: the answer carries a `member_sub`
//! and a timestamp and nothing a decision could be made from. Every member can write every roster
//! entry of their own household, so an attribution could only ever name someone already inside
//! the household — which is why it is fine for a cue and would not be fine for an authorization
//! input (HD-6).

use tauri::{AppHandle, State};
use tracing::debug;

use crate::db::household::{self as db_household, CachedContribution, HouseholdFeedEntry};
use crate::db::household_ai as db_household_ai;
use crate::db::household_delivery::{self as db_household_delivery, MemberAddedExpense};
use crate::db::sync_roster::{self, RowAttribution};
use crate::db::DbState;
use crate::error::AppError;
use crate::household::contributions;

/// The tables whose rows carry an attributed cue (FR-11's money surfaces: Accounts, Assets,
/// Transactions, Income, Recurring).
///
/// An allow-list rather than any table name the caller sends: the parameter reaches a SQL join on
/// `table_name`, and a surface asking about `sync_state` or `chat_messages` would be answering a
/// question nobody asked with bookkeeping about a private table. Unknown names answer EMPTY rather
/// than erroring — a cue is not worth a toast, and a surface that gained a table before this list
/// did should render without attribution, not break.
const ATTRIBUTED_TABLES: &[&str] = &[
    "accounts",
    "passive_assets",
    "expenses",
    "income_entries",
    "income_sources",
    "recurring_expense_templates",
    "recurring_income_templates",
    "recurring_transfer_templates",
    // Story 40.2 / FR-11: the "Last added <Name> · $X · <date>" row of a shared savings project.
    // The CONTRIBUTION is the row a member writes — a project card's own fields say what the goal
    // is, not who put money toward it — so the cue is drawn from this table and never from
    // `projects`.
    "project_contributions",
];

/// Every row of `table` the open dataset can attribute to a member, newest field state first.
///
/// One call per TABLE rather than per row: a surface renders a list, so a per-row command would be
/// one IPC round trip per account. The answer is empty in a personal dataset by construction —
/// nothing records a roster attribution there (`SyncScope::roster_entry` carries no `member_sub`
/// in account scope), so the caller needs no scope argument and cannot be told the wrong thing by
/// passing one.
#[tauri::command(rename_all = "snake_case")]
pub fn household_row_attribution(
    state: State<DbState>,
    table: String,
) -> Result<Vec<RowAttribution>, AppError> {
    if !ATTRIBUTED_TABLES.contains(&table.as_str()) {
        return Ok(Vec::new());
    }

    let active = state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    sync_roster::row_attribution(conn, &table)
}

/// The cache, plus which member THIS computer is.
///
/// `member_sub` is what separates "Shared by you" from "Shared by <Name>", and it is answered here
/// rather than derived on the surface from the roster for one reason: the roster is a NETWORK read
/// and this surface has to be right offline. It is read from the open dataset's own registry entry
/// — the member the household dataset belongs to — which is the same fact `sync::household_host`
/// brokers with. `None` only when the open ledger is not a household one, where the cache is empty
/// anyway. Display NAMES still come from the roster: this command names nobody.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HouseholdContributions {
    pub member_sub: Option<String>,
    pub items: Vec<CachedContribution>,
}

/// Every shared item this computer has cached, labelled with the member who shares it (FR-18).
///
/// A LOCAL read of `household_contribution_cache`, so the household view renders offline with each
/// item's honest `as_of` age.
#[tauri::command(rename_all = "snake_case")]
pub fn household_contributions(
    app: AppHandle,
    state: State<DbState>,
) -> Result<HouseholdContributions, AppError> {
    let member_sub = active_member_sub(&app, &state)?;
    let active = state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    Ok(HouseholdContributions {
        member_sub,
        items: db_household::cached_contributions(conn)?,
    })
}

/// Fetches every member's published projection, caches it, purges departed members, and answers
/// the cache (FR-18, FR-20, HD-8).
///
/// Called when the household view opens and after each household sync cycle. The cycle only runs
/// while that view is open (FR-36), so the surface's own refresh IS the per-cycle refresh; driving
/// it from the surface keeps the fetch out of the sync actor, whose cycle has no business brokering
/// a second kind of request.
///
/// It NEVER fails because of the network. The member list comes from the service (HD-4 is the
/// authority on who is a member) and the objects from the brokered store; if either is unreachable
/// the cache is answered untouched, which is the offline acceptance criterion rather than a
/// degradation. Only a local database failure is an error, because then there is no answer at all.
///
/// Guarded on the HOUSEHOLD dataset being the open one: the cache belongs to the household file,
/// and a refresh while the personal ledger is open would write another dataset's rows into it.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_contributions_refresh(
    app: AppHandle,
    state: State<'_, DbState>,
) -> Result<HouseholdContributions, AppError> {
    let Some(household_id) = active_household_id(&app, &state)? else {
        return household_contributions(app, state);
    };

    let Some(members) = live_members().await else {
        return household_contributions(app, state);
    };
    let member_subs: Vec<String> = members.iter().map(|(sub, _)| sub.clone()).collect();
    // Story 40.3 / FR-44: the only names the assistant may use. Recorded from the same `GET /me`
    // answer the purge takes its member list from, because that is the one place a display name is
    // known, and the household view has to be able to name a member offline.
    let member_names: std::collections::BTreeMap<String, String> = members
        .into_iter()
        .filter(|(_, name)| !name.trim().is_empty())
        .collect();

    let source =
        match crate::sync::household_host::brokered_projection_source(&app, &household_id).await {
            Ok(source) => source,
            // A fixed label, and nothing the surface is told: the member sees the cache they have and
            // the household's own status, which is where a credential problem is reported (AD-16).
            Err(reason) => {
                debug!("the household contributions were not refreshed ({reason})");
                return household_contributions(app, state);
            }
        };

    let answers = contributions::fetch(&source, &member_subs).await;
    let fetched_at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let active = state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })?;
    // `write_uncaptured` and not `write`, deliberately: the table is `LocalOnly` in both scopes so
    // there is nothing to capture, and a `grace` member's household dataset is read-only (HD-9)
    // yet must still cache what it is still allowed to read.
    let stored = active.write_uncaptured(|conn| {
        db_household_ai::record_member_names(conn, &member_names)?;
        contributions::store(conn, &answers, &member_subs, &fetched_at)
    })?;
    debug!(
        "the household contributions were refreshed ({} members, {} items, {} purged, {} unreadable)",
        stored.members, stored.items, stored.purged, stored.unreadable
    );

    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
    let items = db_household::cached_contributions(conn)?;
    drop(active);

    Ok(HouseholdContributions {
        member_sub: active_member_sub(&app, &state)?,
        items,
    })
}

/// What each member added to the household budget from their own card (Story 39.3, FR-24).
///
/// `member_sub` is which member THIS computer is — the same offline registry read
/// `household_contributions` uses, and for the same reason: "From you" must be right with no
/// network. Display NAMES still come from the roster (`household_me`); this command names nobody.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MemberAddedSpending {
    pub member_sub: Option<String>,
    pub items: Vec<MemberAddedExpense>,
}

/// Every household expense a member added from a personal card, with who added it.
///
/// A LOCAL read of the open dataset's `expenses.from_member_sub` (written by 39.1's ingest), so
/// the household budget separates joint spending from member-added spending offline. A personal
/// dataset answers an empty list by construction — nothing there ever writes that column.
#[tauri::command(rename_all = "snake_case")]
pub fn household_member_added_expenses(
    app: AppHandle,
    state: State<DbState>,
) -> Result<MemberAddedSpending, AppError> {
    let member_sub = active_member_sub(&app, &state)?;
    let active = state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    Ok(MemberAddedSpending {
        member_sub,
        items: db_household_delivery::member_added_expenses(conn)?,
    })
}

/// The household id of the OPEN dataset, or `None` when the open ledger is a personal one.
fn active_household_id(
    app: &AppHandle,
    state: &State<'_, DbState>,
) -> Result<Option<String>, AppError> {
    let active_id = crate::datasets::active_dataset_id(state)?;
    let entry = crate::commands::datasets::find_registered(
        crate::datasets::load_registry(app)?,
        &active_id,
    )?;

    Ok(entry.kind.household_id().map(str::to_string))
}

/// Household Today's "What changed since you last looked" (FR-14, UX-DR13, mockup `01-hh-today`).
///
/// `since` is the mark this computer wrote when it last LEFT household view, which is also what
/// the empty state's "Nothing new since <time>" renders; `None` is a first visit and the feed then
/// carries the ten most recent partner changes rather than nothing. `my_sub` is answered so the
/// surface can state whose glance this is without a second call.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HouseholdTodayFeed {
    pub since: Option<String>,
    pub my_sub: Option<String>,
    pub entries: Vec<HouseholdFeedEntry>,
}

/// The feed, read entirely from the OPEN household dataset's own sync bookkeeping.
///
/// Empty outside household view, where there is no member to compare against and no shared rows to
/// describe — so the surface may ask unconditionally and the "is this the household?" decision
/// stays in one place.
#[tauri::command(rename_all = "snake_case")]
pub fn household_today_feed(
    app: AppHandle,
    state: State<DbState>,
) -> Result<HouseholdTodayFeed, AppError> {
    let my_sub = active_member_sub(&app, &state)?;
    let Some(subject) = my_sub.clone() else {
        return Ok(HouseholdTodayFeed {
            since: None,
            my_sub: None,
            entries: Vec::new(),
        });
    };

    let active = state.0.lock().map_err(|error| AppError::Database {
        message: error.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let since = db_household::last_viewed_at(conn);
    let entries =
        db_household::household_feed(conn, since.as_deref(), &subject, db_household::FEED_LIMIT)?;

    Ok(HouseholdTodayFeed {
        since,
        my_sub,
        entries,
    })
}

/// The member the OPEN dataset belongs to: a local registry read, so it answers offline.
fn active_member_sub(
    app: &AppHandle,
    state: &State<'_, DbState>,
) -> Result<Option<String>, AppError> {
    let active_id = crate::datasets::active_dataset_id(state)?;
    let entry = crate::commands::datasets::find_registered(
        crate::datasets::load_registry(app)?,
        &active_id,
    )?;

    Ok(entry
        .kind
        .household_id()
        .is_some()
        .then_some(entry.cognito_sub)
        .flatten())
}

/// Who is in the household right now, from `GET /v1/household/me`, or `None` when this computer
/// cannot ask.
///
/// A `removed` member is not in the list, which is what makes their cached rows purgeable: HD-9's
/// removal deletes their `members/<sub>/*` objects, so keeping their balances on screen would show
/// a number nothing can ever update again.
async fn live_members() -> Option<Vec<(String, String)>> {
    let subject = crate::commands::household::signed_in_subject().await.ok()?;
    let me = crate::household::client::get_me(&subject).await.ok()?;
    let membership = me.membership?;

    let members: Vec<(String, String)> = membership
        .members
        .into_iter()
        .filter(|member| member.status != "removed")
        .map(|member| (member.member_sub, member.display_name))
        .collect();

    (!members.is_empty()).then_some(members)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_attributed_table_is_a_money_surface_fr_11_names() {
        // The guard that matters is the inverse one: a table that is not a money surface must not
        // be reachable through this command's `table` parameter.
        for table in ATTRIBUTED_TABLES {
            assert!(
                crate::sync::registry::TABLES
                    .iter()
                    .any(|rule| rule.table == *table),
                "{table} is not a classified synced table"
            );
        }

        for private in [
            "chat_messages",
            "chat_conversations",
            "config",
            "sync_state",
        ] {
            assert!(
                !ATTRIBUTED_TABLES.contains(&private),
                "{private} must not be reachable through a display cue"
            );
        }
    }

    /// Story 40.2 (FR-11), third acceptance criterion: both members reorder the shared projects at
    /// the same time and the later change wins with NO dialog.
    ///
    /// There is nothing to implement for it and that is the claim being pinned: `priority` is an
    /// `Lww` column of a `Synced` table in household scope, so two concurrent reorders merge field
    /// by field on `(hlc, install)` like any other edit — the engine has no path that parks a
    /// message about them (`sync_pending`/`sync_quarantine` are for rows it cannot apply, and a
    /// `Lww` integer is always applicable). A `Manual`/`Immutable` classification, or the table
    /// turning `LocalOnly` in the household overlay, is what WOULD require asking the member.
    #[test]
    fn a_concurrent_priority_reorder_merges_field_level_lww_with_nothing_to_ask() {
        use crate::sync::registry::{MergeKind, TableClass};
        use crate::sync::scope::ScopedRegistry;

        for scope in [ScopedRegistry::PERSONAL, ScopedRegistry::HOUSEHOLD] {
            let projects = scope
                .table("projects")
                .expect("projects is a classified table in every scope");
            assert_eq!(
                projects.class,
                TableClass::Synced,
                "a shared savings project has to reach the other member"
            );
            assert_eq!(
                scope.merge_kind("projects", "priority"),
                Some(MergeKind::Lww),
                "priority ordering merges last-write-wins per field, so a concurrent reorder needs no dialog"
            );
        }
    }
}

//! Active-dataset selection (AD-6).
//!
//! The hot-swap's entire safety argument is its ordering: the target's directory
//! is resolved and its database opened and migrated *before* `DbState`'s lock is
//! acquired. Any failure therefore happens while the lock is still untouched,
//! leaving the previously active dataset (or "none") provably unchanged with no
//! rollback logic to get wrong.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tracing::{info, warn};

use crate::ai::{self, AiState};
use crate::commands::{recurring, recurring_income, recurring_transfer};
use crate::datasets;
use crate::db::{init_db, ActiveDataset, DbState};
use crate::error::AppError;
use crate::models::{Dataset, DatasetKind};
use crate::sync::capture::Capture;

#[derive(Serialize, Clone)]
struct DatasetSwitchedPayload {
    dataset_id: String,
    kind: DatasetKind,
}

/// Switches the active dataset, or selects the first one of a run.
///
/// Takes `&AppHandle` rather than `State<DbState>` so `lib.rs`'s `.setup()` —
/// which never has a Tauri-injected `State<T>` — selects the Default dataset
/// through this same path instead of a privileged startup-only one.
pub(crate) fn select_dataset_now(app: &AppHandle, dataset_id: &str) -> Result<(), AppError> {
    // Re-selecting the open dataset must not emit `dataset:switched`, or the frontend
    // would wipe the cache and this profile's own import draft for a change that never
    // happened. Safe ahead of the registry read: an active id was validated when it was
    // selected, and startup's id is still None, so the first selection of a run proceeds.
    if is_already_active(&app.state::<DbState>().0, dataset_id)? {
        return Ok(());
    }

    let entry = find_registered(datasets::load_registry(app)?, dataset_id)?;

    // Before anything opens the target: the previous run may have been interrupted
    // mid-swap, and only a process that holds no handle to the file can decide which of
    // the two complete databases survived (AD-9, Story 9's `recover_interrupted_restore`).
    let dir = datasets::dataset_dir(app, &entry.id)?;
    recover_before_open(&dir.join(datasets::DB_FILE_NAME), &entry.id);

    let conn = init_db(&dir)?;

    // Installed before the swap and on the connection that is about to become active, so the
    // very first write of a cloud-linked profile is captured (AD-3). A local profile gets no
    // hook at all (inherited AD-12), which is the structural half of "no sync code runs".
    let capture = crate::sync::capture::Capture::for_dataset(entry.kind.clone(), &conn)?;
    if let Some(capture) = &capture {
        capture.attach(&conn)?;
    }

    // HD-9, set as the dataset is opened and from the last brokered session's access level: a
    // `grace` member's writes could never publish, so the dataset refuses them at
    // `ActiveDataset::write` rather than at forty call sites. It is a DATASET MODE, so flipping it
    // when the next `/credentials` answers differently needs no reopen
    // (`set_household_read_only`).
    let read_only = household_read_only(app, &entry);

    // The sync actor holds its own connection to the dataset it syncs (AD-11), so it has
    // to be gone before `DbState` points somewhere else. Stopped here rather than in a
    // `dataset:switched` listener so the ordering is a guarantee, not a race.
    crate::commands::sync::stop(app);

    swap_active(
        &app.state::<DbState>().0,
        entry.id.clone(),
        conn,
        capture,
        read_only,
    )?;

    info!("Active dataset is now {}", entry.id);

    // Best-effort, matching `import.rs`'s emit precedent: the swap has already
    // happened, so a failed notification must not be reported as a failed switch.
    let _ = app.emit(
        "dataset:switched",
        DatasetSwitchedPayload {
            dataset_id: entry.id,
            kind: entry.kind,
        },
    );

    // After the swap and after the event, so the actor is built from the dataset that is
    // now active. A local-only profile gets no actor at all (inherited AD-12).
    crate::commands::sync::start_for_active_dataset(app);

    // After every selection, not only the launch-time one: `.setup()` always opens Default
    // first (above this call's own call site), so a profile picked afterward — the common
    // case — got no backfill at all when this only ran once at startup.
    spawn_recurring_backfill(app);

    Ok(())
}

/// HD-9's dataset mode for the entry about to be opened.
///
/// `ReadOnly::No` for every personal profile, and for a household whose last brokered session was
/// read-write. Read from the on-disk cache and NOT from the broker, because this runs on the launch
/// and switch paths: a network call here would make opening a dataset depend on the household
/// service (NFR-8). The cache is only ever the OPTIMISTIC half — the authoritative refusal is the
/// session policy the broker mints (HD-13) — so the worst a stale `read_write` can do is let a
/// write be captured that the next broker then refuses to publish.
fn household_read_only(app: &AppHandle, entry: &Dataset) -> crate::db::ReadOnly {
    let Some(household_id) = entry.kind.household_id() else {
        return crate::db::ReadOnly::No;
    };
    let Some(sub) = entry.cognito_sub.as_deref() else {
        return crate::db::ReadOnly::No;
    };
    let Ok(root) = datasets::global_root(app) else {
        return crate::db::ReadOnly::No;
    };

    crate::household::state::load(&root, sub)
        .filter(|state| state.household_id == household_id)
        .map(|state| state.read_only())
        .unwrap_or(crate::db::ReadOnly::No)
}

/// Flips the open dataset's write mode when `/credentials` has just said something different
/// (HD-9).
///
/// A mode and not a per-call argument, which is why this can be a one-field assignment: the
/// member whose plan lapsed mid-session stops being able to write without the dataset being
/// closed and reopened, and the member who pays again starts again the same way.
pub(crate) fn set_household_read_only(app: &AppHandle, read_only: crate::db::ReadOnly) {
    let state = app.state::<DbState>();
    let mut active = state
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    if active.read_only != read_only {
        info!("The open dataset's write mode is now {:?}", read_only);
        active.read_only = read_only;
    }
}

/// Backfills missed recurring expenses, income and transfers for whichever dataset is active once this
/// runs, mirroring a manual "Add transactions" entry closely enough to show up the same way.
///
/// Spawned rather than awaited so a slow backfill cannot delay the switch the caller is waiting
/// on; the dataset lock is taken only inside the task, after `select_dataset_now` has already
/// returned the swap it is reporting on.
fn spawn_recurring_backfill(app: &AppHandle) {
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app_handle.state::<DbState>();
        let (expense_result, income_result, transfer_result) = match state.0.lock() {
            Ok(active) => match active.conn.as_ref() {
                Some(_) => (
                    recurring::apply_due_recurring_expenses(&active),
                    recurring_income::apply_due_recurring_income(&active),
                    recurring_transfer::apply_due_recurring_transfers(&active),
                ),
                // Unreachable in practice — this only runs right after a successful swap —
                // but skipping beats panicking in a task nobody is awaiting.
                None => {
                    warn!("No dataset selected; skipping background recurring apply");
                    return;
                }
            },
            Err(e) => {
                warn!("Failed to lock database for recurring apply: {}", e);
                return;
            }
        };

        match expense_result {
            Ok(created) => {
                if !created.is_empty() {
                    info!(
                        "Background recurring apply: created {} expense(s)",
                        created.len()
                    );
                    let _ = app_handle.emit("recurring:applied", created.len());
                }
            }
            Err(e) => warn!("Background recurring apply failed: {}", e),
        }

        match income_result {
            Ok(created) => {
                if !created.is_empty() {
                    info!(
                        "Background recurring apply: created {} income entry(ies)",
                        created.len()
                    );
                    let _ = app_handle.emit("recurring-income:applied", created.len());
                }
            }
            Err(e) => warn!("Background recurring income apply failed: {}", e),
        }

        match transfer_result {
            Ok(created) => {
                if !created.is_empty() {
                    info!(
                        "Background recurring apply: created {} transfer(s)",
                        created.len()
                    );
                    let _ = app_handle.emit("recurring-transfer:applied", created.len());
                }
            }
            Err(e) => warn!("Background recurring transfer apply failed: {}", e),
        }
    });
}

/// Whether `dataset_id` is the dataset already open, read under the same lock
/// `swap_active` writes through. `None` is startup, which has nothing open yet and
/// so is never a no-op.
///
/// Takes the bare `&Mutex<ActiveDataset>` for the same reason `swap_active` does:
/// the decision is then testable without a Tauri app.
fn is_already_active(lock: &Mutex<ActiveDataset>, dataset_id: &str) -> Result<bool, AppError> {
    let active = lock.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    Ok(active.id.as_deref() == Some(dataset_id))
}

/// The launch-path repair of an interrupted bootstrap, which can only ever be best-effort.
///
/// AD-16: a fault must not block launch. The repair is a rollback COPY, so it can fail on a full
/// disk or a locked file, and propagating that error would panic the app at startup (`lib.rs`
/// `.expect()`s the default-dataset selection). A failure leaves the file exactly as the
/// interrupted run left it and the normal open below is what decides whether the dataset is
/// usable — a reported error instead of a dead app. Logged without any row value.
fn recover_before_open(db_path: &Path, dataset_id: &str) {
    match crate::db::backup::recover_interrupted_restore(db_path) {
        Ok(recovery) => {
            if !recovery.is_noop() {
                info!(
                    "Recovered an interrupted sync restore for {}: {:?}",
                    dataset_id, recovery.outcome
                );
            }
        }
        Err(error) => warn!(
            "Could not repair an interrupted sync restore for {}, opening the dataset as it is: {}",
            dataset_id, error
        ),
    }
}

/// The swap itself: one lock acquisition, one whole-struct assignment, so `id`
/// and `conn` are replaced together and no observer can see them disagree.
///
/// Takes the bare `&Mutex<ActiveDataset>` rather than `&AppHandle` so the step
/// this story's atomicity guarantee rests on is testable without a Tauri app.
/// Reaching it at all is the guarantee's other half: every fallible step lives
/// in `select_dataset_now` *above* this call.
fn swap_active(
    lock: &Mutex<ActiveDataset>,
    id: String,
    conn: Connection,
    capture: Option<Capture>,
    read_only: crate::db::ReadOnly,
) -> Result<(), AppError> {
    let mut active = lock.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    *active = ActiveDataset {
        read_only,
        id: Some(id),
        conn: Some(conn),
        capture,
    };

    Ok(())
}

/// The registry is the sole source of truth for which datasets exist (AD-3) and
/// the only place `kind` lives, so one lookup both validates the id and builds
/// the `dataset:switched` payload.
///
/// Split out of `select_dataset_now` so the unknown-id branch is unit-testable
/// without a running Tauri app, mirroring `datasets::resolve_active_dir`.
pub(crate) fn find_registered(
    entries: Vec<Dataset>,
    dataset_id: &str,
) -> Result<Dataset, AppError> {
    entries
        .into_iter()
        .find(|entry| entry.id == dataset_id)
        .ok_or_else(|| AppError::Validation {
            message: format!("Unknown dataset: {}", dataset_id),
            field: Some("dataset_id".to_string()),
        })
}

/// Recoverable: signing in as that account is exactly what makes the request
/// legitimate. The message names no email, id or subject — the caller just failed
/// to prove it may know anything about this profile.
fn cloud_authorization_error() -> AppError {
    AppError::Auth {
        message: "This profile belongs to a different Nixus Cloud account. Sign in to that account to open it."
            .to_string(),
        recoverable: true,
    }
}

/// Keyed on the Cognito subject rather than on the dataset id, so a caller cannot
/// name its way into another account's data. Pure, and split out of the command,
/// so every kind/session combination is unit-testable without a keyring — which is
/// the only way the reject cases get exercised at all.
fn authorize_selection(
    entry: &Dataset,
    current_subject: Option<&str>,
    membership: Option<&crate::household::state::HouseholdState>,
) -> Result<(), AppError> {
    let entry_subject = entry.cognito_sub.clone().unwrap_or_default();

    match &entry.kind {
        DatasetKind::Local => Ok(()),
        DatasetKind::CloudLinked => {
            if is_signed_in(entry, current_subject) {
                Ok(())
            } else {
                Err(cloud_authorization_error())
            }
        }
        // A household dataset asks the cloud question AND one more: the subject must own the entry
        // (a household is a shared LEDGER, not a shared identity — the member who opened it is the
        // only person whose session may), and their membership must not be `removed`.
        //
        // `membership` is what this computer last knew (`household::state`), so the check works
        // offline (NFR-8) and is only ever the OPTIMISTIC half: `/credentials` refuses a removed
        // member first (36.5's order), so a stale `active` here opens a dataset whose sync then
        // refuses — while a known `removed` opens nothing, which is what HD-10's local copy needs.
        DatasetKind::Household { household_id } => {
            if !is_signed_in(entry, current_subject) {
                return Err(cloud_authorization_error());
            }

            match membership {
                Some(state)
                    if state.household_id == *household_id && state.member_sub == entry_subject =>
                {
                    if state.may_open() {
                        Ok(())
                    } else {
                        Err(removed_member_error())
                    }
                }
                // Nothing known about this household on this computer: opened, because the only
                // authority on membership is the service and refusing here would lock a member out
                // of their own ledger after a reinstall or a cleared cache.
                _ => Ok(()),
            }
        }
    }
}

/// HD-10's signal, and deliberately NOT recoverable: signing in again changes nothing, because the
/// membership is what ended. 37.2 is what offers the local copy.
fn removed_member_error() -> AppError {
    AppError::Household {
        code: "not_member".to_string(),
        message: "You are no longer a member of this household.".to_string(),
        recoverable: false,
    }
}

/// The webview's only way to change the active dataset, and therefore the
/// authorization boundary for one (AD-10). `select_dataset_now` stays the trusted
/// internal seam — startup's Default auto-select and the post-login activation are
/// both authorized by construction — so the check lives here rather than there.
#[tauri::command(rename_all = "snake_case")]
pub async fn select_dataset(app: AppHandle, dataset_id: String) -> Result<(), AppError> {
    let entry = find_registered(datasets::load_registry(&app)?, &dataset_id)?;

    // Resolved only for a dataset that HAS an account, matching `get_active_profile`:
    // `current_subject` can refresh an expired session over the network, and
    // opening a local profile must never trigger that.
    let subject = if entry.kind.is_household() || entry.kind == DatasetKind::CloudLinked {
        crate::commands::auth::current_subject().await.ok()
    } else {
        None
    };
    // Read from disk, never from the household service: opening a dataset must not depend on a
    // network call (NFR-8), and the authoritative refusal is `/credentials`'.
    let membership = subject
        .as_deref()
        .filter(|_| entry.kind.is_household())
        .and_then(|sub| crate::household::state::load(&datasets::global_root(&app).ok()?, sub));
    authorize_selection(&entry, subject.as_deref(), membership.as_ref())?;

    select_dataset_now(&app, &dataset_id)?;
    refresh_ai_state(&app, &dataset_id).await;

    // AD-7's activation trigger, in Rust and in the background: the Profile page may be opened
    // minutes later, so the copy is brought up to date now rather than by a mounted component.
    if let Some(subject) = subject
        .as_deref()
        .filter(|subject| is_signed_in(&entry, Some(subject)))
    {
        crate::commands::profile::spawn_cloud_refresh(&app, subject);
    }

    Ok(())
}

/// Rebuilds `AiState` from the newly selected dataset, so an AI client built
/// from the previous profile's keyring service cannot survive the switch and
/// answer with the wrong profile's key.
///
/// Every path *replaces* the state — there is no early return that leaves the
/// old provider in place, because a stale provider is the exact leak this
/// exists to close. A poisoned guard is recovered with `into_inner()` (the
/// policy `credentials.rs` already uses) rather than bailing out, and an
/// unselected connection resolves to no provider.
///
/// The config read and the state write are separate short critical sections, so
/// neither lock is held across the client's async setup.
pub(crate) async fn refresh_ai_state(app: &AppHandle, dataset_id: &str) {
    let config = {
        let state = app.state::<DbState>();
        let active = state
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.conn.as_ref().map(ai::read_ai_config)
    };

    let rebuilt = match config {
        Some(config) => ai::init_ai_client(&config, dataset_id).await,
        None => AiState { provider: None },
    };

    let ai_state = app.state::<Mutex<AiState>>();
    let mut ai_state = ai_state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *ai_state = rebuilt;
}

/// A one-line wrapper on purpose: reading the registry is `datasets.rs`'s job
/// (AD-3), so this adds an IPC entry point and nothing else.
#[tauri::command(rename_all = "snake_case")]
pub fn list_datasets(app: AppHandle) -> Result<Vec<Dataset>, AppError> {
    datasets::load_registry(&app)
}

/// Adds an empty local profile to the registry, and nothing more: creating and
/// opening are separate user actions, so this neither selects nor activates the
/// result. Resolving the *global* root rather than the active dataset's directory
/// is deliberate — a new dataset is a sibling of every existing one, and
/// `active_dataset_dir` would additionally take `DbState`'s lock for no reason.
#[tauri::command(rename_all = "snake_case")]
pub fn create_dataset(app: AppHandle) -> Result<Dataset, AppError> {
    datasets::create_dataset_at(&datasets::global_root(&app)?)
}

/// Changes a local profile's display label, and nothing else: the same global-root
/// resolution as `create_dataset` above, for the same reason — the registry is a
/// sibling of every dataset, so `active_dataset_dir` would take `DbState`'s lock to
/// answer a question that has nothing to do with the open connection. Renaming a
/// profile the user is *not* currently in has to work too, which is why the id
/// travels explicitly rather than being read off the active dataset.
#[tauri::command(rename_all = "snake_case")]
pub fn rename_dataset(
    app: AppHandle,
    dataset_id: String,
    label: String,
) -> Result<Dataset, AppError> {
    datasets::rename_dataset_at(&datasets::global_root(&app)?, &dataset_id, &label)
}

/// Removes a local profile outright: its directory, its registry entry and its own
/// AI credentials.
///
/// `DbState`'s guard is released *before* `delete_dataset_at` is called, not held
/// across it. `datasets::active_dataset_id` takes that lock and the deleter takes
/// `REGISTRY_LOCK`; holding the first across the second is the deadlock
/// `active_dataset_dir`'s own doc warns about, and the id is a `String` copy so
/// there is nothing to keep borrowed.
///
/// A run with no dataset selected resolves to `None` rather than an error: nothing
/// is open, so nothing is in use, and the picker must not be unable to delete a
/// profile because it has not opened one yet.
///
/// The same global-root resolution as `create_dataset` and `rename_dataset`, for
/// the same reason — the registry is a sibling of every dataset, so
/// `active_dataset_dir` would take `DbState`'s lock to answer a question that has
/// nothing to do with the open connection.
#[tauri::command(rename_all = "snake_case")]
pub fn delete_dataset(app: AppHandle, dataset_id: String) -> Result<(), AppError> {
    let active_id = match datasets::active_dataset_id(&app.state::<DbState>()) {
        Ok(id) => Some(id),
        Err(AppError::NotConfigured) => None,
        Err(error) => return Err(error),
    };

    let root = datasets::global_root(&app)?;
    datasets::delete_dataset_at(&root, &dataset_id, active_id.as_deref())?;

    info!("Deleted profile {}", dataset_id);

    Ok(())
}

/// Which dataset is open, and nothing else.
///
/// Deliberately separate from `get_active_profile` rather than a field the picker
/// reads off it: that command resolves the Cognito subject for a cloud-linked
/// entry, which can refresh an expired session over the network. The picker asks
/// this question for every local row it renders, so it must stay auth-free (NFR7)
/// and never trigger a token refresh just to decide which Delete item to disable.
///
/// `None` is a run with nothing selected, which is not an error here — the answer
/// is "no profile is in use".
#[tauri::command(rename_all = "snake_case")]
pub fn get_active_dataset_id(app: AppHandle) -> Result<Option<String>, AppError> {
    match datasets::active_dataset_id(&app.state::<DbState>()) {
        Ok(id) => Ok(Some(id)),
        Err(AppError::NotConfigured) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether the launch-time picker has been passed during this run (AD-14).
///
/// Deliberately a standalone flag *alongside* `ActiveDataset` rather than derived
/// from it: `lib.rs`'s `.setup()` auto-selects Default before any UI exists, so
/// `ActiveDataset.id` is already `Some` on the first frame and can never answer
/// "has the user chosen yet". Keeping the two separate is what lets the backend go
/// on auto-selecting Default — and the AI client and recurring-apply code go on
/// assuming a live connection right after `.setup()` — while the frontend is still
/// shown the picker first.
///
/// In-memory only: a relaunch is a new run and must show the picker again.
static PICKER_PASSED: AtomicBool = AtomicBool::new(false);

/// Latches the picker as passed for the remainder of this run.
///
/// A separate command from `select_dataset` on purpose: `lib.rs`'s `.setup()` also
/// calls `select_dataset_now` to auto-select Default before any UI exists, and that
/// call must never mark the gate passed or the picker would never appear at all.
/// Only the picker's own click path may latch it, so the frontend issues this as a
/// second invoke after `select_dataset` resolves.
#[tauri::command(rename_all = "snake_case")]
pub fn mark_picker_passed() {
    PICKER_PASSED.store(true, Ordering::SeqCst);
}

fn picker_passed() -> bool {
    PICKER_PASSED.load(Ordering::SeqCst)
}

/// Puts the launch picker back up for the rest of this run.
///
/// The one thing that unlatches the gate, and it is deliberately not a command:
/// only `sign_out` calls it, because the picker is where a signed-out user has to
/// land — otherwise the app stays pointed at the cloud-linked dataset the account
/// just stopped owning.
pub(crate) fn rearm_picker_gate() {
    PICKER_PASSED.store(false, Ordering::SeqCst);
}

/// Same `{ needs_X: bool }` shape as `OnboardingStatus`'s primary field — one boolean the frontend's
/// root `beforeLoad` reads to decide whether to redirect. A wire contract, so the key spelling is
/// asserted in the tests below rather than left to the derive.
#[derive(Serialize)]
pub struct PickerGateStatus {
    pub needs_picker: bool,
}

#[tauri::command(rename_all = "snake_case")]
pub fn check_picker_gate() -> PickerGateStatus {
    PickerGateStatus {
        needs_picker: !picker_passed(),
    }
}

/// What the account menu needs to know about the dataset it is rendering inside
/// (Stories 35.3 and 35.4).
///
/// `is_signed_in` is derived entirely here and travels as a bare boolean: the
/// Cognito subject must never cross IPC (AD-10), and `AuthState`'s wire shape is
/// deliberately left alone so no second source of truth for "signed in" appears.
#[derive(Serialize)]
pub struct ActiveProfile {
    pub dataset_id: String,
    pub kind: DatasetKind,
    pub label: String,
    pub is_signed_in: bool,
}

/// Whether this dataset's own cloud account is the one currently signed in.
///
/// Local datasets are never auth-aware: a local profile is a purely local concept
/// (NFR7), so it reads `false` regardless of any machine-wide session. For a
/// cloud-linked one, a resolver error means "no session", which reads as
/// signed-out rather than as a failure the user has to act on.
pub(crate) fn is_signed_in(entry: &Dataset, current_subject: Option<&str>) -> bool {
    // A HOUSEHOLD dataset counts for the same reason a cloud-linked one does: it records the
    // account it belongs to, and the question is whether that account is the one signed in. A
    // local profile never does, whatever `cognito_sub` a hand-edited registry gives it.
    (entry.kind.is_household() || entry.kind == DatasetKind::CloudLinked)
        && entry.cognito_sub.is_some()
        && entry.cognito_sub.as_deref() == current_subject
}

/// Whether the open profile is a Nixus Cloud one, which is the only kind a session ending can
/// affect. A fault reading the registry answers `false`: nothing is taken away from a profile this
/// could not identify.
pub(crate) fn active_profile_is_cloud_linked(app: &AppHandle) -> bool {
    let Ok(active_id) = datasets::active_dataset_id(&app.state::<DbState>()) else {
        return false;
    };
    let Ok(registry) = datasets::load_registry(app) else {
        return false;
    };

    find_registered(registry, &active_id)
        .map(|entry| entry.kind == DatasetKind::CloudLinked)
        .unwrap_or(false)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn get_active_profile(app: AppHandle) -> Result<ActiveProfile, AppError> {
    let active_id = datasets::active_dataset_id(&app.state::<DbState>())?;
    let entry = find_registered(datasets::load_registry(&app)?, &active_id)?;

    // Resolved for a cloud-linked dataset AND for a household one: `current_subject` can refresh
    // an expired session over the network, and a LOCAL profile must never trigger that just to
    // render its own menu. A household dataset records the account it belongs to (36.8), so
    // omitting it made `is_signed_in` false while the shared ledger was open — the member's own
    // avatar and profile document were unreachable there, which contradicts `is_signed_in`'s own
    // rule that a household dataset counts (Story 36.11 closes 36.9's open item).
    let subject = if entry.kind.is_household() || entry.kind == DatasetKind::CloudLinked {
        crate::commands::auth::current_subject().await.ok()
    } else {
        None
    };

    Ok(ActiveProfile {
        is_signed_in: is_signed_in(&entry, subject.as_deref()),
        dataset_id: entry.id,
        kind: entry.kind,
        label: entry.label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn entry(id: &str, kind: DatasetKind) -> Dataset {
        Dataset {
            id: id.to_string(),
            label: format!("Label {id}"),
            kind,
            cognito_sub: None,
            linked_from: None,
            is_default: false,
            created_at: "2026-01-01T00:00:00+00:00".to_string(),
            household_copy: false,
        }
    }

    // Each connection is tagged with a uniquely-named table so a swap that moved
    // `id` while leaving `conn` behind (or vice versa) is actually detectable —
    // `Connection` itself carries nothing an assertion could distinguish.
    fn tagged_connection(tag: &str) -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory database");
        conn.execute_batch(&format!("CREATE TABLE tag_{tag} (x)"))
            .expect("tag table created");
        conn
    }

    fn tag_of(conn: &Connection) -> String {
        conn.query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .expect("exactly one tag table")
    }

    fn active_tagged(tag: &str) -> ActiveDataset {
        ActiveDataset {
            read_only: crate::db::ReadOnly::No,
            id: Some(tag.to_string()),
            conn: Some(tagged_connection(tag)),
            capture: None,
        }
    }

    #[test]
    fn a_swap_replaces_the_id_and_the_connection_together() {
        let lock = Mutex::new(active_tagged("previous"));

        swap_active(
            &lock,
            "next".to_string(),
            tagged_connection("next"),
            None,
            crate::db::ReadOnly::No,
        )
        .expect("swap succeeds");

        let active = lock.lock().expect("lock is not poisoned");
        assert_eq!(active.id.as_deref(), Some("next"));
        assert_eq!(
            tag_of(
                active
                    .conn
                    .as_ref()
                    .expect("a swapped dataset is connected")
            ),
            "tag_next",
            "the id advanced but the connection is still the previous dataset's"
        );
    }

    #[test]
    fn the_first_swap_of_a_run_fills_an_unselected_active_dataset() {
        let lock = Mutex::new(ActiveDataset {
            read_only: crate::db::ReadOnly::No,
            id: None,
            conn: None,
            capture: None,
        });

        swap_active(
            &lock,
            "default".to_string(),
            tagged_connection("default"),
            None,
            crate::db::ReadOnly::No,
        )
        .expect("swap succeeds");

        let active = lock.lock().expect("lock is not poisoned");
        assert_eq!(active.id.as_deref(), Some("default"));
        assert_eq!(
            tag_of(
                active
                    .conn
                    .as_ref()
                    .expect("a swapped dataset is connected")
            ),
            "tag_default"
        );
    }

    // The story's "no rollback logic needed" claim, exercised rather than
    // asserted: the real `init_db` fails on a corrupt file and its `?` returns
    // before `swap_active` is ever reached, which is *why* prior state survives.
    #[test]
    fn a_failure_before_the_swap_leaves_the_previous_dataset_untouched() {
        let lock = Mutex::new(active_tagged("previous"));
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(
            dir.path().join(crate::datasets::DB_FILE_NAME),
            b"not a sqlite file at all",
        )
        .expect("garbage db written");

        let outcome = (|| -> Result<(), AppError> {
            let conn = init_db(dir.path())?;
            swap_active(
                &lock,
                "next".to_string(),
                conn,
                None,
                crate::db::ReadOnly::No,
            )
        })();

        assert!(
            matches!(outcome, Err(AppError::Database { .. })),
            "expected the open to fail, got {outcome:?}"
        );
        let active = lock.lock().expect("lock is not poisoned");
        assert_eq!(active.id.as_deref(), Some("previous"));
        assert_eq!(
            tag_of(active.conn.as_ref().expect("still connected")),
            "tag_previous"
        );
    }

    #[test]
    fn only_a_different_id_than_the_open_one_is_a_switch() {
        let selected = Mutex::new(active_tagged("work"));

        assert!(
            is_already_active(&selected, "work").expect("lock is not poisoned"),
            "re-selecting the open dataset must be a no-op, not a re-emitting switch"
        );
        assert!(
            !is_already_active(&selected, "home").expect("lock is not poisoned"),
            "a different dataset must still switch"
        );

        let unselected = Mutex::new(ActiveDataset {
            read_only: crate::db::ReadOnly::No,
            id: None,
            conn: None,
            capture: None,
        });

        assert!(
            !is_already_active(&unselected, "default").expect("lock is not poisoned"),
            "startup has nothing open, so its first selection is always a switch"
        );
    }

    #[test]
    fn a_registered_id_resolves_to_its_entry_with_its_kind() {
        let entries = vec![
            entry("default", DatasetKind::Local),
            entry("cloud-1", DatasetKind::CloudLinked),
        ];

        let found = find_registered(entries, "cloud-1").expect("registered id resolves");

        assert_eq!(found.id, "cloud-1");
        assert_eq!(found.kind, DatasetKind::CloudLinked);
    }

    #[test]
    fn an_unregistered_id_is_a_validation_error_naming_the_field() {
        let entries = vec![entry("default", DatasetKind::Local)];

        let error = find_registered(entries, "does-not-exist").expect_err("lookup must fail");

        match error {
            AppError::Validation { field, .. } => assert_eq!(field.as_deref(), Some("dataset_id")),
            other => panic!("expected AppError::Validation, got {other:?}"),
        }
    }

    #[test]
    fn an_empty_registry_resolves_nothing() {
        let error = find_registered(Vec::new(), "default").expect_err("lookup must fail");

        assert!(matches!(error, AppError::Validation { .. }));
    }

    // The payload is a wire contract the frontend reads, so its key and enum
    // spellings are asserted as raw JSON rather than through the struct.
    #[test]
    fn the_switched_event_payload_carries_snake_case_id_and_kebab_case_kind() {
        let json = serde_json::to_string(&DatasetSwitchedPayload {
            dataset_id: "cloud-1".to_string(),
            kind: DatasetKind::CloudLinked,
        })
        .expect("payload serializes");

        assert_eq!(json, r#"{"dataset_id":"cloud-1","kind":"cloud-linked"}"#);
    }

    // Same reasoning as the payload above: `needs_picker` is the key the frontend's
    // root `beforeLoad` reads, so it is asserted as raw JSON.
    #[test]
    fn the_gate_status_payload_carries_snake_case_needs_picker() {
        let json = serde_json::to_string(&PickerGateStatus { needs_picker: true })
            .expect("payload serializes");

        assert_eq!(json, r#"{"needs_picker":true}"#);
    }

    // A cloud-linked profile's badge is the only auth-aware row in the picker's
    // world, so the local case is asserted alongside it rather than assumed.
    #[test]
    fn only_a_cloud_linked_entry_whose_subject_matches_reads_as_signed_in() {
        let cloud = Dataset {
            cognito_sub: Some("sub-1".to_string()),
            ..entry("cloud-1", DatasetKind::CloudLinked)
        };

        assert!(is_signed_in(&cloud, Some("sub-1")));
        assert!(!is_signed_in(&cloud, Some("sub-2")));
        assert!(
            !is_signed_in(&cloud, None),
            "a resolver error means no session, which reads as signed-out"
        );

        let local = Dataset {
            cognito_sub: Some("sub-1".to_string()),
            ..entry("local-1", DatasetKind::Local)
        };
        assert!(
            !is_signed_in(&local, Some("sub-1")),
            "a local profile must never be auth-aware, whatever it records"
        );

        let unlinked_cloud = entry("cloud-2", DatasetKind::CloudLinked);
        assert!(
            !is_signed_in(&unlinked_cloud, None),
            "two absent subjects must not compare equal"
        );
    }

    // The account menu reads these keys, and the subject is deliberately absent
    // from them (AD-10), so the payload is asserted as raw JSON.
    #[test]
    fn the_active_profile_payload_carries_a_bare_signed_in_boolean_and_no_subject() {
        let json = serde_json::to_string(&ActiveProfile {
            dataset_id: "cloud-1".to_string(),
            kind: DatasetKind::CloudLinked,
            label: "user@example.com".to_string(),
            is_signed_in: true,
        })
        .expect("payload serializes");

        assert_eq!(
            json,
            r#"{"dataset_id":"cloud-1","kind":"cloud-linked","label":"user@example.com","is_signed_in":true}"#
        );
        assert!(
            !json.contains("cognito"),
            "the subject must never cross IPC"
        );
    }

    // Deliberately ONE test rather than three: `PICKER_PASSED` is a process-global
    // static and cargo runs a binary's tests in parallel threads, so a second test
    // touching it would make both order-dependent. This one owns the flag's whole
    // lifecycle instead.
    #[test]
    fn the_gate_asks_for_the_picker_until_it_is_marked_passed() {
        assert!(
            check_picker_gate().needs_picker,
            "a fresh run has not passed the picker yet"
        );

        mark_picker_passed();
        assert!(!check_picker_gate().needs_picker);

        // Latching, not toggling: Story 33.5 calls this from a row click, and a
        // second click must not put the gate back up mid-run.
        mark_picker_passed();
        assert!(!check_picker_gate().needs_picker);

        // Sign-out is the one thing that unlatches it: a signed-out user must land
        // on the picker rather than stay inside the profile they no longer own.
        rearm_picker_gate();
        assert!(check_picker_gate().needs_picker);

        // And the gate is still a latch afterwards, not a toggle — re-arming is not
        // a one-shot that leaves the flag stuck down.
        mark_picker_passed();
        assert!(!check_picker_gate().needs_picker);
        rearm_picker_gate();
        assert!(check_picker_gate().needs_picker);
    }

    fn household_entry(sub: &str) -> Dataset {
        Dataset {
            cognito_sub: Some(sub.to_string()),
            ..entry(
                "household-1",
                DatasetKind::Household {
                    household_id: "hh-1".to_string(),
                },
            )
        }
    }

    fn known_membership(
        sub: &str,
        household_id: &str,
        status: &str,
    ) -> crate::household::state::HouseholdState {
        crate::household::state::HouseholdState {
            household_id: household_id.to_string(),
            household_name: "Our place".to_string(),
            member_sub: sub.to_string(),
            status: status.to_string(),
            access: None,
            grace_ends_at: None,
            partner: None,
            dataset_id: Some("household-1".to_string()),
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        }
    }

    /// AC: a household dataset opens only if `cognito_sub == current_subject()` AND the membership
    /// is not `removed`.
    #[test]
    fn a_household_dataset_opens_for_its_own_active_member_and_for_nobody_else() {
        let mine = household_entry("sub-1");

        assert!(authorize_selection(
            &mine,
            Some("sub-1"),
            Some(&known_membership("sub-1", "hh-1", "active"))
        )
        .is_ok());
        assert!(
            authorize_selection(
                &mine,
                Some("sub-1"),
                Some(&known_membership("sub-1", "hh-1", "grace"))
            )
            .is_ok(),
            "FR-41 keeps a lapsed member reading; HD-9 makes the dataset read-only, not unreachable"
        );

        // Another account naming this household's dataset directly — the attack the subject check
        // closes, and it is refused BEFORE the membership is even consulted.
        assert!(authorize_selection(
            &mine,
            Some("sub-2"),
            Some(&known_membership("sub-2", "hh-1", "active"))
        )
        .is_err());
        assert!(
            authorize_selection(&mine, None, None).is_err(),
            "signed out: no session, so no household dataset is authorized"
        );
    }

    /// HD-10's signal: a member this computer knows was REMOVED opens nothing, and the refusal is
    /// not recoverable — signing in again changes nothing, because the membership is what ended.
    #[test]
    fn a_removed_member_cannot_open_the_household_and_is_not_told_to_sign_in_again() {
        let error = authorize_selection(
            &household_entry("sub-1"),
            Some("sub-1"),
            Some(&known_membership("sub-1", "hh-1", "removed")),
        )
        .expect_err("refused");

        assert!(
            matches!(&error, AppError::Household { code, recoverable, .. }
                if code == "not_member" && !*recoverable),
            "{error:?}"
        );
    }

    /// A cache that says nothing — a reinstall, a cleared state file, a membership learned on
    /// another computer — must not lock a member out of their own ledger: the service is the only
    /// authority on membership, and `/credentials` refuses a removed member first (36.5's order).
    #[test]
    fn a_household_with_nothing_known_locally_still_opens_for_its_own_subject() {
        assert!(authorize_selection(&household_entry("sub-1"), Some("sub-1"), None).is_ok());
    }

    /// A state file describing ANOTHER household says nothing about this one, and must not be read
    /// as its membership in either direction.
    #[test]
    fn another_households_cached_membership_is_never_read_as_this_ones() {
        let mine = household_entry("sub-1");

        assert!(
            authorize_selection(
                &mine,
                Some("sub-1"),
                Some(&known_membership("sub-1", "hh-2", "removed"))
            )
            .is_ok(),
            "a removal from a different household cannot close this one"
        );
    }

    /// Every dataset-kind × session combination the public selection boundary can
    /// be handed, as an exhaustive matrix rather than a happy path plus one reject.
    ///
    /// Each cloud fixture's `cognito_sub` differs from the session subject it is
    /// paired against wherever the expectation is a refusal, so a rule that stopped
    /// comparing subjects entirely would fail here rather than pass by coincidence.
    #[test]
    fn only_a_local_dataset_or_a_subject_matched_cloud_one_may_be_selected() {
        let local = entry("local-1", DatasetKind::Local);
        let cloud_sub_1 = Dataset {
            cognito_sub: Some("sub-1".to_string()),
            ..entry("cloud-1", DatasetKind::CloudLinked)
        };
        let unlinked_cloud = entry("cloud-2", DatasetKind::CloudLinked);
        // A local profile that records a subject anyway: hand-edited or left over
        // from a migration source, and still never auth-aware.
        let local_with_sub = Dataset {
            cognito_sub: Some("sub-1".to_string()),
            ..entry("local-2", DatasetKind::Local)
        };

        let allowed: [(&Dataset, Option<&str>); 4] = [
            (&local, None),
            (&local, Some("sub-1")),
            (&local_with_sub, Some("sub-2")),
            (&cloud_sub_1, Some("sub-1")),
        ];
        for (entry, subject) in allowed {
            assert!(
                authorize_selection(entry, subject, None).is_ok(),
                "{} must be selectable with subject {subject:?}",
                entry.id
            );
        }

        let refused: [(&Dataset, Option<&str>); 4] = [
            // Another account's profile, named directly — the attack this closes.
            (&cloud_sub_1, Some("sub-2")),
            // Signed out entirely: no session, so no cloud dataset is authorized.
            (&cloud_sub_1, None),
            // Two absent subjects must not compare equal.
            (&unlinked_cloud, None),
            (&unlinked_cloud, Some("sub-1")),
        ];
        for (entry, subject) in refused {
            let error = authorize_selection(entry, subject, None)
                .expect_err("an unauthorized cloud selection must be refused");
            match error {
                AppError::Auth {
                    recoverable,
                    message,
                } => {
                    assert!(recoverable, "signing in as that account is the remedy");
                    // The refusal must not echo back what the caller failed to prove
                    // it may know about this profile.
                    assert!(!message.contains("sub-"), "{message}");
                    assert!(!message.contains(&entry.id), "{message}");
                }
                other => panic!("expected AppError::Auth, got {other:?}"),
            }
        }
    }

    /// AD-16: the launch path survives a repair that cannot be done. The rollback copy is made to
    /// fail by making the live database path a directory, which is also what makes the file
    /// unusable, so recovery reaches the copy and the copy cannot land.
    #[test]
    fn a_failed_restore_recovery_does_not_block_the_launch_path() {
        let dir = TempDir::new().expect("temp dir");
        let db_path = dir.path().join(datasets::DB_FILE_NAME);
        std::fs::create_dir(&db_path).expect("an unusable database in place");
        let safety =
            crate::db::backup::with_suffix(&db_path, crate::db::backup::BOOTSTRAP_SAFETY_SUFFIX);
        std::fs::write(&safety, b"pre-swap copy").expect("a surviving safety copy");

        assert!(
            crate::db::backup::recover_interrupted_restore(&db_path).is_err(),
            "the scenario must be one where the repair really fails"
        );

        recover_before_open(&db_path, "default");

        assert!(db_path.is_dir(), "a failed repair changes nothing");
        assert!(safety.exists(), "and keeps the copy it could not put back");
    }
}

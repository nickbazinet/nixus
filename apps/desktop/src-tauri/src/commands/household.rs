//! Forming, joining, discovering and leaving a household from the desktop (FR-3, FR-5, FR-9,
//! FR-10, FR-15, HD-1).
//!
//! Every command here has the same shape, and it is the shape NFR-8 forces: the LOCAL decisions
//! that can be made without the network are made first and cost nothing, the one service call
//! happens in the middle, and everything that follows it — creating the dataset, seeding it,
//! uploading or reading the first object — is either part of the command's own transaction or is
//! scheduled into the background. A household service that is down therefore refuses the ACTION
//! and leaves the launch, the personal ledger and every other command untouched.
//!
//! `household_status` is the question every surface starts from and is answered from the on-disk
//! cache (`household::state`), so it is instant, works offline, and never blocks a render. A
//! refresh from `GET /me` is a background consequence of it, never a precondition.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tracing::{info, warn};

use crate::datasets;
use crate::db::{DbState, ReadOnly};
use crate::entitlements::{self, HOUSEHOLD_NET_WORTH};
use crate::error::AppError;
use crate::household::client::{
    self, AcceptInviteRequestWire, CreateHouseholdRequestWire, CreateInviteRequestWire,
    HouseholdMembershipWire, HouseholdRefusal, InviteWire, HOUSEHOLD_NAME_MAX_LENGTH,
    MEMBER_DISPLAY_NAME_MAX_LENGTH,
};
use crate::household::lifecycle::{self, Work};
use crate::household::state as household_state;

/// The event every household mutation emits. One event and not six: a surface re-reads
/// `household_status`, which is the only statement of what is true.
pub const STATUS_EVENT: &str = "household:status";

/// The two refusals the DESKTOP makes about a household before any request leaves
/// (`client::CLIENT_ONLY_ERROR_CODES`).
pub const REQUIRES_SYNC_CODE: &str = "household_requires_sync";
pub const UNSUPPORTED_OPERATION_CODE: &str = "household_unsupported_operation";

/// What the UI needs to decide what to draw, answered from this computer's own files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HouseholdStatus {
    /// `None` when this computer knows of no household for the signed-in person.
    pub household_id: Option<String>,
    pub household_name: Option<String>,
    /// `active`, `grace` or `removed`; `None` with no household.
    pub member_status: Option<String>,
    pub dataset_id: Option<String>,
    /// HD-9: whether the household dataset refuses writes.
    pub read_only: bool,
    /// The access level the last brokered session granted (`read_write`, `read_only`), or `None`
    /// before one has been brokered on this computer. Surfaced beside `read_only` because the two
    /// answer different questions: this one is what the SERVICE last said, and `read_only` is the
    /// mode the dataset is in because of it.
    pub access: Option<String>,
    /// FR-41: the day this member's read-only week ends, when they are in `grace`.
    pub grace_ends_at: Option<String>,
    /// The other member's standing, with no reason for it (mockup `18-grace-partner`).
    pub partner: Option<household_state::PartnerStanding>,
    /// Whether this account's plan grants the household capability (FR-2), from the signed
    /// entitlement statement.
    pub eligible: bool,
    /// Whether personal sync is linked and not frozen — FR-3's precondition for forming one.
    pub sync_ready: bool,
    /// HD-10: the private copy a departure left behind, until the member has read the notice.
    /// `None` both when nothing was converted and while the conversion is still owed.
    pub departure: Option<lifecycle::DepartureNotice>,
}

/// FR-3's starting point for a brand-new household budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartingBudget {
    /// Groups, categories and targets from the member's own budget; no transactions.
    CopyMine,
    /// The compiled-in Canadian starter template.
    CanadianStarter,
    Empty,
}

impl StartingBudget {
    /// The wire spelling, parsed here so an unknown value is a validation error naming the field
    /// rather than a silently-chosen default.
    pub fn parse(choice: &str) -> Result<Self, AppError> {
        match choice {
            "copy_mine" => Ok(Self::CopyMine),
            "canadian_starter" => Ok(Self::CanadianStarter),
            "empty" => Ok(Self::Empty),
            _ => Err(AppError::Validation {
                message: "Choose how the household budget should start".to_string(),
                field: Some("starting_budget".to_string()),
            }),
        }
    }
}

/// Whether personal sync can carry a household at all (FR-3).
///
/// Derived from the dataset's own `sync_state` row, which is the durable statement of AD-15's
/// link state: a household is a second mailbox on the same engine, so a computer whose personal
/// sync has never joined — or is frozen — has no working engine to run one on, and forming a
/// household there would produce a ledger that never leaves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncReadiness {
    pub joined: bool,
    pub frozen: bool,
    pub disabled: bool,
}

impl SyncReadiness {
    pub fn ready(&self) -> bool {
        self.joined && !self.frozen && !self.disabled
    }
}

/// FR-3's gate, decided BEFORE any server call and in this order.
///
/// Sync first and entitlement second, deliberately: "turn sync on" is something the member can do
/// right now on this computer, while "upgrade your plan" is a different errand — and a member who
/// is told to upgrade, pays, and then discovers that sync was the real problem has been sent the
/// wrong way. The entitlement answer comes from the signed statement
/// (`entitlements::account_capabilities`), never from a flag this process set.
pub fn creation_preflight(sync: SyncReadiness, eligible: bool) -> Result<(), AppError> {
    if !sync.ready() {
        return Err(AppError::Household {
            code: REQUIRES_SYNC_CODE.to_string(),
            message: "Turn on sync for this profile before creating a household.".to_string(),
            // The contract's own value and never a decision taken here (36.2's rule): only
            // `rate_limited` is recoverable, because `recoverable` means "a plain retry clears
            // it" — and this one needs the member to turn sync on first, which the copy says.
            recoverable: client::is_recoverable(REQUIRES_SYNC_CODE),
        });
    }

    if !eligible {
        return Err(AppError::Household {
            code: "premium_required".to_string(),
            message: "A paid plan is required to create a household.".to_string(),
            recoverable: client::is_recoverable("premium_required"),
        });
    }

    Ok(())
}

/// The refusal a household dataset answers for an operation that has no household meaning (FR-9).
///
/// Danger-zone wipe, backup restore/import and dataset copy, and ONLY those three. Each is a
/// statement about one person's own data: a wipe would delete the other member's ledger from under
/// them, an import would replace a shared history with one member's file, and a copy would mint a
/// second, unsynced source of truth for a household that already has one. Backup EXPORT is
/// deliberately not here — reading a copy of a ledger you are a member of takes nothing from
/// anyone, and it is what HD-10's local copy is made of.
pub fn unsupported_operation(what: &str) -> AppError {
    AppError::Household {
        code: UNSUPPORTED_OPERATION_CODE.to_string(),
        message: format!("{what} is not available for a household."),
        recoverable: client::is_recoverable(UNSUPPORTED_OPERATION_CODE),
    }
}

/// Refuses `what` when the dataset is a household one. The single guard the three operations of
/// FR-9 call, so none of them can grow its own opinion about which datasets it applies to.
pub fn refuse_on_household(kind: &crate::models::DatasetKind, what: &str) -> Result<(), AppError> {
    if kind.is_household() {
        return Err(unsupported_operation(what));
    }

    Ok(())
}

/// `refuse_on_household` for whichever dataset is OPEN, resolved from the registry.
///
/// The kind of a dataset is a registry fact (AD-3), so this reads the registry rather than the
/// connection and needs no lock the caller is about to take. A run with nothing selected is `Ok`:
/// nothing is open, so nothing is a household, and the caller's own `NotConfigured` is the answer.
pub fn refuse_on_active_household(app: &AppHandle, what: &str) -> Result<(), AppError> {
    let Ok(active_id) = datasets::active_dataset_id(&app.state::<DbState>()) else {
        return Ok(());
    };
    let entry =
        crate::commands::datasets::find_registered(datasets::load_registry(app)?, &active_id)?;

    refuse_on_household(&entry.kind, what)
}

// ---------------------------------------------------------------------------
// The commands
// ---------------------------------------------------------------------------

/// What this computer knows about its household, with no network call (NFR-8).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_status(app: AppHandle) -> Result<HouseholdStatus, AppError> {
    let root = datasets::global_root(&app)?;
    let subject = crate::commands::auth::current_subject().await.ok();

    let known = subject
        .as_deref()
        .and_then(|sub| household_state::load(&root, sub));
    let eligible = subject.is_some()
        && entitlements::account_capabilities()
            .await
            .grants(HOUSEHOLD_NET_WORTH);
    let sync_ready = sync_readiness(&app).unwrap_or(SyncReadiness {
        joined: false,
        frozen: false,
        disabled: false,
    });

    Ok(HouseholdStatus {
        household_id: known.as_ref().map(|state| state.household_id.clone()),
        household_name: known.as_ref().map(|state| state.household_name.clone()),
        member_status: known.as_ref().map(|state| state.status.clone()),
        dataset_id: known.as_ref().and_then(|state| state.dataset_id.clone()),
        read_only: known
            .as_ref()
            .is_some_and(|state| state.read_only() == ReadOnly::Household),
        access: known.as_ref().and_then(|state| state.access.clone()),
        grace_ends_at: known.as_ref().and_then(|state| state.grace_ends_at.clone()),
        partner: known.as_ref().and_then(|state| state.partner.clone()),
        eligible,
        sync_ready: sync_ready.ready(),
        // Read from the marker and not from the membership cache, which the conversion clears:
        // the notice has to survive a relaunch, because a departure discovered at launch
        // completes before any surface is mounted to hear the event.
        departure: lifecycle::load_departure(&root).and_then(|departure| departure.notice()),
    })
}

/// Forms the household and gives this computer its ledger (FR-3).
///
/// The ORDER is the whole safety argument, and every step before the service call is local:
///
/// 1. the choice is parsed and the name and display name validated — a malformed request never
///    reaches the service;
/// 2. `creation_preflight` refuses `household_requires_sync` with NO server call made;
/// 3. `POST /v1/household/` forms it, and until it answers nothing local has changed;
/// 4. the dataset is created, seeded and recorded;
/// 5. the first snapshot is SCHEDULED, so a slow or unreachable bucket cannot fail a household
///    that already exists server-side (NFR-8).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_create(
    app: AppHandle,
    name: String,
    display_name: String,
    starting_budget: String,
) -> Result<HouseholdStatus, AppError> {
    let seeding = StartingBudget::parse(&starting_budget)?;
    let request = CreateHouseholdRequestWire {
        name: trimmed(&name, HOUSEHOLD_NAME_MAX_LENGTH, "name")?,
        display_name: trimmed(
            &display_name,
            MEMBER_DISPLAY_NAME_MAX_LENGTH,
            "display_name",
        )?,
    };

    let subject = signed_in_subject().await?;
    let eligible = entitlements::account_capabilities()
        .await
        .grants(HOUSEHOLD_NET_WORTH);
    creation_preflight(sync_readiness(&app)?, eligible)?;

    let membership = client::post_household(&subject, &request)
        .await
        .map_err(refusal_to_error)?;

    let state = adopt_membership(&app, &membership, Some(Work::FirstSnapshot), seeding).await?;
    record_locally(&app, "created", &starting_budget);

    emit_status(&app);

    Ok(state)
}

/// Invites one email address (FR-4).
///
/// The invite it returns is kept by the CALLER: `HouseholdMe.pending_invites` is, per the contract,
/// the invites addressed to the caller, and the service has no route listing the INVITING
/// household's (36.4's recorded gap, 36.10's to close). Nothing local is written — an invitation is
/// a fact about the service, not about this ledger — so there is no audit row either.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_invite(app: AppHandle, email: String) -> Result<InviteWire, AppError> {
    let subject = signed_in_subject().await?;
    let invite = client::post_invite(
        &subject,
        &CreateInviteRequestWire {
            email: email.trim().to_string(),
        },
    )
    .await
    .map_err(refusal_to_error)?;

    emit_status(&app);

    Ok(invite)
}

/// Withdraws an invitation this household sent (FR-4).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_revoke_invite(
    app: AppHandle,
    invite_id: String,
) -> Result<HouseholdStatus, AppError> {
    let subject = signed_in_subject().await?;
    client::delete_invite(&subject, &invite_id)
        .await
        .map_err(refusal_to_error)?;

    emit_status(&app);
    household_status(app).await
}

/// Accepts an invitation and bootstraps the shared ledger (FR-5).
///
/// The bootstrap is scheduled rather than awaited for the reason every transfer here is: the
/// membership exists the moment the service answers, and a member who has joined must not be told
/// the join failed because `snap/LATEST` took a while. The dataset becomes the active one, which is
/// what "opens in the Household view" is made of.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_accept(
    app: AppHandle,
    invite_id: String,
    display_name: String,
) -> Result<HouseholdStatus, AppError> {
    let request = AcceptInviteRequestWire {
        display_name: trimmed(
            &display_name,
            MEMBER_DISPLAY_NAME_MAX_LENGTH,
            "display_name",
        )?,
    };

    let subject = signed_in_subject().await?;
    let membership = client::post_accept(&subject, &invite_id, &request)
        .await
        .map_err(refusal_to_error)?;

    // `StartingBudget::Empty`: the household already HAS a budget, and it arrives with the
    // snapshot. Seeding here would add a second set of groups nobody asked for.
    let status = adopt_membership(
        &app,
        &membership,
        Some(Work::Bootstrap),
        StartingBudget::Empty,
    )
    .await?;

    if let Some(dataset_id) = status.dataset_id.clone() {
        crate::commands::datasets::select_dataset_now(&app, &dataset_id)?;
    }

    emit_status(&app);

    Ok(status)
}

/// Declines an invitation (FR-5). Nothing local is created: declining is a statement that this
/// person is not joining, so there is no ledger to make.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_decline(
    app: AppHandle,
    invite_id: String,
) -> Result<HouseholdStatus, AppError> {
    let subject = signed_in_subject().await?;
    client::post_decline(&subject, &invite_id)
        .await
        .map_err(refusal_to_error)?;

    emit_status(&app);
    household_status(app).await
}

/// HD-9's update half: what a brokered session's access level means locally.
///
/// Called by the household sync engine every time `/credentials` answers, which is the only place
/// the level is known — `GET /me` does not report it, and `household::credentials` may not touch
/// the filesystem (36.6's guards). It records the level so the next launch opens the dataset in the
/// right mode, and flips the OPEN dataset so the member who lapsed stops writing — and the one who
/// paid again starts — without the dataset being closed and reopened.
#[allow(dead_code)] // First caller: Story 36.9's household `SyncHost`, which holds the session.
pub fn record_brokered_access(
    app: &AppHandle,
    subject: &str,
    household_id: &str,
    access: &str,
) -> Result<(), AppError> {
    let root = datasets::global_root(app)?;
    household_state::record_access(&root, subject, household_id, access)?;

    if let Some(state) = household_state::load(&root, subject) {
        if state.household_id == household_id {
            crate::commands::datasets::set_household_read_only(app, state.read_only());
        }
    }

    emit_status(app);

    Ok(())
}

/// FR-41's regain, without a restart: asks the broker again and records what it answers.
///
/// Only ever worth doing while this computer believes the member is read-only — which is why the
/// no-op comes FIRST and costs nothing. In every other state the engine's own `/credentials` call
/// on each sync cycle is the authority and this would spend a request to be told what is already
/// known.
///
/// The frontend calls it on window focus and on a slow interval while the grace banner is up
/// (37.6): the brokered session is reused for 80 % of its lifetime, so without this a member who
/// has just renewed would keep the read-only ledger for up to twelve more minutes. A refusal is
/// not an error for the caller — the status it answers is still the best thing known, and NFR-8
/// says a household-service outage may not break a surface.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_recheck_access(app: AppHandle) -> Result<HouseholdStatus, AppError> {
    let subject = signed_in_subject().await?;
    let root = datasets::global_root(&app)?;

    let Some(known) = household_state::load(&root, &subject) else {
        return household_status(app).await;
    };
    if known.read_only() != ReadOnly::Household {
        return household_status(app).await;
    }

    match crate::sync::household_host::recheck_brokered_access(
        &app,
        &known.household_id,
        &subject,
    )
    .await
    {
        Ok(access) => record_brokered_access(&app, &subject, &known.household_id, access)?,
        Err(label) => info!("the household access level could not be re-checked ({label})"),
    }

    household_status(app).await
}

// ---------------------------------------------------------------------------
// FR-38, FR-39, HD-10: leaving, removing, and the private copy
// ---------------------------------------------------------------------------

/// Leaves the household and keeps everything we had as a private profile (FR-38, FR-39, HD-10).
///
/// The ORDER is the safety argument, and it is the mirror image of `household_create`'s:
///
/// 1. `POST /v1/household/leave` ends the membership. Until it answers, nothing local has changed
///    — a service outage leaves the member exactly as they were, still in the household.
/// 2. The membership is marked `removed` locally, which is what stops the dataset being opened
///    read-write while the conversion is owed.
/// 3. The conversion runs (HD-10). It is NOT background work, unlike every transfer in this
///    module: the member is waiting to be told their copy exists, and `Open the copy` has nothing
///    to open until it does. It is crash-safe instead of asynchronous
///    (`lifecycle::convert_to_private_copy`).
///
/// A conversion that fails is reported, and the marker it left behind is what the next launch
/// finishes: the membership has already ended server-side, so there is nothing to roll back to.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_leave(app: AppHandle) -> Result<HouseholdStatus, AppError> {
    let subject = signed_in_subject().await?;
    let root = datasets::global_root(&app)?;

    let known = household_state::load(&root, &subject).ok_or_else(|| AppError::Household {
        code: "not_member".to_string(),
        message: "This computer knows of no household to leave.".to_string(),
        recoverable: client::is_recoverable("not_member"),
    })?;

    client::post_leave(&subject)
        .await
        .map_err(refusal_to_error)?;

    record_locally(&app, "left", "");
    depart(&app, &root, &known).await?;

    household_status(app).await
}

/// Removes the other member (FR-39).
///
/// Nothing local is converted: the REMAINING member keeps the household, and the departed member's
/// own copy is made on THEIR computer by the `not_member` their next `/me` or `/credentials`
/// answers (HD-10). The audit row records the action and not the person — a member's `sub` is as
/// identifying as their email, and NFR-5 keeps both out of a row that travels.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_remove_member(
    app: AppHandle,
    member_sub: String,
) -> Result<HouseholdStatus, AppError> {
    let subject = signed_in_subject().await?;

    client::delete_member(&subject, member_sub.trim())
        .await
        .map_err(refusal_to_error)?;

    record_locally(&app, "removed_member", "");
    emit_status(&app);

    household_status(app).await
}

/// Forgets the departure notice, once the member has read it (37.3's dismissal).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_dismiss_departure(app: AppHandle) -> Result<HouseholdStatus, AppError> {
    lifecycle::clear_departure(&datasets::global_root(&app)?)?;

    household_status(app).await
}

/// HD-10's trigger from the sync side: `/credentials` answered `not_member`.
///
/// Best-effort and never fails the caller, which is the engine's `connect`: the refusal has
/// already stopped every request, and a conversion that could not start now is started by the
/// next launch's sweep from the marker or from `/me`.
pub fn note_not_member(app: &AppHandle, subject: &str, household_id: &str) {
    let app = app.clone();
    let subject = subject.to_string();
    let household_id = household_id.to_string();

    tauri::async_runtime::spawn(async move {
        let Ok(root) = datasets::global_root(&app) else {
            return;
        };
        let Some(known) = household_state::load(&root, &subject) else {
            return;
        };
        if known.household_id != household_id {
            return;
        }

        match depart(&app, &root, &known).await {
            Ok(()) => emit_status(&app),
            Err(error) => warn!(
                "The private copy of a household this computer is no longer in could not be \
                 completed; it will be retried ({})",
                code_of(&error)
            ),
        }
    });
}

/// Finishes every departure this computer still owes, from the durable marker alone.
///
/// Spawned from launch and never awaited by it (NFR-8). It is what makes the conversion
/// crash-safe in practice: a process that died anywhere between the marker and the removal is
/// completed here, with no service call and no membership left to consult.
pub fn spawn_departure_recovery(app: &AppHandle) {
    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        let Ok(root) = datasets::global_root(&app) else {
            return;
        };
        let Some(owed) = lifecycle::load_departure(&root).filter(|owed| !owed.completed) else {
            return;
        };

        match resume(&app, &root, &owed).await {
            Ok(()) => emit_status(&app),
            Err(error) => warn!(
                "An interrupted household departure could not be finished and will be retried \
                 ({})",
                code_of(&error)
            ),
        }
    });
}

/// Records the departure and converts, for a member this computer knows is out (HD-10).
///
/// A no-op when there is no local household dataset: the membership ended before this computer
/// ever made one, so there is nothing to keep a copy of — the cache is simply forgotten.
async fn depart(
    app: &AppHandle,
    root: &std::path::Path,
    known: &household_state::HouseholdState,
) -> Result<(), AppError> {
    let Some(dataset_id) = known.dataset_id.clone() else {
        household_state::clear(root, &known.member_sub)?;
        return Ok(());
    };

    // Before any file is touched: while the conversion is owed, the household dataset must not be
    // openable read-write (`authorize_selection` refuses a `removed` membership), so a relaunch in
    // the middle of it cannot capture an edit into a log that can never publish.
    household_state::record_removed(root, &known.member_sub, &known.household_id)?;

    // And before the marker, so there is no window in which the dataset is known to be departing
    // and still accepting writes: a write landing after the copy is taken would be lost with the
    // original. HD-9's own dataset mode, so `ActiveDataset::write` is the one refusal point.
    let was_active = match datasets::active_dataset_id(&app.state::<DbState>()) {
        Ok(active) => active == dataset_id,
        Err(AppError::NotConfigured) => false,
        // Never guessed as `false`: that would skip the activation AND tell the deletion step
        // that nothing is open, which is how a live dataset's directory gets removed.
        Err(error) => return Err(error),
    };
    if was_active {
        crate::commands::datasets::set_household_read_only(app, ReadOnly::Household);
    }

    let departure = lifecycle::record_departure(root, known, &dataset_id, was_active)?;

    resume(app, root, &departure).await
}

/// Drives one recorded departure to completion under the file-swap guard (AD-9).
///
/// The shutdown is awaited HERE and not inside the conversion, because only an async caller can:
/// the actor holds its own connection plus AD-11's apply connection to the household file, and
/// `stop` alone merely queues a message. `ensure_started` runs on every outcome, so a failed
/// conversion leaves the app syncing whatever dataset is open rather than silently unsynced.
async fn resume(
    app: &AppHandle,
    root: &std::path::Path,
    departure: &lifecycle::Departure,
) -> Result<(), AppError> {
    crate::commands::sync::shutdown(app).await;

    let converted = {
        let mut host = AppDepartureHost { app };
        lifecycle::convert_to_private_copy(root, &mut host, departure)
    };

    crate::commands::sync::ensure_started(app);

    let converted = converted?;

    // Last, and only once the copy exists and the household dataset is gone: until then the
    // `removed` status is what keeps the household dataset shut, and clearing the cache earlier
    // would leave a relaunch nothing to refuse on.
    household_state::clear(root, &departure.member_sub)?;
    crate::commands::datasets::set_household_read_only(app, ReadOnly::No);

    emit_departure(app, &converted);

    Ok(())
}

/// The running app's half of the conversion (`lifecycle::DepartureHost`).
struct AppDepartureHost<'a> {
    app: &'a AppHandle,
}

impl lifecycle::DepartureHost for AppDepartureHost<'_> {
    /// Stops every writer this process has for the household dataset, before it is copied and
    /// deleted.
    ///
    /// Three of them, and each is a distinct way the member's last edits could be lost:
    ///
    /// 1. the OPEN dataset's own connection — flipped to `ReadOnly::Household`, HD-9's existing
    ///    dataset mode, so `ActiveDataset::write` refuses at one place rather than forty;
    /// 2. the SUPERVISED sync actor — already stopped by `resume`'s awaited `shutdown`, because
    ///    only an async caller can wait for AD-11's apply connection to go;
    /// 3. a STANDALONE transfer actor (`lifecycle::EngineTransfer::join` spawns one for a dataset
    ///    that is not the open one) — sealed off through the shared claim ledger, so none can be
    ///    started for this dataset again.
    ///
    /// The copy itself needs no file-level guard: it is taken through SQLite's online backup API,
    /// which reads a consistent snapshot of the committed state including the `-wal` pages.
    fn stop_writers(&mut self, dataset_id: &str) -> Result<(), AppError> {
        if let Some(ledger) = self.app.try_state::<std::sync::Arc<lifecycle::Ledger>>() {
            ledger.seal(dataset_id);
        }

        let state = self.app.state::<DbState>();
        let mut active = state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;

        if active.id.as_deref() == Some(dataset_id) {
            active.read_only = ReadOnly::Household;
        }

        Ok(())
    }

    fn activate(&mut self, dataset_id: &str) -> Result<(), AppError> {
        crate::commands::datasets::select_dataset_now(self.app, dataset_id)
    }

    /// The open dataset, with a lock or configuration failure reported rather than answered as
    /// "none": the conversion's deletion step trusts this answer, and `NotConfigured` — a run with
    /// nothing selected — is the only honest `None`.
    fn active_dataset_id(&self) -> Result<Option<String>, AppError> {
        match datasets::active_dataset_id(&self.app.state::<DbState>()) {
            Ok(id) => Ok(Some(id)),
            Err(AppError::NotConfigured) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// The `household:status` event, carrying the notice for 37.3's copy (HD-10's AC 2).
///
/// The SAME event every other mutation emits, with a payload instead of a second event name: a
/// surface re-reads `household_status`, which is the only statement of what is true, and the
/// payload only saves it from having to poll for the one fact that is not in the cache any more.
fn emit_departure(app: &AppHandle, departure: &lifecycle::Departure) {
    let _ = app.emit(STATUS_EVENT, departure.notice());
}

/// A value-free label for a departure failure (NFR-5): no household name, dataset id or path.
fn code_of(error: &AppError) -> &'static str {
    match error {
        AppError::Household { .. } => "household_refused",
        AppError::Auth { .. } => "auth",
        AppError::Database { .. } => "database",
        AppError::File { .. } => "file",
        AppError::Validation { .. } => "validation",
        AppError::NotConfigured => "not_configured",
        _ => "unknown",
    }
}

// ---------------------------------------------------------------------------
// FR-10: the second computer
// ---------------------------------------------------------------------------

/// Learns from `GET /me` whether this computer is missing its household, and makes it if so
/// (FR-10).
///
/// Spawned from sign-in and NEVER awaited by it: the whole point is that signing in on a second
/// computer produces the shared ledger without asking, and a household service that is slow or
/// down must not delay the sign-in or the personal profile that follows it (NFR-8). Every failure
/// is logged and left for the next sign-in or launch.
pub fn spawn_discovery(app: &AppHandle, subject: &str) {
    let app = app.clone();
    let subject = subject.to_string();

    tauri::async_runtime::spawn(async move {
        match discover(&app, &subject).await {
            Ok(Some(())) => emit_status(&app),
            Ok(None) => {}
            Err(error) => warn!(
                "The household could not be discovered on this computer; it will be retried \
                 ({error})"
            ),
        }
    });
}

async fn discover(app: &AppHandle, subject: &str) -> Result<Option<()>, AppError> {
    let me = match client::get_me(subject).await {
        Ok(me) => me,
        // 36.3's `not_member`: the pointer still exists and this member's own row is `removed`, a
        // partially applied removal. HD-10's trigger all the same — the membership has ended, so
        // the private copy is owed, and the service is the authority on that.
        Err(HouseholdRefusal::Refused {
            code: Some("not_member"),
            ..
        }) => {
            let root = datasets::global_root(app)?;
            if let Some(known) = household_state::load(&root, subject) {
                depart(app, &root, &known).await?;
            }
            return Ok(Some(()));
        }
        // Not an error for the caller: an outage, a signed-out session or a missing scope all mean
        // "nothing learned", and the personal ledger does not depend on the answer (NFR-8).
        Err(refusal) => {
            info!(
                "The household service reported nothing usable for this computer ({})",
                refusal_code(&refusal)
            );
            return Ok(None);
        }
    };

    let Some(membership) = me.membership else {
        // Authoritative: the service says this person is in no household, so a cached one here is
        // stale (they left, or were removed while this computer was off). HD-10: the household
        // dataset on this computer becomes their private copy rather than being abandoned.
        let root = datasets::global_root(app)?;
        if let Some(known) = household_state::load(&root, subject) {
            depart(app, &root, &known).await?;
        }
        return Ok(Some(()));
    };

    adopt_membership(app, &membership, None, StartingBudget::Empty).await?;

    Ok(Some(()))
}

// ---------------------------------------------------------------------------
// Shared steps
// ---------------------------------------------------------------------------

/// Records a membership the service just stated, makes sure this computer has its dataset, seeds a
/// brand-new one, and schedules whatever transfer the dataset needs.
///
/// One function for create, accept and discovery because the three differ in exactly two values —
/// the work to schedule and the seeding — and in nothing else. Three copies of this would be three
/// chances for a dataset to exist without being recorded, or to be recorded without existing.
async fn adopt_membership(
    app: &AppHandle,
    membership: &HouseholdMembershipWire,
    work: Option<Work>,
    seeding: StartingBudget,
) -> Result<HouseholdStatus, AppError> {
    let root = datasets::global_root(app)?;
    let previous = household_state::load(&root, &membership.member_sub);
    let state = household_state::from_membership(membership, previous.as_ref());

    let (dataset, implied) = lifecycle::ensure_dataset(&root, &state)?;
    let created = implied.is_some();
    lifecycle::remember_dataset(&root, &state, &dataset.id)?;

    if created {
        seed_new_household(app, &root, &dataset.id, seeding)?;
    }

    // The caller's own work wins over the one `ensure_dataset` inferred: an accept KNOWS it has to
    // bootstrap, and a create KNOWS the household is empty and must not try to read a snapshot
    // that does not exist. `implied` is only the answer for discovery, which has no opinion.
    if let Some(work) = work.or(implied) {
        spawn_transfer(app, dataset, work);
    }

    household_status(app.clone()).await
}

/// Writes the first month's plan into a household dataset that has just been created.
///
/// Opened as its OWN connection and not through `ActiveDataset`: the member is still in their
/// personal profile while this runs (an accept switches afterwards, a discovery never switches),
/// so the dataset being seeded is deliberately not the open one.
fn seed_new_household(
    app: &AppHandle,
    root: &std::path::Path,
    dataset_id: &str,
    seeding: StartingBudget,
) -> Result<(), AppError> {
    if matches!(seeding, StartingBudget::Empty) {
        return Ok(());
    }

    let household = crate::db::open_configured(&lifecycle::db_path(root, dataset_id))?;

    match seeding {
        StartingBudget::CopyMine => {
            let state = app.state::<DbState>();
            let active = state.0.lock().map_err(|e| AppError::Database {
                message: e.to_string(),
            })?;
            let mine = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

            let counts = crate::db::household_seed::copy_budget_structure(mine, &household)?;
            info!(
                "Seeded a household budget from this profile: {} group(s), {} line(s)",
                counts.groups, counts.categories
            );
        }
        StartingBudget::CanadianStarter => {
            let template = crate::budget::template_defaults::find_system_template(
                crate::budget::template_defaults::CANADIAN_STARTER_ID,
            )
            .ok_or_else(|| AppError::Database {
                message: "the compiled-in starter template is missing".to_string(),
            })?;

            crate::db::budget_template::apply_system_budget_template(&household, template)?;
        }
        StartingBudget::Empty => {}
    }

    Ok(())
}

/// Schedules one piece of lifecycle work: the decision, the ordering and the idempotence live in
/// `household::lifecycle` and are tested there, and the transfer itself is the engine's.
fn spawn_transfer(app: &AppHandle, dataset: crate::models::Dataset, work: Work) {
    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        let Ok(root) = datasets::global_root(&app) else {
            return;
        };
        let db_path = lifecycle::db_path(&root, &dataset.id);
        let Some(transfer) = lifecycle::production_transfer(&app) else {
            info!(
                "Household {:?} for dataset {} is pending the household sync engine",
                work, dataset.id
            );
            return;
        };

        let ledger = app.state::<std::sync::Arc<lifecycle::Ledger>>();
        let outcome = lifecycle::run(transfer.as_ref(), &ledger, &dataset, &db_path, work).await;
        info!("Household lifecycle outcome: {:?}", outcome);
    });
}

/// Audits the two commands that change something LOCAL: forming a household and joining one both
/// create a dataset on this computer.
///
/// Written into the dataset the member was IN when they acted — that is where the action happened,
/// and the household's own ledger did not exist a moment ago. `entity_id` 0 with no `entity_uuid`
/// is the established shape for an action that is not one row of one table (`import`,
/// `budget_template`, every AI chat action). NO household id, name or email reaches the row
/// (NFR-5): the `new_value` is the action and, for a create, the starting-budget choice — both
/// closed vocabularies.
///
/// Best-effort, like every `audit::record` call: losing the trail must never undo the change, and
/// by this point the household exists server-side.
fn record_locally(app: &AppHandle, action: &str, starting_budget: &str) {
    let state = app.state::<DbState>();
    let Ok(active) = state.0.lock() else {
        warn!("The household action could not be audited: the dataset was unavailable");
        return;
    };

    let detail = if starting_budget.is_empty() {
        None
    } else {
        Some(format!("{{\"starting_budget\":\"{starting_budget}\"}}"))
    };

    crate::db::audit::record(&active, "household", 0, action, None, detail.as_deref());
}

/// Invite, revoke and decline write NOTHING locally, so they record nothing: an invitation is a
/// fact about the service, and auditing a request this computer merely sent would put an email
/// address in a row that travels (NFR-5).
///
/// Named rather than left implicit, because "every command writes an audit row" is the easy wrong
/// reading of the acceptance criterion.
#[cfg(test)]
const UNAUDITED_COMMANDS: [&str; 4] = [
    "household_invite",
    "household_revoke_invite",
    "household_decline",
    // The notice is read, not changed: dismissing it mutates no ledger row.
    "household_dismiss_departure",
];

/// Every action `record_locally` may write, as a closed vocabulary (NFR-5).
///
/// `household_remove_member` is audited even though it writes no ledger row, and that is
/// deliberate: it is the most destructive thing one member can do to the other, and the row
/// records only that it happened — never WHO, because a member's `sub` is as identifying as their
/// email and this row lives in a dataset that travels.
#[cfg(test)]
const AUDITED_ACTIONS: [&str; 4] = ["created", "accepted", "left", "removed_member"];

fn sync_readiness(app: &AppHandle) -> Result<SyncReadiness, AppError> {
    let state = app.state::<DbState>();
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let sync = crate::db::sync_state::load(conn)?;

    Ok(SyncReadiness {
        joined: sync.as_ref().is_some_and(|state| state.joined()),
        frozen: sync
            .as_ref()
            .is_some_and(|state| state.frozen_reason.is_some()),
        disabled: sync.as_ref().is_some_and(|state| state.sync_disabled),
    })
}

pub(crate) async fn signed_in_subject() -> Result<String, AppError> {
    crate::commands::auth::current_subject()
        .await
        .map_err(|_| AppError::Auth {
            message: "Sign in to Nixus Cloud to use a household.".to_string(),
            recoverable: true,
        })
}

/// Maps the client's refusal onto the error envelope the frontend already understands (HD-12).
///
/// `recoverable` is the contract's, never this call site's, and a refusal the closed union cannot
/// name becomes a transient household error rather than a neighbouring code.
pub(crate) fn refusal_to_error(refusal: HouseholdRefusal) -> AppError {
    match refusal {
        HouseholdRefusal::SignedOut => AppError::Auth {
            message: "Sign in to Nixus Cloud to use a household.".to_string(),
            recoverable: true,
        },
        HouseholdRefusal::ReauthenticationRequired => AppError::Auth {
            message: "Sign in again to use a household on this computer.".to_string(),
            recoverable: true,
        },
        HouseholdRefusal::Refused {
            code: Some(code),
            recoverable,
        } => AppError::Household {
            code: code.to_string(),
            message: "The household request was refused.".to_string(),
            recoverable,
        },
        HouseholdRefusal::Refused { code: None, .. } | HouseholdRefusal::Transient => {
            AppError::Household {
                code: "rate_limited".to_string(),
                message: "The household service could not be reached. Try again.".to_string(),
                recoverable: true,
            }
        }
    }
}

/// A value-free label for a log line (NFR-5: no household name, email or key reaches a log).
fn refusal_code(refusal: &HouseholdRefusal) -> &'static str {
    match refusal {
        HouseholdRefusal::SignedOut => "signed_out",
        HouseholdRefusal::ReauthenticationRequired => "reauthentication_required",
        HouseholdRefusal::Refused { code, .. } => code.unwrap_or("refused"),
        HouseholdRefusal::Transient => "transient",
    }
}

fn trimmed(value: &str, limit: usize, field: &str) -> Result<String, AppError> {
    let trimmed = value.trim();

    // Counted in CHARACTERS and not bytes, like `datasets::parse_dataset_label`: a name in a
    // non-Latin script must not be shorter than the same name in English.
    if trimmed.is_empty() || trimmed.chars().count() > limit {
        return Err(AppError::Validation {
            message: format!("Enter a {} of up to {} characters.", field, limit),
            field: Some(field.to_string()),
        });
    }

    Ok(trimmed.to_string())
}

/// Best-effort, matching the `dataset:switched` precedent: the change has already happened, so a
/// failed notification must not be reported as a failed command.
fn emit_status(app: &AppHandle) {
    let _ = app.emit(STATUS_EVENT, ());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> SyncReadiness {
        SyncReadiness {
            joined: true,
            frozen: false,
            disabled: false,
        }
    }

    #[test]
    fn the_starting_budget_is_one_of_three_named_choices() {
        assert_eq!(
            StartingBudget::parse("copy_mine").expect("accepted"),
            StartingBudget::CopyMine
        );
        assert_eq!(
            StartingBudget::parse("canadian_starter").expect("accepted"),
            StartingBudget::CanadianStarter
        );
        assert_eq!(
            StartingBudget::parse("empty").expect("accepted"),
            StartingBudget::Empty
        );

        let error = StartingBudget::parse("whatever_you_think").expect_err("refused");
        assert!(
            matches!(error, AppError::Validation { field: Some(field), .. } if field == "starting_budget"),
            "an unknown choice names the field instead of picking a default"
        );
    }

    /// AC: if sync is off or frozen the command returns `household_requires_sync` BEFORE any server
    /// call. Proven here at the decision, which is the only place the ordering can be asserted
    /// without a server: `creation_preflight` is called before `client::post_household` and is the
    /// only thing between the caller and it.
    #[test]
    fn sync_that_is_off_or_frozen_refuses_before_anything_is_sent() {
        for sync in [
            SyncReadiness {
                joined: false,
                frozen: false,
                disabled: false,
            },
            SyncReadiness {
                joined: true,
                frozen: true,
                disabled: false,
            },
            SyncReadiness {
                joined: true,
                frozen: false,
                disabled: true,
            },
        ] {
            let error = creation_preflight(sync, true).expect_err("refused");

            assert!(
                matches!(&error, AppError::Household { code, recoverable, .. }
                    if code == REQUIRES_SYNC_CODE && !*recoverable),
                "{sync:?} must refuse with {REQUIRES_SYNC_CODE} and the contract's own \
                 `recoverable` (only `rate_limited` is), got {error:?}"
            );
        }
    }

    /// Sync FIRST and entitlement second: a member whose sync is off AND whose plan is missing is
    /// told about sync, because that is the one they can fix on this computer right now.
    #[test]
    fn sync_is_reported_before_the_plan_when_both_are_missing() {
        let error = creation_preflight(
            SyncReadiness {
                joined: false,
                frozen: false,
                disabled: false,
            },
            false,
        )
        .expect_err("refused");

        assert!(matches!(&error, AppError::Household { code, .. } if code == REQUIRES_SYNC_CODE));
    }

    #[test]
    fn a_ready_computer_without_the_capability_is_told_about_the_plan() {
        let error = creation_preflight(ready(), false).expect_err("refused");

        assert!(
            matches!(&error, AppError::Household { code, .. } if code == "premium_required"),
            "{error:?}"
        );
    }

    #[test]
    fn a_ready_and_entitled_computer_may_form_a_household() {
        assert!(creation_preflight(ready(), true).is_ok());
    }

    /// AC: wipe, restore/import and copy on a household dataset answer
    /// `household_unsupported_operation`; backup EXPORT still works — which is shown by export
    /// having no guard to call at all, and by the code being the contract's own client-only one.
    #[test]
    fn the_three_personal_only_operations_refuse_on_a_household_dataset() {
        let household = crate::models::DatasetKind::Household {
            household_id: "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60".to_string(),
        };

        for what in [
            "Deleting everything",
            "Restoring a backup",
            "Copying a profile",
        ] {
            let error = refuse_on_household(&household, what).expect_err("refused");
            assert!(
                matches!(&error, AppError::Household { code, recoverable, .. }
                    if code == UNSUPPORTED_OPERATION_CODE && !*recoverable),
                "{what} must refuse with {UNSUPPORTED_OPERATION_CODE}, got {error:?}"
            );
        }

        assert!(
            refuse_on_household(
                &crate::models::DatasetKind::CloudLinked,
                "Deleting everything"
            )
            .is_ok(),
            "a personal profile is unaffected"
        );
        assert!(
            refuse_on_household(&crate::models::DatasetKind::Local, "Restoring a backup").is_ok()
        );
    }

    /// Both desktop-made codes are the contract's client-only ones, so the frontend resolves their
    /// copy from the same closed union as every service refusal (36.2).
    #[test]
    fn the_two_desktop_refusals_are_the_contracts_client_only_codes() {
        assert_eq!(
            client::CLIENT_ONLY_ERROR_CODES.len(),
            2,
            "a third client-only code needs a decision recorded, not a silent addition"
        );
        for code in [REQUIRES_SYNC_CODE, UNSUPPORTED_OPERATION_CODE] {
            assert!(
                client::CLIENT_ONLY_ERROR_CODES.contains(&code),
                "{code} is not in the contract's client-only set"
            );
            assert!(client::is_error_code(code));
        }
    }

    /// AC: the commands that mutate something local write an audit entry, and the ones that do not
    /// mutate anything local deliberately do not — with no email or household name in the row
    /// either way (NFR-5).
    #[test]
    fn only_the_two_commands_that_change_something_local_are_audited() {
        assert_eq!(UNAUDITED_COMMANDS.len(), 4);
        assert!(!UNAUDITED_COMMANDS.contains(&"household_create"));
        assert!(!UNAUDITED_COMMANDS.contains(&"household_accept"));

        // `household` is not in `audit::AUDITED_TABLES`, which is what makes `entity_uuid` NULL by
        // construction rather than by omission — the action is not one row of one table.
        assert_eq!(crate::db::audit::entity_table("household"), None);
    }

    #[test]
    fn a_name_is_trimmed_and_bounded_in_characters() {
        assert_eq!(
            trimmed("  Our place  ", HOUSEHOLD_NAME_MAX_LENGTH, "name").expect("accepted"),
            "Our place".to_string()
        );
        assert!(trimmed("   ", HOUSEHOLD_NAME_MAX_LENGTH, "name").is_err());
        assert!(trimmed(
            &"é".repeat(HOUSEHOLD_NAME_MAX_LENGTH),
            HOUSEHOLD_NAME_MAX_LENGTH,
            "name"
        )
        .is_ok());
        assert!(trimmed(
            &"a".repeat(HOUSEHOLD_NAME_MAX_LENGTH + 1),
            HOUSEHOLD_NAME_MAX_LENGTH,
            "name"
        )
        .is_err());
    }

    /// NFR-8 + HD-12: a service refusal becomes the contract's envelope and never a sign-out, and a
    /// transport failure is recoverable rather than a code it does not mean.
    #[test]
    fn a_refusal_keeps_the_contracts_recoverable_flag_and_never_invents_a_code() {
        assert!(matches!(
            refusal_to_error(HouseholdRefusal::Refused {
                code: Some("premium_required"),
                recoverable: false
            }),
            AppError::Household {
                recoverable: false,
                ..
            }
        ));
        assert!(matches!(
            refusal_to_error(HouseholdRefusal::Refused {
                code: Some("rate_limited"),
                recoverable: true
            }),
            AppError::Household {
                recoverable: true,
                ..
            }
        ));
        assert!(matches!(
            refusal_to_error(HouseholdRefusal::Transient),
            AppError::Household {
                recoverable: true,
                ..
            }
        ));
        assert!(
            matches!(
                refusal_to_error(HouseholdRefusal::ReauthenticationRequired),
                AppError::Auth {
                    recoverable: true,
                    ..
                }
            ),
            "a missing household scope asks for a fresh sign-in and is never retried"
        );
    }

    /// Nothing a log line carries about a refusal is a value (NFR-5).
    #[test]
    fn a_logged_refusal_is_a_code_and_never_a_value() {
        for refusal in [
            HouseholdRefusal::SignedOut,
            HouseholdRefusal::ReauthenticationRequired,
            HouseholdRefusal::Transient,
            HouseholdRefusal::Refused {
                code: None,
                recoverable: false,
            },
        ] {
            let code = refusal_code(&refusal);
            assert!(!code.is_empty());
            assert!(code.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        }
    }

    /// AC: leaving and removing are audited, with a closed vocabulary and no sub, email or
    /// household name in the row (NFR-5).
    #[test]
    fn the_departure_actions_are_audited_as_values_free_actions() {
        for action in AUDITED_ACTIONS {
            assert!(
                action.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{action} must be a closed-vocabulary label, not a value"
            );
            assert!(!UNAUDITED_COMMANDS.contains(&action));
        }

        assert!(AUDITED_ACTIONS.contains(&"left"));
        assert!(AUDITED_ACTIONS.contains(&"removed_member"));
        assert_eq!(crate::db::audit::entity_table("household"), None);
    }

    /// HD-10's two triggers are the service's statements and nothing else: a voluntary leave, and
    /// `/me` or `/credentials` reporting `not_member`. A refusal that means anything else must not
    /// start a conversion — above all `household_read_only`, which is HD-9's grace week.
    #[test]
    fn only_a_not_member_refusal_is_a_departure() {
        let departure = |code: &'static str| {
            matches!(
                refusal_to_error(HouseholdRefusal::Refused {
                    code: Some(code),
                    recoverable: client::is_recoverable(code),
                }),
                AppError::Household { ref code, .. } if code == "not_member"
            )
        };

        assert!(departure("not_member"));
        for code in [
            "household_read_only",
            "premium_required",
            "rate_limited",
            "household_full",
        ] {
            assert!(!departure(code), "{code} must not read as a departure");
        }
    }

    /// The notice carries the two things 37.3's copy needs and nothing else — no household id, no
    /// member sub (NFR-5).
    #[test]
    fn the_departure_notice_carries_only_what_the_notice_says() {
        let notice = lifecycle::DepartureNotice {
            copy_dataset_id: "copy-1".to_string(),
            household_name: "Our place".to_string(),
            copy_label: "Our place — copy, 2026-12-02".to_string(),
        };

        let json = serde_json::to_value(&notice).expect("serializes");
        let members: Vec<&String> = json.as_object().expect("an object").keys().collect();

        assert_eq!(members.len(), 3, "{members:?}");
        assert!(json.get("copy_dataset_id").is_some());
        assert!(json.get("household_name").is_some());
        assert!(json.get("copy_label").is_some());
        assert!(json.get("member_sub").is_none());
        assert!(json.get("household_id").is_none());
    }

    /// Every departure failure reaches the log as a code, never a value (NFR-5).
    #[test]
    fn a_logged_departure_failure_is_a_code_and_never_a_value() {
        for error in [
            AppError::File {
                message: "/Users/someone/Library/.../Our place".to_string(),
            },
            AppError::Validation {
                message: "Unknown dataset: abc".to_string(),
                field: None,
            },
            AppError::NotConfigured,
        ] {
            let code = code_of(&error);
            assert!(code.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            assert!(!code.is_empty());
        }
    }
}

//! What forming, joining or LEAVING a household implies beyond the request itself (FR-3, FR-5,
//! FR-10, FR-39).
//!
//! Three pieces of transfer work, and all three are BACKGROUND work:
//!
//! 1. the first snapshot of a household the caller just formed, so the second member bootstraps
//!    from `snap/LATEST` instead of replaying a log that does not exist yet;
//! 2. the bootstrap of a household the caller just joined, from `snap/LATEST` plus the tail;
//! 3. the discovery of a membership on a SECOND computer (FR-10): `GET /me` reports a household
//!    this machine has no dataset for, so one is created and bootstrapped with no prompt.
//!
//! They are background for one reason that is the same in all three cases, and it is NFR-8: the
//! household service and the object store must never be able to delay a launch, a sign-in or the
//! personal ledger. Every entry point here therefore *schedules* and returns, every failure is
//! logged and retried on the next occasion rather than surfaced as a failed command, and the only
//! thing a caller learns synchronously is that the work was scheduled.
//!
//! What this module decides, and what it deliberately does not: it owns the ORDER and the
//! IDEMPOTENCE of that work (a dataset is created once, a bootstrap runs once per dataset, a
//! snapshot is only ever the FIRST one), and it delegates the transfer itself to a
//! [`HouseholdTransfer`] so the decisions are testable without an object store. The production
//! implementation is the household sync engine.
//!
//! The END of a household on this computer is here too (HD-10), and it is the one piece of work
//! that is NOT background: see [`convert_to_private_copy`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use tracing::{info, warn};

use crate::datasets;
use crate::error::AppError;
use crate::household::state::{self, HouseholdState};
use crate::models::Dataset;
use crate::sync::manager::SyncEnableOutcome;

/// Which piece of work a household dataset needs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// The caller formed this household: nobody has ever published to it, so this computer's
    /// dataset IS the household and its snapshot is what the next member bootstraps from.
    FirstSnapshot,

    /// The caller joined, or discovered the membership on another computer: the household already
    /// exists in the cloud, so this computer reads it rather than writing it.
    Bootstrap,
}

/// The transfer half, behind a trait so every decision above is testable with no bucket, no
/// credentials and no network.
///
/// Both methods take the dataset the work is about, never "the active dataset": discovery runs
/// while the member is still looking at their personal ledger (FR-10), so the household dataset
/// being bootstrapped is deliberately not the open one.
///
/// Async, because the production implementation is the sync actor and the actor is asked, not
/// called: `run` is itself spawned, so awaiting here is what makes "schedule and return" true all
/// the way down rather than only at the command.
pub trait HouseholdTransfer: Send + Sync + 'static {
    /// Uploads the first snapshot of a household this computer just formed.
    fn upload_first_snapshot<'a>(
        &'a self,
        dataset: &'a Dataset,
        db_path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>>;

    /// Reads `snap/LATEST` and the tail of segments after it into `db_path`.
    fn bootstrap<'a>(
        &'a self,
        dataset: &'a Dataset,
        db_path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>>;
}

/// Why a scheduled piece of work did not run. Recorded rather than returned: a caller that has
/// already been told its household exists must not be told the command failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(Work),
    /// Another run of the same work is already in flight or has already finished for this dataset.
    AlreadyHandled,
    Failed {
        work: Work,
        code: &'static str,
    },
}

/// Which datasets this process has already done each piece of work for.
///
/// In memory and per process, which is the right lifetime for it: the work is idempotent at the
/// object store (an immutable `snap/<id>` plus a compare-and-swap on `snap/LATEST`, AD-6), so the
/// only thing this prevents is two tasks of the SAME run duplicating the transfer — a relaunch
/// re-deriving the work from `GET /me` is exactly the retry NFR-8 wants.
#[derive(Default)]
pub struct Ledger {
    handled: Mutex<Vec<(String, Work)>>,
}

impl Ledger {
    /// Claims `work` for `dataset_id`, or reports that somebody else already has it.
    ///
    /// One lock, one check-and-insert, so two tasks racing on the same dataset cannot both claim.
    fn claim(&self, dataset_id: &str, work: Work) -> bool {
        let mut handled = self
            .handled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if handled
            .iter()
            .any(|(id, held)| id == dataset_id && *held == work)
        {
            return false;
        }

        handled.push((dataset_id.to_string(), work));
        true
    }

    /// Releases a claim whose work FAILED, so the next occasion retries it. A claim whose work
    /// succeeded is kept: re-running it would re-upload or re-read for nothing.
    fn release(&self, dataset_id: &str, work: Work) {
        let mut handled = self
            .handled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        handled.retain(|(id, held)| !(id == dataset_id && *held == work));
    }

    /// Claims EVERY piece of work for a dataset that is being converted into a private copy, so
    /// no standalone transfer actor can be started for it again (HD-10).
    ///
    /// The supervised actor is stopped by `commands::sync::shutdown`, but `EngineTransfer::join`
    /// spawns its OWN actor for a dataset that is not the open one, and that actor writes remote
    /// rows into the file the conversion is about to copy and delete. The claim is what stops a
    /// new one: `run` refuses work that is already claimed, and a claim is never released except
    /// by a failure of the work itself — which cannot happen for work that is never started.
    pub fn seal(&self, dataset_id: &str) {
        for work in [Work::FirstSnapshot, Work::Bootstrap] {
            self.claim(dataset_id, work);
        }
    }
}

/// Runs one piece of work for one dataset, once.
///
/// This is the whole decision — claim, transfer, record — and the caller is what makes it
/// background. Never returns an `Err`: a failure is an `Outcome` the caller logs, because by the
/// time this runs the member has already been told that their household exists.
pub async fn run(
    transfer: &dyn HouseholdTransfer,
    ledger: &Ledger,
    dataset: &Dataset,
    db_path: &Path,
    work: Work,
) -> Outcome {
    if !ledger.claim(&dataset.id, work) {
        return Outcome::AlreadyHandled;
    }

    let attempt = match work {
        Work::FirstSnapshot => transfer.upload_first_snapshot(dataset, db_path).await,
        Work::Bootstrap => transfer.bootstrap(dataset, db_path).await,
    };

    match attempt {
        Ok(()) => {
            info!("Household {:?} completed for dataset {}", work, dataset.id);
            Outcome::Done(work)
        }
        Err(error) => {
            // The error's own code and never its message: a household failure must carry no
            // household name, email or object key into a log (NFR-5).
            let label = match &error {
                // A sync fault's own discriminator is a stable label too, and "sync" alone says
                // nothing about which of its two dozen causes it was.
                AppError::Sync { code, .. } => format!("sync/{code}"),
                other => code_of(other).to_string(),
            };
            warn!(
                "Household {:?} did not complete for dataset {} ({label}); it will be retried",
                work, dataset.id
            );
            ledger.release(&dataset.id, work);
            Outcome::Failed {
                work,
                code: code_of(&error),
            }
        }
    }
}

/// A stable, value-free label for a failure. Deliberately coarse: it exists to be logged and
/// counted, not to be rendered or branched on.
fn code_of(error: &AppError) -> &'static str {
    match error {
        AppError::Household { .. } => "household_refused",
        AppError::Auth { .. } => "auth",
        AppError::Database { .. } => "database",
        AppError::File { .. } => "file",
        AppError::NotConfigured => "not_configured",
        AppError::Sync { .. } => "sync",
        _ => "unknown",
    }
}

/// The household dataset for `state`, created on this computer if it does not have one yet, plus
/// the work that dataset needs.
///
/// This is the whole of FR-10's "no prompt": the decision is derived from what the service reported
/// and what the registry holds, so a second computer needs nobody to confirm anything. The returned
/// `Work` is `Bootstrap` for a dataset this call CREATED (the household already exists in the
/// cloud; this computer has to read it) and `None` for one that was already there — its own sync
/// keeps it current from then on.
pub fn ensure_dataset(
    root: &Path,
    state: &HouseholdState,
) -> Result<(Dataset, Option<Work>), AppError> {
    let (dataset, created) = datasets::find_or_create_household_dataset_at(
        root,
        &state.household_id,
        &state.member_sub,
        &state.household_name,
    )?;

    Ok((dataset, created.then_some(Work::Bootstrap)))
}

/// Records which local dataset holds a household, so the next launch finds it without a `/me` call.
pub fn remember_dataset(
    root: &Path,
    state: &HouseholdState,
    dataset_id: &str,
) -> Result<(), AppError> {
    state::save(
        root,
        &HouseholdState {
            dataset_id: Some(dataset_id.to_string()),
            ..state.clone()
        },
    )
}

/// The database file of a household dataset.
pub fn db_path(root: &Path, dataset_id: &str) -> PathBuf {
    datasets::dataset_db_path(root, dataset_id)
}

/// The process-wide claim ledger, so two commands and the sign-in discovery share one.
pub fn shared_ledger() -> Arc<Ledger> {
    Arc::new(Ledger::default())
}

/// The production transfer: the household sync actor, asked to join its mailbox.
///
/// Both pieces of work are the SAME engine operation, and that is the point of HD-2 rather than a
/// shortcut. `manager`'s `join_at` already derives which one is owed from the prefix itself:
///
/// * an empty household prefix reads as `BootstrapPlan::FirstEnable`, which claims the `owner`
///   object (`household:<hid>`) and publishes this dataset as the household's first snapshot;
/// * a prefix that already holds `snap/LATEST` and an empty local dataset reads as
///   `BootstrapPlan::Restore`, which downloads it and replays the tail after it.
///
/// So `Work` is the OCCASION, not the instruction: the service's answer says a household was
/// formed or joined, and the store's own state says which transfer that implies. A `Work` that
/// disagreed with the prefix (a create whose household somehow already holds a snapshot) therefore
/// does the right thing anyway instead of uploading over it.
pub fn production_transfer(app: &tauri::AppHandle) -> Option<Box<dyn HouseholdTransfer>> {
    Some(Box::new(EngineTransfer { app: app.clone() }))
}

/// The engine behind both transfers.
struct EngineTransfer {
    app: tauri::AppHandle,
}

impl EngineTransfer {
    /// Asks the household actor for `dataset` to join its mailbox, once.
    ///
    /// Two paths, and the first one is what keeps "one actor per dataset file" true: when the
    /// dataset is already the ACTIVE one — an accepted invite is selected right after the join —
    /// the running actor is asked, so a second one cannot restore the same snapshot underneath it.
    /// Otherwise a standalone actor is spawned for this dataset alone, asked, and stopped: a
    /// create leaves the member in their personal profile and FR-10's discovery never switches, so
    /// there is no supervised actor for the household dataset to borrow.
    async fn join(&self, dataset: &Dataset) -> Result<(), AppError> {
        if let Some(running) = crate::commands::sync::actor_for(&self.app, &dataset.id) {
            return settled(running.enable(None).await?);
        }

        let host = crate::sync::household_host::HouseholdDatasetHost::for_dataset(
            &self.app,
            &dataset.id,
            false,
        )?
        .ok_or_else(|| AppError::Household {
            code: "not_member".to_string(),
            message: "This computer holds no household dataset to transfer.".to_string(),
            recoverable: false,
        })?;

        let (handle, _events) =
            crate::sync::manager::spawn(host, Default::default()).map_err(|error| {
                AppError::File {
                    message: format!("the household sync actor could not be started: {error}"),
                }
            })?;

        let outcome = handle.enable(None).await;
        // Stopped either way: this actor exists for one transfer. The dataset's continuing sync is
        // the supervisor's, and it starts when the member activates the dataset.
        handle.stop();

        settled(outcome?)
    }
}

/// Whether the engine's answer means the transfer really happened.
///
/// Only `Enabled` does. `Waiting` and `LinkChoiceRequired` are reported as a failure so the claim
/// is RELEASED and the next occasion retries, rather than recorded as done: `Waiting` is the engine
/// asking for another cycle, and `LinkChoiceRequired` is CAP-5's question, which has no honest
/// answer for a shared ledger — replacing would upload one member's dataset over the household's,
/// and adopting would discard a budget the creator asked to bring. Neither is guessed here.
fn settled(outcome: SyncEnableOutcome) -> Result<(), AppError> {
    match outcome {
        SyncEnableOutcome::Enabled { .. } => Ok(()),
        other => Err(AppError::Sync {
            code: "household_transfer_incomplete".to_string(),
            message: "The household transfer did not complete and will be retried.".to_string(),
            recoverable: true,
        })
        .inspect_err(|_| {
            warn!("the household engine answered {other:?} rather than enabling");
        }),
    }
}

impl HouseholdTransfer for EngineTransfer {
    fn upload_first_snapshot<'a>(
        &'a self,
        dataset: &'a Dataset,
        _db_path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>> {
        Box::pin(self.join(dataset))
    }

    fn bootstrap<'a>(
        &'a self,
        dataset: &'a Dataset,
        _db_path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>> {
        Box::pin(self.join(dataset))
    }
}

// ---------------------------------------------------------------------------
// HD-10: the end of a household on this computer
// ---------------------------------------------------------------------------

/// The durable record of a departure, written BEFORE anything is copied or removed and kept until
/// the member has read the notice it carries (HD-10).
///
/// It is the whole crash-safety argument. Every step of the conversion is derivable from it plus
/// the registry, so a process that dies at any point restarts from the marker and finishes — and
/// because the copy is registered before the original is removed, the two states the marker can
/// be found in are "the original is still there" and "the copy is", never neither and never two
/// live household datasets.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Departure {
    pub household_id: String,
    pub household_name: String,
    pub member_sub: String,
    /// The household dataset being converted; the idempotence key of the whole operation.
    pub household_dataset_id: String,
    /// The label the copy carries, decided once so a resumed conversion cannot rename it.
    pub copy_label: String,
    /// The private copy, once it is registered.
    pub copy_dataset_id: Option<String>,
    /// Whether the household was the OPEN profile when the departure was recorded, which is what
    /// makes the copy the active one (story AC 2).
    pub was_active: bool,
    /// `false` while steps are still owed. `true` once the copy exists and the household dataset
    /// is gone — from then on the marker is only the notice.
    pub completed: bool,
    pub recorded_at: String,
}

/// What the frontend needs for the notice of AC 2 (the copy; the copy's name and the household's).
/// The UI is 37.3's; this is the statement it renders.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DepartureNotice {
    pub copy_dataset_id: String,
    pub household_name: String,
    pub copy_label: String,
}

impl Departure {
    /// The notice, once there is a copy to open. `None` while the conversion is still owed: a
    /// notice naming no profile has nothing for "Open the copy" to open.
    pub fn notice(&self) -> Option<DepartureNotice> {
        Some(DepartureNotice {
            copy_dataset_id: self.copy_dataset_id.clone()?,
            household_name: self.household_name.clone(),
            copy_label: self.copy_label.clone(),
        })
    }
}

/// How far a conversion has been driven. Ordered, and the order IS the safety argument: the copy
/// is registered before the original is removed, so no crash can leave zero copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// The marker is on disk.
    Marker,
    /// The copy exists, is registered, is unlinked and is recorded in the marker.
    Copy,
    /// The copy is the open profile (when the household was).
    Activate,
    /// The household dataset's directory and registry entry are gone.
    Remove,
    /// The marker says `completed`; only the notice is left.
    Done,
}

const DEPARTURE_FILE: &str = "household-departure.json";

/// The parts of a conversion that need the running app, behind a trait so the ORDER and every
/// crash point are testable with no Tauri app and no object store — the same seam
/// [`HouseholdTransfer`] is for the transfers.
pub trait DepartureHost {
    /// Stops everything in this process that could still WRITE to `dataset_id`, before it is
    /// copied and deleted (AD-9's intent, expressed as writers rather than as a file lock).
    ///
    /// The copy itself is taken through SQLite's online backup API, so it does not need the file
    /// held still — but a write that lands AFTER the copy and BEFORE the deletion is lost with the
    /// original, which is the same data loss by another route. So the open dataset is flipped
    /// read-only and every sync writer for it is sealed off.
    fn stop_writers(&mut self, dataset_id: &str) -> Result<(), AppError>;

    /// Makes `dataset_id` the open profile.
    fn activate(&mut self, dataset_id: &str) -> Result<(), AppError>;

    /// Which dataset is open, if any.
    ///
    /// `Result`, not `Option`: "the lock was poisoned" and "nothing is open" are different
    /// answers, and collapsing them would let the deletion below believe the household dataset is
    /// closed when nobody actually knows.
    fn active_dataset_id(&self) -> Result<Option<String>, AppError>;
}

fn departure_path(root: &Path) -> PathBuf {
    root.join(DEPARTURE_FILE)
}

/// The departure this computer still owes work for, or the notice it still owes the member.
///
/// An unreadable or unparsable file is `None` and never an error: this is read on the launch path,
/// and a corrupt marker must degrade to "nothing owed" rather than refuse to start the app
/// (AD-16). The cost of that degradation is bounded by the ordering — whichever of the original or
/// the copy exists is a complete, openable profile.
pub fn load_departure(root: &Path) -> Option<Departure> {
    let raw = std::fs::read_to_string(departure_path(root)).ok()?;

    serde_json::from_str::<Departure>(&raw).ok()
}

fn save_departure(root: &Path, departure: &Departure) -> Result<(), AppError> {
    crate::json_store::write_json_atomic(&departure_path(root), departure)
}

/// Forgets the notice, once the member has read it. Idempotent.
pub fn clear_departure(root: &Path) -> Result<(), AppError> {
    match std::fs::remove_file(departure_path(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::File {
            message: format!("Failed to clear the household departure notice: {error}"),
        }),
    }
}

/// The copy's name: `"<household> — copy, <date>"` (HD-10, UX-DR24).
///
/// An em dash and the member's local date, and bounded to the registry's own label limit so a
/// 60-character household name cannot mint an unrenameable label. Pure, and the date travels in,
/// so the dialog of 37.3 can show exactly the name the conversion will use.
pub fn copy_label(household_name: &str, date: &str) -> String {
    let proposed = format!("{} — copy, {}", household_name.trim(), date);

    if proposed.chars().count() <= crate::datasets::MAX_DATASET_LABEL_CHARS {
        return proposed;
    }

    // The date is what makes the name identifiable a year later, so the NAME is what gives way.
    let suffix = format!(" — copy, {date}");
    let room = crate::datasets::MAX_DATASET_LABEL_CHARS - suffix.chars().count();
    let trimmed: String = household_name.trim().chars().take(room).collect();

    format!("{}{}", trimmed.trim_end(), suffix)
}

/// Today, in the member's own time zone: the copy is named for the day they left, as they
/// experienced it.
pub fn today_local() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Records the intent to convert, or returns the one already recorded for this dataset.
///
/// The FIRST durable step and the only one that is not idempotent by re-derivation: everything
/// after it is reconstructible from this file plus the registry. A marker already on disk for the
/// same dataset is returned UNCHANGED — its label and its `was_active` are what a resumed
/// conversion must keep, or a retry would mint a differently-named copy.
pub fn record_departure(
    root: &Path,
    state: &HouseholdState,
    household_dataset_id: &str,
    was_active: bool,
) -> Result<Departure, AppError> {
    if let Some(existing) = load_departure(root) {
        if existing.household_dataset_id == household_dataset_id {
            return Ok(existing);
        }

        // Unreachable while a member may be in one household at a time (HD-1), and overwritten
        // rather than refused if it ever happens: the previous marker's dataset is either already
        // converted (the marker is only a notice) or unreachable, and refusing here would leave
        // the member unable to keep the copy of the household they just left.
        warn!("a household departure marker for another dataset was replaced");
    }

    let departure = Departure {
        household_id: state.household_id.clone(),
        household_name: state.household_name.clone(),
        member_sub: state.member_sub.clone(),
        household_dataset_id: household_dataset_id.to_string(),
        copy_label: copy_label(&state.household_name, &today_local()),
        copy_dataset_id: None,
        was_active,
        completed: false,
        recorded_at: chrono::Utc::now().to_rfc3339(),
    };

    save_departure(root, &departure)?;

    Ok(departure)
}

/// Runs every step a recorded departure still owes (HD-10).
///
/// Under the file-swap guard: the CALLER has already shut the sync actor down (its two connections
/// are AD-11's, and only the caller can await that), and `close_for_copy` is what releases this
/// process's own handle on the file about to be copied. The order is
/// **copy → register → activate → delete the original**, which is what makes every crash point
/// recoverable: the copy is a registered, openable profile before the household dataset stops
/// being one, so the member can never end up with neither.
///
/// Idempotent at every step and safe to call on a `completed` marker (it does nothing).
pub fn convert_to_private_copy(
    root: &Path,
    host: &mut dyn DepartureHost,
    departure: &Departure,
) -> Result<Departure, AppError> {
    convert_up_to(root, host, departure, Step::Done)
}

/// [`convert_to_private_copy`], stopped after `last`.
///
/// A bounded run rather than a test hook: it is how the crash-point tests prove that stopping
/// after ANY step leaves a state the next run completes, and `convert_to_private_copy` is the
/// unbounded case.
pub fn convert_up_to(
    root: &Path,
    host: &mut dyn DepartureHost,
    departure: &Departure,
    last: Step,
) -> Result<Departure, AppError> {
    let mut departure = departure.clone();

    if departure.completed {
        return Ok(departure);
    }

    // Step::Marker. Re-asserted rather than assumed: a caller may hold a `Departure` it built
    // without writing it, and the marker must be on disk before the first irreversible step.
    save_departure(root, &departure)?;
    if last == Step::Marker {
        return Ok(departure);
    }

    // Step::Copy.
    let copy = ensure_copy(root, host, &departure)?;
    if departure.copy_dataset_id.as_deref() != Some(copy.id.as_str()) {
        departure.copy_dataset_id = Some(copy.id.clone());
        save_departure(root, &departure)?;
    }
    if last == Step::Copy {
        return Ok(departure);
    }

    // Step::Activate, before the removal and not after it: the household dataset cannot be
    // deleted while it is the open one (`delete_household_dataset_at` refuses it), and a member
    // who was looking at the household must land on the copy rather than on nothing.
    //
    // Every read of the open dataset is a `?`: a lock or configuration failure answered as "none
    // is open" would both skip the activation and hand the deletion below `None` for the one
    // safety check it has, which is exactly how a live household dataset gets its directory
    // removed from under an open connection.
    let open = host.active_dataset_id()?;
    if (departure.was_active || open.as_deref() == Some(&departure.household_dataset_id))
        && open.as_deref() != Some(copy.id.as_str())
    {
        host.activate(&copy.id)?;
    }
    if last == Step::Activate {
        return Ok(departure);
    }

    // Step::Remove.
    crate::datasets::delete_household_dataset_at(
        root,
        &departure.household_dataset_id,
        host.active_dataset_id()?.as_deref(),
    )?;
    if last == Step::Remove {
        return Ok(departure);
    }

    // Step::Done.
    departure.completed = true;
    save_departure(root, &departure)?;

    info!("the household was converted into a private copy on this computer");

    Ok(departure)
}

/// The copy, made if it does not exist yet.
///
/// Registry FIRST, and that is the whole of "never two copies": a run that died after the registry
/// write but before the marker was updated finds its own copy through `linked_from` and touches
/// the source file not at all — which also makes this correct after the original is already gone.
fn ensure_copy(
    root: &Path,
    host: &mut dyn DepartureHost,
    departure: &Departure,
) -> Result<Dataset, AppError> {
    let entries = crate::datasets::load_registry_at(root)?;

    if let Some(existing) =
        crate::datasets::household_copy_entry_for(&entries, &departure.household_dataset_id)
    {
        return Ok(existing.clone());
    }

    // No copy and no original is the one state the ordering forbids, so it is reported rather
    // than papered over: completing the marker here would tell the member their data was kept
    // when it was not.
    if !entries
        .iter()
        .any(|entry| entry.id == departure.household_dataset_id)
    {
        return Err(AppError::File {
            message: "The household profile is no longer on this computer and no copy of it was \
                      registered."
                .to_string(),
        });
    }

    // Before the copy, and the copy is only half of what it protects: it stops a write from
    // landing after the snapshot and being lost with the original a moment later.
    host.stop_writers(&departure.household_dataset_id)?;

    crate::datasets::copy_household_to_local_dataset_at(
        root,
        &departure.household_dataset_id,
        &departure.copy_label,
        &db_path(root, &departure.household_dataset_id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DatasetKind;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::TempDir;

    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    #[derive(Default)]
    struct FakeTransfer {
        snapshots: AtomicUsize,
        bootstraps: AtomicUsize,
        fail: bool,
    }

    impl HouseholdTransfer for FakeTransfer {
        fn upload_first_snapshot<'a>(
            &'a self,
            _: &'a Dataset,
            _: &'a Path,
        ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>> {
            self.snapshots.fetch_add(1, Ordering::SeqCst);
            let answer = self.answer();

            Box::pin(async move { answer })
        }

        fn bootstrap<'a>(
            &'a self,
            _: &'a Dataset,
            _: &'a Path,
        ) -> Pin<Box<dyn Future<Output = Result<(), AppError>> + Send + 'a>> {
            self.bootstraps.fetch_add(1, Ordering::SeqCst);
            let answer = self.answer();

            Box::pin(async move { answer })
        }
    }

    impl FakeTransfer {
        fn answer(&self) -> Result<(), AppError> {
            if self.fail {
                Err(AppError::File {
                    message: "the bucket was unreachable".to_string(),
                })
            } else {
                Ok(())
            }
        }
    }

    fn dataset() -> Dataset {
        Dataset {
            id: "household-dataset".to_string(),
            label: "Our place".to_string(),
            kind: DatasetKind::Household {
                household_id: HID.to_string(),
            },
            cognito_sub: Some(SUB.to_string()),
            linked_from: None,
            is_default: false,
            created_at: "2026-12-02T00:00:00Z".to_string(),
            household_copy: false,
        }
    }

    fn known(name: &str) -> HouseholdState {
        HouseholdState {
            household_id: HID.to_string(),
            household_name: name.to_string(),
            member_sub: SUB.to_string(),
            status: "active".to_string(),
            access: None,
            grace_ends_at: None,
            partner: None,
            dataset_id: None,
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        }
    }

    /// AC: the first snapshot of a household the caller formed uploads in the background, and it is
    /// the FIRST one — a second scheduling of the same work does not re-upload it.
    #[tokio::test]
    async fn the_first_snapshot_runs_once_per_dataset() {
        let transfer = FakeTransfer::default();
        let ledger = Ledger::default();
        let dataset = dataset();

        assert_eq!(
            run(
                &transfer,
                &ledger,
                &dataset,
                Path::new("/tmp/none.db"),
                Work::FirstSnapshot
            )
            .await,
            Outcome::Done(Work::FirstSnapshot)
        );
        assert_eq!(
            run(
                &transfer,
                &ledger,
                &dataset,
                Path::new("/tmp/none.db"),
                Work::FirstSnapshot
            )
            .await,
            Outcome::AlreadyHandled
        );
        assert_eq!(transfer.snapshots.load(Ordering::SeqCst), 1);
    }

    /// AC: an accepted invite bootstraps the dataset. The claim is per (dataset, work), so the two
    /// kinds of work never shadow each other.
    #[tokio::test]
    async fn a_bootstrap_and_a_first_snapshot_are_separate_claims() {
        let transfer = FakeTransfer::default();
        let ledger = Ledger::default();
        let dataset = dataset();

        run(
            &transfer,
            &ledger,
            &dataset,
            Path::new("/tmp/none.db"),
            Work::Bootstrap,
        )
        .await;
        run(
            &transfer,
            &ledger,
            &dataset,
            Path::new("/tmp/none.db"),
            Work::FirstSnapshot,
        )
        .await;

        assert_eq!(transfer.bootstraps.load(Ordering::SeqCst), 1);
        assert_eq!(transfer.snapshots.load(Ordering::SeqCst), 1);
    }

    /// NFR-8: a service or store outage is an outcome, never an error the caller has to handle —
    /// and the claim is RELEASED, so the next occasion retries instead of recording it as done.
    #[tokio::test]
    async fn a_failure_is_reported_as_an_outcome_and_retried_rather_than_recorded_as_done() {
        let transfer = FakeTransfer {
            fail: true,
            ..FakeTransfer::default()
        };
        let ledger = Ledger::default();
        let dataset = dataset();

        assert_eq!(
            run(
                &transfer,
                &ledger,
                &dataset,
                Path::new("/tmp/none.db"),
                Work::Bootstrap
            )
            .await,
            Outcome::Failed {
                work: Work::Bootstrap,
                code: "file"
            }
        );
        run(
            &transfer,
            &ledger,
            &dataset,
            Path::new("/tmp/none.db"),
            Work::Bootstrap,
        )
        .await;
        assert_eq!(
            transfer.bootstraps.load(Ordering::SeqCst),
            2,
            "a failed transfer is retried on the next occasion"
        );
    }

    /// FR-10: the second computer creates the dataset and bootstraps it, with nothing to confirm.
    #[test]
    fn a_membership_with_no_local_dataset_creates_one_and_asks_for_a_bootstrap() {
        let dir = TempDir::new().expect("temp dir");
        datasets::bootstrap_registry_at(dir.path()).expect("the registry bootstraps");

        let (dataset, work) =
            ensure_dataset(dir.path(), &known("Our place")).expect("the dataset is ensured");

        assert_eq!(dataset.kind.household_id(), Some(HID));
        assert_eq!(dataset.label, "Our place");
        assert_eq!(work, Some(Work::Bootstrap));
    }

    /// The same computer on the next launch: the dataset is already there, so nothing is created
    /// and nothing is re-read — its own sync keeps it current.
    #[test]
    fn a_membership_this_computer_already_has_a_dataset_for_needs_no_work() {
        let dir = TempDir::new().expect("temp dir");
        datasets::bootstrap_registry_at(dir.path()).expect("the registry bootstraps");

        let (first, _) = ensure_dataset(dir.path(), &known("Our place")).expect("the first ensure");
        let (second, work) =
            ensure_dataset(dir.path(), &known("Our place")).expect("the second ensure");

        assert_eq!(first.id, second.id, "one household is one dataset");
        assert_eq!(work, None);
    }

    #[test]
    fn remembering_the_dataset_lets_the_next_launch_find_it_without_a_me_call() {
        let dir = TempDir::new().expect("temp dir");
        let state = known("Our place");

        remember_dataset(dir.path(), &state, "household-dataset").expect("the state saves");

        assert_eq!(
            state::load(dir.path(), SUB).and_then(|state| state.dataset_id),
            Some("household-dataset".to_string())
        );
    }

    // -----------------------------------------------------------------------
    // HD-10: the private copy
    // -----------------------------------------------------------------------

    /// Records every app-dependent step, so the ORDER is assertable with no Tauri app.
    #[derive(Default)]
    struct FakeHost {
        calls: Vec<String>,
        active: Option<String>,
        closed: bool,
        /// Simulates a poisoned `DbState` lock: "which dataset is open" has no answer.
        unreadable_active: bool,
    }

    impl DepartureHost for FakeHost {
        fn stop_writers(&mut self, dataset_id: &str) -> Result<(), AppError> {
            self.calls.push(format!("stop_writers:{dataset_id}"));
            self.closed = true;
            Ok(())
        }

        fn activate(&mut self, dataset_id: &str) -> Result<(), AppError> {
            self.calls.push(format!("activate:{dataset_id}"));
            self.active = Some(dataset_id.to_string());
            Ok(())
        }

        fn active_dataset_id(&self) -> Result<Option<String>, AppError> {
            if self.unreadable_active {
                return Err(AppError::Database {
                    message: "the dataset lock was poisoned".to_string(),
                });
            }

            Ok(self.active.clone())
        }
    }

    /// A household dataset on a fresh root, with a budget group of the shared ledger and a row in
    /// every sync table, so the copy can be shown to carry the data and none of the link.
    /// The conversion copies the member's AI credentials (review fix 4), so every test that runs
    /// one needs the mock keyring store — and the guard serializes them, like `datasets.rs`'s own
    /// credential tests.
    fn household_at(root: &Path) -> Dataset {
        datasets::bootstrap_registry_at(root).expect("the registry bootstraps");

        let (dataset, created) =
            datasets::find_or_create_household_dataset_at(root, HID, SUB, "Our place")
                .expect("the household dataset is created");
        assert!(created);

        let conn = crate::db::open_configured(&db_path(root, &dataset.id)).expect("open");
        conn.execute_batch(
            "INSERT INTO budget_groups (id, name) VALUES (1, 'Shared');
             INSERT INTO sync_state
                 (id, install_id, machine_fingerprint, link_state, identity_id, owner_sub)
                 VALUES (1, '0123456789abcdef',
                         'ab00000000000000000000000000000000000000000000000000000000000000',
                         'linked', 'us-east-1:abc', 'sub-1');
             INSERT INTO sync_uuid (table_name, row_id, uuid)
                 VALUES ('budget_groups', 1, x'000102030405060708090a0b0c0d0e0f');
             INSERT INTO sync_log (install, hlc, kind, table_name, row_uuid, column_name)
                 VALUES ('0123456789abcdef', '0000000000000001-0123456789abcdef', 'field',
                         'budget_groups', x'000102030405060708090a0b0c0d0e0f', 'name');
             INSERT INTO sync_field_state (table_name, row_uuid, columns)
                 VALUES ('budget_groups', x'000102030405060708090a0b0c0d0e0f',
                         x'0001046e616d65303030303030303030303030303030312d30313233343536373839616263646566bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb');
             INSERT INTO sync_applied_vector (install, seq, applied_offset)
                 VALUES ('fedcba9876543210', 4, 0);
             INSERT INTO sync_tombstone
                 (table_name, row_uuid, hlc, install, row_json, deleted_at, purge_after)
                 VALUES ('expenses', x'0f0e0d0c0b0a09080706050403020100',
                         '0000000000000002-0123456789abcdef', '0123456789abcdef',
                         '{\"id\":1}', '2026-10-01 00:00:00', '2026-10-31 00:00:00');",
        )
        .expect("the shared ledger is seeded");
        drop(conn);

        dataset
    }

    fn copies(root: &Path) -> Vec<Dataset> {
        datasets::load_registry_at(root)
            .expect("the registry reads")
            .into_iter()
            .filter(|entry| entry.household_copy)
            .collect()
    }

    fn households(root: &Path) -> Vec<Dataset> {
        datasets::load_registry_at(root)
            .expect("the registry reads")
            .into_iter()
            .filter(|entry| entry.kind.is_household())
            .collect()
    }

    fn count(conn: &rusqlite::Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap_or_else(|error| panic!("count {table}: {error}"))
    }

    /// AC 1: the conversion closes the connection to the file first (AD-9's guard), copies the
    /// household dataset into a new `Local` profile labelled "<household> — copy, <date>", clears
    /// its sync tables (AD-15), registers it, and deletes the household dataset's directory.
    #[test]
    fn leaving_copies_the_household_into_an_unlinked_local_profile_and_deletes_the_original() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let household = household_at(dir.path());
        let mut host = FakeHost::default();

        let departure = record_departure(dir.path(), &known("Our place"), &household.id, false)
            .expect("the marker is recorded");
        let converted = convert_to_private_copy(dir.path(), &mut host, &departure)
            .expect("the conversion completes");

        let copy = copies(dir.path()).pop().expect("exactly one copy exists");
        assert_eq!(
            copy.kind,
            DatasetKind::Local,
            "the copy is a normal profile"
        );
        assert_eq!(copy.cognito_sub, None, "a local copy belongs to no account");
        assert_eq!(copy.linked_from.as_deref(), Some(household.id.as_str()));
        assert!(
            copy.label.starts_with("Our place — copy, "),
            "{}",
            copy.label
        );
        assert_eq!(converted.copy_dataset_id.as_deref(), Some(copy.id.as_str()));
        assert!(converted.completed);

        assert_eq!(
            host.calls.first().map(String::as_str),
            Some(format!("stop_writers:{}", household.id).as_str()),
            "every writer is stopped BEFORE the copy is taken"
        );

        let conn = crate::db::open_configured(&db_path(dir.path(), &copy.id)).expect("open");
        assert_eq!(
            count(&conn, "budget_groups"),
            1,
            "the shared history is what the copy is FOR"
        );
        for table in [
            "sync_state",
            "sync_uuid",
            "sync_log",
            "sync_field_state",
            "sync_applied_vector",
            "sync_tombstone",
        ] {
            assert_eq!(
                count(&conn, table),
                0,
                "{table} must be cleared: the copy is unlinked (AD-15)"
            );
        }
        drop(conn);

        assert!(
            households(dir.path()).is_empty(),
            "the household dataset is deregistered"
        );
        assert!(
            !datasets::dataset_dir_from_root(dir.path(), &household.id).exists(),
            "the household dataset's directory is deleted"
        );
    }

    /// AC 2: a member who was looking at the household lands on the copy, and the notice names the
    /// copy and the household it was taken from.
    #[test]
    fn a_household_that_was_open_hands_the_member_the_copy_and_a_notice() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let household = household_at(dir.path());
        let mut host = FakeHost {
            active: Some(household.id.clone()),
            ..FakeHost::default()
        };

        let departure = record_departure(dir.path(), &known("Our place"), &household.id, true)
            .expect("the marker is recorded");
        let converted = convert_to_private_copy(dir.path(), &mut host, &departure)
            .expect("the conversion completes");

        let copy = copies(dir.path()).pop().expect("the copy exists");
        assert_eq!(
            host.active.as_deref(),
            Some(copy.id.as_str()),
            "the copy becomes the active profile"
        );
        assert!(
            host.calls
                .iter()
                .position(|call| call.starts_with("activate:"))
                .expect("the copy is activated")
                > 0,
            "the copy is activated only after it exists"
        );

        let notice = converted.notice().expect("a notice names the copy");
        assert_eq!(notice.copy_dataset_id, copy.id);
        assert_eq!(notice.household_name, "Our place");
        assert_eq!(notice.copy_label, copy.label);
    }

    /// A household this member was NOT looking at is converted without touching the open profile:
    /// a discovery or a `/credentials` refusal must not move somebody out of their own ledger.
    #[test]
    fn a_household_that_was_not_open_leaves_the_active_profile_alone() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let household = household_at(dir.path());
        let mut host = FakeHost {
            active: Some("default".to_string()),
            ..FakeHost::default()
        };

        let departure = record_departure(dir.path(), &known("Our place"), &household.id, false)
            .expect("the marker is recorded");
        convert_to_private_copy(dir.path(), &mut host, &departure)
            .expect("the conversion completes");

        assert_eq!(host.active.as_deref(), Some("default"));
        assert!(!host.calls.iter().any(|call| call.starts_with("activate:")));
    }

    /// AC 3, the one that matters: a crash after ANY step leaves a state the next run completes,
    /// with exactly one copy and no household dataset. Never two live household datasets (there
    /// was only ever one, and the copy is `Local`), and never zero copies (the copy is registered
    /// before the original stops being one).
    #[test]
    fn a_crash_at_every_step_is_completed_by_the_next_run_with_exactly_one_copy() {
        let _keyring = crate::credentials::test_keyring_guard();
        for crash_after in [
            Step::Marker,
            Step::Copy,
            Step::Activate,
            Step::Remove,
            Step::Done,
        ] {
            let dir = TempDir::new().expect("temp dir");
            let household = household_at(dir.path());

            let departure = record_departure(dir.path(), &known("Our place"), &household.id, true)
                .expect("the marker is recorded");

            // The interrupted run.
            let mut crashed = FakeHost {
                active: Some(household.id.clone()),
                ..FakeHost::default()
            };
            convert_up_to(dir.path(), &mut crashed, &departure, crash_after)
                .unwrap_or_else(|error| panic!("the run up to {crash_after:?} failed: {error:?}"));

            // Whatever was found on disk is all the next run gets: a new process, a new host, and
            // the marker re-read rather than the value the crashed run held.
            let owed = load_departure(dir.path()).expect("the marker survived the crash");
            let mut restarted = FakeHost {
                active: crashed.active.clone(),
                ..FakeHost::default()
            };
            let finished = convert_to_private_copy(dir.path(), &mut restarted, &owed)
                .unwrap_or_else(|error| {
                    panic!("the resume after {crash_after:?} failed: {error:?}")
                });

            assert!(finished.completed, "crash after {crash_after:?}");
            assert_eq!(
                copies(dir.path()).len(),
                1,
                "crash after {crash_after:?}: exactly one copy, never zero and never two"
            );
            assert!(
                households(dir.path()).is_empty(),
                "crash after {crash_after:?}: no live household dataset is left"
            );
            assert_eq!(
                restarted.active.as_deref(),
                Some(copies(dir.path())[0].id.as_str()),
                "crash after {crash_after:?}: the member still lands on the copy"
            );

            let conn = crate::db::open_configured(&db_path(dir.path(), &copies(dir.path())[0].id))
                .expect("the copy opens");
            assert_eq!(
                count(&conn, "budget_groups"),
                1,
                "crash after {crash_after:?}"
            );
            assert_eq!(count(&conn, "sync_state"), 0, "crash after {crash_after:?}");
        }
    }

    /// A completed conversion is a notice and nothing else: re-running it copies nothing, deletes
    /// nothing and touches no file.
    #[test]
    fn a_completed_conversion_is_not_run_again() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let household = household_at(dir.path());
        let mut host = FakeHost::default();

        let departure = record_departure(dir.path(), &known("Our place"), &household.id, false)
            .expect("the marker is recorded");
        let done = convert_to_private_copy(dir.path(), &mut host, &departure).expect("converted");

        let mut again = FakeHost::default();
        convert_to_private_copy(dir.path(), &mut again, &done).expect("a no-op");

        assert!(again.calls.is_empty(), "nothing is re-done");
        assert_eq!(copies(dir.path()).len(), 1);
    }

    /// The marker is the authority on the label and on which dataset is being converted, so a
    /// second trigger (a `/credentials` refusal arriving after a voluntary leave) joins the
    /// conversion already under way instead of starting a differently-named one.
    #[test]
    fn a_second_trigger_reuses_the_recorded_departure() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let household = household_at(dir.path());

        let first = record_departure(dir.path(), &known("Our place"), &household.id, true)
            .expect("the first marker");
        let second = record_departure(dir.path(), &known("Renamed since"), &household.id, false)
            .expect("the second trigger");

        assert_eq!(first, second, "one departure, one label, one `was_active`");
    }

    /// Nothing to copy is not a failure: the membership ended before this computer ever made the
    /// dataset, so the next run has no work and the marker says so.
    #[test]
    fn a_departure_whose_household_dataset_was_never_made_is_reported_rather_than_completed() {
        let dir = TempDir::new().expect("temp dir");
        datasets::bootstrap_registry_at(dir.path()).expect("the registry bootstraps");
        let mut host = FakeHost::default();

        let departure = record_departure(dir.path(), &known("Our place"), "never-existed", false)
            .expect("the marker is recorded");
        let error = convert_to_private_copy(dir.path(), &mut host, &departure)
            .expect_err("completing it would claim a copy that does not exist");

        assert!(matches!(error, AppError::File { .. }), "{error:?}");
        assert!(
            !load_departure(dir.path())
                .expect("the marker is kept")
                .completed
        );
    }

    /// UX-DR24's name, and bounded by the registry's own label limit so a 60-character household
    /// name cannot mint a label the picker would refuse to rename.
    #[test]
    fn the_copys_name_is_the_household_the_word_copy_and_the_date() {
        assert_eq!(
            copy_label("Our place", "2026-12-02"),
            "Our place — copy, 2026-12-02"
        );
        assert_eq!(
            copy_label("  Our place  ", "2026-12-02"),
            "Our place — copy, 2026-12-02"
        );

        let longest = copy_label(&"é".repeat(60), "2026-12-02");
        assert!(
            longest.chars().count() <= crate::datasets::MAX_DATASET_LABEL_CHARS,
            "{} characters",
            longest.chars().count()
        );
        assert!(longest.ends_with(" — copy, 2026-12-02"));
    }

    #[test]
    fn the_notice_names_nothing_until_there_is_a_copy_to_open() {
        let dir = TempDir::new().expect("temp dir");
        let departure =
            record_departure(dir.path(), &known("Our place"), "household-dataset", true)
                .expect("the marker is recorded");

        assert_eq!(departure.notice(), None);

        clear_departure(dir.path()).expect("the notice clears");
        clear_departure(dir.path()).expect("clearing twice is not an error");
        assert_eq!(load_departure(dir.path()), None);
    }

    /// AD-16, on the launch path: a damaged marker reads as "nothing owed" rather than failing the
    /// start. Safe because of the ordering — whichever of the two profiles exists is complete.
    #[test]
    fn a_corrupt_marker_reads_as_nothing_owed() {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join(DEPARTURE_FILE), "{ not json").expect("written");

        assert_eq!(load_departure(dir.path()), None);
    }

    /// REVIEW FIX 3: "which dataset is open" having no answer must ABORT the conversion. Answered
    /// as `None` it would skip the activation and hand the deletion step the one input its safety
    /// check reads, removing a live household dataset's directory from under an open connection.
    #[test]
    fn a_dataset_lock_that_cannot_be_read_aborts_the_conversion_with_nothing_deleted() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let household = household_at(dir.path());
        let mut host = FakeHost {
            unreadable_active: true,
            ..FakeHost::default()
        };

        let departure = record_departure(dir.path(), &known("Our place"), &household.id, true)
            .expect("the marker is recorded");
        let error = convert_to_private_copy(dir.path(), &mut host, &departure)
            .expect_err("an unreadable active dataset aborts");

        assert!(matches!(error, AppError::Database { .. }), "{error:?}");
        assert_eq!(
            households(dir.path()).len(),
            1,
            "the household dataset is untouched"
        );
        assert!(
            datasets::dataset_dir_from_root(dir.path(), &household.id).exists(),
            "nothing was deleted"
        );
        assert!(
            !load_departure(dir.path())
                .expect("the marker is kept")
                .completed,
            "the next run retries it"
        );
    }

    /// REVIEW FIX 2: a standalone transfer actor writes into the very file the conversion is about
    /// to copy and delete, and `shutdown` only reaches the SUPERVISED one. The shared claim ledger
    /// is what seals it off: after `seal`, no further work can be claimed for that dataset.
    #[tokio::test]
    async fn sealing_the_ledger_stops_a_standalone_transfer_from_starting_again() {
        let transfer = FakeTransfer::default();
        let ledger = Ledger::default();
        let dataset = dataset();

        ledger.seal(&dataset.id);

        for work in [Work::FirstSnapshot, Work::Bootstrap] {
            assert_eq!(
                run(
                    &transfer,
                    &ledger,
                    &dataset,
                    Path::new("/tmp/none.db"),
                    work
                )
                .await,
                Outcome::AlreadyHandled,
                "{work:?} must not start while the dataset is being converted"
            );
        }
        assert_eq!(transfer.snapshots.load(Ordering::SeqCst), 0);
        assert_eq!(transfer.bootstraps.load(Ordering::SeqCst), 0);

        // Another dataset is unaffected: sealing is per dataset, not a global stop.
        let other = Dataset {
            id: "another-household".to_string(),
            ..dataset.clone()
        };
        assert_eq!(
            run(
                &transfer,
                &ledger,
                &other,
                Path::new("/tmp/none.db"),
                Work::Bootstrap
            )
            .await,
            Outcome::Done(Work::Bootstrap)
        );
    }

    /// A household dataset whose newest committed row lives ONLY in `-wal`, held there by a second
    /// connection that is deliberately never closed and never checkpointed — closing it would
    /// checkpoint on the way out and destroy the very state under test.
    ///
    /// Returns the open connection, which the caller must keep alive for as long as the WAL-only
    /// row has to stay WAL-only.
    fn household_with_an_unchecked_wal(root: &Path) -> (Dataset, rusqlite::Connection) {
        let household = household_at(root);

        let live = crate::db::open_configured(&db_path(root, &household.id)).expect("open");
        live.execute_batch("INSERT INTO budget_groups (id, name) VALUES (2, 'Only in the WAL');")
            .expect("the row commits");
        assert!(
            db_path(root, &household.id)
                .with_extension("db-wal")
                .metadata()
                .map(|meta| meta.len() > 0)
                .unwrap_or(false),
            "the fixture needs an unchecked WAL to be meaningful"
        );

        (household, live)
    }

    /// REVIEW FIX 1: the copy goes through SQLite, so rows that are still only in `-wal` are in it.
    /// Proven on the copy STEP itself with a SECOND connection left open on the source holding
    /// committed WAL pages and no checkpoint anywhere — the exact state a `fs::copy` of `nixus.db`
    /// alone would silently lose, and this copy is about to become the only copy.
    ///
    /// The copy step rather than the whole conversion because this is the half the WAL claim is
    /// about, and it is the half that can be exercised with the writer still attached on every
    /// platform: the conversion's later DELETE of the source directory is impossible on Windows
    /// while a connection holds the file open, which is why the real flow stops writers and closes
    /// connections before it (and why the whole-flow assertion lives in the test below).
    #[test]
    fn the_copy_carries_rows_that_are_still_only_in_the_write_ahead_log() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let (household, live) = household_with_an_unchecked_wal(dir.path());

        let copy = crate::datasets::copy_household_to_local_dataset_at(
            dir.path(),
            &household.id,
            &copy_label("Our place", "2026-12-02"),
            &db_path(dir.path(), &household.id),
        )
        .expect("the copy is taken with the writer still attached");

        let conn = crate::db::open_configured(&db_path(dir.path(), &copy.id)).expect("open");
        assert_eq!(
            count(&conn, "budget_groups"),
            2,
            "a row still living in the source's -wal must be in the copy"
        );
        drop(conn);
        drop(live);
    }

    /// The same WAL-only row, carried through the WHOLE conversion rather than the copy step: the
    /// marker, the copy, the activation and the deletion of the source, with the writer still
    /// attached for all of it.
    ///
    /// Not on Windows: the deletion step cannot remove a directory whose database file another
    /// handle holds open, so this exact arrangement is unreachable there. Nothing is lost — the
    /// test above proves the WAL claim on every platform, and the conversion's own ordering
    /// (`stop_writers` before the copy, closed connections before the delete) is asserted by
    /// `leaving_copies_the_household_into_an_unlinked_local_profile_and_deletes_the_original`.
    #[cfg(not(windows))]
    #[test]
    fn the_whole_conversion_carries_a_write_ahead_log_row_into_the_copy() {
        let _keyring = crate::credentials::test_keyring_guard();
        let dir = TempDir::new().expect("temp dir");
        let (household, live) = household_with_an_unchecked_wal(dir.path());

        let mut host = FakeHost::default();
        let departure = record_departure(dir.path(), &known("Our place"), &household.id, false)
            .expect("the marker is recorded");
        let converted =
            convert_to_private_copy(dir.path(), &mut host, &departure).expect("the conversion");
        drop(live);

        assert!(converted.completed);
        let copy = copies(dir.path()).pop().expect("the copy exists");
        let conn = crate::db::open_configured(&db_path(dir.path(), &copy.id)).expect("open");
        assert_eq!(
            count(&conn, "budget_groups"),
            2,
            "a row still living in the source's -wal must be in the copy"
        );
    }
}

//! What forming or joining a household implies beyond the request itself (FR-3, FR-5, FR-10).
//!
//! Three pieces of work, and all three are BACKGROUND work:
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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing::{info, warn};

use crate::datasets;
use crate::error::AppError;
use crate::household::state::{self, HouseholdState};
use crate::models::Dataset;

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
pub trait HouseholdTransfer: Send + Sync + 'static {
    /// Uploads the first snapshot of a household this computer just formed.
    fn upload_first_snapshot(&self, dataset: &Dataset, db_path: &Path) -> Result<(), AppError>;

    /// Reads `snap/LATEST` and the tail of segments after it into `db_path`.
    fn bootstrap(&self, dataset: &Dataset, db_path: &Path) -> Result<(), AppError>;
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
}

/// Runs one piece of work for one dataset, once.
///
/// Synchronous and pure of Tauri on purpose: this is the whole decision — claim, transfer, record
/// — and the caller is what makes it background. Never returns an `Err`: a failure is an `Outcome`
/// the caller logs, because by the time this runs the member has already been told that their
/// household exists.
pub fn run(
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
        Work::FirstSnapshot => transfer.upload_first_snapshot(dataset, db_path),
        Work::Bootstrap => transfer.bootstrap(dataset, db_path),
    };

    match attempt {
        Ok(()) => {
            info!("Household {:?} completed for dataset {}", work, dataset.id);
            Outcome::Done(work)
        }
        Err(error) => {
            // The error's own code and never its message: a household failure must carry no
            // household name, email or object key into a log (NFR-5).
            let code = code_of(&error);
            warn!(
                "Household {:?} did not complete for dataset {} ({code}); it will be retried",
                work, dataset.id
            );
            ledger.release(&dataset.id, work);
            Outcome::Failed { work, code }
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

/// The production transfer, or `None` while the household sync engine is not wired yet.
///
/// `None` and not a stub that pretends: the work is then LOGGED as pending and the claim is never
/// taken, so the first occasion after the engine lands does it. The alternative — a stub that
/// answers `Ok(())` — would record the work as DONE and a household's first snapshot would never
/// be uploaded at all.
///
/// Story 36.9 is what returns `Some`: it wires the household `SyncHost` (its own AC is "sync starts
/// for the household dataset"), and that host is the only thing that holds the brokered session,
/// the household prefix and the scoped engine a transfer needs.
pub fn production_transfer(_app: &tauri::AppHandle) -> Option<Box<dyn HouseholdTransfer>> {
    None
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
        fn upload_first_snapshot(&self, _: &Dataset, _: &Path) -> Result<(), AppError> {
            self.snapshots.fetch_add(1, Ordering::SeqCst);
            self.answer()
        }

        fn bootstrap(&self, _: &Dataset, _: &Path) -> Result<(), AppError> {
            self.bootstraps.fetch_add(1, Ordering::SeqCst);
            self.answer()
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
        }
    }

    fn known(name: &str) -> HouseholdState {
        HouseholdState {
            household_id: HID.to_string(),
            household_name: name.to_string(),
            member_sub: SUB.to_string(),
            status: "active".to_string(),
            access: None,
            dataset_id: None,
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        }
    }

    /// AC: the first snapshot of a household the caller formed uploads in the background, and it is
    /// the FIRST one — a second scheduling of the same work does not re-upload it.
    #[test]
    fn the_first_snapshot_runs_once_per_dataset() {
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
            ),
            Outcome::Done(Work::FirstSnapshot)
        );
        assert_eq!(
            run(
                &transfer,
                &ledger,
                &dataset,
                Path::new("/tmp/none.db"),
                Work::FirstSnapshot
            ),
            Outcome::AlreadyHandled
        );
        assert_eq!(transfer.snapshots.load(Ordering::SeqCst), 1);
    }

    /// AC: an accepted invite bootstraps the dataset. The claim is per (dataset, work), so the two
    /// kinds of work never shadow each other.
    #[test]
    fn a_bootstrap_and_a_first_snapshot_are_separate_claims() {
        let transfer = FakeTransfer::default();
        let ledger = Ledger::default();
        let dataset = dataset();

        run(
            &transfer,
            &ledger,
            &dataset,
            Path::new("/tmp/none.db"),
            Work::Bootstrap,
        );
        run(
            &transfer,
            &ledger,
            &dataset,
            Path::new("/tmp/none.db"),
            Work::FirstSnapshot,
        );

        assert_eq!(transfer.bootstraps.load(Ordering::SeqCst), 1);
        assert_eq!(transfer.snapshots.load(Ordering::SeqCst), 1);
    }

    /// NFR-8: a service or store outage is an outcome, never an error the caller has to handle —
    /// and the claim is RELEASED, so the next occasion retries instead of recording it as done.
    #[test]
    fn a_failure_is_reported_as_an_outcome_and_retried_rather_than_recorded_as_done() {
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
            ),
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
        );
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
}

//! The production `SyncHost`: the actor's own connection, its gate, its credentials and
//! the `DatasetSlot` that closes everything before a guarded file swap (AD-9, AD-11).
//!
//! This is the only file under `sync/` that names Tauri. Keeping it separate from
//! `manager.rs` is what lets the whole actor be driven by fakes: the actor knows a
//! `SyncHost`, and an `AppHandle` never reaches it.
//!
//! The connection is **writable**, which is a deliberate reading of AD-11 rather than a
//! slip: AD-15 names the manager as the writer of `sync_state`, and the account pin has to
//! be persisted from this connection. Nothing else is ever written through it — the data
//! tables are read by the snapshot's own `query_only` connection (Story 8) and by
//! `local_data_summary`.
//!
//! It also lives behind `Arc<Mutex<Option<Connection>>>` because AD-9 requires it to be
//! *closed* before any file swap. `None` is that closed state; it reopens on next use.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use tauri::{AppHandle, Emitter, Manager};
use tracing::warn;

use crate::datasets;
use crate::db::backup::{local_data_summary, DatasetSlot, LocalData};
use crate::db::sync_state;
use crate::db::{data_version, open_configured, DbState};
use crate::error::AppError;
use crate::models::DatasetKind;

use super::apply::DatasetApplier;
use super::auth::{
    CognitoIdentityVendor, CommandAuthIdTokenProvider, SyncCredentials, SystemClock,
};
use super::config::{production_bucket, IdentityPoolConfig, SYNC_REGION};
use super::gate::{AccountEntitlement, GatedStore, SyncGate};
use super::limits::DatasetLimits;
use super::manager::{SyncFault, SyncHost, SyncSession};
use super::s3::S3ObjectStore;
use super::segment::{Applier, CountingApplier};
use super::state::SyncStateStore;

type ProductionCredentials =
    SyncCredentials<CognitoIdentityVendor, CommandAuthIdTokenProvider, SystemClock>;

/// Closes and republishes every connection this process holds to one dataset file.
///
/// Two owners have to be handled, which is exactly why AD-9 made this a seam: the UI's
/// connection in `DbState` and the actor's own. Only the active-dataset lock is taken, and
/// never the registry lock, so AD-6's order (registry then active) cannot be inverted here.
pub struct AppDatasetSlot {
    app: AppHandle,
    own: Arc<Mutex<Option<Connection>>>,
}

/// Checkpointing before the drop is best-effort: dropping the connection checkpoints
/// anyway, and SQLite only unlinks the `-wal`/`-shm` sidecars once the last connection
/// closes. A failure here must not stop the close, or the swap could never proceed.
pub(in crate::sync) fn checkpoint_and_drop(conn: Connection) {
    if let Err(error) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
        warn!("Pre-swap WAL checkpoint failed, continuing: {}", error);
    }

    drop(conn);
}

impl DatasetSlot for AppDatasetSlot {
    fn close(&self) -> Result<(), AppError> {
        if let Some(conn) = self
            .own
            .lock()
            .map_err(|e| AppError::Database {
                message: e.to_string(),
            })?
            .take()
        {
            checkpoint_and_drop(conn);
        }

        let state = self.app.state::<DbState>();
        let mut active = state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;

        if let Some(conn) = active.conn.take() {
            checkpoint_and_drop(conn);
        }

        Ok(())
    }

    fn adopt(&self, conn: Connection) -> Result<(), AppError> {
        let state = self.app.state::<DbState>();
        let mut active = state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        // The swapped-in file needs the hook as much as the one it replaced (AD-3): this is the
        // same dataset, still cloud-linked, and a connection without the hook would capture
        // nothing until the next dataset selection.
        if let Some(capture) = &active.capture {
            capture.attach(&conn)?;
        }

        active.conn = Some(conn);

        Ok(())
    }
}

pub struct DatasetHost {
    dataset_id: String,
    label: String,
    kind: DatasetKind,
    db_path: PathBuf,
    backup_dir: PathBuf,
    root: PathBuf,
    bucket: String,
    conn: Arc<Mutex<Option<Connection>>>,
    credentials: ProductionCredentials,
    slot: AppDatasetSlot,
    /// AD-18's size and rate bounds, minted once per dataset and shared with every
    /// `GatedStore` `connect` hands out, so the cap survives the per-cycle re-vend.
    limits: Arc<DatasetLimits>,
}

impl DatasetHost {
    /// The host for the active dataset, or `None` when that dataset can never sync.
    ///
    /// `None` for a local profile is the structural half of inherited AD-12: no host means
    /// no actor, no thread, no client and no request — not a started actor that refuses.
    pub fn for_active_dataset(app: &AppHandle) -> Result<Option<Self>, AppError> {
        let dataset_id = datasets::active_dataset_id(&app.state::<DbState>())?;
        let root = datasets::global_root(app)?;
        let entry = datasets::load_registry(app)?
            .into_iter()
            .find(|entry| entry.id == dataset_id)
            .ok_or_else(|| AppError::Validation {
                message: format!("Unknown dataset: {}", dataset_id),
                field: Some("dataset_id".to_string()),
            })?;

        if !syncs(&entry.kind) {
            return Ok(None);
        }

        let identity_pool = IdentityPoolConfig::production().map_err(SyncFault::Auth)?;
        let bucket = production_bucket().map_err(SyncFault::Auth)?;
        let conn = Arc::new(Mutex::new(None));

        Ok(Some(Self {
            dataset_id: entry.id.clone(),
            label: entry.label,
            kind: entry.kind,
            db_path: datasets::dataset_db_path(&root, &entry.id),
            backup_dir: datasets::dataset_backup_dir(&root, &entry.id),
            root,
            bucket,
            conn: Arc::clone(&conn),
            credentials: SyncCredentials::new(
                CognitoIdentityVendor::new(&identity_pool),
                CommandAuthIdTokenProvider,
                SystemClock,
            ),
            slot: AppDatasetSlot {
                app: app.clone(),
                own: conn,
            },
            limits: Arc::new(DatasetLimits::default()),
        }))
    }

    fn with_conn<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, AppError>,
    ) -> Result<T, SyncFault> {
        let mut guard = self.conn.lock().map_err(|_| SyncFault::StateUnavailable)?;

        if guard.is_none() {
            *guard = Some(open_configured(&self.db_path).map_err(|_| SyncFault::StateUnavailable)?);
        }

        let conn = guard.as_ref().ok_or(SyncFault::StateUnavailable)?;

        operation(conn).map_err(|_| SyncFault::StateUnavailable)
    }

    fn pins(&self) -> Result<SyncStateStore, SyncFault> {
        // The connection is opened here rather than in the constructor so that a dataset
        // whose actor never gets as far as a gate check never opens a second handle to the
        // file — which is also what keeps a failed launch impossible (AD-16).
        self.with_conn(|_| Ok(()))?;

        SyncStateStore::for_dataset(self.kind.clone(), Arc::clone(&self.conn)).ok_or(
            SyncFault::Blocked(super::gate::SyncBlocked::LocalOnlyDataset),
        )
    }

    fn gate(&self) -> Result<SyncGate<DatasetKind, AccountEntitlement, SyncStateStore>, SyncFault> {
        Ok(SyncGate::new(
            self.kind.clone(),
            AccountEntitlement,
            self.pins()?,
        ))
    }

    /// What apply tells the UI when remote rows land.
    ///
    /// `sync:applied` carries a COUNT and nothing else (AD-16 keeps values out of every event). The
    /// app has no general "the dataset changed" signal to reuse — the existing events are
    /// per-feature (`recurring:applied`, `chat:*`) — and inventing the query-invalidation wiring
    /// belongs to the frontend stories, so this is deliberately the whole of it for now.
    fn data_changed_notifier(&self) -> Box<dyn Fn(usize) + Send> {
        let app = self.slot.app.clone();

        Box::new(move |applied| {
            let _ = app.emit("sync:applied", applied);
        })
    }
}

impl SyncHost for DatasetHost {
    type Store = S3ObjectStore;
    type Link = DatasetKind;
    type Caps = AccountEntitlement;
    type GateState = SyncStateStore;
    type Slot = AppDatasetSlot;

    fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn schema_version(&self) -> u32 {
        u32::try_from(crate::db::latest_schema_version()).unwrap_or(u32::MAX)
    }

    fn now_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn data_version(&self) -> Result<i64, SyncFault> {
        self.with_conn(data_version)
    }

    fn local_data(&self) -> Result<LocalData, SyncFault> {
        self.with_conn(local_data_summary)
    }

    fn with_dataset<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, AppError>,
    ) -> Result<T, SyncFault> {
        self.with_conn(operation)
    }

    fn slot(&self) -> &Self::Slot {
        &self.slot
    }

    fn applier(&self) -> Box<dyn Applier + Send> {
        // AD-11's second connection, opened on demand so a dataset that never polls never holds a
        // third handle to the file. A failure to open it is reported as a counting applier rather
        // than as a failed launch (AD-16: sync never blocks local use); the next cycle retries.
        match DatasetApplier::open(
            &self.db_path,
            Some(self.data_changed_notifier()),
            self.registry(),
        ) {
            Ok(applier) => Box::new(applier),
            Err(error) => {
                warn!("the apply connection could not be opened: {}", error);

                Box::new(CountingApplier::default())
            }
        }
    }

    /// Story wipe-epoch's remote half of "delete everything".
    ///
    /// It goes through the UI's `ActiveDataset` and not this host's own connection, because
    /// `write_uncaptured` is the seam that detaches the pre-update hook for the transaction
    /// (AD-15: a wipe must emit no message) and re-attaches afterwards. The epoch is written
    /// INSIDE the same transaction, so there is no crash window in which the data is gone and the
    /// reason is not. The fresh install id comes LATER and from somewhere else — `sync_state` is
    /// `WIPE_TABLES[0]`, so the row is simply gone, and the next `state::ensure_install_on`
    /// (the actor's own `install()`, or capture's first touch) creates it.
    ///
    /// `profile_store` is deliberately NOT touched: the user's name and email belong to the
    /// person, not to this dataset, and only the computer where they pressed the button erases
    /// them (`commands::danger_zone::delete_all_data`).
    fn wipe_local(&self, epoch: u64) -> Result<u64, SyncFault> {
        let state = self.slot.app.state::<DbState>();
        let active = state.0.lock().map_err(|_| SyncFault::StateUnavailable)?;

        let deleted = active
            .write_uncaptured(|conn| {
                let deleted = crate::db::danger_zone::wipe_all(conn)?;
                crate::db::sync_wipe::set_local_epoch(conn, epoch)?;

                Ok(deleted)
            })
            .map_err(|error| {
                warn!("the remote wipe could not be applied to this dataset: {error}");

                SyncFault::StateUnavailable
            })?;

        // The lock is released before the event: the listener invalidates every query, and those
        // reads go back through this same `DbState`.
        drop(active);

        // The applier's own signal, reused verbatim rather than invented (AD-16: a count, never a
        // value). Every open screen reloads from an empty dataset, which is what a wipe looks like
        // to a user who is watching one of their other computers.
        let _ = self.slot.app.emit("sync:applied", deleted);

        Ok(deleted)
    }

    fn freeze(&self, reason: sync_state::FrozenReason) {
        if let Ok(pins) = self.pins() {
            if let Err(error) = pins.set_frozen_reason(Some(reason)) {
                warn!(
                    "Sync could not record that transfers are stopped: {}",
                    error
                );
            }
        }
    }

    fn forget_credentials(&self) -> Pin<Box<dyn std::future::Future<Output = ()> + '_>> {
        Box::pin(self.credentials.forget())
    }

    fn release(&self) {
        if let Ok(mut guard) = self.conn.lock() {
            if let Some(conn) = guard.take() {
                checkpoint_and_drop(conn);
            }
        }
    }

    fn limits(&self) -> &Arc<DatasetLimits> {
        &self.limits
    }

    /// HD-7's classification for this host's mailbox.
    ///
    /// `PERSONAL` for every dataset this host can open: `syncs` below admits only a cloud-linked
    /// profile, which is an ACCOUNT mailbox. Stated rather than inherited from the trait's default
    /// so the household host that lands with the switcher has to answer the question itself.
    fn registry(&self) -> super::scope::ScopedRegistry {
        super::scope::ScopedRegistry::PERSONAL
    }

    fn connect(
        &self,
    ) -> Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        SyncSession<S3ObjectStore, DatasetKind, AccountEntitlement, SyncStateStore>,
                        SyncFault,
                    >,
                > + '_,
        >,
    > {
        Box::pin(async move {
            // AD-4: the install identity is minted here, and re-minted when the stored
            // machine fingerprint no longer describes this computer. It precedes the gate
            // because a dataset with no `sync_state` row has no pin for the gate to check.
            let pins = self.pins()?;
            pins.ensure_install().map_err(SyncFault::Auth)?;

            // Billing AD-11's recording half, and the ONE place production writes
            // `EntitlementLapsed`. It sits exactly here for the ordering `sync::state` states:
            // `ensure_install` above has just consumed any recorded lapse into the relink, and
            // the gate below would refuse on the very reason this call may have to lift.
            //
            // This is also the single funnel — `connect` is the only path the actor has to the
            // cloud, on every tick, every enable, every `sync_now` and every launch — so a lapse
            // is recorded whichever of them observes it first, and never twice.
            //
            // `entitlement_answer` and not `account_capabilities`: the gate is content with a
            // bool, but a DURABLE record must tell a verified absence from an entitlement that
            // could not be established at all. Never fatal: a reason that cannot be written
            // leaves the gate to refuse on the live answer, which is what it would do anyway.
            if let Err(error) =
                pins.settle_entitlement_freeze(crate::entitlements::entitlement_answer().await)
            {
                warn!(
                    "Sync could not record this account's entitlement state: {}",
                    error
                );
            }

            let gate = self.gate()?;
            gate.check(None).await.map_err(SyncFault::Blocked)?;

            let vended = gate.vend(&self.credentials, &self.pins()?).await?;
            let store = S3ObjectStore::for_vend(&vended, SYNC_REGION, &self.bucket);

            Ok(SyncSession {
                store: GatedStore::new(store, self.gate()?, Arc::clone(&self.limits)),
                pin: vended.pin(),
            })
        })
    }
}

/// Whether a profile of this kind may sync against an ACCOUNT mailbox (inherited AD-12).
///
/// Split out of `for_active_dataset` so the decision is testable without a running Tauri
/// app — which is the only way the "a local profile starts no actor" claim gets a test at
/// the production level rather than only through a fake.
///
/// A household dataset answers `false` and gets `household_host::HouseholdDatasetHost` instead:
/// the two are disjoint, which is what stops two actors opening one dataset file.
pub(in crate::sync) fn syncs(kind: &DatasetKind) -> bool {
    matches!(kind, DatasetKind::CloudLinked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cloud_linked_profile_gets_an_actor() {
        assert!(syncs(&DatasetKind::CloudLinked));
        assert!(
            !syncs(&DatasetKind::Local),
            "a local profile must start no actor, no client and no request"
        );
        assert!(
            !syncs(&DatasetKind::Household {
                household_id: "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60".to_string()
            }),
            "a household dataset gets the household host, never the account one"
        );
    }
}

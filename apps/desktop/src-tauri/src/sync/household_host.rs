//! The household `SyncHost` (HD-2, HD-3): the SAME actor, pointed at a household mailbox.
//!
//! One engine, two kinds of mailbox. Everything the actor does — assess, claim the owner object,
//! publish the first snapshot, restore `snap/LATEST`, ship segments, poll heads, apply, prune — is
//! `manager.rs`'s and is not re-implemented here. This file supplies the four values that make
//! that actor a HOUSEHOLD one, and nothing else:
//!
//! 1. the **store**, built from the brokered session (`household::credentials`) with the broker's
//!    own bucket, region and `hh/<hid>/` prefix (HD-3: the service is the authority on where it
//!    just granted access);
//! 2. the **pin**, `AccountPin::new("hh/<hid>", "household:<hid>")` — `SyncScope::owner_claim`, so
//!    the `owner` object names the household and never a person (HD-2);
//! 3. the **classification**, `ScopedRegistry::HOUSEHOLD` (HD-7), which is what keeps a member's
//!    chat on their own computer and the `config` allow-list honoured;
//! 4. the **roster entry**, which carries this member's `sub` so HD-6's attribution can resolve a
//!    change to a person rather than to "another device".
//!
//! Two things are deliberately NOT a household difference. The gate is the account's own
//! (`MULTI_DEVICE_SYNC`): household sync runs on the member's own sync capability, and
//! `household_create` already refuses before the household exists when sync is off. And the
//! `GateState` is the household dataset's own `sync_state` row, so the install identity, the
//! frozen reason and the pin are per dataset exactly as they are for a personal profile (AD-15).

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
use crate::household::credentials::{ApiCredentialsBroker, HouseholdCredentials, SystemClock};
use crate::household::inbox::MAX_INBOX_OBJECT_BYTES;
use crate::household::state as household_state;
use crate::models::DatasetKind;

use super::apply::DatasetApplier;
use super::auth::{AccountPin, AccountPinStore, AuthError, PinField, PinMismatch};
use super::gate::{AccountEntitlement, DatasetLink, GatedStore, SyncGate};
use super::host::checkpoint_and_drop;
use super::limits::DatasetLimits;
use super::manager::{SyncFault, SyncHost, SyncSession};
use super::s3::S3ObjectStore;
use super::scope::{HouseholdCredentialSource, RosterEntry, ScopeCredentialSource, SyncScope};
use super::segment::{Applier, CountingApplier};
use super::state::SyncStateStore;
use super::store::{ETag, MalformedObject, ObjectStore, StoreError};

type BrokeredCredentials = HouseholdCredentials<ApiCredentialsBroker, SystemClock>;

/// Whether this dataset is eligible to sync at all, for a household (inherited AD-12).
///
/// `true` unconditionally, and it is its own type rather than a widening of
/// `DatasetKind::is_cloud_linked`: that impl answers the ACCOUNT question ("is this profile linked
/// to a Cognito identity?"), which is `false` for a household dataset and must stay `false` — a
/// household dataset that answered `true` there would be handed an identity-pool vend for the
/// signed-in person's own prefix. A household dataset is linked BY EXISTING: the only way to have
/// one is to have been in the household the service put it in.
pub struct HouseholdLink;

impl DatasetLink for HouseholdLink {
    fn is_cloud_linked(&self) -> bool {
        true
    }
}

/// Closes and republishes the connections this process holds to a household dataset file.
///
/// Two cases, because a household transfer runs on a dataset that is usually NOT the open one
/// (FR-10's discovery never switches, and a create leaves the member in their personal profile):
///
/// * `app: Some(..)` — this household dataset is the active one, so `DbState`'s connection has to
///   be closed and the restored one published, exactly like `host::AppDatasetSlot`;
/// * `app: None` — nothing but this host has the file open, so the proved connection is dropped
///   (`backup::UnopenedDataset`'s rule). Publishing it into `DbState` would point the UI at the
///   household file while the member is looking at their personal ledger.
pub struct HouseholdSlot {
    app: Option<AppHandle>,
    own: Arc<Mutex<Option<Connection>>>,
}

impl DatasetSlot for HouseholdSlot {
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

        let Some(app) = &self.app else {
            return Ok(());
        };

        let state = app.state::<DbState>();
        let mut active = state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;

        if let Some(conn) = active.conn.take() {
            checkpoint_and_drop(conn);
        }

        Ok(())
    }

    fn adopt(&self, conn: Connection) -> Result<(), AppError> {
        let Some(app) = &self.app else {
            drop(conn);

            return Ok(());
        };

        let state = app.state::<DbState>();
        let mut active = state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;

        // The swapped-in file needs the hook as much as the one it replaced (AD-3).
        if let Some(capture) = &active.capture {
            capture.attach(&conn)?;
        }

        active.conn = Some(conn);

        Ok(())
    }
}

pub struct HouseholdDatasetHost {
    dataset_id: String,
    label: String,
    kind: DatasetKind,
    household_id: String,
    /// The member this computer is signed in as, for HD-6's roster attribution and for HD-9's
    /// `record_brokered_access`. Not an authorization input anywhere.
    member_sub: String,
    db_path: PathBuf,
    backup_dir: PathBuf,
    root: PathBuf,
    app: AppHandle,
    conn: Arc<Mutex<Option<Connection>>>,
    credentials: BrokeredCredentials,
    slot: HouseholdSlot,
    limits: Arc<DatasetLimits>,
}

impl HouseholdDatasetHost {
    /// The host for the active dataset when that dataset is a household one, else `None`.
    pub fn for_active_dataset(app: &AppHandle) -> Result<Option<Self>, AppError> {
        let dataset_id = datasets::active_dataset_id(&app.state::<DbState>())?;

        Self::for_dataset(app, &dataset_id, true)
    }

    /// The host for ONE household dataset, named rather than active.
    ///
    /// `is_active` decides which slot the file swap goes through; see [`HouseholdSlot`]. It is
    /// passed in and not derived, because the caller is the only one that knows whether the
    /// dataset it is asking about is the one the UI has open.
    pub fn for_dataset(
        app: &AppHandle,
        dataset_id: &str,
        is_active: bool,
    ) -> Result<Option<Self>, AppError> {
        let root = datasets::global_root(app)?;
        let Some(entry) = datasets::load_registry(app)?
            .into_iter()
            .find(|entry| entry.id == dataset_id)
        else {
            return Ok(None);
        };

        let Some(household_id) = household_id_of(&entry.kind) else {
            return Ok(None);
        };
        let household_id = household_id.to_string();

        // The member this dataset belongs to. Taken from the dataset registry and not from the
        // live session: the dataset records the account it was created for, and a host built for
        // somebody else's household dataset must not broker with this person's token.
        let Some(member_sub) = entry.cognito_sub.clone() else {
            return Ok(None);
        };

        // A `removed` membership gets no engine at all (HD-10): the brokered session would be
        // refused, and 37.2 turns the dataset into a local copy instead. The cache is enough to
        // decide this — it is only ever the optimistic half, and the broker is the authority.
        if household_state::load(&root, &member_sub)
            .is_some_and(|state| state.household_id == household_id && !state.may_open())
        {
            return Ok(None);
        }

        let conn = Arc::new(Mutex::new(None));

        Ok(Some(Self {
            dataset_id: entry.id.clone(),
            label: entry.label,
            kind: entry.kind,
            db_path: datasets::dataset_db_path(&root, &entry.id),
            backup_dir: datasets::dataset_backup_dir(&root, &entry.id),
            root,
            app: app.clone(),
            conn: Arc::clone(&conn),
            credentials: HouseholdCredentials::new(
                ApiCredentialsBroker::new(&member_sub),
                SystemClock,
            ),
            slot: HouseholdSlot {
                app: is_active.then(|| app.clone()),
                own: conn,
            },
            limits: Arc::new(DatasetLimits::default()),
            household_id,
            member_sub,
        }))
    }

    fn scope(&self) -> SyncScope {
        SyncScope::household(&self.household_id)
    }

    /// The pin this dataset is bound to: the household's prefix root and the household's own
    /// `owner` claim (HD-2). Never the member's `sub` — pinning a person would make the second
    /// member's first sync look like the "another account owns this prefix" refusal.
    fn pin(&self) -> AccountPin {
        AccountPin::new(
            format!("hh/{}", self.household_id),
            self.scope().owner_claim(&self.member_sub),
        )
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
        self.with_conn(|_| Ok(()))?;

        SyncStateStore::for_dataset(self.kind.clone(), Arc::clone(&self.conn)).ok_or(
            SyncFault::Blocked(super::gate::SyncBlocked::LocalOnlyDataset),
        )
    }

    fn gate(
        &self,
    ) -> Result<SyncGate<HouseholdLink, AccountEntitlement, SyncStateStore>, SyncFault> {
        Ok(SyncGate::new(
            HouseholdLink,
            AccountEntitlement,
            self.pins()?,
        ))
    }

    fn data_changed_notifier(&self) -> Box<dyn Fn(usize) + Send> {
        let app = self.app.clone();

        Box::new(move |applied| {
            let _ = app.emit("sync:applied", applied);
        })
    }
}

/// The household id a dataset kind names, if it names one.
///
/// Split out so the "which kind gets a household host" decision has a test that needs no running
/// Tauri app, which is the same reason `host::syncs` exists.
pub(in crate::sync) fn household_id_of(kind: &DatasetKind) -> Option<&str> {
    kind.household_id()
}

impl SyncHost for HouseholdDatasetHost {
    type Store = S3ObjectStore;
    type Link = HouseholdLink;
    type Caps = AccountEntitlement;
    type GateState = SyncStateStore;
    type Slot = HouseholdSlot;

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

    /// Unreachable by construction, and reported as a transient fault rather than performed.
    ///
    /// "Delete everything" is refused on a household dataset (FR-9,
    /// `commands::household::refuse_on_household`), so no computer can ever write a `wipe` marker
    /// into a household prefix and no household actor can observe one. Answering
    /// `StateUnavailable` means a prefix that somehow held one is retried rather than emptied: a
    /// shared ledger must not be erased on the strength of a marker nothing in this product writes.
    fn wipe_local(&self, _epoch: u64) -> Result<u64, SyncFault> {
        warn!("a household prefix reported a wipe epoch, which nothing in this product writes");

        Err(SyncFault::StateUnavailable)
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

    /// HD-7's overlay, which is what makes this the household engine rather than the personal one
    /// pointed at a different prefix.
    fn registry(&self) -> super::scope::ScopedRegistry {
        self.scope().registry()
    }

    /// HD-6: this install's roster entry carries the member's `sub`, so a change can be attributed
    /// to a person instead of to "another device".
    fn roster_entry(&self, install: &str) -> RosterEntry {
        self.scope().roster_entry(install, &self.member_sub)
    }

    fn connect(
        &self,
    ) -> Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        SyncSession<
                            S3ObjectStore,
                            HouseholdLink,
                            AccountEntitlement,
                            SyncStateStore,
                        >,
                        SyncFault,
                    >,
                > + '_,
        >,
    > {
        Box::pin(async move {
            // AD-4, exactly as the account host does it: a dataset with no `sync_state` row has no
            // install identity to ship under and no pin for the gate to check.
            let pins = self.pins()?;
            pins.ensure_install().map_err(SyncFault::Auth)?;

            let gate = self.gate()?;
            gate.check(None).await.map_err(SyncFault::Blocked)?;

            let scope = self.scope();
            let source = HouseholdCredentialSource::new(&self.household_id, &self.credentials);
            let brokered = source.credentials().await.map_err(|error| {
                // HD-10's trigger: the broker says this membership has ENDED. The device's answer
                // is to keep the shared ledger as a private copy, started here because this is
                // where the refusal is first seen — and the dataset this engine runs on is the one
                // being converted, so the fault it returns must still stop the cycle.
                if error.ended_membership() {
                    crate::commands::household::note_not_member(
                        &self.app,
                        &self.member_sub,
                        &self.household_id,
                    );
                }

                // A broker answering for ANOTHER household is the same fault as a vend for another
                // identity (36.6): state `error` and the persisted freeze, never a retry.
                match error.pin_mismatch() {
                    Some(mismatch) => SyncFault::Auth(AuthError::PinMismatch(mismatch)),
                    None if error.retryable() => SyncFault::StateUnavailable,
                    None => SyncFault::Auth(AuthError::Session),
                }
            })?;

            // The prefix the broker granted must be the one this engine joins keys under. The
            // source already compared them; re-stated here because this is the value the store is
            // built from, and a store built under another prefix is a second source of truth.
            if brokered.prefix_root != scope.prefix_root() {
                return Err(SyncFault::Auth(AuthError::PinMismatch(PinMismatch {
                    field: PinField::IdentityId,
                })));
            }

            // HD-9's update half: `/credentials` is the only place the access level is known
            // (`GET /me` does not report it), so the brokered answer is what records the dataset's
            // read-only mode and flips the OPEN dataset. Best-effort — a mode that could not be
            // written must not stop the transfer the member is waiting for, and the authoritative
            // refusal is the session policy itself (HD-13).
            if let Err(error) = crate::commands::household::record_brokered_access(
                &self.app,
                &self.member_sub,
                &self.household_id,
                brokered.access_level(),
            ) {
                warn!("the brokered access level could not be recorded: {error}");
            }

            // AD-7's pin, persisted on the first connect and refused on a change: a dataset bound
            // to one household can never start writing into another's prefix.
            let pin = self.pin();
            pins.store(&pin).map_err(SyncFault::Auth)?;

            let store = S3ObjectStore::for_brokered(&brokered);

            Ok(SyncSession {
                store: GatedStore::new(store, self.gate()?, Arc::clone(&self.limits)),
                pin,
            })
        })
    }
}

/// An object store for the PROJECTION publisher (Story 38.2, HD-8), built from the brokered
/// session exactly the way the sync actor's is.
///
/// It lives here rather than in `household/publisher.rs` because `S3ObjectStore::for_brokered` and
/// `ScopedCredentials` are `pub(in crate::sync)` — the adapter and the credential shape stay
/// inside sync (AD-6/AD-7's port boundary), so the publisher is handed a ready port instead of the
/// secrets one would be built from.
///
/// A READ-ONLY session yields no store at all: a `grace` member may not write (HD-9), and the
/// publisher must not spend requests discovering that from the session policy.
///
/// The failure is a fixed label, never the broker's prose (AD-16).
pub(crate) async fn brokered_projection_store(
    app: &AppHandle,
    household_id: &str,
) -> Result<BrokeredProjectionStore, String> {
    let credentials = brokered_credentials(app).await?;
    let brokered = HouseholdCredentialSource::new(household_id, credentials.as_ref())
        .credentials()
        .await
        .map_err(refusal_label)?;

    if brokered.read_only {
        return Err("read_only".to_string());
    }

    Ok(BrokeredProjectionStore(S3ObjectStore::for_brokered(
        &brokered,
    )))
}

/// A read-only source of the OTHER members' projections (Story 38.3), built from the same brokered
/// session.
///
/// Separate from [`brokered_projection_store`] in exactly one way, and it is the point: a
/// READ-ONLY (grace) session still gets a source. HD-9 takes a grace member's ability to WRITE,
/// not their ability to read the household they are still in — refusing here would blank the
/// household view of the member who most needs to see it. The store cannot write with it either
/// way: the shape has one operation, and `members/<other sub>/` is refused by the session policy.
pub(crate) async fn brokered_projection_source(
    app: &AppHandle,
    household_id: &str,
) -> Result<BrokeredProjectionStore, String> {
    let credentials = brokered_credentials(app).await?;
    let brokered = HouseholdCredentialSource::new(household_id, credentials.as_ref())
        .credentials()
        .await
        .map_err(refusal_label)?;

    Ok(BrokeredProjectionStore(S3ObjectStore::for_brokered(
        &brokered,
    )))
}

/// A fixed label for a broker refusal, never the broker's prose (AD-16).
fn refusal_label(error: super::scope::ScopeCredentialError) -> String {
    match error {
        super::scope::ScopeCredentialError::Household(
            crate::household::credentials::CredentialsError::Refused(_),
        ) => "refused".to_string(),
        super::scope::ScopeCredentialError::Household(
            crate::household::credentials::CredentialsError::PrefixMismatch,
        ) => "prefix_mismatch".to_string(),
        _ => "unusable".to_string(),
    }
}

/// The one implementation of `household::publisher::ProjectionStore`.
///
/// It is NOT behind `GatedStore`, and that is deliberate rather than an omission: AD-14's gate
/// answers "may this computer sync at all" from the signed statement, and for this path the
/// authority is stronger and server-side — `POST /v1/household/credentials` refuses without the
/// `household_net_worth` entitlement and an `active` membership (HD-3, HD-4), and the session
/// policy it mints is what actually permits the write. A grace member never gets a store at all
/// (above). The gate's other job, the byte budget, has nothing to measure here: one projection is
/// a few hundred bytes and replaces itself.
pub(crate) struct BrokeredProjectionStore(S3ObjectStore);

impl crate::household::publisher::ProjectionStore for BrokeredProjectionStore {
    async fn read(&self, key: &str) -> Result<Option<(ETag, Vec<u8>)>, StoreError> {
        match self.0.get(key).await {
            Ok(stored) => Ok(Some((stored.meta.etag, stored.bytes))),
            Err(StoreError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn create(&self, key: &str, body: Vec<u8>) -> Result<ETag, StoreError> {
        self.0.put_if_absent(key, body).await
    }

    async fn swap(&self, key: &str, expected: &ETag, body: Vec<u8>) -> Result<ETag, StoreError> {
        self.0.put_if_match(key, expected, body).await
    }
}

/// The one implementation of `household::contributions::ProjectionSource` (Story 38.3), on the
/// same brokered store: reading another member's projection is a plain `GET` under the household's
/// own prefix, which every member of the household may do (HD-3's read grant).
impl crate::household::contributions::ProjectionSource for BrokeredProjectionStore {
    async fn read(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        match self.0.get(key).await {
            Ok(stored) => Ok(Some(stored.bytes)),
            Err(StoreError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// The one implementation of `household::inbox::DeliveryStore` (Story 39.1, HD-8): the outbox's
/// uploads and deletions, and the ingest's listing, reads and acks, on the same brokered session.
///
/// A WRITABLE session is required and a read-only (grace) one yields no store: every one of the
/// four operations exists to write or to delete, and HD-9 refuses both for a lapsed member. The
/// session policy would refuse anyway — this just keeps the member from spending requests
/// discovering it.
pub(crate) async fn brokered_delivery_store(
    app: &AppHandle,
    household_id: &str,
) -> Result<BrokeredDeliveryStore, String> {
    let credentials = brokered_credentials(app).await?;
    let brokered = HouseholdCredentialSource::new(household_id, credentials.as_ref())
        .credentials()
        .await
        // The same fixed labels the projection store maps, spelled here rather than shared:
        // this function has to stand on its own (AD-16 — a fixed label, never the broker's prose).
        .map_err(|error| match error {
            super::scope::ScopeCredentialError::Household(
                crate::household::credentials::CredentialsError::Refused(_),
            ) => "refused".to_string(),
            super::scope::ScopeCredentialError::Household(
                crate::household::credentials::CredentialsError::PrefixMismatch,
            ) => "prefix_mismatch".to_string(),
            _ => "unusable".to_string(),
        })?;

    if brokered.read_only {
        return Err("read_only".to_string());
    }

    Ok(BrokeredDeliveryStore(S3ObjectStore::for_brokered(
        &brokered,
    )))
}

pub(crate) struct BrokeredDeliveryStore(S3ObjectStore);

impl crate::household::inbox::DeliveryStore for BrokeredDeliveryStore {
    async fn list(
        &self,
        prefix: &str,
    ) -> Result<Vec<crate::household::inbox::ListedKey>, StoreError> {
        Ok(self
            .0
            .list(prefix)
            .await?
            .into_iter()
            .map(|listed| crate::household::inbox::ListedKey { key: listed.key })
            .collect())
    }

    /// Size-capped, which this adapter has to do itself (AD-18): the delivery path is not behind
    /// `GatedStore`, so `limits::object_size_limit` never sees these keys. An object over the cap
    /// is MALFORMED and not a transport fault — the ingest counts it and moves on rather than
    /// retrying it for ever (`household::ingest::run`).
    async fn get(&self, key: &str) -> Result<Vec<u8>, StoreError> {
        let bytes = self.0.get(key).await?.bytes;
        if bytes.len() > MAX_INBOX_OBJECT_BYTES {
            return Err(StoreError::MalformedObject {
                key: key.to_string(),
                reason: MalformedObject::TooLarge,
            });
        }

        Ok(bytes)
    }

    /// `If-None-Match: *`. An existing key holding byte-identical content is `AlreadyStored`,
    /// which the port reports as success — see `household::inbox`'s module header on why a
    /// re-upload after a crash has to be free.
    ///
    /// The cap is checked BEFORE the request: an oversized body is this build's own bug, and
    /// refusing it locally costs no request and cannot leave an object nobody can read again.
    async fn put_immutable(&self, key: &str, body: Vec<u8>) -> Result<(), StoreError> {
        if body.len() > MAX_INBOX_OBJECT_BYTES {
            return Err(StoreError::MalformedObject {
                key: key.to_string(),
                reason: MalformedObject::TooLarge,
            });
        }

        self.0.put_immutable(key, body).await.map(|_| ())
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.0.delete(key).await
    }
}

/// HD-9's REGAIN path, on demand: brokers a fresh session and answers the access level it granted.
///
/// The engine already records the level on every connect, but a brokered session is reused until
/// 80 % of its own lifetime has elapsed (36.6's margin), so a member who has just paid again would
/// otherwise keep the read-only session — and the read-only UI — for up to twelve more minutes.
/// `forget()` first is the whole point: this is the one caller that wants a NEW answer rather than
/// a cheap one, and it is only ever reached while the member is in grace.
///
/// The failure is a fixed label, never the broker's prose (AD-16), and it is a `String` for the
/// same reason `brokered_projection_store`'s is: `ScopeCredentialError` is `pub(in crate::sync)`.
pub(crate) async fn recheck_brokered_access(
    app: &AppHandle,
    household_id: &str,
    member_sub: &str,
) -> Result<&'static str, String> {
    let credentials = brokered_credentials(app).await?;
    credentials.forget().await;

    let brokered = HouseholdCredentialSource::new(household_id, credentials.as_ref())
        .credentials()
        .await
        .map_err(|error| {
            // The same HD-10 trigger `connect` has: if the broker says the membership has ended,
            // the private copy is owed, and this may well be the first call to hear it — a grace
            // week that ran out is exactly what 36.5 answers `not_member` for.
            if error.ended_membership() {
                crate::commands::household::note_not_member(app, member_sub, household_id);
            }

            match error {
                super::scope::ScopeCredentialError::Household(
                    crate::household::credentials::CredentialsError::Refused(_),
                ) => "refused".to_string(),
                _ => "unusable".to_string(),
            }
        })?;

    Ok(brokered.access_level())
}

/// The process-wide brokered session holder, so the publisher's `/credentials` calls coalesce on
/// 36.6's own 720-second refresh margin instead of brokering one session per poll.
async fn brokered_credentials(app: &AppHandle) -> Result<Arc<BrokeredCredentials>, String> {
    if let Some(held) = app.try_state::<Arc<BrokeredCredentials>>() {
        return Ok(Arc::clone(held.inner()));
    }

    let sub = crate::commands::auth::current_subject()
        .await
        .map_err(|_| "signed_out".to_string())?;
    let credentials = Arc::new(HouseholdCredentials::new(
        ApiCredentialsBroker::new(sub),
        SystemClock,
    ));
    app.manage(Arc::clone(&credentials));

    Ok(credentials)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    /// The two hosts are DISJOINT and together cover every kind that may sync: a cloud-linked
    /// profile gets the account host (`host::syncs`), a household dataset gets this one, and a
    /// local profile gets neither — no actor, no thread, no request (inherited AD-12).
    #[test]
    fn exactly_one_host_claims_each_dataset_kind() {
        for kind in [
            DatasetKind::CloudLinked,
            DatasetKind::Local,
            DatasetKind::Household {
                household_id: HID.to_string(),
            },
        ] {
            let account = super::super::host::syncs(&kind);
            let household = household_id_of(&kind).is_some();

            assert!(
                !(account && household),
                "{kind:?} would get two actors on one dataset file"
            );
        }

        assert_eq!(
            household_id_of(&DatasetKind::Household {
                household_id: HID.to_string()
            }),
            Some(HID)
        );
        assert!(household_id_of(&DatasetKind::CloudLinked).is_none());
        assert!(household_id_of(&DatasetKind::Local).is_none());
    }

    /// A household dataset must keep answering `false` to the ACCOUNT link question, or it would be
    /// handed an identity-pool vend for the signed-in person's own prefix.
    #[test]
    fn the_household_link_is_its_own_and_never_a_widening_of_the_account_one() {
        assert!(HouseholdLink.is_cloud_linked());
        assert!(!DatasetKind::Household {
            household_id: HID.to_string()
        }
        .is_cloud_linked());
        assert!(DatasetKind::CloudLinked.is_cloud_linked());
    }
}

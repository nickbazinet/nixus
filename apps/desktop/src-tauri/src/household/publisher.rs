//! The projection publisher (HD-8, FR-19, FR-20, FR-36): the personal side of the household.
//!
//! One job: keep `hh/<hid>/members/<sub>/shared` equal to what this member currently shares, with
//! no part of the personal ledger ever leaving the computer. It runs in the PERSONAL context, it
//! is driven by the app's own lifecycle rather than by any screen being mounted (FR-19), and it is
//! never on a path the user waits for (NFR-3, NFR-8).
//!
//! The design is a REDERIVATION rather than a notification:
//!
//! - every poll recomputes the whole projection from the local tables (`db::household`) and hashes
//!   its content (`projection::identity_hash`). A nudge wired into N write sites is a list someone
//!   extends a balance update without noticing; a derived read of the handful of shared rows
//!   cannot be forgotten, and the share flag, the name, the balance and the `as_of` stamp all come
//!   out of the same read (FR-20: an unshared item is simply not in the next projection).
//! - an unchanged hash uploads NOTHING, which is what keeps a projection from being rewritten
//!   every poll.
//! - a changed hash waits out a debounce — 30 seconds measured from the FIRST unpublished change,
//!   not reset by later ones, so a member editing continuously still publishes within the 30 s the
//!   story asks for — and then compare-and-swaps the object.
//!
//! CONCURRENCY. `members/<sub>/` has exactly one writer per member (HD-3's session policy), but
//! that member may have two computers. Both publish content DERIVED FROM CONVERGED DATA, so a CAS
//! conflict is resolved by re-reading: if the object already holds this member's content (identity
//! hash equal, `generated_at` aside), there is nothing to write and the publishers have converged;
//! if it does not, the re-read hands back a fresh ETag and the swap is retried.
//!
//! FAILURE. Nothing here returns `Err` to its caller. An unreachable bucket, an outage, a refused
//! broker or a read-only session is an `Outcome` the next poll retries from (NFR-3/NFR-8): the
//! projection is derived state, so there is never anything to lose by being late.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::datasets;
use crate::db::household::SharedItemRow;
use crate::db::household_delivery as delivery_db;
use crate::db::DbState;
use crate::error::AppError;
use crate::household::credentials::{Clock, SystemClock};
use crate::household::projection::{self, EncodedProjection};
use crate::household::state::{self as household_state, HouseholdState};
use crate::household::{ingest, outbox};
use crate::sync::store::{ETag, StoreError};

/// How long a change waits before it is published, measured from the first unpublished change.
pub const DEBOUNCE_SECONDS: i64 = 30;

/// How often the production loop looks. Smaller than the debounce so the 30-second promise is a
/// bound and not a target, and large enough that the two small reads it does are free.
const TICK: Duration = Duration::from_secs(5);

/// How many times one poll will re-read and swap again before leaving it to the next poll. Two
/// losses in a row against the member's own other computer is already pathological, and a third
/// attempt is better spent after the next debounce than inside this one.
const CAS_ATTEMPTS: usize = 3;

/// Where the shared rows come from. A trait so the publisher's whole decision table is testable
/// with no database, and so the production reader is the only thing that knows about `DbState`.
///
/// `None` is "not readable right now", and it is NOT the same answer as an empty list — that
/// distinction is load-bearing. The rows live in the member's own ledger, and this process has at
/// most one dataset open, so while the HOUSEHOLD view is open nothing can be read. Answering an
/// empty list there would publish an empty projection and blank the partner's view of items the
/// member never stopped sharing (Story 39.1 fix to Story 38.2).
pub trait SharedItems {
    fn shared_items(&self) -> Result<Option<Vec<SharedItemRow>>, AppError>;
}

/// The three operations publishing one mutable object needs, and not one more.
///
/// A port of its own rather than the sync transport itself, because AD-14 keeps that transport
/// nameable only from inside `sync/`: the one implementation lives in `sync::household_host`
/// beside the brokered session it is built from, and the publisher cannot reach a bucket by any
/// other route. It also means these tests need no object store at all.
///
/// `create` is `If-None-Match: *` and `swap` is `If-Match: <etag>`; both report a lost condition
/// as `StoreError::PreconditionFailed` or `ConditionalConflict`, which the caller cures by
/// re-reading rather than by retrying.
pub trait ProjectionStore {
    /// The stored object and its concurrency token, or `None` when the key does not exist.
    async fn read(&self, key: &str) -> Result<Option<(ETag, Vec<u8>)>, StoreError>;

    async fn create(&self, key: &str, body: Vec<u8>) -> Result<ETag, StoreError>;

    async fn swap(&self, key: &str, expected: &ETag, body: Vec<u8>) -> Result<ETag, StoreError>;
}

/// What one poll did. Reported rather than returned as an error, because none of these is
/// something a user is waiting on or can act on (AD-16: counts and states, never values).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The object already says what this member shares. The common case.
    UpToDate,
    /// There is a change, and its debounce has not elapsed.
    Debouncing,
    Published {
        bytes: usize,
    },
    /// The member's other computer had already published the same content.
    AlreadyConverged,
    /// Nothing is published for this member right now: no household, not `active`, or a read-only
    /// (grace) session. Not a failure — grace members may not write (HD-9).
    NotPublishing,
    /// The store, the broker or the local read failed. Retried by the next poll.
    Deferred {
        reason: String,
    },
}

/// Whether this computer should be publishing a projection at all.
///
/// Two independent refusals, and both are the story's: a member who is not in a household has
/// nothing to publish, and a `grace` member may not write (HD-9 brokers them a read-only session,
/// so an attempt would be refused by the session policy anyway — but buffering an upload that can
/// never succeed is the thing worth not doing). An `access` this computer has never brokered is
/// NOT a refusal: the broker is the authority and will say.
pub fn household_to_publish_to(known: Option<&HouseholdState>) -> Option<String> {
    let known = known?;
    if known.status != "active" {
        return None;
    }
    if known.access.as_deref() == Some(household_state::ACCESS_READ_ONLY) {
        return None;
    }

    Some(known.household_id.clone())
}

/// What this computer last knew about the published object. `Unknown` is the state after a launch:
/// the first poll reads the object once, so an unchanged projection publishes nothing at all after
/// a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Remote {
    Unknown,
    Absent,
    Present { etag: ETag, identity_hash: String },
}

#[derive(Debug)]
struct State {
    remote: Remote,
    /// When the currently-unpublished content was first seen. The debounce runs from here.
    pending_since: Option<DateTime<Utc>>,
}

/// One member's publisher for one household. Holds the debounce and the concurrency token across
/// polls; the store is passed in per poll, because a brokered session lives 900 seconds and the
/// store is rebuilt from the current one (HD-3).
pub struct Publisher<C> {
    household_id: String,
    member_sub: String,
    clock: C,
    state: Mutex<State>,
}

impl<C: Clock> Publisher<C> {
    pub fn new(household_id: impl Into<String>, member_sub: impl Into<String>, clock: C) -> Self {
        Self {
            household_id: household_id.into(),
            member_sub: member_sub.into(),
            clock,
            state: Mutex::new(State {
                remote: Remote::Unknown,
                pending_since: None,
            }),
        }
    }

    pub fn household_id(&self) -> &str {
        &self.household_id
    }

    pub fn member_sub(&self) -> &str {
        &self.member_sub
    }

    /// One pass: recompute, compare, debounce, publish. Never fails.
    pub async fn poll<S, I>(&self, store: &S, items: &I) -> Outcome
    where
        S: ProjectionStore,
        I: SharedItems,
    {
        let rows = match items.shared_items() {
            Ok(Some(rows)) => rows,
            // The member's own ledger is not open, so there is nothing to derive a projection
            // FROM. Publishing anything here (an empty projection above all) would be a statement
            // this computer cannot currently make.
            Ok(None) => return Outcome::NotPublishing,
            // A local read that failed says nothing about what should be published, so the
            // previous object stands and the next poll tries again.
            Err(error) => return deferred(&error),
        };

        let now = self.clock.now();
        let projection = projection::build(
            &self.household_id,
            &self.member_sub,
            &now.to_rfc3339(),
            &rows,
        );
        let encoded = match projection::encode(&projection) {
            Ok(encoded) => encoded,
            Err(error) => return deferred(&error),
        };

        let key = projection::key_for(&self.member_sub);
        let mut state = self.state.lock().await;

        if let Err(outcome) = self.learn_remote(&mut state, store, &key).await {
            return outcome;
        }

        match &state.remote {
            Remote::Present { identity_hash, .. } if *identity_hash == encoded.identity_hash => {
                state.pending_since = None;
                return Outcome::UpToDate;
            }
            // Nothing has ever been published and there is nothing to publish. An object is not
            // created to say "I share nothing": the absence already says it, and the partner's
            // reader treats a missing projection as no contribution (Story 38.3). An object that
            // DOES exist is updated to the empty projection, which is what FR-20 requires when
            // the last shared item is unshared.
            Remote::Absent if rows.is_empty() => {
                state.pending_since = None;
                return Outcome::UpToDate;
            }
            _ => {}
        }

        match state.pending_since {
            None => {
                state.pending_since = Some(now);
                return Outcome::Debouncing;
            }
            Some(since)
                if now.signed_duration_since(since)
                    < TimeDelta::try_seconds(DEBOUNCE_SECONDS).unwrap_or_default() =>
            {
                return Outcome::Debouncing;
            }
            Some(_) => {}
        }

        self.publish(&mut state, store, &key, &encoded).await
    }

    /// Reads the object once, so the publisher knows both the concurrency token it must swap
    /// against and whether its own content is already there.
    async fn learn_remote<S: ProjectionStore>(
        &self,
        state: &mut State,
        store: &S,
        key: &str,
    ) -> Result<(), Outcome> {
        if state.remote != Remote::Unknown {
            return Ok(());
        }

        match store.read(key).await {
            Ok(Some((etag, bytes))) => {
                let identity_hash = match projection::decode(&bytes) {
                    Ok(published) => projection::identity_hash(&published),
                    // Unreadable bytes are treated as content that does not match anything, so the
                    // next swap replaces them. Refusing instead would leave a member's projection
                    // permanently stale because of one bad object.
                    Err(error) => {
                        warn!("the published household projection is unreadable ({error}); it will be replaced");
                        String::new()
                    }
                };
                state.remote = Remote::Present {
                    etag,
                    identity_hash,
                };
                Ok(())
            }
            Ok(None) | Err(StoreError::NotFound) => {
                state.remote = Remote::Absent;
                Ok(())
            }
            Err(error) => Err(deferred_store(&error)),
        }
    }

    async fn publish<S: ProjectionStore>(
        &self,
        state: &mut State,
        store: &S,
        key: &str,
        encoded: &EncodedProjection,
    ) -> Outcome {
        for _ in 0..CAS_ATTEMPTS {
            let written = match &state.remote {
                // First publish: `If-None-Match: *`, so a projection another computer created a
                // moment ago is never overwritten blindly.
                Remote::Absent | Remote::Unknown => {
                    store.create(key, encoded.bytes.clone()).await.map(Some)
                }
                Remote::Present { etag, .. } => {
                    store.swap(key, etag, encoded.bytes.clone()).await.map(Some)
                }
            };

            match written {
                Ok(Some(etag)) => {
                    state.remote = Remote::Present {
                        etag,
                        identity_hash: encoded.identity_hash.clone(),
                    };
                    state.pending_since = None;
                    return Outcome::Published {
                        bytes: encoded.bytes.len(),
                    };
                }
                Ok(None) => unreachable!("every branch above writes or fails"),
                // The object moved under us: the member's other computer published. Re-read and
                // decide again — the same content means the two have converged and there is
                // nothing left to write, different content means swap against the new token.
                Err(error) if is_cas_conflict(&error) => {
                    state.remote = Remote::Unknown;
                    if let Err(outcome) = self.learn_remote(state, store, key).await {
                        return outcome;
                    }
                    if let Remote::Present { identity_hash, .. } = &state.remote {
                        if *identity_hash == encoded.identity_hash {
                            state.pending_since = None;
                            return Outcome::AlreadyConverged;
                        }
                    }
                }
                Err(error) => return deferred_store(&error),
            }
        }

        Outcome::Deferred {
            reason: "cas_contended".to_string(),
        }
    }
}

/// A conditional write that lost: the key exists when a create-only put expected absence, or the
/// ETag moved. All three are cured by re-reading, never by retrying the same request.
fn is_cas_conflict(error: &StoreError) -> bool {
    matches!(
        error,
        StoreError::PreconditionFailed
            | StoreError::ConditionalConflict
            | StoreError::ContentHashMismatch
    )
}

fn deferred(_error: &AppError) -> Outcome {
    // The reason is a fixed label, never the error's message: AD-16 keeps diagnostics to counts,
    // states and codes, and a database or serialization message can carry a value.
    Outcome::Deferred {
        reason: "local_read".to_string(),
    }
}

fn deferred_store(error: &StoreError) -> Outcome {
    Outcome::Deferred {
        reason: match error {
            StoreError::NotFound => "not_found",
            StoreError::PreconditionFailed | StoreError::ConditionalConflict => "conflict",
            StoreError::ContentHashMismatch => "content_mismatch",
            StoreError::Forbidden => "forbidden",
            StoreError::CredentialsExpired => "credentials_expired",
            StoreError::MalformedObject { .. } => "malformed_object",
            StoreError::InvalidKey { .. } => "invalid_key",
            StoreError::Transport { .. } => "transport",
        }
        .to_string(),
    }
}

// ---------------------------------------------------------------------------
// The production wiring
// ---------------------------------------------------------------------------

/// Which dataset is open, which is the one question all three household jobs on this loop ask.
///
/// Publishing a projection and draining the outbox both need the member's OWN ledger (that is
/// where the shared rows and the queue are); ingesting needs the household dataset. Asked once, as
/// a value, so the three cannot form different opinions about it — and so "the household view is
/// open" can never be mistaken for "this member shares nothing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveRole {
    /// The member's own cloud-linked profile.
    MyLedger,
    /// The household dataset of the household this member belongs to.
    TheHousehold,
    /// Another profile, a local one, or none at all.
    Neither,
}

fn active_role(app: &AppHandle, member_sub: &str, household_id: &str) -> ActiveRole {
    role_and_dataset(app, member_sub, household_id).0
}

/// The role AND the dataset id it was decided from, which is what every later step has to be
/// pinned to.
///
/// The id is not a convenience: the jobs below `await` the broker and the object store between
/// their database calls, and the user can switch context during those awaits. Carrying the id
/// means each call can assert it is still talking to the dataset the decision was made about,
/// instead of to whatever is open by then (39.1 review finding).
fn role_and_dataset(
    app: &AppHandle,
    member_sub: &str,
    household_id: &str,
) -> (ActiveRole, Option<String>) {
    let Ok(active_id) = datasets::active_dataset_id(&app.state::<DbState>()) else {
        return (ActiveRole::Neither, None);
    };
    let Ok(registry) = datasets::load_registry(app) else {
        return (ActiveRole::Neither, None);
    };
    let Ok(entry) = crate::commands::datasets::find_registered(registry, &active_id) else {
        return (ActiveRole::Neither, None);
    };

    let role = match &entry.kind {
        crate::models::DatasetKind::CloudLinked
            if entry.cognito_sub.as_deref() == Some(member_sub) =>
        {
            ActiveRole::MyLedger
        }
        crate::models::DatasetKind::Household { household_id: open } if open == household_id => {
            ActiveRole::TheHousehold
        }
        _ => ActiveRole::Neither,
    };

    (role, Some(active_id))
}

/// The one guard both delivery jobs run before every statement: is the open dataset still the one
/// this job was started for?
///
/// `ActiveDataset::write` cannot answer this — it knows whether the dataset is writable, not WHICH
/// dataset it is — so a job that awaited a network call has to ask here. `NotConfigured` rather
/// than a household-specific error: the caller's whole reaction is to defer and retry on the next
/// cycle, by which time the role is re-decided from scratch.
fn still_the_same_dataset(open: Option<&str>, expected: &str) -> Result<(), AppError> {
    if open == Some(expected) {
        return Ok(());
    }

    Err(AppError::NotConfigured)
}

/// The shared rows of whichever personal dataset is open.
///
/// Reads the ACTIVE dataset and only when it is the member's own cloud-linked profile. That is not
/// a view dependency — nothing here is mounted, and the loop keeps running while the household is
/// open — it is the honest extent of what can be read without a second connection to a dataset
/// file this process has not opened. Nothing is lost by it either: a personal account's balance,
/// name or share flag cannot change while the personal ledger is closed, so there is no change to
/// miss, and the first poll after switching back publishes whatever moved in the meantime.
struct ActivePersonalItems {
    app: AppHandle,
    member_sub: String,
    household_id: String,
}

impl SharedItems for ActivePersonalItems {
    fn shared_items(&self) -> Result<Option<Vec<SharedItemRow>>, AppError> {
        if active_role(&self.app, &self.member_sub, &self.household_id) != ActiveRole::MyLedger {
            return Ok(None);
        }

        let state = self.app.state::<DbState>();
        let active = state.0.lock().map_err(|_| AppError::Database {
            message: "the dataset was unavailable".to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or_else(|| AppError::Database {
            message: "no dataset is open".to_string(),
        })?;

        crate::db::household::shared_items(conn).map(Some)
    }
}

/// The outbox of whichever dataset is open, locked per operation.
///
/// Every method takes `DbState`'s guard, acts and releases it: the drain awaits the store BETWEEN
/// these calls, and a guard held across an await would both block every command and make the
/// spawned future non-`Send`. Which is exactly why `dataset_id` is here — see
/// [`still_the_same_dataset`].
struct ActiveOutbox {
    app: AppHandle,
    household_id: String,
    member_sub: String,
    /// The dataset this drain was started for. Every operation refuses if it is no longer open.
    dataset_id: String,
}

impl ActiveOutbox {
    fn with<T>(
        &self,
        operation: impl FnOnce(&crate::db::ActiveDataset) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let state = self.app.state::<DbState>();
        let active = state.0.lock().map_err(|_| AppError::Database {
            message: "the dataset was unavailable".to_string(),
        })?;
        still_the_same_dataset(active.id.as_deref(), &self.dataset_id)?;

        operation(&active)
    }

    fn read<T>(
        &self,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        self.with(|active| {
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

            operation(conn)
        })
    }
}

impl outbox::OutboxQueue for ActiveOutbox {
    fn unsent(&self) -> Result<Vec<delivery_db::OutboxRow>, AppError> {
        self.read(|conn| delivery_db::unsent(conn, &self.household_id, &self.member_sub))
    }

    fn awaiting_ack(&self) -> Result<Vec<delivery_db::SentRow>, AppError> {
        self.read(|conn| delivery_db::awaiting_ack(conn, &self.household_id, &self.member_sub))
    }

    fn acked_before(&self, cutoff: &str) -> Result<Vec<delivery_db::SentRow>, AppError> {
        self.read(|conn| {
            delivery_db::acked_before(conn, &self.household_id, &self.member_sub, cutoff)
        })
    }

    fn mark_sent(&self, id: i64, at: &str) -> Result<(), AppError> {
        self.with(|active| active.write(|tx| delivery_db::mark_sent(tx, id, at)))
    }

    fn mark_acked(&self, id: i64, at: &str) -> Result<(), AppError> {
        self.with(|active| active.write(|tx| delivery_db::mark_acked(tx, id, at)))
    }

    fn forget(&self, id: i64) -> Result<(), AppError> {
        self.with(|active| active.write(|tx| delivery_db::forget(tx, id)))
    }
}

/// The household ledger of whichever dataset is open, on the same per-operation lock.
///
/// The `dataset_id` is load-bearing and was the 39.1 review's first finding: `ingest::run` decides
/// the role once and then awaits a LIST, a GET and a PUT per message. A switch to the member's own
/// profile during any of those awaits would otherwise make the next `apply` write the delivered
/// expense and its `household_ingest_log` row into the PERSONAL dataset — where they would be
/// captured and replicated to that member's other computers — and then acknowledge the message, so
/// the sender would delete the only copy. The check is per operation because the lock is.
struct ActiveHouseholdLedger {
    app: AppHandle,
    dataset_id: String,
}

impl ActiveHouseholdLedger {
    fn with<T>(
        &self,
        operation: impl FnOnce(&crate::db::ActiveDataset) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let state = self.app.state::<DbState>();
        let active = state.0.lock().map_err(|_| AppError::Database {
            message: "the dataset was unavailable".to_string(),
        })?;
        still_the_same_dataset(active.id.as_deref(), &self.dataset_id)?;

        operation(&active)
    }
}

impl ingest::HouseholdLedger for ActiveHouseholdLedger {
    fn applied(&self) -> Result<Vec<delivery_db::IngestedRow>, AppError> {
        self.with(|active| {
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

            delivery_db::applied_messages(conn)
        })
    }

    fn apply(
        &self,
        message: &crate::household::inbox::InboxMessageV1,
        now: DateTime<Utc>,
    ) -> Result<Result<ingest::Applied, ingest::Deferral>, AppError> {
        // ORDINARY CAPTURED WRITE (HD-8): what this writes replicates to the other member through
        // the same log, segment and apply path as any household edit.
        self.with(|active| active.write(|tx| ingest::apply_one(tx, message, now)))
    }

    fn acknowledged(
        &self,
        member_sub: &str,
        seq: &str,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.with(|active| {
            active.write(|tx| {
                delivery_db::record_acknowledged(tx, member_sub, seq, &now.to_rfc3339())
            })
        })
    }
}

/// Starts the publisher for the life of the process (FR-19).
///
/// Spawned from launch and never awaited by it. Every tick is a handful of local reads and, when
/// there is nothing to say, not one request: the whole loop is invisible unless the member has a
/// household, is `active`, has their own profile open and has actually changed a shared item.
///
/// The same loop carries Story 39.1's delivery (HD-8's outbox and ingest), because it is the same
/// question on the same clock: which dataset is open, and is there anything owed. A second loop
/// would broker a second session and answer that question a second way.
pub fn spawn(app: &AppHandle) {
    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        let mut running: Option<Arc<Publisher<SystemClock>>> = None;

        loop {
            tokio::time::sleep(TICK).await;

            let outcome = tick(&app, &mut running).await;
            match outcome {
                Outcome::Published { bytes } => {
                    debug!("the household projection was published ({bytes} bytes)")
                }
                Outcome::Deferred { reason } => {
                    debug!("the household projection will be published later ({reason})")
                }
                _ => {}
            }

            match deliver(&app).await {
                Delivery::Sent(outbox::Outcome::Deferred { reason }) => {
                    debug!("the household outbox will be drained later ({reason})")
                }
                Delivery::Sent(outcome) => debug!("the household outbox drained ({outcome:?})"),
                Delivery::Ingested(ingest::Outcome::Deferred { reason }) => {
                    debug!("the household inbox will be ingested later ({reason})")
                }
                Delivery::Ingested(outcome) => debug!("the household inbox ran ({outcome:?})"),
                Delivery::Nothing => {}
            }
        }
    });
}

/// What one delivery pass did, so the loop's logging distinguishes the two jobs.
#[derive(Debug)]
enum Delivery {
    Sent(outbox::Outcome),
    Ingested(ingest::Outcome),
    Nothing,
}

async fn tick(app: &AppHandle, running: &mut Option<Arc<Publisher<SystemClock>>>) -> Outcome {
    let Some((member_sub, household_id)) = member_and_household(app).await else {
        *running = None;
        return Outcome::NotPublishing;
    };

    // Rebuilt, with its debounce and its token, whenever the member or the household changes:
    // one publisher's state says nothing about another mailbox.
    let publisher = match running {
        Some(held) if held.household_id() == household_id && held.member_sub() == member_sub => {
            Arc::clone(held)
        }
        _ => {
            let fresh = Arc::new(Publisher::new(
                household_id.clone(),
                member_sub.clone(),
                SystemClock,
            ));
            *running = Some(Arc::clone(&fresh));
            fresh
        }
    };

    let store =
        match crate::sync::household_host::brokered_projection_store(app, &household_id).await {
            Ok(store) => store,
            Err(reason) => return Outcome::Deferred { reason },
        };

    publisher
        .poll(
            &store,
            &ActivePersonalItems {
                app: app.clone(),
                member_sub,
                household_id,
            },
        )
        .await
}

/// HD-8's delivery half: drain the outbox when the member's own ledger is open, ingest the inboxes
/// when the household is.
///
/// Both jobs are skipped when neither dataset is open, and NEITHER does any work without one: the
/// queue and the ingest log live in the two dataset files, and this process has at most one open.
async fn deliver(app: &AppHandle) -> Delivery {
    let Some((member_sub, household_id)) = member_and_household(app).await else {
        return Delivery::Nothing;
    };

    let (role, dataset_id) = role_and_dataset(app, &member_sub, &household_id);
    let Some(dataset_id) = dataset_id.filter(|_| role != ActiveRole::Neither) else {
        return Delivery::Nothing;
    };

    let store = match crate::sync::household_host::brokered_delivery_store(app, &household_id).await
    {
        Ok(store) => store,
        Err(reason) => {
            return match role {
                ActiveRole::TheHousehold => {
                    Delivery::Ingested(ingest::Outcome::Deferred { reason })
                }
                _ => Delivery::Sent(outbox::Outcome::Deferred { reason }),
            }
        }
    };
    let now = SystemClock.now();

    match role {
        ActiveRole::MyLedger => {
            let queue = ActiveOutbox {
                app: app.clone(),
                household_id: household_id.clone(),
                member_sub: member_sub.clone(),
                dataset_id,
            };
            let outcome = outbox::drain(&store, &queue, &member_sub, now).await;
            // HD-8's SECOND PHASE, and the order on this line is the safety argument: the drain
            // has just collected whatever acks the bucket holds, so a move whose every chunk is
            // acknowledged may now lose its personal originals — and not one moment before.
            complete_moves(&queue, &household_id, &member_sub);
            // Story 39.5 / FR-33: the member answered "yes, remove my personal copy" in HOUSEHOLD
            // view, where their own ledger is closed. This is the next moment it is open.
            apply_duplicate_decisions(app, &queue, &household_id, &member_sub);

            Delivery::Sent(outcome)
        }
        ActiveRole::TheHousehold => {
            // While the shared ledger is the open one, write down its budget categories for the
            // personal-side picker (Story 39.2): this is the only context that can read them, and
            // the dialog that needs them opens in the other one.
            refresh_category_cache(app, &household_id, &dataset_id);

            Delivery::Ingested(
                ingest::run(
                    &store,
                    &ActiveHouseholdLedger {
                        app: app.clone(),
                        dataset_id,
                    },
                    &household_id,
                    now,
                )
                .await,
            )
        }
        ActiveRole::Neither => Delivery::Nothing,
    }
}

/// The moves whose personal originals have just been deleted, waiting for the surface to toast
/// them (Story 39.4, AC 4).
///
/// A small in-memory buffer rather than a row or a file: the fact is "tell the member once, on
/// this computer, now". A quit before the toast loses only the toast — the move itself is
/// finished, the household has the item and the originals are gone from the ledger the member is
/// looking at, so nothing is left in an unclear state.
static COMPLETED_MOVES: std::sync::Mutex<Vec<crate::household::move_item::CompletedMove>> =
    std::sync::Mutex::new(Vec::new());

/// Takes everything the buffer holds (`household_completed_moves`).
pub fn drain_completed_moves() -> Vec<crate::household::move_item::CompletedMove> {
    match COMPLETED_MOVES.lock() {
        Ok(mut held) => std::mem::take(&mut *held),
        Err(_) => Vec::new(),
    }
}

/// HD-8's phase 2: the personal originals of every fully acknowledged move.
///
/// Guarded on the open dataset by `ActiveOutbox::with`, for the reason 39.1's review recorded:
/// the drain awaits the store between operations, and a context switch to the household dataset
/// in between must not let a personal delete run against the shared ledger.
///
/// Best effort and silent on failure: the link and the queue rows are durable, so the next cycle
/// tries again, and nothing has been deleted that is not already in the household.
fn complete_moves(queue: &ActiveOutbox, household_id: &str, member_sub: &str) {
    let completed = queue.with(|active| {
        crate::household::move_item::complete_acked_moves(active, household_id, member_sub)
    });
    match completed {
        Ok(moves) if !moves.is_empty() => {
            if let Ok(mut held) = COMPLETED_MOVES.lock() {
                held.extend(moves);
            }
        }
        Ok(_) => {}
        Err(_) => {
            // A fixed label, never the error (AD-16).
            tracing::warn!("a household move could not be completed on this cycle");
        }
    }
}

/// Carries out every duplicate decision the member took in household view (Story 39.5, FR-33).
///
/// Here rather than in the command that took the answer because the answer is about a PERSONAL
/// account and was given while that dataset was closed (AD-6). Guarded by `ActiveOutbox::with`
/// like 39.4's phase 2, so the delete cannot run against the shared ledger.
///
/// Best effort and silent: the decision file is durable, so the next cycle tries again, and
/// nothing here is urgent — the member has already moved on to another view.
fn apply_duplicate_decisions(
    app: &AppHandle,
    queue: &ActiveOutbox,
    household_id: &str,
    member_sub: &str,
) {
    let Ok(root) = crate::datasets::global_root(app) else {
        return;
    };

    let applied = queue.with(|active| {
        crate::household::duplicates::apply_pending(&root, active, household_id, member_sub)
    });
    if applied.is_err() {
        // A fixed label, never the error (AD-16).
        tracing::warn!("a household duplicate decision could not be applied on this cycle");
    }
}

/// Caches the household's own budget categories on this computer (Story 39.2).
///
/// Best effort and silent: it is a picker's convenience, the delivered message carries the chosen
/// name and uuid anyway, and the household side defers on a name it cannot resolve (39.1). Guarded
/// on the dataset for the same reason every other operation on this loop is — the categories of
/// whatever is open now would otherwise be cached as the household's.
fn refresh_category_cache(app: &AppHandle, household_id: &str, dataset_id: &str) {
    let read = || -> Result<Vec<crate::household::categories::HouseholdCategory>, AppError> {
        let state = app.state::<DbState>();
        let active = state.0.lock().map_err(|_| AppError::NotConfigured)?;
        still_the_same_dataset(active.id.as_deref(), dataset_id)?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

        Ok(
            crate::db::household_links::budget_categories_for_cache(conn)?
                .into_iter()
                .map(|(name, group_name, identity)| {
                    crate::household::categories::HouseholdCategory {
                        name,
                        group_name,
                        identity,
                    }
                })
                .collect(),
        )
    };

    let Ok(categories) = read() else {
        return;
    };
    let Ok(root) = datasets::global_root(app) else {
        return;
    };
    if let Err(error) = crate::household::categories::save(&root, household_id, categories) {
        tracing::debug!("the household category cache was not refreshed: {error}");
    }
}

/// The signed-in member and the household they may write to, or `None` for neither.
async fn member_and_household(app: &AppHandle) -> Option<(String, String)> {
    let root = datasets::global_root(app).ok()?;
    let member_sub = crate::commands::auth::current_subject().await.ok()?;
    let household_id = household_to_publish_to(household_state::load(&root, &member_sub).as_ref())?;

    Some((member_sub, household_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::projection::{KIND_ACCOUNT, KIND_PASSIVE_ASSET};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";

    /// One mutable key with its concurrency token, which is the whole of what this port is.
    ///
    /// Written here rather than borrowed from `sync::test_support`: AD-14 keeps the sync transport
    /// nameable only inside `sync/`, and these tests are about the decision table, not about S3.
    /// Shared behind an `Arc`, one instance is "one bucket, two computers".
    #[derive(Default)]
    struct FakeStore {
        objects: std::sync::Mutex<HashMap<String, (ETag, Vec<u8>)>>,
        next_etag: AtomicU64,
        calls: AtomicU64,
        fault: std::sync::Mutex<Option<StoreError>>,
    }

    impl FakeStore {
        fn calls(&self) -> u64 {
            self.calls.load(Ordering::SeqCst)
        }

        fn fail_next_read(&self, error: StoreError) {
            *self.fault.lock().expect("not poisoned") = Some(error);
        }

        fn stored(&self, key: &str) -> Option<Vec<u8>> {
            self.objects
                .lock()
                .expect("not poisoned")
                .get(key)
                .map(|(_, bytes)| bytes.clone())
        }

        fn etag_of(&self, key: &str) -> Option<ETag> {
            self.objects
                .lock()
                .expect("not poisoned")
                .get(key)
                .map(|(etag, _)| etag.clone())
        }

        fn is_empty(&self) -> bool {
            self.objects.lock().expect("not poisoned").is_empty()
        }

        fn mint(&self) -> ETag {
            ETag::new(format!(
                "\"{}\"",
                self.next_etag.fetch_add(1, Ordering::SeqCst)
            ))
        }

        fn enter(&self) -> Result<(), StoreError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.fault.lock().expect("not poisoned").take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    impl ProjectionStore for FakeStore {
        async fn read(&self, key: &str) -> Result<Option<(ETag, Vec<u8>)>, StoreError> {
            self.enter()?;
            Ok(self.objects.lock().expect("not poisoned").get(key).cloned())
        }

        async fn create(&self, key: &str, body: Vec<u8>) -> Result<ETag, StoreError> {
            self.enter()?;
            let mut objects = self.objects.lock().expect("not poisoned");
            if objects.contains_key(key) {
                return Err(StoreError::PreconditionFailed);
            }
            let etag = self.mint();
            objects.insert(key.to_string(), (etag.clone(), body));
            Ok(etag)
        }

        async fn swap(
            &self,
            key: &str,
            expected: &ETag,
            body: Vec<u8>,
        ) -> Result<ETag, StoreError> {
            self.enter()?;
            let mut objects = self.objects.lock().expect("not poisoned");
            match objects.get(key) {
                Some((held, _)) if held == expected => {
                    let etag = self.mint();
                    objects.insert(key.to_string(), (etag.clone(), body));
                    Ok(etag)
                }
                Some(_) => Err(StoreError::PreconditionFailed),
                None => Err(StoreError::PreconditionFailed),
            }
        }
    }

    impl ProjectionStore for Arc<FakeStore> {
        async fn read(&self, key: &str) -> Result<Option<(ETag, Vec<u8>)>, StoreError> {
            (**self).read(key).await
        }

        async fn create(&self, key: &str, body: Vec<u8>) -> Result<ETag, StoreError> {
            (**self).create(key, body).await
        }

        async fn swap(
            &self,
            key: &str,
            expected: &ETag,
            body: Vec<u8>,
        ) -> Result<ETag, StoreError> {
            (**self).swap(key, expected, body).await
        }
    }

    struct TestClock(AtomicI64);

    impl TestClock {
        fn at(seconds: i64) -> Self {
            Self(AtomicI64::new(seconds))
        }

        fn advance(&self, seconds: i64) {
            self.0.fetch_add(seconds, Ordering::SeqCst);
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> DateTime<Utc> {
            DateTime::from_timestamp(self.0.load(Ordering::SeqCst), 0).expect("a valid instant")
        }
    }

    /// The local tables, as a value a test can edit.
    struct Shared {
        rows: std::sync::Mutex<Result<Option<Vec<SharedItemRow>>, ()>>,
    }

    impl Shared {
        fn of(rows: Vec<SharedItemRow>) -> Self {
            Self {
                rows: std::sync::Mutex::new(Ok(Some(rows))),
            }
        }

        fn set(&self, rows: Vec<SharedItemRow>) {
            *self.rows.lock().expect("not poisoned") = Ok(Some(rows));
        }

        /// The member's own ledger is closed - the household view is open.
        fn unreadable(&self) {
            *self.rows.lock().expect("not poisoned") = Ok(None);
        }

        fn fail(&self) {
            *self.rows.lock().expect("not poisoned") = Err(());
        }
    }

    impl SharedItems for Shared {
        fn shared_items(&self) -> Result<Option<Vec<SharedItemRow>>, AppError> {
            self.rows
                .lock()
                .expect("not poisoned")
                .clone()
                .map_err(|()| AppError::Database {
                    message: "the dataset was unavailable".to_string(),
                })
        }
    }

    fn account(name: &str, balance_cents: i64) -> SharedItemRow {
        SharedItemRow {
            uuid: [0x11; 16],
            kind: KIND_ACCOUNT,
            name: name.to_string(),
            item_type: "checking".to_string(),
            institution: Some("Tangerine".to_string()),
            currency: Some("CAD".to_string()),
            balance_cents: Some(balance_cents),
            value_cents: None,
            updated_at: "2026-12-02T10:00:00Z".to_string(),
        }
    }

    fn asset() -> SharedItemRow {
        SharedItemRow {
            uuid: [0x22; 16],
            kind: KIND_PASSIVE_ASSET,
            name: "The condo".to_string(),
            item_type: "real_estate".to_string(),
            institution: None,
            currency: None,
            balance_cents: None,
            value_cents: Some(42_000_000),
            updated_at: "2026-12-02T11:00:00Z".to_string(),
        }
    }

    fn publisher(clock: TestClock) -> Publisher<TestClock> {
        Publisher::new(HID, SUB, clock)
    }

    fn key() -> String {
        projection::key_for(SUB)
    }

    /// The whole second acceptance criterion: a change is published within the debounce, to the
    /// member's own single-writer key, and an unchanged projection uploads nothing at all.
    #[tokio::test]
    async fn a_change_is_published_after_the_debounce_and_an_unchanged_one_is_not_uploaded() {
        let store = FakeStore::default();
        let shared = Shared::of(vec![account("Joint chequing", 125_000)]);
        let clock = TestClock::at(1_000);
        let publisher = publisher(clock);

        assert_eq!(
            publisher.poll(&store, &shared).await,
            Outcome::Debouncing,
            "the first sight of a change starts the 30 s window"
        );
        assert!(store.stored(&key()).is_none());

        publisher.clock.advance(DEBOUNCE_SECONDS - 1);
        assert_eq!(publisher.poll(&store, &shared).await, Outcome::Debouncing);
        assert!(store.stored(&key()).is_none(), "29 s is not 30 s");

        publisher.clock.advance(1);
        let outcome = publisher.poll(&store, &shared).await;
        assert!(matches!(outcome, Outcome::Published { .. }), "{outcome:?}");

        let published = projection::decode(&store.stored(&key()).expect("it was published"))
            .expect("it is a projection");
        assert_eq!(published.household_id, HID);
        assert_eq!(published.member_sub, SUB);
        assert_eq!(published.items.len(), 1);
        assert_eq!(published.items[0].balance_cents, Some(125_000));

        let uploads = store.calls();
        publisher.clock.advance(600);
        assert_eq!(
            publisher.poll(&store, &shared).await,
            Outcome::UpToDate,
            "an unchanged hash is not uploaded"
        );
        assert_eq!(store.calls(), uploads, "and makes no request at all");
    }

    /// FR-20: the projection is a statement of what is shared NOW, so an unshared item is absent
    /// from the next one — and an empty projection is still published once something was there.
    #[tokio::test]
    async fn unsharing_the_last_item_publishes_an_empty_projection() {
        let store = FakeStore::default();
        let shared = Shared::of(vec![account("Joint chequing", 125_000), asset()]);
        let publisher = publisher(TestClock::at(1_000));

        publisher.poll(&store, &shared).await;
        publisher.clock.advance(DEBOUNCE_SECONDS);
        publisher.poll(&store, &shared).await;
        assert_eq!(
            projection::decode(&store.stored(&key()).expect("published"))
                .expect("a projection")
                .items
                .len(),
            2
        );

        shared.set(vec![asset()]);
        publisher.clock.advance(DEBOUNCE_SECONDS);
        publisher.poll(&store, &shared).await;
        publisher.clock.advance(DEBOUNCE_SECONDS);
        publisher.poll(&store, &shared).await;
        let after = projection::decode(&store.stored(&key()).expect("published")).expect("valid");
        assert_eq!(after.items.len(), 1);
        assert_eq!(after.items[0].kind, KIND_PASSIVE_ASSET);

        shared.set(Vec::new());
        publisher.clock.advance(DEBOUNCE_SECONDS);
        publisher.poll(&store, &shared).await;
        publisher.clock.advance(DEBOUNCE_SECONDS);
        let outcome = publisher.poll(&store, &shared).await;
        assert!(matches!(outcome, Outcome::Published { .. }), "{outcome:?}");
        assert!(
            projection::decode(&store.stored(&key()).expect("published"))
                .expect("valid")
                .items
                .is_empty(),
            "the partner must see the item go, not keep the last value forever"
        );
    }

    /// A member who shares nothing and has published nothing creates no object: the absence is the
    /// statement, and an empty object would be one more thing to keep current.
    #[tokio::test]
    async fn a_member_who_shares_nothing_publishes_nothing() {
        let store = FakeStore::default();
        let shared = Shared::of(Vec::new());
        let publisher = publisher(TestClock::at(1_000));

        assert_eq!(publisher.poll(&store, &shared).await, Outcome::UpToDate);
        publisher.clock.advance(DEBOUNCE_SECONDS * 10);
        assert_eq!(publisher.poll(&store, &shared).await, Outcome::UpToDate);
        assert!(store.is_empty());
    }

    /// Two of the member's computers, one mailbox, one shared fake store. The second one's CAS
    /// loses, it re-reads, and because both derived their content from converged personal data it
    /// finds its own projection already there and writes nothing.
    #[tokio::test]
    async fn two_computers_publishing_at_once_converge_through_the_cas() {
        let store = Arc::new(FakeStore::default());
        let rows = vec![account("Joint chequing", 125_000)];
        let one = publisher(TestClock::at(1_000));
        let two = publisher(TestClock::at(1_007));
        let shared_one = Shared::of(rows.clone());
        let shared_two = Shared::of(rows);

        // Both see the change and both finish their debounce before either uploads.
        one.poll(&store, &shared_one).await;
        two.poll(&store, &shared_two).await;
        one.clock.advance(DEBOUNCE_SECONDS);
        two.clock.advance(DEBOUNCE_SECONDS);

        let first = one.poll(&store, &shared_one).await;
        assert!(matches!(first, Outcome::Published { .. }), "{first:?}");
        assert_eq!(
            two.poll(&store, &shared_two).await,
            Outcome::AlreadyConverged,
            "the loser re-reads, finds converged content and stops"
        );

        let published = projection::decode(&store.stored(&key()).expect("published")).expect("ok");
        assert_eq!(published.items[0].balance_cents, Some(125_000));
    }

    /// The same race, but the loser's data is genuinely newer: it must swap against the token it
    /// just read rather than give up or overwrite blindly.
    #[tokio::test]
    async fn a_lost_cas_with_newer_data_retries_against_the_token_it_just_read() {
        let store = Arc::new(FakeStore::default());
        let stale = publisher(TestClock::at(1_000));
        let fresh = publisher(TestClock::at(1_000));

        let stale_rows = Shared::of(vec![account("Joint chequing", 125_000)]);
        let fresh_rows = Shared::of(vec![account("Joint chequing", 999_999)]);

        stale.poll(&store, &stale_rows).await;
        stale.clock.advance(DEBOUNCE_SECONDS);
        stale.poll(&store, &stale_rows).await;

        // `fresh` has never read the object, so its first put is create-only and loses.
        fresh.poll(&store, &fresh_rows).await;
        fresh.clock.advance(DEBOUNCE_SECONDS);
        let outcome = fresh.poll(&store, &fresh_rows).await;
        assert!(matches!(outcome, Outcome::Published { .. }), "{outcome:?}");

        let published = projection::decode(&store.stored(&key()).expect("published")).expect("ok");
        assert_eq!(published.items[0].balance_cents, Some(999_999));
    }

    /// NFR-3/NFR-8: a store that cannot be reached is a deferral, never an error and never a
    /// blocked caller, and the next poll publishes.
    #[tokio::test]
    async fn an_unreachable_store_defers_and_the_next_poll_publishes() {
        let store = FakeStore::default();
        let shared = Shared::of(vec![account("Joint chequing", 125_000)]);
        let publisher = publisher(TestClock::at(1_000));

        store.fail_next_read(StoreError::Transport {
            operation: crate::sync::store::StoreOp::Get,
            status: None,
            code: None,
            retryable: true,
        });
        assert_eq!(
            publisher.poll(&store, &shared).await,
            Outcome::Deferred {
                reason: "transport".to_string()
            }
        );
        assert!(store.is_empty());

        publisher.poll(&store, &shared).await;
        publisher.clock.advance(DEBOUNCE_SECONDS);
        let outcome = publisher.poll(&store, &shared).await;
        assert!(matches!(outcome, Outcome::Published { .. }), "{outcome:?}");
    }

    /// A local read that failed must not be read as "this member shares nothing": publishing an
    /// empty projection on a database hiccup would blank the partner's view.
    #[tokio::test]
    async fn a_failed_local_read_never_publishes_an_empty_projection() {
        let store = FakeStore::default();
        let shared = Shared::of(vec![account("Joint chequing", 125_000)]);
        let publisher = publisher(TestClock::at(1_000));

        publisher.poll(&store, &shared).await;
        publisher.clock.advance(DEBOUNCE_SECONDS);
        publisher.poll(&store, &shared).await;
        let published = store.stored(&key()).expect("published");

        shared.fail();
        publisher.clock.advance(DEBOUNCE_SECONDS);
        assert!(matches!(
            publisher.poll(&store, &shared).await,
            Outcome::Deferred { .. }
        ));
        assert_eq!(
            store.stored(&key()).expect("still there"),
            published,
            "the previous projection stands"
        );
    }

    /// The 39.1 integration fix: while the HOUSEHOLD view is open the member's own ledger is
    /// closed, so nothing can be read - and "nothing readable" must not be published as "I share
    /// nothing". The published projection stands untouched until the member switches back.
    #[tokio::test]
    async fn opening_the_household_view_does_not_blank_the_published_projection() {
        let store = FakeStore::default();
        let shared = Shared::of(vec![account("Joint chequing", 125_000)]);
        let publisher = publisher(TestClock::at(1_000));

        publisher.poll(&store, &shared).await;
        publisher.clock.advance(DEBOUNCE_SECONDS);
        publisher.poll(&store, &shared).await;
        let published = store.stored(&key()).expect("published");
        let uploads = store.calls();

        shared.unreadable();
        publisher.clock.advance(DEBOUNCE_SECONDS * 10);
        assert_eq!(
            publisher.poll(&store, &shared).await,
            Outcome::NotPublishing
        );
        publisher.clock.advance(DEBOUNCE_SECONDS * 10);
        assert_eq!(
            publisher.poll(&store, &shared).await,
            Outcome::NotPublishing
        );

        assert_eq!(
            store.stored(&key()).expect("still there"),
            published,
            "the partner still sees what the member never stopped sharing"
        );
        assert_eq!(store.calls(), uploads, "and no request was made at all");
    }

    /// Restarting the app must not republish an unchanged projection: the first poll reads the
    /// object, learns its content and finds nothing to do.
    #[tokio::test]
    async fn a_restart_with_unchanged_data_uploads_nothing() {
        let store = Arc::new(FakeStore::default());
        let shared = Shared::of(vec![account("Joint chequing", 125_000)]);
        let first_run = publisher(TestClock::at(1_000));

        first_run.poll(&store, &shared).await;
        first_run.clock.advance(DEBOUNCE_SECONDS);
        first_run.poll(&store, &shared).await;
        let etag = store.etag_of(&key()).expect("published");

        let after_restart = publisher(TestClock::at(99_000));
        assert_eq!(after_restart.poll(&store, &shared).await, Outcome::UpToDate);
        after_restart.clock.advance(DEBOUNCE_SECONDS * 10);
        assert_eq!(after_restart.poll(&store, &shared).await, Outcome::UpToDate);
        assert_eq!(
            store.etag_of(&key()),
            Some(etag),
            "the object was never rewritten"
        );
    }

    /// HD-9 and the story's last guard: a member who is not in a household, is not `active`, or
    /// holds a read-only (grace) session publishes nothing.
    #[test]
    fn only_an_active_member_with_a_writable_session_publishes() {
        let state = |status: &str, access: Option<&str>| HouseholdState {
            household_id: HID.to_string(),
            household_name: "Our place".to_string(),
            member_sub: SUB.to_string(),
            status: status.to_string(),
            access: access.map(str::to_string),
            grace_ends_at: None,
            partner: None,
            dataset_id: None,
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        };

        assert_eq!(
            household_to_publish_to(Some(&state(
                "active",
                Some(household_state::ACCESS_READ_WRITE)
            ))),
            Some(HID.to_string())
        );
        assert_eq!(
            household_to_publish_to(Some(&state("active", None))),
            Some(HID.to_string()),
            "before the first broker the broker is the authority, not this cache"
        );
        assert_eq!(
            household_to_publish_to(Some(&state(
                "grace",
                Some(household_state::ACCESS_READ_ONLY)
            ))),
            None,
            "grace members may not write"
        );
        assert_eq!(
            household_to_publish_to(Some(&state(
                "active",
                Some(household_state::ACCESS_READ_ONLY)
            ))),
            None,
            "a read-only session is a refusal whatever the roster says"
        );
        assert_eq!(household_to_publish_to(Some(&state("removed", None))), None);
        assert_eq!(
            household_to_publish_to(None),
            None,
            "no household, no writes"
        );
    }

    /// REVIEW FIX (39.1): both delivery jobs refuse the moment the open dataset is not the one
    /// they were started for.
    ///
    /// This is the predicate `ActiveOutbox::with` and `ActiveHouseholdLedger::with` run before
    /// every statement. It exists because the jobs await the broker and the object store between
    /// their writes, and a context switch during those awaits used to send the ingest's household
    /// rows into the member's PERSONAL ledger (where they replicate) and then acknowledge the
    /// message — see `ingest::tests::a_ledger_that_stops_being_the_household_...` for the
    /// consequence this returns instead.
    #[test]
    fn a_delivery_job_refuses_a_dataset_that_is_no_longer_the_one_it_was_started_for() {
        assert!(still_the_same_dataset(Some("household-1"), "household-1").is_ok());

        for open in [None, Some("my-profile"), Some("household-2")] {
            assert!(
                matches!(
                    still_the_same_dataset(open, "household-1"),
                    Err(AppError::NotConfigured)
                ),
                "a job started for household-1 may not write to {open:?}"
            );
        }
    }
}

//! The brokered household session (HD-3), held in memory and nowhere else.
//!
//! `household/client.rs` fetches it; this module is the only thing that keeps one. Four
//! properties are load-bearing, and each has a test below or a source guard in
//! `sync/tests_auth_boundary.rs`:
//!
//! **Memory only.** No `Serialize`, no `rusqlite`, no `std::fs`, no `keyring` — the same rule
//! `sync::auth::VendedCredentials` follows, for the same reason: a serializer in the file that
//! holds brokered AWS credentials is the first step of every accidental persistence. The
//! session is dropped with the process, and a relaunch brokers a new one.
//!
//! **Never logged.** `Debug` is hand-written and redacts all three secrets. The wire struct it
//! is built from does the same.
//!
//! **Unreachable from `ai/`.** Hosted AI keeps its "no AWS credential on a device" property
//! because nothing under `ai/` may name these types (guarded by source test).
//!
//! **Refreshed before it lapses.** HD-3's session is 900 seconds, which is STS's floor, so the
//! margin is expressed as a fraction of the session's own lifetime rather than as a fixed number
//! of seconds: a hard 300-second margin — what personal sync's hour-long vend uses — would be a
//! third of a household session and a later duration change would silently invalidate it.

use std::fmt;

use chrono::{DateTime, TimeDelta, Utc};

use super::client::{HouseholdCredentialsWire, HouseholdRefusal};

/// How much of the session's lifetime may elapse before the next caller re-brokers: 80 %, i.e.
/// a refresh once the remaining validity is under 20 % (720 s of 900 s). Large enough that a
/// multi-megabyte snapshot started at the boundary still finishes inside the session it was
/// handed, small enough that it is not one request per call.
const REFRESH_AT_PERCENT_OF_LIFETIME: i64 = 80;

/// Time, injectable, so the refresh boundary is testable without sleeping. Deliberately local
/// rather than borrowed from `sync::auth`: that trait is `pub(in crate::sync)` and widening it
/// would make sync's credential types nameable from outside sync.
pub trait Clock {
    fn now(&self) -> DateTime<Utc>;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Why a brokered session could not be produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialsError {
    /// The broker refused, or could not be reached. Carries the service's own answer.
    Refused(HouseholdRefusal),
    /// The broker answered with a session this build cannot use: an `expires_at` that is not an
    /// RFC 3339 instant, an empty secret, an access level outside the contract's vocabulary, or a
    /// `prefix` that is not a `hh/<hid>/` root. Not retryable as-is, and never half-used.
    Unusable,
    /// The broker answered for a DIFFERENT household than this engine is running against: the
    /// prefix is well-formed but names another mailbox.
    ///
    /// Its own variant and not `Unusable`, because the two have different consequences: an
    /// unusable answer is a malformed response to retry nothing about, while this one is the pin
    /// refusal AD-7 exists for — writing a converged dataset into another household's prefix
    /// would make it a second source of truth. `ScopeCredentialError::pin_mismatch` surfaces it,
    /// so it reaches the same `account_mismatch` fault, state `error` and persisted freeze as the
    /// account path's own mismatch.
    PrefixMismatch,
    /// A fresh broker call answered with a session that has already expired — this computer's
    /// clock and AWS's disagree by more than the session length. Caching it would produce one
    /// broker call per request forever, so it is terminal instead.
    Expired,
}

impl CredentialsError {
    pub fn retryable(&self) -> bool {
        match self {
            CredentialsError::Refused(refusal) => matches!(
                refusal,
                HouseholdRefusal::Transient
                    | HouseholdRefusal::Refused {
                        recoverable: true,
                        ..
                    }
            ),
            CredentialsError::Unusable
            | CredentialsError::PrefixMismatch
            | CredentialsError::Expired => false,
        }
    }
}

/// One brokered session: the three STS members, the window they are valid in, and the
/// authoritative prefix every object key is joined under (HD-3).
///
/// `pub(crate)` on the secrets is the narrowest visibility that still lets `sync/scope.rs`
/// configure an object store from one. It is not what keeps `ai/` out — `ai/` is a sibling
/// module — so the source guard in `sync/tests_auth_boundary.rs` is the enforcement.
#[derive(Clone)]
pub struct BrokeredSession {
    pub(crate) access_key_id: String,
    pub(crate) secret_access_key: String,
    pub(crate) session_token: String,
    pub(crate) expires_at: DateTime<Utc>,
    /// When this session was observed, so the refresh margin is a fraction of its real lifetime
    /// rather than of an assumed one.
    pub(crate) issued_at: DateTime<Utc>,
    /// The server's own answer, trailing slash included. Clients build every key from it, so one
    /// server-side layout change cannot leave a device writing outside its session policy.
    pub(crate) prefix: String,
    pub(crate) bucket: String,
    pub(crate) region: String,
    /// `grace` membership brokers a read-only session (HD-9); the write path must refuse rather
    /// than discover it as a 403.
    pub(crate) read_only: bool,
}

impl BrokeredSession {
    fn from_wire(
        wire: &HouseholdCredentialsWire,
        now: DateTime<Utc>,
    ) -> Result<Self, CredentialsError> {
        let expires_at = DateTime::parse_from_rfc3339(&wire.expires_at)
            .map_err(|_| CredentialsError::Unusable)?
            .with_timezone(&Utc);

        // The access level is a CLOSED vocabulary (`client::ACCESS_LEVELS`), and an unknown or
        // empty value must not fail open: `is_read_only` compares against `"read_only"`, so a
        // broker answering `""`, `readonly` or a level a later version adds would otherwise be
        // used as full read-write access to a shared ledger.
        if !super::client::ACCESS_LEVELS.contains(&wire.access.as_str()) {
            return Err(CredentialsError::Unusable);
        }

        if !is_household_prefix(wire.prefix.trim()) {
            return Err(CredentialsError::Unusable);
        }
        let prefix = wire.prefix.trim();

        for secret in [
            &wire.access_key_id,
            &wire.secret_access_key,
            &wire.session_token,
        ] {
            if secret.is_empty() {
                return Err(CredentialsError::Unusable);
            }
        }

        if wire.bucket.is_empty() || wire.region.is_empty() {
            return Err(CredentialsError::Unusable);
        }

        Ok(Self {
            access_key_id: wire.access_key_id.clone(),
            secret_access_key: wire.secret_access_key.clone(),
            session_token: wire.session_token.clone(),
            expires_at,
            issued_at: now,
            prefix: prefix.to_string(),
            bucket: wire.bucket.clone(),
            region: wire.region.clone(),
            read_only: wire.is_read_only(),
        })
    }

    pub(crate) fn is_expired(&self, now: DateTime<Utc>) -> bool {
        now >= self.expires_at
    }

    /// True once more than `REFRESH_AT_PERCENT_OF_LIFETIME` of the session's own lifetime has
    /// elapsed — i.e. the remaining validity is inside the last 20 %.
    ///
    /// A lifetime that is zero or negative (a broker answering with an `expires_at` at or before
    /// the moment it was observed) always needs a refresh, which `current` then resolves as the
    /// terminal `Expired` rather than as a loop.
    pub(crate) fn needs_refresh(&self, now: DateTime<Utc>) -> bool {
        let lifetime = (self.expires_at - self.issued_at).num_milliseconds();
        if lifetime <= 0 {
            return true;
        }
        let elapsed = (now - self.issued_at).num_milliseconds();
        elapsed * 100 >= lifetime * REFRESH_AT_PERCENT_OF_LIFETIME
    }

    /// How long this session is still usable for, for a caller deciding whether to start a
    /// transfer. Never negative.
    pub(crate) fn remaining(&self, now: DateTime<Utc>) -> TimeDelta {
        let remaining = self.expires_at - now;
        if remaining < TimeDelta::zero() {
            TimeDelta::zero()
        } else {
            remaining
        }
    }
}

/// Exactly `hh/<segment>/`, and nothing that could be read as something else.
///
/// `starts_with("hh/") && ends_with('/')` admitted `hh//`, `hh/a/b/`, `hh/../` and a percent
/// escape — and this string is the authority every object key is joined under, so a traversal or
/// an empty segment in it is a write outside the session policy (or into another household's
/// prefix) rather than a cosmetic problem. The id itself is checked against the SCOPE as well
/// (`sync::scope`), which is what ties it to the household this engine is running against; this
/// check is what makes the string a prefix at all.
fn is_household_prefix(prefix: &str) -> bool {
    let parts: Vec<&str> = prefix.split('/').collect();
    if parts.len() != 3 || parts[0] != "hh" || !parts[2].is_empty() {
        return false;
    }

    let id = parts[1];
    !id.is_empty()
        && id != "."
        && id != ".."
        && !id.contains('%')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

impl fmt::Debug for BrokeredSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrokeredSession")
            .field("prefix", &self.prefix)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("read_only", &self.read_only)
            .field("expires_at", &self.expires_at)
            .field("access_key_id", &"<redacted>")
            .field("secret_access_key", &"<redacted>")
            .field("session_token", &"<redacted>")
            .finish()
    }
}

/// Where a brokered session comes from. A trait so the holder's behaviour — the margin,
/// coalescing, refusal handling — is tested against a counting fake, while the HTTP path is
/// tested on its own in `household/client.rs`.
pub trait CredentialsBroker {
    async fn broker(&self) -> Result<HouseholdCredentialsWire, HouseholdRefusal>;
}

/// The production broker: `POST /v1/household/credentials` through the one household client.
pub struct ApiCredentialsBroker {
    expected_sub: String,
}

impl ApiCredentialsBroker {
    pub fn new(expected_sub: impl Into<String>) -> Self {
        Self {
            expected_sub: expected_sub.into(),
        }
    }
}

impl CredentialsBroker for ApiCredentialsBroker {
    async fn broker(&self) -> Result<HouseholdCredentialsWire, HouseholdRefusal> {
        super::client::post_credentials(&self.expected_sub).await
    }
}

/// The in-memory holder: one brokered session shared by every caller, re-brokered before it
/// lapses, and never written anywhere.
///
/// Coalescing is the single `tokio::sync::Mutex` held **across** the broker call, the shape
/// `sync::auth::SyncCredentials` uses and for the same reason: checking the cache, deciding to
/// re-broker and publishing the result are one critical section, so N concurrent callers produce
/// exactly one `POST /credentials`. A read-then-write split would instead let all N decide to
/// re-broker at once — a thundering herd against the broker every 12 minutes, each call racing
/// to overwrite the others' session.
pub struct HouseholdCredentials<B, C> {
    broker: B,
    clock: C,
    cached: tokio::sync::Mutex<Option<BrokeredSession>>,
}

impl<B, C> HouseholdCredentials<B, C>
where
    B: CredentialsBroker,
    C: Clock,
{
    pub fn new(broker: B, clock: C) -> Self {
        Self {
            broker,
            clock,
            cached: tokio::sync::Mutex::new(None),
        }
    }

    pub async fn current(&self) -> Result<BrokeredSession, CredentialsError> {
        let mut cached = self.cached.lock().await;

        if let Some(session) = cached.as_ref() {
            if !session.needs_refresh(self.clock.now()) {
                return Ok(session.clone());
            }
        }

        let wire = match self.broker.broker().await {
            Ok(wire) => wire,
            Err(refusal) => {
                // A refusal — above all `not_member`, which is HD-10's trigger — must not leave
                // the previous session reachable: it was brokered against a membership that no
                // longer holds, and keeping it would let writes continue for up to the 720 s
                // refresh margin after access was revoked.
                *cached = None;
                return Err(CredentialsError::Refused(refusal));
            }
        };

        let fresh = match BrokeredSession::from_wire(&wire, self.clock.now()) {
            Ok(fresh) => fresh,
            Err(error) => {
                // An unusable answer must not leave a stale session reachable: the next caller
                // has to re-observe membership, which is what makes revocation take effect.
                *cached = None;
                return Err(error);
            }
        };

        if fresh.is_expired(self.clock.now()) {
            *cached = None;
            return Err(CredentialsError::Expired);
        }

        *cached = Some(fresh.clone());
        Ok(fresh)
    }

    /// Drops the held session, so leaving a household, a dataset switch or a sign-out can never
    /// let the next caller inherit access that has just been revoked.
    pub async fn forget(&self) {
        *self.cached.lock().await = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    fn at(unix_secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(unix_secs, 0).expect("a valid timestamp")
    }

    fn wire(expires_at: DateTime<Utc>, access: &str) -> HouseholdCredentialsWire {
        HouseholdCredentialsWire {
            access: access.to_string(),
            access_key_id: "ASIAEXAMPLE".to_string(),
            secret_access_key: "secret-example".to_string(),
            session_token: "session-example".to_string(),
            expires_at: expires_at.to_rfc3339(),
            bucket: "nixus-sync-objects-example".to_string(),
            region: "us-east-1".to_string(),
            prefix: format!("hh/{HID}/"),
        }
    }

    /// Counts broker calls and reports the expiry it is told to, so the margin, the coalescing
    /// and the refusal handling are observable without a network or a sleep.
    struct FakeBroker {
        calls: AtomicUsize,
        answers: Mutex<Vec<Result<HouseholdCredentialsWire, HouseholdRefusal>>>,
        delay: Option<std::time::Duration>,
    }

    impl FakeBroker {
        fn answering(answers: Vec<Result<HouseholdCredentialsWire, HouseholdRefusal>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                answers: Mutex::new(answers),
                delay: None,
            }
        }

        fn with_delay(mut self, delay: std::time::Duration) -> Self {
            self.delay = Some(delay);
            self
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl CredentialsBroker for FakeBroker {
        async fn broker(&self) -> Result<HouseholdCredentialsWire, HouseholdRefusal> {
            if let Some(delay) = self.delay {
                tokio::time::sleep(delay).await;
            }
            self.calls.fetch_add(1, Ordering::SeqCst);

            let mut answers = self.answers.lock().expect("not poisoned");
            if answers.len() > 1 {
                answers.remove(0)
            } else {
                answers[0].clone()
            }
        }
    }

    struct FakeClock {
        now: Mutex<DateTime<Utc>>,
    }

    impl FakeClock {
        fn at(unix_secs: i64) -> Self {
            Self {
                now: Mutex::new(at(unix_secs)),
            }
        }

        fn set(&self, unix_secs: i64) {
            *self.now.lock().expect("not poisoned") = at(unix_secs);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> DateTime<Utc> {
            *self.now.lock().expect("not poisoned")
        }
    }

    fn holder(
        answers: Vec<Result<HouseholdCredentialsWire, HouseholdRefusal>>,
        now: i64,
    ) -> HouseholdCredentials<FakeBroker, FakeClock> {
        HouseholdCredentials::new(FakeBroker::answering(answers), FakeClock::at(now))
    }

    #[tokio::test]
    async fn a_session_is_brokered_once_and_reused_while_it_is_fresh() {
        let holder = holder(
            vec![Ok(wire(at(1_700_000_900), "read_write"))],
            1_700_000_000,
        );

        let session = holder.current().await.expect("brokers");
        holder.current().await.expect("reuses the held session");

        assert_eq!(holder.broker.calls(), 1);
        assert_eq!(session.prefix, format!("hh/{HID}/"));
        assert!(!session.read_only);
    }

    /// AC: within 20 % of expiry the session is refreshed — 720 s into a 900 s session, and not
    /// a millisecond earlier.
    #[tokio::test]
    async fn the_last_twenty_percent_of_the_lifetime_is_what_triggers_a_refresh() {
        let holder = holder(
            vec![
                Ok(wire(at(1_700_000_900), "read_write")),
                Ok(wire(at(1_700_001_800), "read_write")),
            ],
            1_700_000_000,
        );

        holder.current().await.expect("brokers");

        holder.clock.set(1_700_000_719);
        holder.current().await.expect("reuses the held session");
        assert_eq!(
            holder.broker.calls(),
            1,
            "719 s of 900 s is still inside 80 %"
        );

        holder.clock.set(1_700_000_720);
        let refreshed = holder.current().await.expect("re-brokers");
        assert_eq!(holder.broker.calls(), 2);
        assert_eq!(
            refreshed.expires_at,
            at(1_700_001_800),
            "the refreshed session, not the held one, is returned"
        );
    }

    /// The margin is a fraction of the real lifetime, so a broker that starts issuing longer
    /// sessions gets a proportionally later refresh with no code change.
    #[test]
    fn the_margin_follows_the_sessions_own_lifetime_rather_than_a_fixed_number_of_seconds() {
        let hour =
            BrokeredSession::from_wire(&wire(at(1_700_003_600), "read_write"), at(1_700_000_000))
                .expect("a usable session");

        assert!(!hour.needs_refresh(at(1_700_002_879)));
        assert!(hour.needs_refresh(at(1_700_002_880)));
        assert_eq!(hour.remaining(at(1_700_002_880)).num_seconds(), 720);
        assert_eq!(hour.remaining(at(1_700_900_000)).num_seconds(), 0);
    }

    #[tokio::test]
    async fn a_broker_answer_that_is_already_expired_is_terminal_rather_than_a_hot_loop() {
        let holder = holder(
            vec![Ok(wire(at(1_700_000_000), "read_write"))],
            1_700_000_001,
        );

        assert_eq!(
            holder
                .current()
                .await
                .expect_err("an expired session is refused"),
            CredentialsError::Expired
        );
        assert_eq!(holder.broker.calls(), 1);
    }

    #[tokio::test]
    async fn an_answer_this_build_cannot_use_is_never_half_used() {
        for mutate in [
            (|w: &mut HouseholdCredentialsWire| w.expires_at = "not-a-date".to_string())
                as fn(&mut HouseholdCredentialsWire),
            |w| w.prefix = format!("acct/{HID}/"),
            |w| w.prefix = format!("hh/{HID}"),
            |w| w.session_token = String::new(),
            |w| w.bucket = String::new(),
            |w| w.region = String::new(),
        ] {
            let mut answer = wire(at(1_700_000_900), "read_write");
            mutate(&mut answer);

            let holder = holder(vec![Ok(answer)], 1_700_000_000);
            assert_eq!(
                holder
                    .current()
                    .await
                    .expect_err("an unusable answer is refused"),
                CredentialsError::Unusable
            );
        }
    }

    #[tokio::test]
    async fn a_read_only_broker_answer_is_carried_as_read_only() {
        let holder = holder(
            vec![Ok(wire(at(1_700_000_900), "read_only"))],
            1_700_000_000,
        );

        assert!(holder.current().await.expect("brokers").read_only);
    }

    /// 36.6 review finding 2: the cache is PRE-POPULATED, so this proves the refusal CLEARS a
    /// live session and not merely that none was ever held. A `not_member` that left the previous
    /// session reachable would keep writes working for up to the 720 s refresh margin after the
    /// membership ended — which is exactly the window HD-10 turns into a local copy.
    #[tokio::test]
    async fn a_refusal_is_carried_with_its_contract_recoverability_and_drops_the_held_session() {
        let holder = holder(
            vec![
                Ok(wire(at(1_700_000_900), "read_write")),
                Err(HouseholdRefusal::Refused {
                    code: Some("not_member"),
                    recoverable: false,
                }),
            ],
            1_700_000_000,
        );

        holder.current().await.expect("the first call brokers");
        assert!(
            holder.cached.lock().await.is_some(),
            "a session really is held before the refusal"
        );

        // Past the refresh margin, so the next call re-brokers and is refused.
        holder.clock.set(1_700_000_800);
        let error = holder.current().await.expect_err("a refusal fails");
        assert_eq!(
            error,
            CredentialsError::Refused(HouseholdRefusal::Refused {
                code: Some("not_member"),
                recoverable: false
            })
        );
        assert!(!error.retryable());
        assert!(
            holder.cached.lock().await.is_none(),
            "a refused re-broker must not leave the old session reachable"
        );
    }

    /// 36.6 review finding 1: `access` is a closed vocabulary and an unknown value must not fail
    /// open to read-write. `""`, `readonly` and a level a later version introduces are all
    /// refused rather than used.
    #[tokio::test]
    async fn an_access_level_outside_the_contract_is_refused_rather_than_read_as_read_write() {
        for unknown in ["", "readonly", "read-only", "READ_ONLY", "admin", "write"] {
            let holder = holder(vec![Ok(wire(at(1_700_000_900), unknown))], 1_700_000_000);

            assert_eq!(
                holder.current().await.expect_err("an unknown level fails"),
                CredentialsError::Unusable,
                "access {unknown:?} must not be usable"
            );
        }

        for known in super::super::client::ACCESS_LEVELS {
            let holder = holder(vec![Ok(wire(at(1_700_000_900), known))], 1_700_000_000);
            holder
                .current()
                .await
                .unwrap_or_else(|_| panic!("the contract's own level {known} is usable"));
        }
    }

    /// 36.6 review finding 4: the prefix is the authority every object key is joined under, so it
    /// has to be exactly `hh/<id>/` — not merely something that starts with `hh/` and ends with a
    /// slash. A traversal or an empty segment in it is a write outside the session policy.
    #[tokio::test]
    async fn a_prefix_that_is_not_exactly_one_household_root_is_refused() {
        for malformed in [
            "hh//",
            "hh/../",
            "hh/./",
            "hh/a/b/",
            &format!("hh/{HID}/log/"),
            &format!("hh/{HID}"),
            &format!("hh/%2e%2e/{HID}/"),
            "hh/a%2fb/",
            "acct/123/",
            "/hh/a/",
            "hh/",
        ] {
            let mut answer = wire(at(1_700_000_900), "read_write");
            answer.prefix = malformed.to_string();
            let holder = holder(vec![Ok(answer)], 1_700_000_000);

            assert_eq!(
                holder
                    .current()
                    .await
                    .expect_err("a malformed prefix fails"),
                CredentialsError::Unusable,
                "prefix {malformed:?} must not be usable"
            );
        }

        // And the real shape still is, with surrounding whitespace trimmed.
        let mut padded = wire(at(1_700_000_900), "read_write");
        padded.prefix = format!("  hh/{HID}/  ");
        let holder = holder(vec![Ok(padded)], 1_700_000_000);
        assert_eq!(
            holder.current().await.expect("the real shape works").prefix,
            format!("hh/{HID}/")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_callers_coalesce_onto_one_broker_call() {
        let holder = std::sync::Arc::new(HouseholdCredentials::new(
            FakeBroker::answering(vec![Ok(wire(at(1_700_000_900), "read_write"))])
                .with_delay(std::time::Duration::from_millis(50)),
            FakeClock::at(1_700_000_000),
        ));

        let mut callers = Vec::new();
        for _ in 0..8 {
            let holder = std::sync::Arc::clone(&holder);
            callers.push(tokio::spawn(async move { holder.current().await }));
        }
        for caller in callers {
            caller
                .await
                .expect("the task completes")
                .expect("every caller gets a session");
        }

        assert_eq!(holder.broker.calls(), 1);
    }

    #[tokio::test]
    async fn forgetting_the_session_forces_the_next_caller_to_broker_again() {
        let holder = holder(
            vec![Ok(wire(at(1_700_000_900), "read_write"))],
            1_700_000_000,
        );

        holder.current().await.expect("brokers");
        holder.forget().await;
        holder.current().await.expect("brokers again");

        assert_eq!(holder.broker.calls(), 2);
    }

    /// 37.6's AC 3, end to end over the two pieces that make it true: a member in grace holds a
    /// READ-ONLY session and a dataset to match it; they renew; the re-check drops the held
    /// session, brokers a `read_write` one WELL INSIDE the 80 % refresh margin (the clock does not
    /// move), and the recorded mode flips back — which is what lets editing resume with no restart
    /// and no reopen of the dataset.
    #[tokio::test]
    async fn a_renewal_flips_the_recorded_read_only_mode_back_within_the_refresh_margin() {
        use crate::household::state;
        use tempfile::TempDir;

        const SUB: &str = "66666666-7777-8888-9999-000000000000";
        let dir = TempDir::new().expect("temp dir");
        state::save(
            dir.path(),
            &state::HouseholdState {
                household_id: HID.to_string(),
                household_name: "Our place".to_string(),
                member_sub: SUB.to_string(),
                status: "grace".to_string(),
                access: None,
                grace_ends_at: Some("2026-12-08T00:00:00Z".to_string()),
                partner: None,
                dataset_id: Some("dataset-1".to_string()),
                updated_at: "2026-12-02T00:00:00Z".to_string(),
            },
        )
        .expect("the state saves");

        let holder = holder(
            vec![
                Ok(wire(at(1_700_000_900), "read_only")),
                Ok(wire(at(1_700_000_900), "read_write")),
            ],
            1_700_000_000,
        );

        let lapsed = holder.current().await.expect("brokers");
        assert!(lapsed.read_only);
        state::record_access(dir.path(), SUB, HID, state::ACCESS_READ_ONLY).expect("records");
        assert_eq!(
            state::load(dir.path(), SUB).map(|known| known.read_only()),
            Some(crate::db::ReadOnly::Household),
            "a grace member's dataset refuses writes (HD-9)"
        );

        // Without the forget the held read-only session would be reused for 720 s, and the member
        // who has just paid would keep reading a view-only ledger.
        holder.forget().await;
        let renewed = holder.current().await.expect("brokers again");

        assert!(!renewed.read_only);
        state::record_access(dir.path(), SUB, HID, state::ACCESS_READ_WRITE).expect("records");
        assert_eq!(
            state::load(dir.path(), SUB).map(|known| known.read_only()),
            Some(crate::db::ReadOnly::No)
        );
        assert_eq!(holder.broker.calls(), 2);
    }

    /// AC: never logged. The holder's own `Debug` is the one a diagnostic would reach for.
    #[tokio::test]
    async fn none_of_the_three_secrets_can_reach_a_log_line() {
        let holder = holder(
            vec![Ok(wire(at(1_700_000_900), "read_write"))],
            1_700_000_000,
        );
        let session = holder.current().await.expect("brokers");

        let rendered = format!("{session:?}");
        for secret in ["ASIAEXAMPLE", "secret-example", "session-example"] {
            assert!(
                !rendered.contains(secret),
                "{secret} leaked into the Debug output"
            );
        }
        assert!(rendered.contains(HID), "the prefix stays visible");
    }
}

//! Which mailbox this engine is running against (HD-2).
//!
//! One engine, two kinds of prefix. `SyncScope` is the **only** place the difference between a
//! personal account prefix and a household prefix is expressed, and it supplies exactly three
//! things to the rest of sync:
//!
//! 1. the **prefix root** every object key is joined under (`acct/<id>/` or `hh/<hid>/`);
//! 2. the **credential source** (the identity-pool vend of AD-7, or the brokered household
//!    session of HD-3);
//! 3. the **pin check** — the `owner` object holds the user-pool `sub` for an account, and
//!    `household:<hid>` for a household;
//! 4. the **registry overlay** (HD-7) and the **roster entry shape** (HD-6), both resolved into
//!    values: a [`ScopedRegistry`] the engine classifies tables through, and a [`RosterEntry`]
//!    the roster object is written from.
//!
//! Everything else — capture, apply, segment, snapshot, retention, reconcile, the simulator —
//! is scope-agnostic, and that is enforced rather than hoped for: `sync/tests_scope_guard.rs`
//! fails the build if any other file under `sync/**` matches on a scope variant. A household
//! branch in `apply.rs` would compile perfectly and be invisible in review; that guard is what
//! makes it fail. The consequence for later stories is deliberate: a scope difference is
//! resolved **here**, into a value the rest of the engine consumes without asking which scope
//! it is in.
//!
//! The pin is the reason this is not just a string prefix. A dataset that starts writing under
//! another account's — or another household's — prefix becomes a second source of truth, which
//! no retry can make safe. Both scopes refuse the same way, with the same
//! `AuthError::PinMismatch` the account path has always used, so a household mismatch reports
//! state `error` through exactly the `SyncFault` mapping that already exists (AD-7).

use chrono::{DateTime, Utc};
use std::fmt;

use crate::household::credentials::{
    Clock as HouseholdClock, CredentialsBroker, CredentialsError, HouseholdCredentials,
};

use super::auth::{
    AccountPinStore, AuthError, Clock, CredentialVendor, IdTokenProvider, PinField, PinMismatch,
    PinOutcome, SyncCredentials,
};
use super::gate::{CapabilitySource, DatasetLink, GateStateSource, GatedError, SyncGate};
use super::owner::owner_sub_from_body;
use super::registry::{self, ColumnRule, MergeKind, RowIdentity, TableClass};
use super::segment::Roster;

// Story 36.6 lands the scope seam; Story 36.7 is the first caller that runs the engine through
// it (the registry overlay and the household merge rules), and 36.8 the first command. Marked
// item by item rather than with a subtree-wide allow, which is the rule the module header states.

/// The `owner` claim a household prefix is bound to, prefixed so it can never collide with a
/// user-pool `sub` (HD-2's pin rule): `household:<hid>`.
#[allow(dead_code)] // First caller: Story 36.7.
pub const HOUSEHOLD_OWNER_CLAIM_PREFIX: &str = "household:";

/// Which mailbox this engine instance is running against, derived from the active dataset's
/// kind by the caller (HD-2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // First caller: Story 36.7.
pub enum SyncScope {
    Account { identity_id: String },
    Household { household_id: String },
}

#[allow(dead_code)] // First caller: Story 36.7.
impl SyncScope {
    pub fn account(identity_id: impl Into<String>) -> Self {
        Self::Account {
            identity_id: identity_id.into(),
        }
    }

    pub fn household(household_id: impl Into<String>) -> Self {
        Self::Household {
            household_id: household_id.into(),
        }
    }

    /// The prefix root every key in this scope is joined under, trailing slash included — the
    /// one expression of AD-6's `acct/<identity-id>/` and HD-3's `hh/<hid>/` layouts.
    pub fn prefix_root(&self) -> String {
        match self {
            Self::Account { identity_id } => format!("acct/{identity_id}/"),
            Self::Household { household_id } => format!("hh/{household_id}/"),
        }
    }

    /// What the scope's `owner` object must hold: the signed-in user's own user-pool `sub` for
    /// an account prefix, and `household:<hid>` for a household one.
    ///
    /// A household's `owner` deliberately does **not** name a person. Every member reads and
    /// writes the same prefix, so pinning it to whoever created the household would make the
    /// second member's first sync look exactly like the "another account owns this prefix"
    /// refusal this check exists to produce.
    pub fn owner_claim(&self, session_sub: &str) -> String {
        match self {
            Self::Account { .. } => session_sub.to_string(),
            Self::Household { household_id } => {
                format!("{HOUSEHOLD_OWNER_CLAIM_PREFIX}{household_id}")
            }
        }
    }

    /// Reads the `owner` object and refuses unless it holds this scope's claim.
    ///
    /// The error is `AuthError::PinMismatch` on the `OwnerSub` field in **both** scopes, not a
    /// household-specific one: `SyncFault::code()` already maps that to `account_mismatch`,
    /// which the manager turns into state `error` and a persisted `OwnerMismatch` freeze. A new
    /// variant would have to be wired through all of that to arrive at the same place, and
    /// until it was would arrive somewhere else.
    pub fn verify_owner_object(
        &self,
        body: &[u8],
        session_sub: &str,
    ) -> Result<PinOutcome, AuthError> {
        let observed = owner_sub_from_body(body)?;

        if observed != self.owner_claim(session_sub) {
            return Err(AuthError::PinMismatch(PinMismatch {
                field: PinField::OwnerSub,
            }));
        }

        Ok(PinOutcome::Matches)
    }

    /// The classification the engine must use in this scope (HD-7), as a value.
    ///
    /// This is the fourth thing a scope supplies, and it is a VALUE rather than a branch for the
    /// reason the module header gives: capture, apply, snapshot and reconcile ask the registry
    /// what a table is, and none of them may ask which scope they are in.
    pub fn registry(&self) -> ScopedRegistry {
        match self {
            Self::Account { .. } => ScopedRegistry::PERSONAL,
            Self::Household { .. } => ScopedRegistry::HOUSEHOLD,
        }
    }

    /// This install's own entry in the `roster` object (HD-6).
    ///
    /// Account scope carries no `member_sub`: every install on an account is the same person, so
    /// recording one would be a fact about nothing — and it keeps the account roster's bytes
    /// exactly what they have always been.
    pub fn roster_entry(&self, install: &str, session_sub: &str) -> RosterEntry {
        match self {
            Self::Account { .. } => RosterEntry {
                install: install.to_string(),
                member_sub: None,
            },
            Self::Household { .. } => RosterEntry {
                install: install.to_string(),
                member_sub: Some(session_sub.to_string()),
            },
        }
    }

    /// HD-6's attribution, DISPLAY ONLY: which member's computer stamped a `sync_field_state` row.
    ///
    /// Never an authorization input, and the type makes that the easy reading: it answers a
    /// `member_sub` for a cue to resolve into a display name, and nothing else. Every member can
    /// write every roster entry of their own household, so a member could only ever misattribute
    /// a change to someone inside the household they are already in — which is why trusting it
    /// for a cue is fine and trusting it for a decision is not.
    ///
    /// `None` in account scope, and for an install the roster has no entry for: an unresolved
    /// attribution renders as the existing "changed on another device", never as a guess.
    pub fn attributed_member<'r>(&self, roster: &'r Roster, install: &str) -> Option<&'r str> {
        match self {
            Self::Account { .. } => None,
            Self::Household { .. } => roster.member_sub(install),
        }
    }
}

/// One override HD-7's overlay applies on top of `registry.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // First production caller: Story 36.8 (the household dataset).
pub struct TableOverride {
    pub table: &'static str,
    pub class: TableClass,
    /// `None` exactly when the class is `LocalOnly`, the same invariant `registry::TableRule`
    /// carries: a table that never travels has no identity to agree on.
    pub identity: Option<RowIdentity>,
}

/// HD-7's overlay, as the table of facts the base registry is: what a household's engine must
/// classify differently from a personal one, and nothing else.
pub const HOUSEHOLD_TABLE_OVERRIDES: &[TableOverride] = &[
    // FR-16. A member's AI conversations are private to the person, not to the ledger: they are
    // written in the household dataset (the chat is where the user is) and must never leave the
    // computer that holds them. LocalOnly here is a TABLE class, so capture resolves no shape for
    // the table at all and cannot build a message about any row of it even in principle. (Only
    // `config` is excluded per ROW, by `ConfigKeyPolicy` below.)
    table_override("chat_conversations", TableClass::LocalOnly, None),
    table_override("chat_messages", TableClass::LocalOnly, None),
    // What the assistants remember about a person belongs to that person, like the chat it comes
    // from: the household dataset holds its own notes on this computer and they never reach the
    // other member.
    table_override("ai_memories", TableClass::LocalOnly, None),
    // HD-8's cache of the other members' published projections (Story 38.3). Stated here as well
    // as in `registry::TABLES` because THIS list is what a household snapshot empties
    // (`scoped_local_only_tables`): a projection cache that travelled would make the owner's own
    // published items replicate a second time and be snapshot-double-counted.
    table_override("household_contribution_cache", TableClass::LocalOnly, None),
    // Story 39.2 / HD-8: a link says "this PERSONAL expense of mine is in the household budget".
    // It is a fact about a row of the member's own ledger, which the household does not hold, so
    // in this scope the table is local and a household snapshot carries none of it.
    table_override("household_links", TableClass::LocalOnly, None),
    // FR-23 + HD-7. Two members' computers each compute net worth for the same date, so the row
    // needs a key both derive the same way: UUIDv5 over `(snapshot_date)`
    // (`identity::net_worth_snapshot`). Surrogate identities would give one date two rows and
    // double the household's net worth. Also closes the sync spine's deferred "no per-date
    // uniqueness" risk, for this scope.
    table_override(
        "net_worth_snapshots",
        TableClass::Synced,
        Some(RowIdentity::Natural),
    ),
];

/// The `config` keys that travel in household scope — HD-7's allow-list, default deny.
///
/// Deliberately short. The inverse of AD-5's personal deny-list: in a household every key is
/// assumed to be about the person or their computer until someone states otherwise here, because
/// the cost of a wrong guess is a setting of mine silently changing on my partner's machine.
///
/// `onboarding_completed` is a fact about the SHARED DATASET (this ledger has been set up), so the
/// second member's computer must not re-run onboarding on a household that is already in use.
pub const HOUSEHOLD_SYNCED_CONFIG_KEYS: &[&str] = &["onboarding_completed"];

/// HD-7's COLUMN overlay: the merge kinds a household classifies differently.
///
/// One entry, and it is load-bearing. `net_worth_snapshots` is `Natural` over `(snapshot_date)` in
/// this scope, so the date is the row's IDENTITY — a last-write-wins date would let one member's
/// edit re-point a row at another day and make two dates collapse onto one identity. `Immutable`
/// states that a travelled change to it is never applied, which is what an identity column means.
///
/// The personal registry is untouched: `ScopedRegistry::PERSONAL` carries no column overrides, so
/// every lookup there resolves to exactly the `registry::COLUMNS` entry it always did.
pub const HOUSEHOLD_COLUMN_OVERRIDES: &[ColumnRule] = &[ColumnRule {
    table: "net_worth_snapshots",
    column: "snapshot_date",
    merge: MergeKind::Immutable,
}];

/// Which `config` rows travel, as a value rather than a branch (AD-5 for an account, HD-7 for a
/// household).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKeyPolicy {
    /// Account scope, unchanged: everything except AD-5's deny-list of credential-state keys.
    AllButDenied,

    /// Household scope: nothing except the allow-list.
    OnlyAllowed(&'static [&'static str]),
}

impl ConfigKeyPolicy {
    /// Whether a `config` row with this key may be captured at all.
    ///
    /// The allow-list is INTERSECTED with the personal deny-list rather than replacing it: a key
    /// describing this computer's credential state must not travel in any scope, and allow-listing
    /// one by accident would publish a credential fact to the other member.
    pub fn travels(&self, key: &str) -> bool {
        if registry::config_key_is_local_only(key) {
            return false;
        }

        match self {
            Self::AllButDenied => true,
            Self::OnlyAllowed(allowed) => allowed.contains(&key),
        }
    }
}

/// One table's classification IN A SCOPE: the base registry's fact, or the overlay's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopedTableRule {
    /// Owned by `registry::TABLES`, never by a message: every identifier that can reach a
    /// formatted statement has to be a `&'static str` this build declares (AD-2).
    pub table: &'static str,
    pub class: TableClass,
    pub identity: Option<RowIdentity>,
}

/// HD-7's registry overlay resolved into one value: the base table of facts plus this scope's
/// overrides and its `config` policy.
///
/// Every consumer (capture today, apply/snapshot/reconcile as they are migrated) holds one of
/// these and asks it what a table is. That is what keeps "one engine, two kinds of mailbox" true:
/// the difference is data, so it cannot grow a second opinion in a second file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopedRegistry {
    overrides: &'static [TableOverride],
    columns: &'static [ColumnRule],
    config_keys: ConfigKeyPolicy,
    shared: bool,
}

impl ScopedRegistry {
    /// Personal sync, byte for byte the behaviour that shipped: no overrides, AD-5's deny-list.
    pub const PERSONAL: ScopedRegistry = ScopedRegistry {
        overrides: &[],
        columns: &[],
        config_keys: ConfigKeyPolicy::AllButDenied,
        shared: false,
    };

    /// Household scope (HD-7).
    pub const HOUSEHOLD: ScopedRegistry = ScopedRegistry {
        overrides: HOUSEHOLD_TABLE_OVERRIDES,
        columns: HOUSEHOLD_COLUMN_OVERRIDES,
        config_keys: ConfigKeyPolicy::OnlyAllowed(HOUSEHOLD_SYNCED_CONFIG_KEYS),
        shared: true,
    };

    /// Whether this scope's ledger is shared by SEVERAL PEOPLE rather than by one person's own
    /// computers (HD-7).
    ///
    /// The one question about the scope itself that a surface outside the engine asks, declared
    /// here next to the overlay for the same reason the overlay is: a caller that re-derived "am I
    /// in a household" from a dataset registry read could disagree with what capture is actually
    /// doing. Story 38.4's net worth is the first consumer — a shared ledger's net worth includes
    /// what each member chose to share (FR-21), a personal one never does.
    pub fn is_shared_ledger(&self) -> bool {
        self.shared
    }

    pub fn config_keys(&self) -> ConfigKeyPolicy {
        self.config_keys
    }

    /// Whether a `config` row with this key may be captured, reconciled, snapshotted or applied in
    /// this scope. One question, asked by every consumer, so none of them can disagree.
    pub fn config_key_travels(&self, key: &str) -> bool {
        self.config_keys.travels(key)
    }

    /// What this scope says one table is. `None` for a table no scope classifies, which is what
    /// the per-scope classification tests fail on.
    pub fn table(&self, name: &str) -> Option<ScopedTableRule> {
        let base = registry::table(name)?;
        let overridden = self.overrides.iter().find(|rule| rule.table == name);

        Some(match overridden {
            Some(rule) => ScopedTableRule {
                table: base.table,
                class: rule.class,
                identity: rule.identity,
            },
            None => ScopedTableRule {
                table: base.table,
                class: base.class,
                identity: base.identity,
            },
        })
    }

    /// The declared rule for one column IN THIS SCOPE. `&'static` like the base registry's, so the
    /// `column` field stays the build-declared identifier every formatted statement is built from
    /// (AD-2) whether it came from the overlay or from `registry::COLUMNS`.
    pub fn column_rule(&self, table: &str, column: &str) -> Option<&'static ColumnRule> {
        self.columns
            .iter()
            .find(|rule| rule.table == table && rule.column == column)
            .or_else(|| registry::column_rule(table, column))
    }

    /// Every declared column of one table, with this scope's merge kinds substituted in place.
    ///
    /// Order and membership come from `registry::COLUMNS` — the overlay only ever REPLACES a rule,
    /// never adds or removes one — so a scope cannot change which columns a row materializes from.
    pub fn columns_of(
        &self,
        table: &'static str,
    ) -> impl Iterator<Item = &'static ColumnRule> + '_ {
        registry::columns_of(table)
            .map(move |base| self.column_rule(base.table, base.column).unwrap_or(base))
    }

    pub fn merge_kind(&self, table: &str, column: &str) -> Option<MergeKind> {
        self.column_rule(table, column).map(|rule| rule.merge)
    }

    /// Whether anything in this table leaves the computer in this scope.
    #[allow(dead_code)] // Read by the per-scope classification tests, by design.
    pub fn travels(&self, name: &str) -> bool {
        self.table(name)
            .is_some_and(|rule| !matches!(rule.class, TableClass::LocalOnly))
    }

    /// Every table the BASE registry lets travel and this scope does not — the overlay's own
    /// `LocalOnly` set, which is what a snapshot of this scope has to empty.
    ///
    /// Empty for `PERSONAL` by construction, so the personal snapshot strip deletes exactly the
    /// tables it always did. Tables the base registry does not declare yet (38.3's contribution
    /// cache) are included: a snapshot must empty them the moment the migration lands, and
    /// emptying a table that does not exist is a no-op the caller skips.
    pub fn scoped_local_only_tables(&self) -> Vec<&'static str> {
        self.overrides
            .iter()
            .filter(|rule| matches!(rule.class, TableClass::LocalOnly))
            .map(|rule| rule.table)
            .collect()
    }

    /// Overrides for a table the base registry does not declare — a table a later story adds.
    ///
    /// Reported rather than hidden: the classification tests assert this set is exactly the one
    /// documented pending entry, so an override that stops matching anything (a rename, a dropped
    /// table) shows up instead of silently classifying nothing.
    #[allow(dead_code)] // Read by the per-scope classification tests only, by design.
    pub fn pending_overrides(&self) -> Vec<&'static str> {
        self.overrides
            .iter()
            .filter(|rule| registry::table(rule.table).is_none())
            .map(|rule| rule.table)
            .collect()
    }

    /// Every table whose rows travel in this scope, in the base registry's fixed order so a
    /// reconcile cursor means the same thing twice.
    pub fn travelling(&self) -> Vec<ScopedTableRule> {
        registry::TABLES
            .iter()
            .filter_map(|base| self.table(base.table))
            .filter(|rule| !matches!(rule.class, TableClass::LocalOnly))
            .collect()
    }
}

const fn table_override(
    table: &'static str,
    class: TableClass,
    identity: Option<RowIdentity>,
) -> TableOverride {
    TableOverride {
        table,
        class,
        identity,
    }
}

/// HD-6: what the `roster` object records about one install.
///
/// In household scope an entry is `{ install, member_sub }` — the whole of HD-6's wire change, and
/// the reason the household needed no change to the message format: attribution is a roster fact,
/// so every segment, head and field-state row stays exactly what personal sync writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterEntry {
    pub install: String,
    /// `Some` only in household scope.
    pub member_sub: Option<String>,
}

/// Credentials for whichever mailbox the scope names, in the single shape the object store is
/// configured from.
///
/// `pub(in crate::sync)` for the same reason `VendedCredentials` is: nothing outside `sync/` —
/// `ai/` above all — can name this type, so no other feature can acquire an AWS credential by
/// holding one of these. No `Serialize`, redacted `Debug`, never persisted.
#[derive(Clone)]
#[allow(dead_code)] // First caller: Story 36.7.
pub(in crate::sync) struct ScopedCredentials {
    pub(in crate::sync) access_key_id: String,
    pub(in crate::sync) secret_access_key: String,
    pub(in crate::sync) session_token: String,
    pub(in crate::sync) expires_at: DateTime<Utc>,
    /// Where this credential set may write, as the credential's own issuer stated it. Checked
    /// against `SyncScope::prefix_root` before it is handed out, so a broker answering with a
    /// different household's prefix is a refusal rather than a cross-household write.
    pub(in crate::sync) prefix_root: String,
    /// `None` keeps the compiled-in bucket and region (account scope reads them from
    /// `sync/config.rs`); the household broker states both, since it is the authority on where
    /// it just granted access.
    pub(in crate::sync) bucket: Option<String>,
    pub(in crate::sync) region: Option<String>,
    /// A `grace` membership brokers a read-only session (HD-9). Always false in account scope.
    pub(in crate::sync) read_only: bool,
}

impl ScopedCredentials {
    /// The contract's own spelling of this session's access level (`client::ACCESS_LEVELS`), which
    /// is what `household::state` records and what HD-9's dataset mode is derived from.
    ///
    /// Derived from the boolean rather than carried as a string, so there is exactly one place the
    /// level can be spelled and a session can never report a level it was not minted with.
    pub(in crate::sync) fn access_level(&self) -> &'static str {
        if self.read_only {
            crate::household::state::ACCESS_READ_ONLY
        } else {
            crate::household::state::ACCESS_READ_WRITE
        }
    }
}

impl fmt::Debug for ScopedCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedCredentials")
            .field("prefix_root", &self.prefix_root)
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

/// Why a scope could not produce credentials. Two arms because the two sources fail in genuinely
/// different vocabularies — an identity pool is not a membership broker — and flattening them
/// would force one to be reported as the other.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // First caller: Story 36.7.
pub(in crate::sync) enum ScopeCredentialError {
    Account(GatedError),
    Household(CredentialsError),
}

#[allow(dead_code)] // First caller: Story 36.7.
impl ScopeCredentialError {
    pub(in crate::sync) fn retryable(&self) -> bool {
        match self {
            Self::Account(GatedError::Auth(error)) => error.retryable(),
            Self::Account(GatedError::Store(error)) => error.retryable(),
            Self::Account(_) => false,
            Self::Household(error) => error.retryable(),
        }
    }

    /// The pin refusal inside, if that is what this is. The one fault both scopes share, and the
    /// one a caller must never retry: it is how a second source of truth is prevented (AD-7).
    pub(in crate::sync) fn pin_mismatch(&self) -> Option<PinMismatch> {
        match self {
            Self::Account(GatedError::Auth(AuthError::PinMismatch(mismatch))) => Some(*mismatch),
            Self::Account(GatedError::Blocked(super::gate::SyncBlocked::PinMismatch { field })) => {
                Some(PinMismatch { field: *field })
            }
            // A broker answering for another household is the SAME fault as a vend for another
            // identity: the mailbox the credentials unlock is not the one this engine is running
            // against. Reported on `IdentityId` — the field that means "wrong mailbox" — so it
            // reaches `SyncFault::code() == "account_mismatch"`, state `error` and the persisted
            // freeze, instead of being retried as an ordinary refusal.
            Self::Household(CredentialsError::PrefixMismatch) => Some(PinMismatch {
                field: PinField::IdentityId,
            }),
            _ => None,
        }
    }

    /// Whether the household broker refused because the membership has ENDED (HD-10's trigger).
    ///
    /// Distinct from every other refusal and from a pin mismatch: it is not a fault to retry or
    /// freeze on, it is the statement that this dataset's household is over, and the device's
    /// answer to it is to keep the data as a private copy. Only the household arm can be it — an
    /// identity pool has no concept of membership.
    pub(in crate::sync) fn ended_membership(&self) -> bool {
        matches!(
            self,
            Self::Household(CredentialsError::Refused(
                crate::household::client::HouseholdRefusal::Refused {
                    code: Some("not_member"),
                    ..
                }
            ))
        )
    }
}

/// The scope's second job: where credentials come from. A trait so the engine holds one of these
/// and never asks which scope it is in.
#[allow(dead_code)] // First caller: Story 36.7.
pub(in crate::sync) trait ScopeCredentialSource {
    fn scope(&self) -> &SyncScope;
    async fn credentials(&self) -> Result<ScopedCredentials, ScopeCredentialError>;
}

/// Account scope: the existing identity-pool vend, pinned, unchanged (AD-7).
///
/// A thin adapter on purpose — personal sync's behaviour is not allowed to change in this story,
/// so the margins, the coalescing and the pin store all stay exactly where they were and this
/// type only restates the result in the scope's own shape.
#[allow(dead_code)] // First caller: Story 36.7.
pub(in crate::sync) struct IdentityPoolCredentialSource<'a, L, G, T, V, P, C, S> {
    scope: SyncScope,
    gate: &'a SyncGate<L, G, T>,
    credentials: &'a SyncCredentials<V, P, C>,
    pins: &'a S,
}

#[allow(dead_code)] // First caller: Story 36.7.
impl<'a, L, G, T, V, P, C, S> IdentityPoolCredentialSource<'a, L, G, T, V, P, C, S> {
    pub(in crate::sync) fn new(
        identity_id: impl Into<String>,
        gate: &'a SyncGate<L, G, T>,
        credentials: &'a SyncCredentials<V, P, C>,
        pins: &'a S,
    ) -> Self {
        Self {
            scope: SyncScope::account(identity_id),
            gate,
            credentials,
            pins,
        }
    }
}

impl<L, G, T, V, P, C, S> ScopeCredentialSource
    for IdentityPoolCredentialSource<'_, L, G, T, V, P, C, S>
where
    L: DatasetLink,
    G: CapabilitySource,
    T: GateStateSource,
    V: CredentialVendor,
    P: IdTokenProvider,
    C: Clock,
    S: AccountPinStore,
{
    fn scope(&self) -> &SyncScope {
        &self.scope
    }

    async fn credentials(&self) -> Result<ScopedCredentials, ScopeCredentialError> {
        // Through the gate, never around it: vending is itself two network calls, so AD-14's
        // "no uploads or downloads while Frozen or un-entitled" has to cover it, and
        // `tests_gate_boundary.rs` is what keeps this the only path.
        let vended = self
            .gate
            .vend(self.credentials, self.pins)
            .await
            .map_err(ScopeCredentialError::Account)?;

        // The vend names the identity whose prefix it unlocks. If that is not the identity this
        // scope was built for, the keys below would be joined under an identity the credentials
        // cannot write to — reported as the pin refusal it is, not discovered as a 403.
        if SyncScope::account(&vended.identity_id) != self.scope {
            return Err(ScopeCredentialError::Account(GatedError::Auth(
                AuthError::PinMismatch(PinMismatch {
                    field: PinField::IdentityId,
                }),
            )));
        }

        Ok(ScopedCredentials {
            access_key_id: vended.access_key_id.clone(),
            secret_access_key: vended.secret_access_key.clone(),
            session_token: vended.session_token.clone(),
            expires_at: vended.expires_at,
            prefix_root: self.scope.prefix_root(),
            bucket: None,
            region: None,
            read_only: false,
        })
    }
}

/// Household scope: the brokered 900-second session (HD-3), held in memory by
/// `household::credentials` and never persisted.
#[allow(dead_code)] // First caller: Story 36.7.
pub(in crate::sync) struct HouseholdCredentialSource<'a, B, C> {
    scope: SyncScope,
    credentials: &'a HouseholdCredentials<B, C>,
}

#[allow(dead_code)] // First caller: Story 36.7.
impl<'a, B, C> HouseholdCredentialSource<'a, B, C> {
    pub(in crate::sync) fn new(
        household_id: impl Into<String>,
        credentials: &'a HouseholdCredentials<B, C>,
    ) -> Self {
        Self {
            scope: SyncScope::household(household_id),
            credentials,
        }
    }
}

impl<B, C> ScopeCredentialSource for HouseholdCredentialSource<'_, B, C>
where
    B: CredentialsBroker,
    C: HouseholdClock,
{
    fn scope(&self) -> &SyncScope {
        &self.scope
    }

    async fn credentials(&self) -> Result<ScopedCredentials, ScopeCredentialError> {
        let session = self
            .credentials
            .current()
            .await
            .map_err(ScopeCredentialError::Household)?;

        // The broker's `prefix` is authoritative for the session policy it just minted, and the
        // scope is authoritative for which household this engine is running against. They must
        // be the same string: a broker answering with another household's prefix would otherwise
        // have this engine write a converged dataset into it.
        if session.prefix != self.scope.prefix_root() {
            return Err(ScopeCredentialError::Household(
                CredentialsError::PrefixMismatch,
            ));
        }

        Ok(ScopedCredentials {
            access_key_id: session.access_key_id.clone(),
            secret_access_key: session.secret_access_key.clone(),
            session_token: session.session_token.clone(),
            expires_at: session.expires_at,
            prefix_root: session.prefix.clone(),
            bucket: Some(session.bucket.clone()),
            region: Some(session.region.clone()),
            read_only: session.read_only,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::client::{HouseholdCredentialsWire, HouseholdRefusal};
    use crate::household::credentials::CredentialsBroker;
    use crate::sync::auth::AccountPin;
    use crate::sync::manager::SyncFault;
    use crate::sync::owner::owner_object_body;

    const IDENTITY: &str = "us-east-1:11111111-2222-3333-4444-555555555555";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    #[test]
    fn the_scope_is_the_only_thing_that_decides_the_prefix_root() {
        assert_eq!(
            SyncScope::account(IDENTITY).prefix_root(),
            format!("acct/{IDENTITY}/")
        );
        assert_eq!(
            SyncScope::household(HID).prefix_root(),
            format!("hh/{HID}/")
        );
    }

    #[test]
    fn a_household_claim_can_never_be_mistaken_for_a_user_pool_sub() {
        assert_eq!(SyncScope::account(IDENTITY).owner_claim(SUB), SUB);
        assert_eq!(
            SyncScope::household(HID).owner_claim(SUB),
            format!("household:{HID}")
        );
        assert_ne!(SyncScope::household(HID).owner_claim(SUB), SUB);
        assert_ne!(
            SyncScope::household(HID).owner_claim(SUB),
            SyncScope::household("0000aaaa-bbbb-cccc-dddd-eeeeffff1111").owner_claim(SUB),
            "the claim names the household, so two households never share one"
        );
    }

    fn household_owner_body(household_id: &str) -> Vec<u8> {
        owner_object_body(
            &AccountPin::new(
                format!("hh/{household_id}"),
                format!("household:{household_id}"),
            ),
            1_760_000_000_000,
        )
    }

    #[test]
    fn each_scope_accepts_only_its_own_owner_object() {
        let account_body = owner_object_body(&AccountPin::new(IDENTITY, SUB), 1);

        assert_eq!(
            SyncScope::account(IDENTITY).verify_owner_object(&account_body, SUB),
            Ok(PinOutcome::Matches)
        );
        assert_eq!(
            SyncScope::household(HID).verify_owner_object(&household_owner_body(HID), SUB),
            Ok(PinOutcome::Matches)
        );
    }

    /// AC: a household `owner` object that does not read `household:<hid>` refuses with state
    /// `error` exactly like the account-pin mismatch — which is proven by the two producing the
    /// *identical* fault, so they cannot diverge later.
    #[test]
    fn a_household_owner_naming_another_household_refuses_exactly_like_the_account_pin() {
        let wrong = SyncScope::household(HID)
            .verify_owner_object(
                &household_owner_body("0000aaaa-bbbb-cccc-dddd-eeeeffff1111"),
                SUB,
            )
            .expect_err("another household's owner object refuses");

        let account_mismatch = AuthError::PinMismatch(PinMismatch {
            field: PinField::OwnerSub,
        });
        assert_eq!(wrong, account_mismatch);

        let fault = SyncFault::Auth(wrong);
        assert_eq!(fault.code(), "account_mismatch");
        assert!(!fault.retryable());
        assert!(!fault.recoverable());
        assert_eq!(fault, SyncFault::Auth(account_mismatch));
    }

    /// A household prefix whose `owner` still holds a person's `sub` — what a naive reuse of the
    /// account check would have written — is refused, not accepted.
    #[test]
    fn a_household_prefix_owned_by_a_person_is_refused() {
        let personal = owner_object_body(&AccountPin::new(IDENTITY, SUB), 1);

        assert_eq!(
            SyncScope::household(HID).verify_owner_object(&personal, SUB),
            Err(AuthError::PinMismatch(PinMismatch {
                field: PinField::OwnerSub
            }))
        );
        assert_eq!(
            SyncScope::account(IDENTITY).verify_owner_object(&household_owner_body(HID), SUB),
            Err(AuthError::PinMismatch(PinMismatch {
                field: PinField::OwnerSub
            }))
        );
    }

    #[test]
    fn a_malformed_owner_object_is_still_never_mistaken_for_an_absent_one() {
        assert_eq!(
            SyncScope::household(HID).verify_owner_object(br#"{"v":1}"#, SUB),
            Err(AuthError::MalformedOwnerObject)
        );
    }

    struct FakeBroker {
        prefix: String,
    }

    impl CredentialsBroker for FakeBroker {
        async fn broker(&self) -> Result<HouseholdCredentialsWire, HouseholdRefusal> {
            Ok(HouseholdCredentialsWire {
                access: "read_write".to_string(),
                access_key_id: "ASIAEXAMPLE".to_string(),
                secret_access_key: "secret-example".to_string(),
                session_token: "session-example".to_string(),
                expires_at: "2099-01-01T00:00:00Z".to_string(),
                bucket: "nixus-sync-objects-example".to_string(),
                region: "us-east-1".to_string(),
                prefix: self.prefix.clone(),
            })
        }
    }

    struct TestClock;

    impl HouseholdClock for TestClock {
        fn now(&self) -> DateTime<Utc> {
            DateTime::from_timestamp(1_700_000_000, 0).expect("a valid timestamp")
        }
    }

    #[tokio::test]
    async fn the_household_source_supplies_the_brokers_own_prefix_bucket_and_region() {
        let held = HouseholdCredentials::new(
            FakeBroker {
                prefix: format!("hh/{HID}/"),
            },
            TestClock,
        );
        let source = HouseholdCredentialSource::new(HID, &held);

        let credentials = source.credentials().await.expect("brokers a session");

        assert_eq!(credentials.prefix_root, format!("hh/{HID}/"));
        assert_eq!(source.scope(), &SyncScope::household(HID));
        assert_eq!(
            credentials.bucket.as_deref(),
            Some("nixus-sync-objects-example")
        );
        assert_eq!(credentials.region.as_deref(), Some("us-east-1"));
        assert!(!credentials.read_only);
        assert!(!format!("{credentials:?}").contains("secret-example"));
    }

    struct FakeVendor {
        identity_id: String,
    }

    impl CredentialVendor for FakeVendor {
        async fn vend(
            &self,
            _token: &crate::sync::auth::IdToken,
        ) -> Result<crate::sync::auth::VendedCredentials, AuthError> {
            Ok(crate::sync::auth::VendedCredentials {
                identity_id: self.identity_id.clone(),
                owner_sub: SUB.to_string(),
                access_key_id: "ASIAEXAMPLE".to_string(),
                secret_access_key: "secret-example".to_string(),
                session_token: "session-example".to_string(),
                expires_at: DateTime::from_timestamp(1_700_003_600, 0).expect("valid"),
            })
        }
    }

    struct FakeProvider;

    impl IdTokenProvider for FakeProvider {
        async fn id_token(&self) -> Result<crate::sync::auth::IdToken, AuthError> {
            crate::sync::auth::IdToken::new("header.payload.signature", SUB)
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> DateTime<Utc> {
            DateTime::from_timestamp(1_700_000_000, 0).expect("a valid timestamp")
        }
    }

    struct OpenGateState;

    impl GateStateSource for OpenGateState {
        fn gate_state(&self) -> Result<crate::sync::state::GateState, AuthError> {
            Ok(crate::sync::state::GateState {
                pin: Some(AccountPin::new(IDENTITY, SUB)),
                frozen_reason: None,
            })
        }
    }

    struct EntitledAccount;

    impl CapabilitySource for EntitledAccount {
        async fn capabilities(&self) -> crate::entitlements::AccountCapabilities {
            crate::entitlements::AccountCapabilities::from_capabilities(&[
                crate::entitlements::MULTI_DEVICE_SYNC,
            ])
        }
    }

    fn open_gate() -> SyncGate<crate::models::DatasetKind, EntitledAccount, OpenGateState> {
        SyncGate::new(
            crate::models::DatasetKind::CloudLinked,
            EntitledAccount,
            OpenGateState,
        )
    }

    struct FakePinStore;

    impl AccountPinStore for FakePinStore {
        fn load(&self) -> Result<Option<AccountPin>, AuthError> {
            Ok(Some(AccountPin::new(IDENTITY, SUB)))
        }

        fn store(&self, _pin: &AccountPin) -> Result<(), AuthError> {
            Ok(())
        }
    }

    /// AC: the credential-source trait carries the **existing** identity-pool implementation —
    /// the same pinned vend personal sync has always used, restated in the scope's shape.
    #[tokio::test]
    async fn the_identity_pool_source_supplies_the_account_prefix_and_the_compiled_in_bucket() {
        let vend = SyncCredentials::new(
            FakeVendor {
                identity_id: IDENTITY.to_string(),
            },
            FakeProvider,
            TestClock,
        );
        let pins = FakePinStore;
        let gate = open_gate();
        let source = IdentityPoolCredentialSource::new(IDENTITY, &gate, &vend, &pins);

        let credentials = source.credentials().await.expect("vends");

        assert_eq!(credentials.prefix_root, format!("acct/{IDENTITY}/"));
        assert_eq!(source.scope(), &SyncScope::account(IDENTITY));
        assert_eq!(
            credentials.bucket, None,
            "account scope keeps sync/config.rs's bucket"
        );
        assert_eq!(credentials.region, None);
        assert!(!credentials.read_only);
        assert!(!format!("{credentials:?}").contains("secret-example"));
    }

    /// A vend for a different identity than the scope was built for is the pin refusal, not a
    /// 403 discovered three requests later.
    #[tokio::test]
    async fn a_vend_for_another_identity_than_the_scope_refuses_as_a_pin_mismatch() {
        let vend = SyncCredentials::new(
            FakeVendor {
                identity_id: "us-east-1:someone-else".to_string(),
            },
            FakeProvider,
            TestClock,
        );
        let pins = FakePinStore;
        let gate = open_gate();
        let source =
            IdentityPoolCredentialSource::new("us-east-1:someone-else", &gate, &vend, &pins);
        // The store is pinned to IDENTITY, so the vend's own pin check refuses first; the scope
        // check below is what catches a *matching* pin under the wrong scope.
        assert_eq!(
            source
                .credentials()
                .await
                .expect_err("a different identity refuses")
                .pin_mismatch(),
            Some(PinMismatch {
                field: PinField::IdentityId
            })
        );
    }

    /// 36.7 review finding 3: the table is `Natural` over `(snapshot_date)` in a household, so the
    /// date is the row's IDENTITY — an `Lww` date would let one member's edit re-point a row at
    /// another day and collapse two dates onto one identity.
    #[test]
    fn a_households_net_worth_date_is_its_identity_and_therefore_immutable() {
        assert_eq!(
            ScopedRegistry::HOUSEHOLD.merge_kind("net_worth_snapshots", "snapshot_date"),
            Some(crate::sync::registry::MergeKind::Immutable)
        );
        assert_eq!(
            ScopedRegistry::HOUSEHOLD
                .table("net_worth_snapshots")
                .map(|rule| rule.identity),
            Some(Some(RowIdentity::Natural))
        );
    }

    /// The personal registry is BYTE-IDENTICAL in behaviour: no column override, so every lookup
    /// resolves to exactly the `registry::COLUMNS` entry it always did. Proven over every declared
    /// column rather than for the one the overlay touches, because "we changed nothing" is the
    /// claim that has to hold for the whole table.
    #[test]
    fn the_personal_registry_resolves_every_column_exactly_as_the_base_one_does() {
        let mut checked = 0;

        for column in crate::sync::registry::COLUMNS {
            assert_eq!(
                ScopedRegistry::PERSONAL.merge_kind(column.table, column.column),
                Some(column.merge),
                "{}.{} changed in the personal scope",
                column.table,
                column.column
            );
            checked += 1;
        }

        assert!(checked > 100, "the scan found almost nothing: {checked}");
        assert_eq!(
            ScopedRegistry::PERSONAL.merge_kind("net_worth_snapshots", "snapshot_date"),
            Some(crate::sync::registry::MergeKind::Lww),
            "the account's own date stays last-write-wins"
        );
    }

    /// The overlay only ever REPLACES a column rule: a scope must not be able to change WHICH
    /// columns a row materializes from, or two scopes would build different rows from one message.
    #[test]
    fn a_scope_can_change_a_columns_merge_kind_and_never_the_column_set() {
        for table in ["net_worth_snapshots", "accounts", "config"] {
            let personal: Vec<&str> = ScopedRegistry::PERSONAL
                .columns_of(table)
                .map(|column| column.column)
                .collect();
            let household: Vec<&str> = ScopedRegistry::HOUSEHOLD
                .columns_of(table)
                .map(|column| column.column)
                .collect();

            assert_eq!(
                personal, household,
                "{table}'s column set is not a scope's to change"
            );
            assert!(!personal.is_empty());
        }
    }

    /// What a snapshot of each scope has to EMPTY (36.7 review finding 1). Empty for an account, so
    /// the personal snapshot's bytes are what every shipped version wrote.
    #[test]
    fn only_a_household_snapshot_has_scoped_tables_to_empty() {
        assert!(ScopedRegistry::PERSONAL
            .scoped_local_only_tables()
            .is_empty());
        assert_eq!(
            ScopedRegistry::HOUSEHOLD.scoped_local_only_tables(),
            vec![
                "chat_conversations",
                "chat_messages",
                "ai_memories",
                "household_contribution_cache",
                "household_links"
            ]
        );
    }

    /// Reconcile walks THIS list, so it is the one thing that decides what a pass may ship.
    #[test]
    fn the_travelling_set_drops_exactly_the_tables_the_overlay_makes_local_only() {
        let personal: Vec<&str> = ScopedRegistry::PERSONAL
            .travelling()
            .into_iter()
            .map(|rule| rule.table)
            .collect();
        let household: Vec<&str> = ScopedRegistry::HOUSEHOLD
            .travelling()
            .into_iter()
            .map(|rule| rule.table)
            .collect();

        assert!(personal.contains(&"chat_messages"));
        assert!(!household.contains(&"chat_messages"));
        assert!(!household.contains(&"chat_conversations"));
        assert!(!household.contains(&"household_links"));
        assert_eq!(
            personal.len() - household.len(),
            4,
            "exactly the two chat tables, the assistants' memories and Story 39.2's links, and \
             nothing else, stops travelling"
        );
        assert!(household.contains(&"net_worth_snapshots"));
    }

    #[tokio::test]
    async fn a_session_brokered_for_another_household_is_refused_rather_than_used() {
        let held = HouseholdCredentials::new(
            FakeBroker {
                prefix: "hh/0000aaaa-bbbb-cccc-dddd-eeeeffff1111/".to_string(),
            },
            TestClock,
        );
        let source = HouseholdCredentialSource::new(HID, &held);

        let error = source
            .credentials()
            .await
            .expect_err("another household's session is refused");

        assert_eq!(
            error,
            ScopeCredentialError::Household(CredentialsError::PrefixMismatch)
        );
        assert!(!error.retryable());
        // AC: it refuses exactly like the account path's pin mismatch, so it reaches the freeze
        // rather than a retry loop (36.6 review finding 3).
        assert_eq!(
            error.pin_mismatch(),
            Some(PinMismatch {
                field: PinField::IdentityId
            })
        );
        assert_eq!(
            SyncFault::Auth(AuthError::PinMismatch(
                error.pin_mismatch().expect("a pin mismatch")
            ))
            .code(),
            "account_mismatch"
        );
    }

    /// HD-10's trigger, told apart from every other refusal: `not_member` means the membership has
    /// ENDED, so the device keeps the shared ledger as a private copy. `household_read_only` is
    /// HD-9's grace week and must NOT be it — converting there would take a lapsed member's
    /// household away a week early — and a pin mismatch is a fault, not a departure.
    #[test]
    fn only_a_not_member_refusal_is_an_ended_membership() {
        let refusal = |code: &'static str| {
            ScopeCredentialError::Household(CredentialsError::Refused(HouseholdRefusal::Refused {
                code: Some(code),
                recoverable: false,
            }))
        };

        assert!(refusal("not_member").ended_membership());

        // Every OTHER code of the closed union, read off `household::client::ERROR_CODES` rather
        // than restated. Two reasons, both load-bearing: the vocabulary lives in the wire mirror,
        // so a code added there is covered here the day it is added (the three codes this started
        // with were not); and AD-14's guard forbids any file under `sync/**` from spelling a
        // tier-like token, which `premium_required` — the wire code, not a tier the gate reads —
        // is. Naming the list is the fix, not an exemption for the guard.
        let mut others = 0;
        for code in crate::household::client::ERROR_CODES
            .iter()
            .copied()
            .filter(|code| *code != "not_member")
        {
            assert!(
                !refusal(code).ended_membership(),
                "{code} must not read as a departure"
            );
            others += 1;
        }
        assert_eq!(
            others,
            crate::household::client::ERROR_CODE_COUNT - 1,
            "the union must be walked, or this proves nothing"
        );
        assert!(
            !ScopeCredentialError::Household(CredentialsError::PrefixMismatch).ended_membership()
        );
        assert!(
            !ScopeCredentialError::Household(CredentialsError::Expired).ended_membership(),
            "an expired session is re-brokered, not converted"
        );
        assert!(
            !ScopeCredentialError::Account(GatedError::Auth(AuthError::Session)).ended_membership(),
            "an identity pool has no concept of membership"
        );
    }
}

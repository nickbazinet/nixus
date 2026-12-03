//! The Rust mirror of the household wire contract, `packages/shared/src/types/household.ts`
//! (HD-12).
//!
//! This module holds the closed vocabularies, the policy numbers and the wire structs; from Story
//! 36.6 it also holds the HTTP client, and it stays the only file that names the household API.
//! Its tests are the desktop half of the contract tests: they read the TypeScript source for the
//! vocabularies and round-trip the shared fixtures through these structs, so a member or a code
//! added, removed or renamed on either side fails here.
//!
//! Evolution rule, same as the account and billing mirrors: unknown response members are ignored
//! (serde's default) so a newer service cannot break an older desktop, and `Option` members
//! serialize as `null` rather than being omitted so a round-trip is byte-for-byte.

use serde::{Deserialize, Serialize};

use crate::commands::auth::{self, AccessTokenAuth, HOUSEHOLD_SCOPE};
use crate::error::AppError;

/// The closed error union (HD-12), in the contract's own order. Order is asserted, not just
/// membership: the two lists are read side by side by anyone changing them.
pub const ERROR_CODES: [&str; ERROR_CODE_COUNT] = [
    "not_member",
    "already_in_household",
    "household_full",
    "invite_not_found",
    "invite_expired",
    "invite_email_mismatch",
    "premium_required",
    "household_read_only",
    "household_requires_sync",
    "household_unsupported_operation",
    "rate_limited",
];

pub const ERROR_CODE_COUNT: usize = 11;

/// The two codes the service never emits: the desktop refuses locally, before any request
/// (FR-3/FR-4 in 36.8 and 37.7), which is why neither carries an HTTP status.
pub const CLIENT_ONLY_ERROR_CODES: [&str; 2] =
    ["household_requires_sync", "household_unsupported_operation"];

/// The only refusal a plain retry can clear. Everything else needs the user to change something,
/// so `AppError::Household`'s `recoverable` is derived from this list and never guessed per site.
pub const RECOVERABLE_ERROR_CODES: [&str; 1] = ["rate_limited"];

pub const HOUSEHOLD_STATUSES: [&str; 2] = ["active", "archived"];
pub const MEMBER_STATUSES: [&str; 3] = ["active", "grace", "removed"];
pub const MEMBER_REMOVAL_REASONS: [&str; 3] = ["left", "removed_by_member", "lapsed"];
pub const ACCESS_LEVELS: [&str; 2] = ["read_write", "read_only"];
pub const PROJECTION_ITEM_KINDS: [&str; 2] = ["account", "passive_asset"];
pub const INBOX_MESSAGE_KINDS: [&str; 3] = ["assign_upsert", "assign_remove", "move_bundle"];

pub const DEFAULT_MAX_MEMBERS: u32 = 2;
pub const HOUSEHOLD_NAME_MAX_LENGTH: usize = 60;
pub const MEMBER_DISPLAY_NAME_MAX_LENGTH: usize = 40;
pub const INVITE_TTL_DAYS: i64 = 7;
pub const MAX_PENDING_INVITES: usize = 3;
pub const INVITE_CREATIONS_PER_USER_PER_DAY: u32 = 10;
pub const GRACE_DAYS: i64 = 7;
/// STS's floor, and therefore the brokered session length (HD-3).
pub const CREDENTIALS_DURATION_SECONDS: i64 = 900;
pub const PROJECTION_FORMAT_VERSION: u16 = 1;
pub const INBOX_FORMAT_VERSION: u16 = 1;

pub fn is_error_code(code: &str) -> bool {
    ERROR_CODES.contains(&code)
}

/// Maps a wire code onto the closed union, or `None` for one this build has never heard of.
///
/// `None` rather than a nearest neighbour, which is what the account and billing mirrors degrade
/// to: this union has no "something went wrong" member, and every code it does have makes a
/// specific claim about the household or the plan. Reporting an unknown refusal as `not_member`
/// would tell someone they had been removed. The caller still reports it as a household failure.
pub fn normalize_error_code(code: &str) -> Option<&'static str> {
    ERROR_CODES.iter().find(|known| **known == code).copied()
}

/// Whether re-sending the same request unchanged could plausibly succeed, i.e.
/// `AppError::Household`'s `recoverable`.
pub fn is_recoverable(code: &str) -> bool {
    RECOVERABLE_ERROR_CODES.contains(&code)
}

/// `HOUSEHOLD#<hid>/META`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdWire {
    pub household_id: String,
    pub name: String,
    pub status: String,
    pub max_members: u32,
    pub version: u64,
    pub created_at: String,
}

/// `HOUSEHOLD#<hid>/MEMBER#<sub>`. `display_name` is the only name attribution ever renders; the
/// household wire carries no email, and `member_sub` is a key, never shown.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberWire {
    pub member_sub: String,
    pub display_name: String,
    pub status: String,
    pub joined_at: String,
    pub grace_ends_at: Option<String>,
    pub removed_at: Option<String>,
    pub removal_reason: Option<String>,
}

/// The caller's membership. `member_sub` indexes `members` instead of repeating the caller's own
/// row, so one response cannot describe the same member two ways (`member_for`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdMembershipWire {
    pub household: HouseholdWire,
    pub member_sub: String,
    pub members: Vec<MemberWire>,
}

impl HouseholdMembershipWire {
    /// The caller's own row, or `None` if a response ever contradicted itself.
    pub fn member_for_caller(&self) -> Option<&MemberWire> {
        self.members
            .iter()
            .find(|member| member.member_sub == self.member_sub)
    }
}

/// An invitation. `email` is `Some` only on an invite returned to a member of the inviting
/// household; an invitee-facing invite omits the address it was addressed to (NFR-5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteWire {
    pub invite_id: String,
    pub household_id: String,
    pub household_name: String,
    pub inviter_display_name: String,
    pub email: Option<String>,
    pub created_at: String,
    pub expires_at: String,
}

/// `GET /v1/household/me`. Belonging to no household is an ordinary 200, never an error (HD-5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdMeWire {
    pub membership: Option<HouseholdMembershipWire>,
    pub pending_invites: Vec<InviteWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateHouseholdRequestWire {
    pub name: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameHouseholdRequestWire {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateInviteRequestWire {
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptInviteRequestWire {
    pub display_name: String,
}

/// `POST /v1/household/credentials` — the only shape in this contract that carries a secret.
///
/// `Serialize` is derived ONLY under `cfg(test)`, where the parity test needs it: a production
/// build therefore has no serde path that could write one of these into a log line, a JSON store
/// or a sync object, which is the same guarantee `sync::auth::VendedCredentials` gets by having no
/// `Serialize` at all. `Debug` is hand-written and redacted for the same reason.
///
/// `prefix` is authoritative and is what every object key is built from, so one server-side change
/// of layout cannot leave a client writing outside what the session policy allows.
#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(Serialize))]
pub struct HouseholdCredentialsWire {
    pub access: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    pub expires_at: String,
    pub bucket: String,
    pub region: String,
    pub prefix: String,
}

impl HouseholdCredentialsWire {
    pub fn is_read_only(&self) -> bool {
        self.access == "read_only"
    }
}

impl std::fmt::Debug for HouseholdCredentialsWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HouseholdCredentialsWire")
            .field("access", &self.access)
            .field("expires_at", &self.expires_at)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("prefix", &self.prefix)
            .field("access_key_id", &"<redacted>")
            .field("secret_access_key", &"<redacted>")
            .field("session_token", &"<redacted>")
            .finish()
    }
}

/// One shared account or asset in a member's projection (HD-8, format v1).
///
/// Flat, with one money member per kind: the publisher recomputes both local tables into one
/// array and the reader sums it, and a flat record round-trips through serde with exact member
/// equality — which is what lets the parity test fail on a single renamed member.
/// `amount_cents` is the only place the kind-to-money rule lives.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdProjectionItem {
    pub source_uuid: String,
    pub kind: String,
    pub name: String,
    /// The local `account_type` or `asset_type` verbatim. Named `item_type` rather than `type` so
    /// neither side needs a raw identifier.
    pub item_type: String,
    pub institution: Option<String>,
    pub currency: Option<String>,
    pub balance_cents: Option<i64>,
    pub value_cents: Option<i64>,
    pub as_of: String,
}

impl HouseholdProjectionItem {
    /// The item's contribution in cents, or `None` when the record contradicts its own kind.
    ///
    /// `None` rather than `0`: a shared item whose money member is missing is a bug on the
    /// writer's side, and counting it as nothing would quietly understate household net worth.
    pub fn amount_cents(&self) -> Option<i64> {
        if self.kind == "account" {
            self.balance_cents
        } else {
            self.value_cents
        }
    }
}

/// `hh/<hid>/members/<sub>/shared` payload, format v1. The byte framing around it (sync header +
/// zstd) and its golden tests belong to Story 38.2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdProjectionV1 {
    pub format_version: u16,
    pub member_sub: String,
    pub household_id: String,
    pub generated_at: String,
    pub items: Vec<HouseholdProjectionItem>,
}

/// The household API's error envelope. Flat: no code carries a member of its own, so the surface
/// resolves its copy from `code` alone and `message` — a fixed English support sentence — is never
/// rendered and never carries a submitted value, an email or an object key (NFR-5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdErrorWire {
    pub code: String,
    pub message: String,
    /// Always set by the dispatcher — the household API is the only producer of this envelope —
    /// and required here so the member set matches the contract's interface exactly.
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseholdErrorEnvelopeWire {
    pub error: HouseholdErrorWire,
}

// ---------------------------------------------------------------------------
// The HTTP client (Story 36.6). This half is why HD-12 names one file: the base URL, the
// route table and the Bearer token for the household API exist here and nowhere else, so a
// second module reaching for household data fails `commands/cloud_link.rs`'s networked-module
// guard instead of quietly becoming a second place a Cognito access token can be sent.
//
// No credential is *read* here: the only one is a call-time access token from
// `commands/auth.rs`, checked against `HOUSEHOLD_SCOPE` before any request leaves — so this
// module must never call `credentials.rs` or `keyring_core`.
// ---------------------------------------------------------------------------

/// Compiled into every build, and the only household base URL a release binary can reach
/// (HD-3's broker). The `/v1/household` stage path the shared contract documents.
const PRODUCTION_BASE_URL: &str = "https://api.nixusapp.com/v1/household";

#[cfg(debug_assertions)]
const OVERRIDE_ENV: &str = "NIXUS_HOUSEHOLD_API_BASE_URL";

/// Lets the tests below drive the real client against a loopback stub. `#[cfg(test)]`, so it
/// does not exist in any shipped binary — the seam `billing_client.rs` uses, and the reason the
/// `debug_assertions` override can stay `https`-only with no exception.
#[cfg(test)]
const TEST_OVERRIDE_ENV: &str = "NIXUS_TEST_HOUSEHOLD_API_BASE_URL";

const REQUEST_TIMEOUT_SECS: u64 = 15;

fn base_url() -> String {
    #[cfg(test)]
    if let Ok(raw) = std::env::var(TEST_OVERRIDE_ENV) {
        let trimmed = raw.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    #[cfg(debug_assertions)]
    if let Ok(raw) = std::env::var(OVERRIDE_ENV) {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.starts_with("https://") {
            return trimmed.to_string();
        }
        if !trimmed.is_empty() {
            // The Bearer access token travels on this connection, so anything but `https` is
            // refused outright rather than honoured with a warning.
            tracing::warn!("Ignoring the household API base URL override: it must be https");
        }
    }

    PRODUCTION_BASE_URL.to_string()
}

/// The routes this build knows. Every one has a caller: 36.6 added `/credentials`, and 36.8 the
/// six its commands need — an unused route would be an untested code path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Credentials,
    /// `GET /v1/household/me`: who the caller is in a household, and the invites addressed to them.
    Me,
    /// `POST /v1/household/`: forms the household (FR-3).
    Create,
    /// `PATCH /v1/household/` (FR-15): renames it. Member-only, and refused for a `grace`
    /// membership (`household_read_only`, HD-9).
    Rename,
    Invite,
    /// `DELETE /v1/household/invites/{id}`. The id is a validated path SEGMENT
    /// (`invite_path_segment`), never raw caller text.
    RevokeInvite(String),
    Accept(String),
    Decline(String),
    /// `POST /v1/household/leave` (FR-38): the caller leaves their own household.
    Leave,
    /// `DELETE /v1/household/members/{sub}` (FR-39): removes the OTHER member. The sub is a
    /// validated path SEGMENT (`member_path_segment`), never raw caller text.
    RemoveMember(String),
}

/// Which HTTP method a route is sent with.
///
/// Held beside the route rather than passed by each caller: the method is part of the service's
/// contract for that path, and a caller that could choose it could send a read as a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

impl Route {
    /// The invite id a route carries, percent-free by construction: ids are the service's own
    /// opaque identifiers and anything else is refused BEFORE a request is built (`invite_id`).
    fn url(&self) -> String {
        let base = base_url();
        match self {
            Self::Credentials => format!("{base}/credentials"),
            Self::Me => format!("{base}/me"),
            Self::Create => format!("{base}/"),
            Self::Rename => format!("{base}/"),
            Self::Invite => format!("{base}/invites"),
            Self::RevokeInvite(id) => format!("{base}/invites/{id}"),
            Self::Accept(id) => format!("{base}/invites/{id}/accept"),
            Self::Decline(id) => format!("{base}/invites/{id}/decline"),
            Self::Leave => format!("{base}/leave"),
            Self::RemoveMember(sub) => format!("{base}/members/{sub}"),
        }
    }

    fn method(&self) -> Method {
        match self {
            Self::Me => Method::Get,
            Self::Rename => Method::Patch,
            Self::RevokeInvite(_) | Self::RemoveMember(_) => Method::Delete,
            Self::Credentials
            | Self::Create
            | Self::Invite
            | Self::Accept(_)
            | Self::Decline(_)
            | Self::Leave => Method::Post,
        }
    }
}

/// An invite id this build will put in a URL path.
///
/// Validated here and nowhere else, before any request is formed: the id reaches the service as a
/// PATH SEGMENT, so a value carrying `/`, `.`, `..` or a percent escape could address a route the
/// caller did not name. Leaked as a `&'static str`-shaped owned string rather than interpolated
/// raw, and an invalid one is `invite_not_found` — from the caller's side there is no such invite.
fn invite_path_segment(invite_id: &str) -> Result<String, HouseholdRefusal> {
    let usable = !invite_id.is_empty()
        && invite_id.len() <= 64
        && invite_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));

    if usable {
        Ok(invite_id.to_string())
    } else {
        Err(HouseholdRefusal::refused("invite_not_found"))
    }
}

/// A member `sub` this build will put in a URL path (FR-39).
///
/// Validated for the same reason `invite_path_segment` is, and refused as `not_member`: a value
/// carrying `/`, `.`, `..` or a percent escape could address a route the caller did not name, and
/// from the caller's side a sub that cannot be a sub names no member of their household.
fn member_path_segment(member_sub: &str) -> Result<String, HouseholdRefusal> {
    let usable = !member_sub.is_empty()
        && member_sub.len() <= 64
        && member_sub
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));

    if usable {
        Ok(member_sub.to_string())
    } else {
        Err(HouseholdRefusal::refused("not_member"))
    }
}

/// Why a household call granted nothing.
///
/// Four classes rather than one error, because they are acted on differently:
///
/// - `SignedOut` is the only one that may end the session.
/// - `ReauthenticationRequired` is a missing `nixus-api/household` grant. A refresh cannot add a
///   scope (Cognito replays the originally granted set), so it demands a fresh sign-in — the
///   classification Story 36.1 pinned for this call site rather than for the stale-session check.
/// - `Refused` is the service's own answer. `code` is `None` for a failure the closed union
///   cannot name (a malformed body, a server fault, a gateway rejection), which is exactly what
///   the contract's `HOUSEHOLD_GATEWAY_RESPONSES` maps to `null`.
/// - `Transient` is everything a wait or a retry can repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HouseholdRefusal {
    SignedOut,
    ReauthenticationRequired,
    Refused {
        code: Option<&'static str>,
        recoverable: bool,
    },
    Transient,
}

impl HouseholdRefusal {
    /// A refusal built from a wire code, with `recoverable` taken from the contract rather than
    /// decided here (the 36.2 rule: no call site invents it).
    fn refused(code: &str) -> Self {
        match normalize_error_code(code) {
            Some(known) => Self::Refused {
                code: Some(known),
                recoverable: is_recoverable(known),
            },
            // Degraded to `None`, never to a neighbour: this union has no neutral member and
            // every code it holds makes a specific claim about the household or the plan.
            None => Self::Refused {
                code: None,
                recoverable: false,
            },
        }
    }

    pub fn recoverable(&self) -> bool {
        match self {
            Self::Refused { recoverable, .. } => *recoverable,
            Self::Transient => true,
            Self::SignedOut | Self::ReauthenticationRequired => false,
        }
    }
}

/// The inverse of the contract's status map, for a rejection whose body is not a parsable
/// envelope. Only statuses a code can be recovered from unambiguously are mapped; everything
/// else carries no code at all, which is the contract's own `null`.
fn code_for_status(status: u16) -> Option<&'static str> {
    match status {
        404 => Some("invite_not_found"),
        410 => Some("invite_expired"),
        429 => Some("rate_limited"),
        _ => None,
    }
}

/// Resolves the call-time accessor's answer into a token, or into the refusal that answer
/// means — without issuing any request, which is the point of checking the scope locally.
///
/// `expected_sub` is mandatory: the keyring holds one machine-wide session, so a token whose
/// subject is not the caller's own `sub` would broker a session into another person's household.
fn credential_for(
    auth: Result<AccessTokenAuth, AppError>,
    expected_sub: &str,
) -> Result<String, HouseholdRefusal> {
    match auth {
        Ok(AccessTokenAuth::Ready {
            access_token,
            subject_sub,
        }) => {
            if subject_sub == expected_sub {
                Ok(access_token)
            } else {
                Err(HouseholdRefusal::SignedOut)
            }
        }
        Ok(AccessTokenAuth::ReauthenticationRequired) => {
            Err(HouseholdRefusal::ReauthenticationRequired)
        }
        Ok(AccessTokenAuth::SignedOut) => Err(HouseholdRefusal::SignedOut),
        // An unreadable session blob is a local fault, not a statement that this account lost
        // its session, so it is transient rather than a sign-out.
        Err(_) => Err(HouseholdRefusal::Transient),
    }
}

enum Attempted {
    Body(String),
    /// The one status worth a refresh: the server rejected a token this device still considers
    /// live, which no local expiry check can detect.
    Unauthorized,
    Refused(HouseholdRefusal),
}

async fn attempt(
    client: &reqwest::Client,
    method: Method,
    url: &str,
    body: Option<&str>,
    access_token: &str,
) -> Attempted {
    // A GET and a DELETE carry no body at all rather than an empty object: a read that sent one
    // would be a write-shaped request to every proxy and log between here and the service.
    let request = match method {
        Method::Get => client.get(url),
        Method::Delete => client.delete(url),
        Method::Patch => client
            .patch(url)
            .header("Content-Type", "application/json")
            .body(body.unwrap_or("{}").to_string()),
        Method::Post => client
            .post(url)
            .header("Content-Type", "application/json")
            .body(body.unwrap_or("{}").to_string()),
    };

    let response = match request.bearer_auth(access_token).send().await {
        Ok(response) => response,
        Err(error) => {
            // Only a boolean: reqwest's Display carries the URL and the request detail.
            tracing::error!(
                "Household API transport failure (timeout={})",
                error.is_timeout()
            );
            return Attempted::Refused(HouseholdRefusal::Transient);
        }
    };

    let status = response.status().as_u16();
    if status == 401 {
        return Attempted::Unauthorized;
    }

    if !response.status().is_success() {
        tracing::error!("Household API returned status {}", status);
        let body = response.text().await.unwrap_or_default();
        return Attempted::Refused(
            match serde_json::from_str::<HouseholdErrorEnvelopeWire>(&body) {
                Ok(envelope) => HouseholdRefusal::refused(&envelope.error.code),
                Err(_) => match code_for_status(status) {
                    Some(code) => HouseholdRefusal::refused(code),
                    None => HouseholdRefusal::Refused {
                        code: None,
                        recoverable: status == 429,
                    },
                },
            },
        );
    }

    match response.text().await {
        Ok(body) => Attempted::Body(body),
        Err(_) => Attempted::Refused(HouseholdRefusal::Transient),
    }
}

/// Sends one call, spending at most one refresh-and-retry, and only on a `401`. A `403` is never
/// retried: whatever its code — a missing scope, a lapsed plan, a read-only membership — no
/// refresh can repair it.
async fn send<T: serde::de::DeserializeOwned>(
    route: Route,
    body: Option<&serde_json::Value>,
    expected_sub: &str,
) -> Result<T, HouseholdRefusal> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .map_err(|_| HouseholdRefusal::Transient)?;

    let url = route.url();
    let method = route.method();
    let body = body
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| HouseholdRefusal::Transient)?;
    let access_token = credential_for(auth::access_token(HOUSEHOLD_SCOPE).await, expected_sub)?;

    let mut outcome = attempt(&client, method, &url, body.as_deref(), &access_token).await;

    if matches!(outcome, Attempted::Unauthorized) {
        let refreshed = credential_for(
            auth::refresh_access_token(HOUSEHOLD_SCOPE).await,
            expected_sub,
        )?;
        outcome = attempt(&client, method, &url, body.as_deref(), &refreshed).await;
    }

    match outcome {
        Attempted::Body(body) => serde_json::from_str::<T>(&body).map_err(|_| {
            // The body itself is never logged: on this route it carries a brokered session.
            tracing::error!(
                "Household API response could not be deserialized ({} bytes)",
                body.len()
            );
            HouseholdRefusal::Transient
        }),
        Attempted::Unauthorized => Err(HouseholdRefusal::SignedOut),
        Attempted::Refused(refusal) => Err(refusal),
    }
}

/// `POST /v1/household/credentials` (HD-3): the 900-second brokered session for this member's
/// household prefix.
///
/// The request carries no body of its own — membership, member status and entitlement are all
/// read from the access token's subject on the server, so there is nothing for a client to
/// assert — and an empty JSON object is sent so the dispatcher's body parse has something
/// well-formed to read.
///
/// The answer is returned as the wire struct and handed straight to
/// `household::credentials`, which is the only thing that ever holds one: nothing here caches,
/// logs or persists it.
pub async fn post_credentials(
    expected_sub: &str,
) -> Result<HouseholdCredentialsWire, HouseholdRefusal> {
    send(
        Route::Credentials,
        Some(&serde_json::json!({})),
        expected_sub,
    )
    .await
}

/// `GET /v1/household/me` (FR-5, FR-10): this member's membership and the invites addressed to
/// them, or `membership: null` when they are in no household.
///
/// The question every surface starts from, and the one the second computer's discovery asks on
/// sign-in. A refusal is never fatal to the app: NFR-8 makes the household service's availability
/// irrelevant to the personal ledger, so every caller treats this as "nothing known yet".
pub async fn get_me(expected_sub: &str) -> Result<HouseholdMeWire, HouseholdRefusal> {
    send(Route::Me, None, expected_sub).await
}

/// `POST /v1/household/` (FR-3): forms the household and makes the caller its first member.
pub async fn post_household(
    expected_sub: &str,
    request: &CreateHouseholdRequestWire,
) -> Result<HouseholdMembershipWire, HouseholdRefusal> {
    // The service answers with the whole `HouseholdMe`, as it does for every other membership
    // change; the membership is the part the caller adopts.
    let me: HouseholdMeWire = send(Route::Create, Some(&to_body(request)?), expected_sub).await?;

    membership_of(me)
}

/// `PATCH /v1/household/` (FR-15): renames the household.
///
/// Member-only and with no entitlement check of its own (36.4's decision): renaming takes nothing
/// from anyone, and the answer is the whole of `HouseholdMe` with the bumped version, so the
/// caller refreshes its cached name from the service's own statement rather than from what was
/// typed.
pub async fn patch_household(
    expected_sub: &str,
    request: &RenameHouseholdRequestWire,
) -> Result<HouseholdMeWire, HouseholdRefusal> {
    send(Route::Rename, Some(&to_body(request)?), expected_sub).await
}

/// `POST /v1/household/invites` (FR-4): invites one email address.
///
/// The answer carries the invite the caller just created — including its id and expiry — which is
/// the only source the inviting surface has for its pending list today (36.4 KNOWN ISSUE: the
/// service has no route listing the INVITING household's invites; 36.10 closes it).
pub async fn post_invite(
    expected_sub: &str,
    request: &CreateInviteRequestWire,
) -> Result<InviteWire, HouseholdRefusal> {
    send(Route::Invite, Some(&to_body(request)?), expected_sub).await
}

/// `DELETE /v1/household/invites/{id}` (FR-4).
pub async fn delete_invite(
    expected_sub: &str,
    invite_id: &str,
) -> Result<HouseholdMeWire, HouseholdRefusal> {
    let id = invite_path_segment(invite_id)?;

    send(Route::RevokeInvite(id), None, expected_sub).await
}

/// `POST /v1/household/invites/{id}/accept` (FR-5): joins the household.
pub async fn post_accept(
    expected_sub: &str,
    invite_id: &str,
    request: &AcceptInviteRequestWire,
) -> Result<HouseholdMembershipWire, HouseholdRefusal> {
    let id = invite_path_segment(invite_id)?;
    let me: HouseholdMeWire =
        send(Route::Accept(id), Some(&to_body(request)?), expected_sub).await?;

    membership_of(me)
}

/// The membership a create or an accept just formed. An answer that carries none contradicts the
/// request that was acknowledged, so it is refused as an unnamed failure rather than adopted.
fn membership_of(me: HouseholdMeWire) -> Result<HouseholdMembershipWire, HouseholdRefusal> {
    me.membership.ok_or(HouseholdRefusal::Refused {
        code: None,
        recoverable: false,
    })
}

/// `POST /v1/household/invites/{id}/decline` (FR-5).
pub async fn post_decline(
    expected_sub: &str,
    invite_id: &str,
) -> Result<HouseholdMeWire, HouseholdRefusal> {
    let id = invite_path_segment(invite_id)?;

    send(Route::Decline(id), None, expected_sub).await
}

/// `POST /v1/household/leave` (FR-38): the caller leaves their own household.
///
/// The answer is the service's own statement that the membership has ended, and the caller's
/// household is `archived` by the same transaction when they were the last live member (FR-40).
/// It carries no body: the subject of the departure is the access token's own sub, so there is
/// nothing a client could assert — and an empty JSON object is sent for the same reason
/// `post_credentials` sends one.
pub async fn post_leave(expected_sub: &str) -> Result<HouseholdMeWire, HouseholdRefusal> {
    send(Route::Leave, Some(&serde_json::json!({})), expected_sub).await
}

/// `DELETE /v1/household/members/{sub}` (FR-39): removes the OTHER member.
///
/// Removing YOURSELF through this route is refused by the service (37.1's `malformed_request`),
/// and refused here first: the desktop knows its own sub, so the request is never formed.
pub async fn delete_member(
    expected_sub: &str,
    member_sub: &str,
) -> Result<HouseholdMeWire, HouseholdRefusal> {
    if member_sub == expected_sub {
        return Err(HouseholdRefusal::refused("household_unsupported_operation"));
    }

    let sub = member_path_segment(member_sub)?;

    send(Route::RemoveMember(sub), None, expected_sub).await
}

fn to_body<T: Serialize>(request: &T) -> Result<serde_json::Value, HouseholdRefusal> {
    serde_json::to_value(request).map_err(|_| HouseholdRefusal::Transient)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::PathBuf;

    fn shared_types_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../packages/shared/src/types")
    }

    fn contract_source() -> String {
        std::fs::read_to_string(shared_types_dir().join("household.ts"))
            .expect("household.ts is readable")
    }

    fn fixtures() -> Value {
        let raw = std::fs::read_to_string(shared_types_dir().join("household.fixtures.json"))
            .expect("household.fixtures.json is readable");
        serde_json::from_str(&raw).expect("fixtures parse")
    }

    /// The quoted members of `export const <name> = [ ... ] as const`, comments skipped. The same
    /// reader `account_contract` and `billing_client` use, so every contract test parses alike.
    fn ts_array(source: &str, name: &str) -> Vec<String> {
        let start_marker = format!("export const {name} = [");
        let start = source
            .find(&start_marker)
            .unwrap_or_else(|| panic!("{name} is declared in household.ts"))
            + start_marker.len();
        let end = start + source[start..].find("] as const").expect("array is closed");

        source[start..end]
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("/**") && !line.starts_with('*'))
            .flat_map(|line| line.split(','))
            .filter_map(|item| {
                let item = item.trim();
                item.strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .map(str::to_string)
            })
            .collect()
    }

    fn ts_number(source: &str, name: &str) -> String {
        let marker = format!("export const {name} = ");
        let start = source
            .find(&marker)
            .unwrap_or_else(|| panic!("{name} is declared in household.ts"))
            + marker.len();
        let end = start + source[start..].find(';').expect("statement ends");
        source[start..end].trim().to_string()
    }

    fn strs(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    /// Deserializes a fixture into `T` and asserts that re-serializing reproduces the fixture
    /// EXACTLY.
    ///
    /// That equality is the whole parity mechanism, and it fails in every direction that matters:
    /// a member this side gained appears in the output and not in the fixture; a member it lost or
    /// renamed is in the fixture and not in the output (or fails to deserialize outright); a
    /// member whose type changed comes back as different JSON. The TypeScript half pins the same
    /// fixture against `Record<keyof T, true>` literals, so the fixture is the hinge and neither
    /// side can move without the other failing.
    fn round_trip<T>(fixtures: &Value, name: &str) -> T
    where
        T: serde::de::DeserializeOwned + Serialize,
    {
        let fixture = fixtures
            .get(name)
            .unwrap_or_else(|| panic!("the {name} fixture exists"));
        let parsed: T = serde_json::from_value(fixture.clone())
            .unwrap_or_else(|error| panic!("{name} deserializes into the Rust mirror: {error}"));
        assert_eq!(
            &serde_json::to_value(&parsed).expect("the mirror serializes"),
            fixture,
            "{name} must round-trip member for member: a member added, removed or renamed on \
             either side of the contract shows up here"
        );
        parsed
    }

    // --- the closed vocabularies, read from the contract's own source ---------------------

    #[test]
    fn the_error_union_matches_the_shared_contract_exactly_and_in_order() {
        let source = contract_source();
        assert_eq!(
            strs(&ERROR_CODES),
            ts_array(&source, "HOUSEHOLD_ERROR_CODES"),
            "the closed error union is the same on both sides, in the same order"
        );
        assert_eq!(ERROR_CODES.len(), ERROR_CODE_COUNT);
        assert_eq!(
            strs(&CLIENT_ONLY_ERROR_CODES),
            ts_array(&source, "HOUSEHOLD_CLIENT_ONLY_ERROR_CODES")
        );
        assert_eq!(
            strs(&RECOVERABLE_ERROR_CODES),
            ts_array(&source, "HOUSEHOLD_RECOVERABLE_ERROR_CODES")
        );
        for code in CLIENT_ONLY_ERROR_CODES {
            assert!(is_error_code(code), "{code} is part of the union");
        }
    }

    #[test]
    fn every_other_vocabulary_matches_the_shared_contract() {
        let source = contract_source();
        assert_eq!(
            strs(&HOUSEHOLD_STATUSES),
            ts_array(&source, "HOUSEHOLD_STATUSES")
        );
        assert_eq!(strs(&MEMBER_STATUSES), ts_array(&source, "MEMBER_STATUSES"));
        assert_eq!(
            strs(&MEMBER_REMOVAL_REASONS),
            ts_array(&source, "MEMBER_REMOVAL_REASONS")
        );
        assert_eq!(
            strs(&ACCESS_LEVELS),
            ts_array(&source, "HOUSEHOLD_ACCESS_LEVELS")
        );
        assert_eq!(
            strs(&PROJECTION_ITEM_KINDS),
            ts_array(&source, "HOUSEHOLD_PROJECTION_ITEM_KINDS")
        );
        assert_eq!(
            strs(&INBOX_MESSAGE_KINDS),
            ts_array(&source, "HOUSEHOLD_INBOX_MESSAGE_KINDS")
        );
    }

    #[test]
    fn every_policy_number_matches_the_shared_contract() {
        let source = contract_source();
        for (name, mirrored) in [
            (
                "HOUSEHOLD_DEFAULT_MAX_MEMBERS",
                DEFAULT_MAX_MEMBERS.to_string(),
            ),
            (
                "HOUSEHOLD_NAME_MAX_LENGTH",
                HOUSEHOLD_NAME_MAX_LENGTH.to_string(),
            ),
            (
                "MEMBER_DISPLAY_NAME_MAX_LENGTH",
                MEMBER_DISPLAY_NAME_MAX_LENGTH.to_string(),
            ),
            ("HOUSEHOLD_INVITE_TTL_DAYS", INVITE_TTL_DAYS.to_string()),
            (
                "HOUSEHOLD_MAX_PENDING_INVITES",
                MAX_PENDING_INVITES.to_string(),
            ),
            (
                "HOUSEHOLD_INVITE_CREATIONS_PER_USER_PER_DAY",
                INVITE_CREATIONS_PER_USER_PER_DAY.to_string(),
            ),
            ("HOUSEHOLD_GRACE_DAYS", GRACE_DAYS.to_string()),
            (
                "HOUSEHOLD_CREDENTIALS_DURATION_SECONDS",
                CREDENTIALS_DURATION_SECONDS.to_string(),
            ),
            (
                "HOUSEHOLD_PROJECTION_FORMAT_VERSION",
                PROJECTION_FORMAT_VERSION.to_string(),
            ),
            (
                "HOUSEHOLD_INBOX_FORMAT_VERSION",
                INBOX_FORMAT_VERSION.to_string(),
            ),
        ] {
            assert_eq!(ts_number(&source, name), mirrored, "{name} drifted");
        }
    }

    /// Every service-emitted code carries exactly one HTTP status, and neither client-only code
    /// carries any. Read out of the contract rather than restated, so a code added to the union
    /// without a status fails on this side too.
    #[test]
    fn the_status_map_covers_the_service_half_of_the_union() {
        let source = contract_source();
        let marker = "export const HOUSEHOLD_ERROR_HTTP_STATUS = {";
        let start = source.find(marker).expect("the status map is declared") + marker.len();
        let end = start + source[start..].find('}').expect("the map is closed");

        let mut mapped: Vec<String> = Vec::new();
        for line in source[start..end].lines() {
            let Some((code, status)) = line.trim().trim_end_matches(',').split_once(": ") else {
                continue;
            };
            let status: u16 = status.trim().parse().expect("a numeric status");
            assert!(
                (400..500).contains(&status),
                "a refusal is a 4xx, and {code} is {status}"
            );
            mapped.push(code.trim().to_string());
        }

        let expected: Vec<String> = ERROR_CODES
            .iter()
            .filter(|code| !CLIENT_ONLY_ERROR_CODES.contains(code))
            .map(|code| code.to_string())
            .collect();
        assert_eq!(mapped, expected);
    }

    #[test]
    fn only_rate_limiting_is_recoverable() {
        for code in ERROR_CODES {
            assert_eq!(
                is_recoverable(code),
                code == "rate_limited",
                "{code}'s recoverability"
            );
        }
        assert!(!is_recoverable("household_exploded"));
    }

    #[test]
    fn an_unknown_error_code_normalizes_to_none_rather_than_to_a_neighbour() {
        assert_eq!(normalize_error_code("household_exploded"), None);
        assert_eq!(normalize_error_code("unavailable"), None);
        assert_eq!(normalize_error_code(""), None);
        for code in ERROR_CODES {
            assert_eq!(normalize_error_code(code), Some(code));
        }
    }

    // --- the shared fixtures, round-tripped member for member -----------------------------

    #[test]
    fn every_wire_shape_round_trips_the_shared_fixtures() {
        let fixtures = fixtures();

        for name in ["me_no_household", "me_member", "me_invitee"] {
            round_trip::<HouseholdMeWire>(&fixtures, name);
        }
        for name in ["household", "household_archived"] {
            round_trip::<HouseholdWire>(&fixtures, name);
        }
        for name in ["member_active", "member_grace", "member_removed"] {
            round_trip::<MemberWire>(&fixtures, name);
        }
        for name in ["invite_for_member", "invite_for_invitee"] {
            round_trip::<InviteWire>(&fixtures, name);
        }
        for name in ["credentials_read_write", "credentials_read_only"] {
            round_trip::<HouseholdCredentialsWire>(&fixtures, name);
        }
        round_trip::<CreateHouseholdRequestWire>(&fixtures, "create_household_request");
        round_trip::<RenameHouseholdRequestWire>(&fixtures, "rename_household_request");
        round_trip::<CreateInviteRequestWire>(&fixtures, "create_invite_request");
        round_trip::<AcceptInviteRequestWire>(&fixtures, "accept_invite_request");
        for name in ["projection", "projection_empty"] {
            round_trip::<HouseholdProjectionV1>(&fixtures, name);
        }
    }

    #[test]
    fn me_reports_no_membership_as_an_ordinary_answer() {
        let fixtures = fixtures();
        let me: HouseholdMeWire = round_trip(&fixtures, "me_no_household");
        assert!(me.membership.is_none());
        assert!(me.pending_invites.is_empty());
    }

    #[test]
    fn the_callers_own_member_row_is_found_once_and_never_duplicated() {
        let fixtures = fixtures();
        let me: HouseholdMeWire = round_trip(&fixtures, "me_member");
        let membership = me.membership.expect("a membership");

        let caller = membership.member_for_caller().expect("the caller's row");
        assert_eq!(caller.member_sub, membership.member_sub);
        assert_eq!(caller.status, "active");
        assert_eq!(
            membership
                .members
                .iter()
                .filter(|member| member.member_sub == membership.member_sub)
                .count(),
            1
        );

        for member in &membership.members {
            assert!(MEMBER_STATUSES.contains(&member.status.as_str()));
            match member.status.as_str() {
                "grace" => {
                    assert!(member.grace_ends_at.is_some());
                    assert!(member.removed_at.is_none());
                }
                "removed" => {
                    assert!(member.removed_at.is_some());
                    let reason = member.removal_reason.as_deref().expect("a reason");
                    assert!(MEMBER_REMOVAL_REASONS.contains(&reason));
                }
                _ => {
                    assert!(member.grace_ends_at.is_none());
                    assert!(member.removal_reason.is_none());
                }
            }
        }

        let orphaned = HouseholdMembershipWire {
            member_sub: "someone-else".to_string(),
            ..membership
        };
        assert!(orphaned.member_for_caller().is_none());
    }

    #[test]
    fn an_invitee_facing_invite_carries_no_address() {
        let fixtures = fixtures();
        let for_member: InviteWire = round_trip(&fixtures, "invite_for_member");
        assert!(for_member.email.is_some());

        let for_invitee: InviteWire = round_trip(&fixtures, "invite_for_invitee");
        assert!(
            for_invitee.email.is_none(),
            "an invitee already knows their own address, so it stays off this wire"
        );

        let me: HouseholdMeWire = round_trip(&fixtures, "me_invitee");
        assert_eq!(me.pending_invites.len(), 1);
        assert!(me.pending_invites[0].email.is_none());
        assert_eq!(me.pending_invites[0].inviter_display_name, "Ada");
    }

    #[test]
    fn credentials_report_their_access_and_never_print_their_secrets() {
        let fixtures = fixtures();
        let read_write: HouseholdCredentialsWire = round_trip(&fixtures, "credentials_read_write");
        assert!(ACCESS_LEVELS.contains(&read_write.access.as_str()));
        assert!(!read_write.is_read_only());
        assert!(read_write.prefix.starts_with("hh/"));
        assert!(read_write.prefix.ends_with('/'));

        let read_only: HouseholdCredentialsWire = round_trip(&fixtures, "credentials_read_only");
        assert!(read_only.is_read_only());

        let printed = format!("{read_write:?}");
        assert!(!printed.contains(&read_write.secret_access_key));
        assert!(!printed.contains(&read_write.session_token));
        assert!(!printed.contains(&read_write.access_key_id));
        assert!(printed.contains("<redacted>"));
        assert!(printed.contains("read_write"), "the access level is safe");
    }

    #[test]
    fn a_projection_item_carries_exactly_one_money_member_for_its_kind() {
        let fixtures = fixtures();
        let projection: HouseholdProjectionV1 = round_trip(&fixtures, "projection");
        assert_eq!(projection.format_version, PROJECTION_FORMAT_VERSION);
        assert_eq!(projection.items.len(), 3);

        for item in &projection.items {
            assert!(PROJECTION_ITEM_KINDS.contains(&item.kind.as_str()));
            if item.kind == "account" {
                assert!(item.balance_cents.is_some());
                assert!(item.value_cents.is_none());
                assert!(item.currency.is_some());
            } else {
                assert!(item.value_cents.is_some());
                assert!(item.balance_cents.is_none());
                assert!(item.institution.is_none());
                assert!(item.currency.is_none());
            }
            assert!(item.amount_cents().is_some());
        }

        // A liability is an account whose type is a liability type, so a negative balance is
        // ordinary and the projection takes no position on it.
        assert_eq!(
            projection
                .items
                .iter()
                .filter_map(HouseholdProjectionItem::amount_cents)
                .collect::<Vec<i64>>(),
            vec![412_300, -87_450, 42_500_000]
        );

        let empty: HouseholdProjectionV1 = round_trip(&fixtures, "projection_empty");
        assert!(empty.items.is_empty());
    }

    #[test]
    fn a_projection_item_that_contradicts_its_kind_reports_no_amount() {
        let fixtures = fixtures();
        let mut projection: HouseholdProjectionV1 = round_trip(&fixtures, "projection");
        projection.items[0].balance_cents = None;
        assert_eq!(projection.items[0].amount_cents(), None);
    }

    #[test]
    fn the_error_fixtures_cover_the_service_half_of_the_union_with_no_personal_data() {
        let fixtures = fixtures();
        let envelopes = fixtures["errors"].as_array().expect("the errors array");

        let mut seen: Vec<String> = Vec::new();
        for (index, entry) in envelopes.iter().enumerate() {
            let envelope: HouseholdErrorEnvelopeWire =
                serde_json::from_value(entry.clone()).expect("an error envelope");
            assert_eq!(
                serde_json::to_value(&envelope).expect("the mirror serializes"),
                *entry,
                "error envelope {index} must round-trip member for member"
            );
            assert!(
                normalize_error_code(&envelope.error.code).is_some(),
                "{} is part of the closed union",
                envelope.error.code
            );
            assert!(!envelope.error.request_id.is_empty());
            // A fixed English support sentence: no email, no display name, no object key (NFR-5).
            let message = &envelope.error.message;
            for forbidden in ["@", "example.com", "Ada", "Charles", "hh/"] {
                assert!(
                    !message.contains(forbidden),
                    "{} must not carry {forbidden}",
                    envelope.error.code
                );
            }
            seen.push(envelope.error.code);
        }

        seen.sort();
        let mut expected: Vec<String> = ERROR_CODES
            .iter()
            .filter(|code| !CLIENT_ONLY_ERROR_CODES.contains(code))
            .map(|code| code.to_string())
            .collect();
        expected.sort();
        assert_eq!(seen, expected);
    }

    /// Additive evolution: a newer service's extra member must not break an older desktop.
    #[test]
    fn an_unknown_response_member_is_ignored() {
        let mut fixtures = fixtures();
        fixtures["me_member"]["membership"]["household"]["currency"] = serde_json::json!("CAD");
        fixtures["me_member"]["theme"] = serde_json::json!("dark");

        let me: HouseholdMeWire = serde_json::from_value(fixtures["me_member"].clone())
            .expect("unknown members are ignored");
        assert_eq!(
            me.membership.expect("a membership").household.name,
            "The Lovelaces"
        );
    }

    /// A member the mirror declares and the contract does not is the other direction of the same
    /// drift, and it must fail rather than deserialize as a default.
    #[test]
    fn a_response_missing_a_contract_member_fails_to_deserialize() {
        let mut fixtures = fixtures();
        let household = fixtures["household"].as_object_mut().expect("an object");
        household.remove("max_members");

        let parsed: Result<HouseholdWire, _> =
            serde_json::from_value(fixtures["household"].clone());
        assert!(parsed.is_err(), "a missing contract member is a failure");
    }

    // ---- the HTTP client (Story 36.6) ----

    /// A release binary reaches exactly one household base URL, and it is https.
    ///
    /// Serialized against the loopback-stub tests through the SAME process-wide guard they hold:
    /// `TEST_OVERRIDE_ENV` is a process-wide environment variable, so without this the assertion
    /// below reads another test's stub URL and fails depending on scheduling (36.8's recorded
    /// flake). The guard is released by `with_stub` only after it has removed the override.
    #[test]
    fn the_compiled_in_base_url_is_the_production_household_stage() {
        let _guard = crate::credentials::test_keyring_guard();

        assert_eq!(PRODUCTION_BASE_URL, "https://api.nixusapp.com/v1/household");
        assert!(PRODUCTION_BASE_URL.starts_with("https://"));
        assert_eq!(
            Route::Credentials.url(),
            format!("{PRODUCTION_BASE_URL}/credentials"),
            "no override is set in this test, so the production URL is what is reached"
        );
    }

    /// AC + Story 36.1's pinned choice: a session without `nixus-api/household` is classified at
    /// this call site as `reauthentication_required`, not retried and not a sign-out — a refresh
    /// replays the originally granted scopes and can never add one.
    #[test]
    fn a_session_without_the_household_scope_demands_a_fresh_sign_in() {
        assert_eq!(HOUSEHOLD_SCOPE, "nixus-api/household");
        assert_eq!(
            credential_for(Ok(AccessTokenAuth::ReauthenticationRequired), "sub-1")
                .expect_err("a missing scope refuses"),
            HouseholdRefusal::ReauthenticationRequired
        );
        assert!(!HouseholdRefusal::ReauthenticationRequired.recoverable());
    }

    /// The machine-wide keyring holds one session, so a token for another subject must never
    /// broker a session into that person's household.
    #[test]
    fn a_token_for_another_subject_is_never_used() {
        assert_eq!(
            credential_for(
                Ok(AccessTokenAuth::Ready {
                    access_token: "at".to_string(),
                    subject_sub: "sub-2".to_string(),
                }),
                "sub-1"
            )
            .expect_err("another subject refuses"),
            HouseholdRefusal::SignedOut
        );
        assert_eq!(
            credential_for(
                Ok(AccessTokenAuth::Ready {
                    access_token: "at".to_string(),
                    subject_sub: "sub-1".to_string(),
                }),
                "sub-1"
            )
            .expect("the caller's own token is used"),
            "at"
        );
        assert_eq!(
            credential_for(Ok(AccessTokenAuth::SignedOut), "sub-1").expect_err("no session"),
            HouseholdRefusal::SignedOut
        );
        // An unreadable session blob is a local fault, not a lost session.
        assert_eq!(
            credential_for(
                Err(AppError::Validation {
                    message: "unreadable".to_string(),
                    field: None,
                }),
                "sub-1"
            )
            .expect_err("a local fault"),
            HouseholdRefusal::Transient
        );
    }

    /// `recoverable` is contract-derived, never decided per call site, and an unknown code
    /// degrades to `None` rather than to a neighbour that would make a specific claim.
    #[test]
    fn a_wire_code_becomes_a_refusal_with_the_contracts_own_recoverability() {
        assert_eq!(
            HouseholdRefusal::refused("rate_limited"),
            HouseholdRefusal::Refused {
                code: Some("rate_limited"),
                recoverable: true
            }
        );
        assert_eq!(
            HouseholdRefusal::refused("not_member"),
            HouseholdRefusal::Refused {
                code: Some("not_member"),
                recoverable: false
            }
        );
        assert_eq!(
            HouseholdRefusal::refused("a_code_from_a_later_service"),
            HouseholdRefusal::Refused {
                code: None,
                recoverable: false
            }
        );
    }

    /// Only the statuses the contract maps unambiguously yield a code; a 403 does not, because
    /// three different codes share it and guessing one would claim something about the plan or
    /// the membership that the server did not say.
    #[test]
    fn a_status_without_an_envelope_only_yields_a_code_it_can_be_sure_of() {
        assert_eq!(code_for_status(404), Some("invite_not_found"));
        assert_eq!(code_for_status(410), Some("invite_expired"));
        assert_eq!(code_for_status(429), Some("rate_limited"));
        for status in [400, 403, 409, 413, 500, 503] {
            assert_eq!(code_for_status(status), None, "status {status}");
        }
    }

    // --- the real client against a loopback stub (36.6 review finding 6) -------------------
    //
    // Minimal on purpose: `billing_client.rs` owns the exhaustive version of this harness, and
    // what is untested here otherwise is the only thing `send` adds over the pure functions
    // above — the single refresh-and-retry budget, and the envelope-to-refusal mapping as the
    // REAL response path produces it rather than as a unit test hands it over.

    const TOKEN_BASE_URL_ENV: &str = "NIXUS_TEST_COGNITO_TOKEN_BASE_URL";
    const SUBJECT: &str = "11111111-2222-3333-4444-555555555555";
    const FULL_SCOPES: &str = "openid email profile nixus-api/household";

    fn jwt(payload: &str) -> String {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#),
            URL_SAFE_NO_PAD.encode(payload),
            "c2ln"
        )
    }

    fn stub_access_token(marker: &str) -> String {
        jwt(&format!(
            r#"{{"sub":"{SUBJECT}","token_use":"access","scope":"{FULL_SCOPES}","jti":"{marker}"}}"#
        ))
    }

    fn stub_id_token() -> String {
        jwt(&format!(
            r#"{{"sub":"{SUBJECT}","email":"user@example.com","token_use":"id"}}"#
        ))
    }

    struct Stub {
        server: std::sync::Arc<tiny_http::Server>,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        authorizations: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    /// Replies in order; the last reply repeats, so a test expecting one call fails loudly on a
    /// second instead of hanging.
    fn spawn_stub(script: Vec<(u16, String)>) -> (String, Stub) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").expect("stub binds"));
        let base = format!(
            "http://127.0.0.1:{}",
            server.server_addr().to_ip().expect("ip addr").port()
        );

        let calls = Arc::new(AtomicUsize::new(0));
        let authorizations = Arc::new(Mutex::new(Vec::new()));
        let stub = Stub {
            server: Arc::clone(&server),
            calls: Arc::clone(&calls),
            authorizations: Arc::clone(&authorizations),
        };

        std::thread::spawn(move || {
            while let Ok(request) = server.recv() {
                let index = calls.fetch_add(1, Ordering::SeqCst);
                let authorization = request
                    .headers()
                    .iter()
                    .find(|header| header.field.equiv("Authorization"))
                    .map(|header| header.value.as_str().to_string())
                    .unwrap_or_default();
                authorizations
                    .lock()
                    .expect("auth lock")
                    .push(authorization);

                let (status, reply) = script
                    .get(index)
                    .or_else(|| script.last())
                    .cloned()
                    .unwrap_or((503, String::new()));
                let header =
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                        .expect("header");
                let _ = request.respond(
                    tiny_http::Response::from_string(reply)
                        .with_status_code(status)
                        .with_header(header),
                );
            }
        });

        (base, stub)
    }

    fn with_stub<T>(script: Vec<(u16, String)>, body: impl FnOnce() -> T) -> (T, Stub) {
        let _guard = crate::credentials::test_keyring_guard();
        let (base, stub) = spawn_stub(script);
        let (token_base, token_stub) = spawn_stub(vec![(
            200,
            serde_json::json!({
                "access_token": stub_access_token("refreshed"),
                "id_token": stub_id_token(),
                "expires_in": 3600,
            })
            .to_string(),
        )]);

        crate::credentials::store_cognito_session(&crate::models::CognitoSession {
            access_token: stub_access_token("original"),
            id_token: stub_id_token(),
            refresh_token: "refresh".to_string(),
            expires_at: 4_000_000_000,
        })
        .expect("session stored");

        std::env::set_var(TEST_OVERRIDE_ENV, &base);
        std::env::set_var(TOKEN_BASE_URL_ENV, &token_base);

        let outcome = body();

        std::env::remove_var(TEST_OVERRIDE_ENV);
        std::env::remove_var(TOKEN_BASE_URL_ENV);
        stub.server.unblock();
        token_stub.server.unblock();

        (outcome, stub)
    }

    fn credentials_body() -> String {
        serde_json::json!({
            "access": "read_write",
            "access_key_id": "ASIAEXAMPLE",
            "secret_access_key": "secret-example",
            "session_token": "session-example",
            "expires_at": "2099-01-01T00:00:00Z",
            "bucket": "nixus-sync-objects-example",
            "region": "us-east-1",
            "prefix": "hh/7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60/",
        })
        .to_string()
    }

    fn wire_envelope(code: &str) -> String {
        serde_json::json!({
            "error": { "code": code, "message": "refused", "request_id": "req-1" }
        })
        .to_string()
    }

    /// The service answers a create and an accept with the whole `HouseholdMe` (a regression: the
    /// client once expected the bare membership, so a household that WAS formed read as a failure
    /// and the retry hit `already_in_household`).
    #[test]
    fn a_create_and_an_accept_are_read_from_the_whole_me_answer() {
        let me = fixtures()["me_member"].to_string();
        let ((created, accepted), _stub) = with_stub(vec![(200, me)], || {
            let created = tauri::async_runtime::block_on(post_household(
                SUBJECT,
                &CreateHouseholdRequestWire {
                    name: "Our home".to_string(),
                    display_name: "Nicolas".to_string(),
                },
            ));
            let accepted = tauri::async_runtime::block_on(post_accept(
                SUBJECT,
                "11111111-2222-4333-8444-555555555555",
                &AcceptInviteRequestWire {
                    display_name: "Émilie".to_string(),
                },
            ));
            (created, accepted)
        });

        let created = created.expect("the create answer parses");
        assert_eq!(
            created.member_sub,
            accepted.expect("the accept answer parses").member_sub
        );
        assert!(!created.members.is_empty());
    }

    /// An acknowledged create whose answer holds no membership is a contradiction, not a success.
    #[test]
    fn a_create_answer_without_a_membership_is_refused() {
        let body = serde_json::json!({ "membership": null, "pending_invites": [] }).to_string();
        let (outcome, _stub) = with_stub(vec![(200, body)], || {
            tauri::async_runtime::block_on(post_household(
                SUBJECT,
                &CreateHouseholdRequestWire {
                    name: "Our home".to_string(),
                    display_name: "Nicolas".to_string(),
                },
            ))
        });

        assert!(matches!(
            outcome,
            Err(HouseholdRefusal::Refused { code: None, .. })
        ));
    }

    /// AD-9's single refresh-and-retry, on the one route that exists: the second attempt must
    /// carry a DIFFERENT token, or the retry is a replay that cannot repair anything.
    #[test]
    fn a_401_is_retried_exactly_once_with_a_refreshed_token() {
        use std::sync::atomic::Ordering;

        let (outcome, stub) = with_stub(
            vec![
                (401, String::from(r#"{"message":"Unauthorized"}"#)),
                (200, credentials_body()),
            ],
            || tauri::async_runtime::block_on(post_credentials(SUBJECT)),
        );

        let session = outcome.expect("the retry succeeds");
        assert!(!session.is_read_only());
        assert_eq!(stub.calls.load(Ordering::SeqCst), 2);

        let authorizations = stub.authorizations.lock().expect("auth");
        assert!(authorizations[0].starts_with("Bearer "));
        assert_ne!(
            authorizations[0], authorizations[1],
            "the retry must spend the refreshed token, not replay the rejected one"
        );
    }

    /// A second `401` is a signed-out session, never a third attempt.
    #[test]
    fn a_second_401_signs_out_rather_than_retrying_again() {
        use std::sync::atomic::Ordering;

        let (outcome, stub) = with_stub(
            vec![(401, String::from(r#"{"message":"Unauthorized"}"#))],
            || tauri::async_runtime::block_on(post_credentials(SUBJECT)),
        );

        assert_eq!(
            outcome.expect_err("refused"),
            HouseholdRefusal::SignedOut,
            "a session the service rejects twice is not a transient fault"
        );
        assert_eq!(
            stub.calls.load(Ordering::SeqCst),
            2,
            "one attempt plus one retry, never a third"
        );
    }

    /// The envelope decides, through the real response path, and a `403` is NEVER retried: no
    /// refresh can repair a lapsed plan, a read-only membership or a removed member.
    #[test]
    fn an_envelope_becomes_its_contract_refusal_and_a_403_is_never_retried() {
        use std::sync::atomic::Ordering;

        for (status, code, expected) in [
            (
                403,
                "not_member",
                HouseholdRefusal::Refused {
                    code: Some("not_member"),
                    recoverable: false,
                },
            ),
            (
                403,
                "household_read_only",
                HouseholdRefusal::Refused {
                    code: Some("household_read_only"),
                    recoverable: false,
                },
            ),
            // A code this build's closed union cannot name degrades to `None` through the real
            // response path too — never to a neighbour.
            (
                403,
                "something_a_later_service_invented",
                HouseholdRefusal::Refused {
                    code: None,
                    recoverable: false,
                },
            ),
            (
                429,
                "rate_limited",
                HouseholdRefusal::Refused {
                    code: Some("rate_limited"),
                    recoverable: true,
                },
            ),
        ] {
            let (outcome, stub) = with_stub(vec![(status, wire_envelope(code))], || {
                tauri::async_runtime::block_on(post_credentials(SUBJECT))
            });

            assert_eq!(outcome.expect_err("refused"), expected, "code {code}");
            assert_eq!(
                stub.calls.load(Ordering::SeqCst),
                1,
                "a stated refusal spends no refresh budget ({code})"
            );
        }
    }

    /// AC (37.1's routes, from the desktop): leaving is a POST to `/leave` and removing the other
    /// member is a DELETE of `/members/{sub}` — the two shapes 37.1 implemented, so a desktop that
    /// sent either as the other would be refused by the dispatcher.
    #[test]
    fn the_two_departure_routes_are_the_methods_and_paths_the_service_implements() {
        let _guard = crate::credentials::test_keyring_guard();

        assert_eq!(Route::Leave.url(), format!("{PRODUCTION_BASE_URL}/leave"));
        assert_eq!(Route::Leave.method(), Method::Post);

        let sub = "66666666-7777-8888-9999-000000000000";
        assert_eq!(
            Route::RemoveMember(sub.to_string()).url(),
            format!("{PRODUCTION_BASE_URL}/members/{sub}")
        );
        assert_eq!(
            Route::RemoveMember(sub.to_string()).method(),
            Method::Delete
        );
    }

    /// A member sub becomes a URL PATH SEGMENT, so anything that could address another route is
    /// refused before a request is formed — and refused as `not_member`, because from the caller's
    /// side a value that cannot be a sub names nobody in their household.
    #[test]
    fn a_member_sub_that_could_address_another_route_is_refused_before_anything_is_sent() {
        for value in [
            "",
            "../credentials",
            "a/b",
            "%2e%2e",
            "sub.1",
            &"a".repeat(65),
        ] {
            assert_eq!(
                member_path_segment(value).expect_err("refused"),
                HouseholdRefusal::refused("not_member"),
                "{value:?} must never reach a URL"
            );
        }

        assert_eq!(
            member_path_segment("66666666-7777-8888-9999-000000000000").expect("accepted"),
            "66666666-7777-8888-9999-000000000000"
        );
    }

    /// 37.1 refuses self-removal through the DELETE route; the desktop knows its own sub, so the
    /// request is never formed — and the code is the contract's client-only one, which is exactly
    /// what "use the other route" means on this side.
    #[tokio::test]
    async fn removing_yourself_through_the_member_route_never_reaches_the_service() {
        let sub = "66666666-7777-8888-9999-000000000000";

        assert_eq!(
            delete_member(sub, sub)
                .await
                .expect_err("self-removal is refused"),
            HouseholdRefusal::refused("household_unsupported_operation")
        );
    }
}

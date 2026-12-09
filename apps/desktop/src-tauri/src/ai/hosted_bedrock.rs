//! HTTP/NDJSON client for `apps/api-bedrock` (AD-1, AD-7).
//!
//! No AWS credential of any kind exists on this path: the only credential is a
//! Cognito access token obtained from `commands/auth.rs`, which owns the keyring
//! boundary. This module must never call `credentials.rs` or `keyring_core`.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::ai::backend::{
    self, AiAttachment, AiBlock, AiEvent, AiEventSink, AiImageFormat, AiOperation, AiReply,
    AiRequest, AiRole, AiStopReason, ToolUse,
};
use crate::ai::hosted_state::{self, HostedAiStatus};
use crate::commands::auth::{self, AccessTokenAuth};
use crate::error::AppError;

/// Stable production URL, compiled into release builds (AD-15).
const PRODUCTION_BASE_URL: &str = "https://api.nixusapp.com";
const BASE_URL_ENV: &str = "NIXUS_CLOUD_AI_API_URL";

/// Generous enough for a long chat completion; the server's own 300s Lambda
/// timeout and 10s soft deadline are the real bounds.
const REQUEST_TIMEOUT_SECS: u64 = 300;
const STATUS_TIMEOUT_SECS: u64 = 15;

/// Upper bound on a single un-terminated NDJSON line.
///
/// Frames are newline-delimited, so a response that never emits one would otherwise
/// grow the buffer without limit. The ceiling is well above any legitimate frame:
/// the largest is a `delta`, bounded by the 4096-8192 output-token ceiling, but a
/// server bug or a hostile proxy is not bounded by anything.
const MAX_NDJSON_LINE_BYTES: usize = 1024 * 1024;

/// The result of attempting a hosted invocation. The distinction between
/// `PreOutput` and `Committed` is the whole point: only the former may fall back.
pub enum HostedOutcome {
    Completed {
        reply: AiReply,
    },
    /// Failure before `messageStart`. Refunded server-side; fallback may be legal
    /// per the closed table.
    PreOutput {
        code: String,
        message: String,
    },
    /// Failure after `messageStart`. Charged, never refunded, never retried, and
    /// never falls back (AD-7).
    Committed {
        code: String,
        message: String,
    },
    /// Hosted was not attempted at all — not configured, no session, or the
    /// cached status says this user has no premium quota. Not a failure.
    Skipped,
}

/// `None` disables hosted AI entirely.
///
/// Every build defaults to production so a signed-in user gets the same routing in
/// development and release. The override remains available for a local stub.
fn base_url() -> Option<String> {
    if let Ok(url) = std::env::var(BASE_URL_ENV) {
        let trimmed = url.trim().trim_end_matches('/').to_string();
        if !trimmed.is_empty() {
            if !is_transport_allowed(&trimmed) {
                // The Bearer token and the user's financial prompt both travel on
                // this connection, so a plaintext override is refused outright
                // rather than honoured with a warning.
                tracing::error!(
                    "Ignoring {} : hosted AI requires https, or http only on loopback",
                    BASE_URL_ENV
                );
                return None;
            }
            return Some(trimmed);
        }
    }

    Some(PRODUCTION_BASE_URL.to_string())
}

/// HTTPS everywhere, with a loopback exception so `sam local` and a stub gateway
/// remain usable in development. Loopback is safe because the traffic never leaves
/// the machine; any other plaintext host would expose the access token on the wire.
fn is_transport_allowed(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }

    let Some(authority) = url.strip_prefix("http://") else {
        return false;
    };

    // Strip any path, then the port, leaving the host.
    let authority = authority.split('/').next().unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        // An IPv6 literal is bracketed, so the host ends at the closing bracket and
        // its internal colons must not be mistaken for a port separator.
        match rest.find(']') {
            Some(end) => &authority[..=end + 1],
            None => return false,
        }
    } else {
        authority.split(':').next().unwrap_or("")
    };

    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireContent {
    Text {
        text: String,
    },
    Image {
        format: &'static str,
        data_base64: String,
    },
    Document {
        format: &'static str,
        data_base64: String,
    },
    ToolUse {
        tool_use_id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        tool_use_id: String,
        status: &'static str,
        text: String,
    },
}

#[derive(Serialize)]
struct WireMessage {
    role: &'static str,
    content: Vec<WireContent>,
}

/// One block of the chat system prompt. `cache` is only ever written as `true`: a client can ask
/// for a checkpoint after a block but never picks a lifetime, which the server owns.
#[derive(Serialize)]
struct WireSystemBlock {
    #[serde(rename = "type")]
    kind: &'static str,
    text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cache: bool,
}

/// A string unless a chat prompt has something to cache, so every other operation (and any
/// chat with nothing cached) is byte-identical to what an older Lambda has always accepted.
#[derive(Serialize)]
#[serde(untagged)]
enum WireSystem {
    Text(String),
    Blocks(Vec<WireSystemBlock>),
}

#[derive(Serialize)]
struct WireToolSpec {
    name: &'static str,
    description: &'static str,
    input_schema: serde_json::Value,
}

/// `tools` is the contract's one optional top-level field. It is left out entirely when empty, so
/// every request that is not a chat turn with tools is byte-identical to what an older Lambda
/// accepted: that Lambda answers any unknown field with `validation`, which never falls back.
#[derive(Serialize)]
struct WireInvokeRequest {
    operation: &'static str,
    system: WireSystem,
    messages: Vec<WireMessage>,
    client_request_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireToolSpec>,
}

#[derive(Deserialize)]
struct WireErrorBody {
    error: WireError,
}

#[derive(Deserialize)]
struct WireError {
    code: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct WireStatus {
    premium: bool,
    monthly_request_limit: i64,
    charged_count: i64,
    period: String,
}

/// NDJSON frame. `#[serde(tag = "type")]` makes an unknown frame a parse error
/// rather than a silently ignored one.
///
/// The two tool frames are sent only to a request that carried `tools`, so a Lambda that predates
/// them is never asked a question it would answer with a frame this enum does not know.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireFrame {
    Meta {},
    Delta {
        text: String,
    },
    ToolUseStart {
        tool_use_id: String,
        name: String,
    },
    ToolUse {
        tool_use_id: String,
        name: String,
        input_json: String,
    },
    End {
        stop_reason: String,
        /// Absent from a Lambda that predates caching, hence the defaults.
        #[serde(default)]
        cache_read_input_tokens: u64,
        #[serde(default)]
        cache_write_input_tokens: u64,
    },
    Error {
        code: String,
        #[serde(default)]
        message: String,
    },
}

fn new_client_request_id() -> String {
    // UUIDv4 shape, tracing-only. Never an idempotency or auth token: the server
    // generates its own idempotency tokens.
    let mut bytes = rand::random::<[u8; 16]>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let hex: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn wire_system(request: &AiRequest) -> WireSystem {
    let caches =
        request.operation == AiOperation::Chat && request.system.iter().any(|block| block.cache);

    if !caches {
        return WireSystem::Text(backend::join_system(&request.system));
    }

    WireSystem::Blocks(
        request
            .system
            .iter()
            .map(|block| WireSystemBlock {
                kind: "text",
                text: block.text.clone(),
                cache: block.cache,
            })
            .collect(),
    )
}

fn wire_block(block: &AiBlock) -> WireContent {
    match block {
        AiBlock::Text(text) => WireContent::Text { text: text.clone() },
        AiBlock::ToolUse { id, name, input } => WireContent::ToolUse {
            tool_use_id: id.clone(),
            name: name.clone(),
            input: input.clone(),
        },
        AiBlock::ToolResult { id, text, is_error } => WireContent::ToolResult {
            tool_use_id: id.clone(),
            status: if *is_error { "error" } else { "success" },
            text: text.clone(),
        },
    }
}

fn wire_body(request: &AiRequest) -> WireInvokeRequest {
    let mut messages: Vec<WireMessage> = Vec::with_capacity(request.turns.len());
    let carrier = backend::attachment_turn_index(&request.turns);

    for (index, turn) in request.turns.iter().enumerate() {
        let mut content: Vec<WireContent> = turn.blocks.iter().map(wire_block).collect();

        // The turn's own blocks first, then the media block: tool results lead a user message and
        // nothing may precede them, and the contract's statement_import example validates
        // positionally by count rather than order.
        if Some(index) == carrier {
            if let Some(attachment) = &request.attachment {
                content.push(match attachment {
                    AiAttachment::Image { format, bytes } => WireContent::Image {
                        format: match format {
                            AiImageFormat::Png => "png",
                            AiImageFormat::Jpeg => "jpeg",
                        },
                        data_base64: STANDARD.encode(bytes),
                    },
                    AiAttachment::Document { format, bytes } => WireContent::Document {
                        format: format.wire_name(),
                        data_base64: STANDARD.encode(bytes),
                    },
                });
            }
        }

        messages.push(WireMessage {
            role: match turn.role {
                AiRole::User => "user",
                AiRole::Assistant => "assistant",
            },
            content,
        });
    }

    WireInvokeRequest {
        operation: request.operation.wire_name(),
        system: wire_system(request),
        messages,
        client_request_id: new_client_request_id(),
        tools: request
            .tools
            .iter()
            .map(|spec| WireToolSpec {
                name: spec.name,
                description: spec.description,
                input_schema: spec.input_schema.clone(),
            })
            .collect(),
    }
}

fn unavailable(message: &str) -> HostedOutcome {
    HostedOutcome::PreOutput {
        code: "hosted_unavailable".to_string(),
        message: message.to_string(),
    }
}

/// Applies the cache rules for an error response (AD-9 Conventions): any 403, 429,
/// or 503 invalidates the cached status immediately so a console premium/limit
/// change or a kill-switch flip is observed on the next call.
fn apply_error_cache_rules(status: u16, subject_sub: &str) {
    match status {
        403 | 429 => hosted_state::invalidate_status(),
        503 => hosted_state::mark_unavailable(subject_sub),
        _ => {}
    }
}

pub async fn try_invoke(request: &AiRequest, sink: AiEventSink<'_>) -> HostedOutcome {
    invoke_with_auth(request, sink, false).await
}

/// The single refresh+retry the closed table permits for a `401`.
pub async fn retry_after_refresh(request: &AiRequest, sink: AiEventSink<'_>) -> HostedOutcome {
    invoke_with_auth(request, sink, true).await
}

fn reauthentication_required() -> HostedOutcome {
    HostedOutcome::PreOutput {
        code: "reauthentication_required".to_string(),
        message: "Please sign in again to use Nixus Cloud AI.".to_string(),
    }
}

/// Adapts the scope-agnostic accessor (AD-9) to the hosted path, and owns the one side
/// effect that accessor deliberately does not: a session that cannot serve a hosted call
/// must not leave a subject-bound premium/quota answer behind, or the next user to sign in
/// could be routed against the previous user's status.
///
/// An `Err` is left uncleared on purpose: an unreadable session blob is a local fault, not
/// a statement that this account lost its session.
fn resolve_hosted_auth(
    auth_result: Result<AccessTokenAuth, AppError>,
) -> Result<(String, String), HostedOutcome> {
    match auth_result {
        Ok(AccessTokenAuth::Ready {
            access_token,
            subject_sub,
        }) => Ok((access_token, subject_sub)),
        Ok(AccessTokenAuth::ReauthenticationRequired) => {
            hosted_state::clear();
            Err(reauthentication_required())
        }
        Err(_) => Err(reauthentication_required()),
        Ok(AccessTokenAuth::SignedOut) => {
            hosted_state::clear();
            Err(HostedOutcome::Skipped)
        }
    }
}

/// The hosted path's required scope, verified by the accessor and never requested.
async fn hosted_auth(force_refresh: bool) -> Result<AccessTokenAuth, AppError> {
    if force_refresh {
        auth::refresh_access_token(auth::HOSTED_AI_SCOPE).await
    } else {
        auth::access_token(auth::HOSTED_AI_SCOPE).await
    }
}

async fn invoke_with_auth(
    request: &AiRequest,
    sink: AiEventSink<'_>,
    force_refresh: bool,
) -> HostedOutcome {
    let Some(base) = base_url() else {
        return HostedOutcome::Skipped;
    };

    let (access_token, subject_sub) = match resolve_hosted_auth(hosted_auth(force_refresh).await) {
        Ok(credentials) => credentials,
        Err(outcome) => return outcome,
    };

    // AD-12: the entitlement is the offline-verified statement's, and it is checked before any
    // network call, so an account whose plan does not include hosted AI spends no round trip on
    // usage figures it may not use. Not selected, so the surface uses its configured provider:
    // precedence, not fallback.
    match crate::entitlements::entitlement_answer().await {
        crate::entitlements::EntitlementAnswer::Verified(capabilities)
            if capabilities.grants(crate::entitlements::HOSTED_AI) => {}
        crate::entitlements::EntitlementAnswer::Verified(_) => return HostedOutcome::Skipped,
        crate::entitlements::EntitlementAnswer::Unestablished => {
            return unestablished_outcome().await
        }
    }

    // Client-side courtesy backoff after a recent 503. Never a substitute for a
    // real check: the window is at most 60 seconds and the server stays
    // authoritative once it elapses.
    if hosted_state::is_unavailable(&subject_sub) {
        return unavailable("Hosted AI is temporarily unavailable.");
    }

    match ensure_status(&base, &access_token, &subject_sub).await {
        Some(status) if status.has_remaining_quota() => {}
        // Out of quota: hosted is not selected either, for the same reason and with the same
        // precedence. The two refusals stay distinguishable one level up, in `eligibility`.
        Some(_) => return HostedOutcome::Skipped,
        None => return unavailable("Hosted AI status could not be read."),
    }

    post_invoke(&base, &access_token, &subject_sub, request, sink).await
}

/// The one hosted-AI fact outside this crate may know: whether the signed-in account's
/// entitlement grants `hosted_ai`.
///
/// **Capability-derived, never tier-derived and never a boolean the quota route carries**
/// (billing AD-12). The answer is `entitlements::account_capabilities`'s, which is the offline
/// verification of the server-signed statement — so hosted AI and sync are gated by one authority
/// and neither can branch on a plan label. Under two paid tiers that is not a refinement but a
/// correctness requirement: a Classic subscriber is a paying premium customer who is not granted
/// hosted AI, and a `premium` bit cannot say so.
///
/// Fail-closed and infallible on purpose. No statement, an unverifiable one, no session and an
/// unreachable billing API all answer `false` — the caller's contract is to make no claim, not to
/// report a problem, so there is no error channel here for a toast to reach.
///
/// Deliberately the entitlement, never the quota: an exhausted period does not revoke what the
/// account holds, and the limit, charged count and period key stay in this crate (AD-9).
pub async fn hosted_ai_entitled() -> bool {
    crate::entitlements::account_capabilities()
        .await
        .grants(crate::entitlements::HOSTED_AI)
}

/// Whether the signed-in account may use a hosted-ONLY surface right now (Home, PRD FR-11).
///
/// Richer than `hosted_ai_entitled` by exactly one distinction the Home surface must message on
/// its own — entitled but out of this period's quota — and still carries no figure: the limit, the
/// charged count and the period never leave this crate (AD-9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostedEligibility {
    Eligible,
    SignedOut,
    ReauthenticationRequired,
    /// The entitlement does not grant `hosted_ai` (billing AD-12).
    ///
    /// The variant name is kept because `commands::home` maps it onto the `not_premium` wire
    /// string the frontend already switches on, and that union evolves additively — but its
    /// MEANING is narrowed to "your plan does not include this capability", which is equally
    /// true of a free account and of a paying Classic subscriber. Nothing rendered from it may
    /// say the word premium.
    NotPremium,
    QuotaExhausted,
    /// A transient hosted problem (status unreadable, recent `503`): FR-7, not FR-11.
    Unavailable,
}

/// The two halves of eligibility, combined in the one place that may combine them.
///
/// `entitled` is the capability answer and `status` is this period's arithmetic. Keeping them as
/// separate inputs is what makes "your plan does not include hosted AI" and "your plan does, and
/// this period's requests are used up" structurally unable to collapse into one sentence (AD-12).
pub fn classify_status(entitled: bool, status: &HostedAiStatus) -> HostedEligibility {
    if !entitled {
        HostedEligibility::NotPremium
    } else if !status.has_remaining_quota() {
        HostedEligibility::QuotaExhausted
    } else {
        HostedEligibility::Eligible
    }
}

pub async fn eligibility() -> HostedEligibility {
    eligibility_with(false).await
}

/// Which non-granting state an unestablished entitlement actually is.
///
/// Decides the refusal a surface SHOWS, never what is granted - both members grant nothing, so
/// this cannot widen access. Read from the stored session alone, so a second call within one
/// refresh window cannot answer differently.
pub fn unestablished_refusal(billing_auth: &AccessTokenAuth) -> HostedEligibility {
    match billing_auth {
        AccessTokenAuth::ReauthenticationRequired => HostedEligibility::ReauthenticationRequired,
        _ => HostedEligibility::Unavailable,
    }
}

/// What an invocation does when no entitlement could be established.
///
/// A session that predates `nixus-api/billing` can never fetch a statement, so skipping hosted AI
/// silently left a paying subscriber on "not configured" with nothing saying a fresh sign-in
/// fixes it. That one cause is reported as `reauthentication_required`; every other
/// non-answer (offline, billing outage) stays a quiet skip, because it may clear on its own.
/// Neither grants access.
async fn unestablished_outcome() -> HostedOutcome {
    match unestablished_eligibility().await {
        HostedEligibility::ReauthenticationRequired => reauthentication_required(),
        _ => HostedOutcome::Skipped,
    }
}

async fn unestablished_eligibility() -> HostedEligibility {
    match auth::access_token(auth::BILLING_SCOPE).await {
        Ok(billing_auth) => unestablished_refusal(&billing_auth),
        // A session this build cannot read at all proves nothing either way.
        Err(_) => HostedEligibility::Unavailable,
    }
}

/// Reads the entitlement from the statement and the quota through the shared status cache, so the
/// answer cannot disagree with the one the invocation is then routed against. Spends the closed
/// table's single refresh on a `401` from the quota read.
async fn eligibility_with(refreshed: bool) -> HostedEligibility {
    let Some(base) = base_url() else {
        return HostedEligibility::Unavailable;
    };

    let (access_token, subject_sub) = match resolve_hosted_auth(hosted_auth(refreshed).await) {
        Ok(credentials) => credentials,
        Err(HostedOutcome::Skipped) => return HostedEligibility::SignedOut,
        Err(_) => return HostedEligibility::ReauthenticationRequired,
    };

    let entitled = match crate::entitlements::entitlement_answer().await {
        crate::entitlements::EntitlementAnswer::Verified(capabilities) => {
            capabilities.grants(crate::entitlements::HOSTED_AI)
        }
        // No entitlement this device can act on. Still never a plan limitation (FR-7, not FR-11):
        // a surface must not invite an upgrade it cannot know is needed, which is the whole reason
        // a free account receives a verifiable statement of its own (AD-9).
        //
        // WHICH non-granting state, though, is read from the session: a refresh cannot widen scope
        // (AD-9), so a token minted before `nixus-api/billing` existed makes this permanent, and
        // "try again" would be a button that cannot work for as long as that session lasts.
        crate::entitlements::EntitlementAnswer::Unestablished => {
            return unestablished_eligibility().await
        }
    };
    if !entitled {
        // Answered with no quota read at all: a plan that does not include hosted AI needs no
        // usage figures to be refused, and fetching them would spend a round trip per check.
        return HostedEligibility::NotPremium;
    }

    if hosted_state::is_unavailable(&subject_sub) {
        return HostedEligibility::Unavailable;
    }
    if let Some(cached) = hosted_state::get_fresh(&subject_sub) {
        return classify_status(entitled, &cached);
    }

    match fetch_status(&base, &access_token, &subject_sub).await {
        StatusRead::Ready(status) => classify_status(entitled, &status),
        StatusRead::Unauthorized if !refreshed => Box::pin(eligibility_with(true)).await,
        StatusRead::Unauthorized => HostedEligibility::ReauthenticationRequired,
        StatusRead::Failed => HostedEligibility::Unavailable,
    }
}

/// Outcome of one `/v1/ai/status` read. `Unauthorized` is split out from `Failed`
/// because it is the only status the closed table lets a caller repair; every other
/// failure is terminal for that read.
enum StatusRead {
    Ready(HostedAiStatus),
    Unauthorized,
    Failed,
}

/// One authenticated `/v1/ai/status` round-trip, with the cache write and the `503`
/// courtesy marking that both readers need. Deliberately does NOT refresh or retry:
/// the refresh budget belongs to the caller, so the routing path keeps its existing
/// single-attempt behaviour while the entitlement read can spend its own.
async fn fetch_status(base: &str, access_token: &str, subject_sub: &str) -> StatusRead {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(STATUS_TIMEOUT_SECS))
        .build()
    else {
        return StatusRead::Failed;
    };

    let Ok(response) = client
        .get(format!("{}/v1/ai/status", base))
        .bearer_auth(access_token)
        .send()
        .await
    else {
        return StatusRead::Failed;
    };

    let status_code = response.status().as_u16();
    if status_code != 200 {
        tracing::error!("Hosted AI status read returned {}", status_code);
        if status_code == 503 {
            hosted_state::mark_unavailable(subject_sub);
        }
        if status_code == 401 {
            return StatusRead::Unauthorized;
        }
        return StatusRead::Failed;
    }

    let Ok(body) = response.json::<WireStatus>().await else {
        return StatusRead::Failed;
    };
    let status = HostedAiStatus {
        premium: body.premium,
        monthly_request_limit: body.monthly_request_limit,
        charged_count: body.charged_count,
        period: body.period,
    };

    hosted_state::store(subject_sub, status.clone());
    StatusRead::Ready(status)
}

/// Lazily refreshes the subject-scoped status cache when it is absent, older than
/// its TTL, or was fetched for a different `sub` (AD-9).
async fn ensure_status(
    base: &str,
    access_token: &str,
    subject_sub: &str,
) -> Option<HostedAiStatus> {
    if let Some(cached) = hosted_state::get_fresh(subject_sub) {
        return Some(cached);
    }

    match fetch_status(base, access_token, subject_sub).await {
        StatusRead::Ready(status) => Some(status),
        // Unchanged for the routing path: a status read it cannot complete — for any
        // reason, including a 401 — means hosted is not selected for this invocation.
        StatusRead::Unauthorized | StatusRead::Failed => None,
    }
}

async fn post_invoke(
    base: &str,
    access_token: &str,
    subject_sub: &str,
    request: &AiRequest,
    sink: AiEventSink<'_>,
) -> HostedOutcome {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
    {
        Ok(client) => client,
        Err(_) => return unavailable("Hosted AI client could not be created."),
    };

    let response = match client
        .post(format!("{}/v1/ai/invoke", base))
        .bearer_auth(access_token)
        .json(&wire_body(request))
        .send()
        .await
    {
        Ok(response) => response,
        Err(e) => {
            // Only the timeout flag is logged: reqwest's Display can carry the
            // request body's surrounding detail.
            tracing::error!(
                "Hosted AI invoke transport failure (operation={}, timeout={})",
                request.operation.wire_name(),
                e.is_timeout()
            );
            return unavailable("Hosted AI could not be reached.");
        }
    };

    let status_code = response.status().as_u16();
    if status_code != 200 {
        apply_error_cache_rules(status_code, subject_sub);

        let (code, message) = match response.json::<WireErrorBody>().await {
            Ok(body) => (body.error.code, body.error.message),
            // A non-canonical body still has to resolve to a canonical code, or
            // the closed table has nothing to key on.
            Err(_) => (
                code_for_status(status_code).to_string(),
                "Hosted AI rejected the request.".to_string(),
            ),
        };

        tracing::error!(
            "Hosted AI invoke rejected (operation={}, status={}, code={})",
            request.operation.wire_name(),
            status_code,
            code
        );

        return HostedOutcome::PreOutput { code, message };
    }

    read_ndjson_stream(response, request, sink).await
}

/// Maps an HTTP status with a non-canonical body onto the closed code union.
fn code_for_status(status: u16) -> &'static str {
    match status {
        400 => "validation",
        401 => "unauthorized",
        403 => "premium_required",
        413 => "payload_too_large",
        415 => "unsupported_encoding",
        429 => "quota_exhausted",
        _ => "hosted_unavailable",
    }
}

async fn read_ndjson_stream(
    response: reqwest::Response,
    request: &AiRequest,
    sink: AiEventSink<'_>,
) -> HostedOutcome {
    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut text = String::new();
    let mut tool_uses: Vec<ToolUse> = Vec::new();
    let mut stop = AiStopReason::Other;
    let mut committed = false;
    let mut ended = false;

    loop {
        let chunk = match stream.next().await {
            Some(Ok(chunk)) => chunk,
            Some(Err(_)) => {
                return interrupted(committed, request);
            }
            None => break,
        };

        buffer.extend_from_slice(&chunk);

        // Checked before scanning for a newline: a response that never emits one
        // must be refused rather than buffered without limit.
        if buffer.len() > MAX_NDJSON_LINE_BYTES {
            tracing::error!(
                "Hosted AI sent an oversized NDJSON line (operation={}, bytes={})",
                request.operation.wire_name(),
                buffer.len()
            );
            return interrupted(committed, request);
        }

        while let Some(newline) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=newline).collect();
            let line = &line[..line.len() - 1];
            if line.is_empty() {
                continue;
            }

            match serde_json::from_slice::<WireFrame>(line) {
                Ok(WireFrame::Meta {}) => {
                    // The commit point. From here on nothing may fall back.
                    committed = true;
                }
                Ok(WireFrame::Delta { text: delta }) => {
                    // `meta` is the commit event, so output before it would be
                    // shown to the user from an invocation that never committed and
                    // is still eligible to fall back - duplicating the answer.
                    if !committed {
                        tracing::error!(
                            "Hosted AI sent a delta before meta (operation={})",
                            request.operation.wire_name()
                        );
                        return interrupted(false, request);
                    }
                    text.push_str(&delta);
                    sink(AiEvent::TextDelta(&delta));
                }
                Ok(WireFrame::ToolUseStart { tool_use_id, name }) => {
                    if !committed {
                        tracing::error!(
                            "Hosted AI sent a tool frame before meta (operation={})",
                            request.operation.wire_name()
                        );
                        return interrupted(false, request);
                    }
                    sink(AiEvent::ToolUseStarted {
                        id: &tool_use_id,
                        name: &name,
                    });
                }
                Ok(WireFrame::ToolUse {
                    tool_use_id,
                    name,
                    input_json,
                }) => {
                    if !committed {
                        tracing::error!(
                            "Hosted AI sent a tool frame before meta (operation={})",
                            request.operation.wire_name()
                        );
                        return interrupted(false, request);
                    }
                    tool_uses.push(ToolUse {
                        id: tool_use_id,
                        name,
                        input_json,
                    });
                }
                Ok(WireFrame::End {
                    stop_reason,
                    cache_read_input_tokens,
                    cache_write_input_tokens,
                }) => {
                    if !committed {
                        tracing::error!(
                            "Hosted AI sent end before meta (operation={})",
                            request.operation.wire_name()
                        );
                        return interrupted(false, request);
                    }
                    // Counts only (AD-11): how the cache is seen working from the desktop log.
                    tracing::info!(
                        "Hosted AI usage (operation={}, cache_read={}, cache_write={})",
                        request.operation.wire_name(),
                        cache_read_input_tokens,
                        cache_write_input_tokens
                    );
                    stop = AiStopReason::from_wire(&stop_reason);
                    ended = true;
                }
                Ok(WireFrame::Error { code, message }) => {
                    hosted_state::invalidate_status();
                    // An error frame is only legal after `meta`; before it, the
                    // failure is still pre-output and fallback is still legal.
                    if !committed {
                        return HostedOutcome::PreOutput { code, message };
                    }
                    return HostedOutcome::Committed { code, message };
                }
                Err(_) => {
                    tracing::error!(
                        "Hosted AI emitted an unparseable frame (operation={})",
                        request.operation.wire_name()
                    );
                    return interrupted(committed, request);
                }
            }
        }
    }

    if !committed || !ended {
        return interrupted(committed, request);
    }

    HostedOutcome::Completed {
        reply: AiReply {
            text,
            tool_uses,
            stop,
        },
    }
}

/// A broken stream before the commit point is still a refundable pre-output
/// failure; after it, the unit is charged and no fallback is legal.
fn interrupted(committed: bool, request: &AiRequest) -> HostedOutcome {
    tracing::error!(
        "Hosted AI stream ended abnormally (operation={}, committed={})",
        request.operation.wire_name(),
        committed
    );

    if committed {
        HostedOutcome::Committed {
            code: "hosted_unavailable".to_string(),
            message: "The hosted AI response was interrupted.".to_string(),
        }
    } else {
        unavailable("Hosted AI could not complete the request.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::backend::{AiBlock, AiDocumentFormat, AiOperation, AiSystemBlock, AiTurn};
    use crate::error::AppError;

    /// `base_url()` reads a process-wide env var, so the tests that set it must not
    /// run concurrently with each other or they observe one another's value.
    fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Sets the override, evaluates `base_url()`, and always restores the previous
    /// value - so a failing assertion cannot leak state into another test.
    fn base_url_with(value: Option<&str>) -> Option<String> {
        let _guard = env_guard();
        let previous = std::env::var(BASE_URL_ENV).ok();

        match value {
            Some(value) => std::env::set_var(BASE_URL_ENV, value),
            None => std::env::remove_var(BASE_URL_ENV),
        }

        let resolved = base_url();

        match previous {
            Some(previous) => std::env::set_var(BASE_URL_ENV, previous),
            None => std::env::remove_var(BASE_URL_ENV),
        }

        resolved
    }

    fn chat_request() -> AiRequest {
        AiRequest {
            operation: AiOperation::Chat,
            system: AiSystemBlock::plain("You are helpful."),
            turns: vec![AiTurn::user("hello")],
            attachment: None,
            tools: Vec::new(),
        }
    }

    fn statement_request() -> AiRequest {
        AiRequest {
            operation: AiOperation::StatementImport,
            system: AiSystemBlock::plain("Extract."),
            turns: vec![AiTurn::user("Extract all transactions.")],
            attachment: Some(AiAttachment::Document {
                format: AiDocumentFormat::Pdf,
                bytes: vec![1, 2, 3, 4],
            }),
            tools: Vec::new(),
        }
    }

    fn body_json(request: &AiRequest) -> serde_json::Value {
        serde_json::to_value(wire_body(request)).expect("serializes")
    }

    #[test]
    fn a_chat_body_matches_the_closed_wire_contract() {
        let body = body_json(&chat_request());

        assert_eq!(body["operation"], "chat");
        assert_eq!(body["system"], "You are helpful.");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["messages"][0]["content"][0]["text"], "hello");
    }

    fn cached_chat() -> AiRequest {
        AiRequest {
            system: vec![
                AiSystemBlock::cached("Stable instructions."),
                AiSystemBlock::cached("Today and the data."),
            ],
            ..chat_request()
        }
    }

    #[test]
    fn a_cached_chat_prompt_is_sent_as_blocks_with_cache_true() {
        let body = body_json(&cached_chat());

        assert_eq!(
            body["system"],
            serde_json::json!([
                { "type": "text", "text": "Stable instructions.", "cache": true },
                { "type": "text", "text": "Today and the data.", "cache": true },
            ])
        );
    }

    #[test]
    fn a_block_without_a_cache_request_carries_no_cache_key() {
        let request = AiRequest {
            system: vec![
                AiSystemBlock::cached("Stable."),
                AiSystemBlock {
                    text: "Plain.".to_string(),
                    cache: false,
                },
            ],
            ..chat_request()
        };

        let body = body_json(&request);

        assert_eq!(body["system"][0]["cache"], true);
        assert!(body["system"][1].get("cache").is_none());
    }

    /// An older Lambda rejects the block form, and that never falls back, so the string form is
    /// what goes out unless chat actually asks for a checkpoint.
    #[test]
    fn every_other_body_keeps_a_string_system() {
        assert_eq!(body_json(&chat_request())["system"], "You are helpful.");

        for operation in [
            AiOperation::StatementImport,
            AiOperation::ProjectAdvice,
            AiOperation::TrendsInsight,
        ] {
            let request = AiRequest {
                operation,
                system: vec![AiSystemBlock::cached("A"), AiSystemBlock::cached("B")],
                ..chat_request()
            };

            assert_eq!(body_json(&request)["system"], "A\n\nB", "{operation:?}");
        }
    }

    #[test]
    fn a_cached_chat_body_still_has_exactly_the_four_contract_fields_and_no_model() {
        let body = body_json(&cached_chat());
        let mut keys: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec!["client_request_id", "messages", "operation", "system"]
        );

        let serialized = serde_json::to_string(&wire_body(&cached_chat())).unwrap();
        assert!(!serialized.contains("model"));
        assert!(!serialized.contains("max_tokens"));
        assert!(!serialized.contains("\"name\""));
    }

    /// The contract is closed: any extra top-level field is a 400 server-side.
    #[test]
    fn the_body_carries_exactly_the_four_contract_fields() {
        let body = body_json(&chat_request());
        let object = body.as_object().expect("object");

        let mut keys: Vec<&str> = object.keys().map(|k| k.as_str()).collect();
        keys.sort();
        assert_eq!(
            keys,
            vec!["client_request_id", "messages", "operation", "system"]
        );
    }

    /// No model id and no token limit may ever be client-supplied (AD-8).
    #[test]
    fn the_body_never_carries_a_model_or_token_limit() {
        // The keys are what the contract closes, so they are checked as keys: a tool's description
        // is free text and may use any word.
        let body = body_json(&chat_request());
        for key in body.as_object().unwrap().keys() {
            assert!(!key.contains("model") && !key.contains("token"), "{key}");
        }
        let serialized = serde_json::to_string(&body).unwrap();

        assert!(!serialized.contains("model"));
        assert!(!serialized.contains("max_tokens"));
        assert!(!serialized.contains("maxTokens"));
        assert!(!serialized.contains("temperature"));
    }

    #[test]
    fn a_statement_body_sends_exactly_one_text_and_one_document_block() {
        let body = body_json(&statement_request());

        assert_eq!(body["operation"], "statement_import");
        let content = body["messages"][0]["content"]
            .as_array()
            .expect("content array");
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "document");
        assert_eq!(content[1]["format"], "pdf");
        assert_eq!(content[1]["data_base64"], STANDARD.encode([1u8, 2, 3, 4]));
    }

    #[test]
    fn an_image_attachment_sends_its_declared_format() {
        for (format, expected) in [(AiImageFormat::Png, "png"), (AiImageFormat::Jpeg, "jpeg")] {
            let request = AiRequest {
                operation: AiOperation::StatementImport,
                system: AiSystemBlock::plain("s"),
                turns: vec![AiTurn::user("t")],
                attachment: Some(AiAttachment::Image {
                    format,
                    bytes: vec![9],
                }),
                tools: Vec::new(),
            };
            let body = body_json(&request);
            assert_eq!(body["messages"][0]["content"][1]["type"], "image");
            assert_eq!(body["messages"][0]["content"][1]["format"], expected);
        }
    }

    /// A document block must never carry a client-supplied document name.
    #[test]
    fn a_document_block_carries_no_name_field() {
        let body = body_json(&statement_request());
        let media = &body["messages"][0]["content"][1];

        assert!(media.get("name").is_none());
        let mut keys: Vec<&str> = media
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort();
        assert_eq!(keys, vec!["data_base64", "format", "type"]);
    }

    fn chat_with_attachment(format: AiDocumentFormat) -> AiRequest {
        AiRequest {
            operation: AiOperation::Chat,
            system: AiSystemBlock::plain("You are helpful."),
            turns: vec![
                AiTurn::user("first question"),
                AiTurn::new(AiRole::Assistant, "first answer".to_string()),
                AiTurn::user("what is in this file?"),
            ],
            attachment: Some(AiAttachment::Document {
                format,
                bytes: vec![5, 6],
            }),
            tools: Vec::new(),
        }
    }

    /// The server rejects a chat media block that is not on the newest user message, so
    /// a body built against turn zero would be a 400 that never falls back.
    #[test]
    fn a_chat_attachment_is_sent_on_the_newest_user_message_only() {
        let body = body_json(&chat_with_attachment(AiDocumentFormat::Csv));
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["content"].as_array().unwrap().len(), 1);
        assert_eq!(messages[1]["content"].as_array().unwrap().len(), 1);

        let newest = messages[2]["content"].as_array().unwrap();
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0]["type"], "text");
        assert_eq!(newest[1]["type"], "document");
        assert_eq!(newest[1]["format"], "csv");
        assert_eq!(newest[1]["data_base64"], STANDARD.encode([5u8, 6]));
    }

    /// Each format must travel as its own literal: sending everything as `pdf` makes the
    /// server accept the request and the model read a spreadsheet as a broken PDF.
    #[test]
    fn every_document_format_travels_as_its_own_wire_literal() {
        for (format, expected) in [
            (AiDocumentFormat::Pdf, "pdf"),
            (AiDocumentFormat::Csv, "csv"),
            (AiDocumentFormat::Txt, "txt"),
            (AiDocumentFormat::Xls, "xls"),
            (AiDocumentFormat::Xlsx, "xlsx"),
        ] {
            let body = body_json(&chat_with_attachment(format));
            assert_eq!(body["messages"][2]["content"][1]["format"], expected);
        }
    }

    /// A chat turn without a file must be byte-identical to what it was before
    /// attachments existed, or every existing conversation changes shape.
    #[test]
    fn a_chat_body_without_an_attachment_carries_only_text_blocks() {
        let body = body_json(&chat_with_attachment(AiDocumentFormat::Csv));
        let unattached = body_json(&AiRequest {
            attachment: None,
            ..chat_with_attachment(AiDocumentFormat::Csv)
        });

        assert_ne!(body["messages"], unattached["messages"]);
        for message in unattached["messages"].as_array().unwrap() {
            let content = message["content"].as_array().unwrap();
            assert_eq!(content.len(), 1);
            assert_eq!(content[0]["type"], "text");
        }
    }

    /// The basename never reaches the wire: the type has no field for it, and this is the
    /// serialized proof (AD-11).
    #[test]
    fn a_chat_attachment_never_puts_a_file_name_on_the_wire() {
        // Scoped to the messages: a tool spec has a `name` of its own, and the rule is about what
        // the attachment carries, which is the message content and never a file name.
        let body = body_json(&chat_with_attachment(AiDocumentFormat::Xlsx));
        let messages = serde_json::to_string(&body["messages"]).unwrap();

        assert!(!messages.contains("name"));
        assert!(!serde_json::to_string(&body).unwrap().contains(".xlsx"));
    }

    #[test]
    fn assistant_turns_round_trip_as_assistant_role() {
        let request = AiRequest {
            operation: AiOperation::Chat,
            system: AiSystemBlock::plain("s"),
            turns: vec![
                AiTurn::user("one"),
                AiTurn::new(AiRole::Assistant, "two".to_string()),
            ],
            attachment: None,
            tools: Vec::new(),
        };

        let body = body_json(&request);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][1]["role"], "assistant");
    }

    #[test]
    fn client_request_ids_are_distinct_uuid_v4_shapes() {
        let a = new_client_request_id();
        let b = new_client_request_id();

        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        // Version nibble 4 and RFC 4122 variant, so the server's UUID check passes.
        assert_eq!(&a[14..15], "4");
        assert!(["8", "9", "a", "b"].contains(&&a[19..20]));
    }

    #[test]
    fn status_codes_without_a_canonical_body_still_map_into_the_closed_union() {
        assert_eq!(code_for_status(400), "validation");
        assert_eq!(code_for_status(401), "unauthorized");
        assert_eq!(code_for_status(403), "premium_required");
        assert_eq!(code_for_status(413), "payload_too_large");
        assert_eq!(code_for_status(415), "unsupported_encoding");
        assert_eq!(code_for_status(429), "quota_exhausted");
        assert_eq!(code_for_status(500), "hosted_unavailable");
        assert_eq!(code_for_status(503), "hosted_unavailable");
    }

    #[test]
    fn frames_parse_into_the_closed_union() {
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"meta","operation":"chat","request_id":"r"}"#
            ),
            Ok(WireFrame::Meta {})
        ));
        assert!(matches!(
            serde_json::from_str::<WireFrame>(r#"{"type":"delta","text":"hi"}"#),
            Ok(WireFrame::Delta { .. })
        ));
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"end","stop_reason":"end_turn","input_tokens":1,"output_tokens":2}"#
            ),
            Ok(WireFrame::End { .. })
        ));
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"end","stop_reason":"end_turn","input_tokens":1,"output_tokens":2,"cache_read_input_tokens":2048,"cache_write_input_tokens":512}"#
            ),
            Ok(WireFrame::End {
                cache_read_input_tokens: 2048,
                cache_write_input_tokens: 512,
                ..
            })
        ));
    }

    #[test]
    fn an_end_frame_from_a_lambda_without_the_cache_fields_reads_them_as_zero() {
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"end","stop_reason":"end_turn","input_tokens":1,"output_tokens":2}"#
            ),
            Ok(WireFrame::End {
                cache_read_input_tokens: 0,
                cache_write_input_tokens: 0,
                ..
            })
        ));
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"error","code":"hosted_unavailable","message":"x"}"#
            ),
            Ok(WireFrame::Error { .. })
        ));
    }

    fn chat_with_tools() -> AiRequest {
        AiRequest {
            tools: vec![crate::ai::backend::ToolSpec {
                name: "query_expenses",
                description: "Searches expenses.",
                input_schema: serde_json::json!({ "type": "object", "properties": {} }),
            }],
            ..chat_request()
        }
    }

    #[test]
    fn a_request_without_tools_has_no_tools_key_and_stays_byte_identical() {
        for request in [chat_request(), cached_chat(), statement_request()] {
            assert!(body_json(&request).get("tools").is_none());
        }
    }

    #[test]
    fn a_chat_request_with_tools_adds_exactly_one_optional_top_level_field() {
        let body = body_json(&chat_with_tools());
        let mut keys: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort();

        assert_eq!(
            keys,
            vec![
                "client_request_id",
                "messages",
                "operation",
                "system",
                "tools"
            ]
        );
        assert_eq!(body["tools"][0]["name"], "query_expenses");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert!(body["tools"][0].get("display").is_none());
        // Tool specs name themselves; the messages, which the attachment rule is about, do not.
        assert!(!serde_json::to_string(&body["messages"])
            .unwrap()
            .contains("name"));
    }

    #[test]
    fn tool_blocks_travel_in_the_contracts_shape_with_results_before_the_attachment() {
        let request = AiRequest {
            turns: vec![
                AiTurn::user("what is in this file?"),
                AiTurn {
                    role: AiRole::Assistant,
                    blocks: vec![AiBlock::ToolUse {
                        id: "t1".to_string(),
                        name: "query_expenses".to_string(),
                        input: serde_json::json!({ "limit": 5 }),
                    }],
                },
                AiTurn {
                    role: AiRole::User,
                    blocks: vec![
                        AiBlock::ToolResult {
                            id: "t1".to_string(),
                            text: "3 found".to_string(),
                            is_error: true,
                        },
                        AiBlock::Text("No more lookups are available.".to_string()),
                    ],
                },
            ],
            attachment: Some(AiAttachment::Document {
                format: AiDocumentFormat::Csv,
                bytes: vec![1],
            }),
            ..chat_with_tools()
        };

        let body = body_json(&request);

        assert_eq!(
            body["messages"][1]["content"][0],
            serde_json::json!({ "type": "tool_use", "tool_use_id": "t1", "name": "query_expenses", "input": { "limit": 5 } })
        );
        let last = body["messages"][2]["content"].as_array().unwrap();
        assert_eq!(
            last[0],
            serde_json::json!({ "type": "tool_result", "tool_use_id": "t1", "status": "error", "text": "3 found" })
        );
        assert_eq!(last[1]["type"], "text");
        assert_eq!(last[2]["type"], "document");
        assert_eq!(body["messages"][0]["content"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn the_tool_frames_parse_and_the_old_frame_set_still_does() {
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"tool_use_start","tool_use_id":"a","name":"query_expenses"}"#
            ),
            Ok(WireFrame::ToolUseStart { .. })
        ));
        assert!(matches!(
            serde_json::from_str::<WireFrame>(
                r#"{"type":"tool_use","tool_use_id":"a","name":"query_expenses","input_json":"{}"}"#
            ),
            Ok(WireFrame::ToolUse { .. })
        ));
        assert_eq!(AiStopReason::from_wire("tool_use"), AiStopReason::ToolUse);
        assert_eq!(AiStopReason::from_wire("end_turn"), AiStopReason::EndTurn);
        assert_eq!(
            AiStopReason::from_wire("content_filtered"),
            AiStopReason::Other
        );
    }

    /// The same fixtures the Lambda's contract test validates, so a field renamed on one side and
    /// not the other fails here and there.
    #[test]
    fn the_shared_wire_fixtures_parse_as_desktop_frames_and_requests() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../packages/shared/src/types/cloud-ai.fixtures.json");
        let fixtures: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixtures")).expect("json");

        for (name, frames) in fixtures["frames"].as_object().expect("frames") {
            for frame in frames.as_array().expect("a frame list") {
                serde_json::from_value::<WireFrame>(frame.clone())
                    .unwrap_or_else(|e| panic!("{name}: {frame}: {e}"));
            }
        }

        for (name, request) in fixtures["requests"].as_object().expect("requests") {
            assert!(request["operation"] == "chat", "{name}");
            for message in request["messages"].as_array().expect("messages") {
                for block in message["content"].as_array().expect("content") {
                    let kind = block["type"].as_str().expect("a type");
                    assert!(
                        ["text", "image", "document", "tool_use", "tool_result"].contains(&kind),
                        "{name}: {kind}"
                    );
                    if kind == "tool_use" {
                        assert!(block["tool_use_id"].is_string() && block["input"].is_object());
                    }
                    if kind == "tool_result" {
                        assert!(["success", "error"].contains(&block["status"].as_str().unwrap()));
                    }
                }
            }
        }
    }

    #[test]
    fn an_unknown_frame_type_is_a_parse_error_rather_than_being_ignored() {
        assert!(serde_json::from_str::<WireFrame>(r#"{"type":"surprise"}"#).is_err());
    }

    #[test]
    fn local_development_defaults_to_the_production_hosted_api() {
        let resolved = base_url_with(None);
        assert_eq!(resolved.as_deref(), Some(PRODUCTION_BASE_URL));
    }

    #[test]
    fn an_explicit_override_is_honoured_and_trimmed() {
        assert_eq!(
            base_url_with(Some("  http://127.0.0.1:3000/  ")).as_deref(),
            Some("http://127.0.0.1:3000")
        );
    }

    #[test]
    fn a_blank_override_falls_back_to_the_production_hosted_api() {
        let resolved = base_url_with(Some("   "));
        assert_eq!(resolved.as_deref(), Some(PRODUCTION_BASE_URL));
    }

    #[test]
    fn a_secure_storage_error_requires_reauthentication_instead_of_skipping_hosted_ai() {
        let outcome = resolve_hosted_auth(Err(AppError::Auth {
            message: "secure storage access was canceled".to_string(),
            recoverable: true,
        }));

        assert!(matches!(
            outcome,
            Err(HostedOutcome::PreOutput { code, .. }) if code == "reauthentication_required"
        ));
    }

    fn seed_status_cache() {
        hosted_state::store(
            "abc-123",
            HostedAiStatus {
                premium: true,
                monthly_request_limit: 100,
                charged_count: 0,
                period: "2026-08".to_string(),
            },
        );
    }

    /// Losing the session must take the subject-bound status with it, or the next user to
    /// sign in could be routed against the previous user's quota (AD-9). Owned here rather
    /// than in `commands/auth.rs` since Epic C: the accessor is scope-agnostic and must not
    /// clear an AI cache when it is a *profile* call that lacks its scope.
    #[test]
    fn a_signed_out_session_clears_the_hosted_status_cache() {
        // The status cache is process-global and these three share one key, so they take the
        // same guard every other cache-touching test in the crate does.
        let _guard = crate::credentials::test_keyring_guard();
        seed_status_cache();

        let outcome = resolve_hosted_auth(Ok(AccessTokenAuth::SignedOut));

        assert!(matches!(outcome, Err(HostedOutcome::Skipped)));
        assert!(hosted_state::get_fresh("abc-123").is_none());
    }

    #[test]
    fn a_missing_hosted_scope_also_clears_the_hosted_status_cache() {
        // The status cache is process-global and these three share one key, so they take the
        // same guard every other cache-touching test in the crate does.
        let _guard = crate::credentials::test_keyring_guard();
        seed_status_cache();

        let outcome = resolve_hosted_auth(Ok(AccessTokenAuth::ReauthenticationRequired));

        assert!(matches!(
            outcome,
            Err(HostedOutcome::PreOutput { code, .. }) if code == "reauthentication_required"
        ));
        assert!(hosted_state::get_fresh("abc-123").is_none());
    }

    /// A local fault is not a statement that the account lost its session, so the cached
    /// answer survives it — the one asymmetry between the `Err` and `Ok` refusals.
    #[test]
    fn a_secure_storage_error_leaves_the_hosted_status_cache_intact() {
        // The status cache is process-global and these three share one key, so they take the
        // same guard every other cache-touching test in the crate does.
        let _guard = crate::credentials::test_keyring_guard();
        seed_status_cache();

        resolve_hosted_auth(Err(AppError::Auth {
            message: "secure storage access was canceled".to_string(),
            recoverable: true,
        }))
        .expect_err("a storage fault cannot yield credentials");

        assert!(hosted_state::get_fresh("abc-123").is_some());
        hosted_state::clear();
    }

    /// The Bearer token and the user's financial prompt both travel on this
    /// connection, so plaintext is refused unless it cannot leave the machine.
    #[test]
    fn only_https_or_loopback_http_is_an_allowed_transport() {
        for allowed in [
            "https://api.nixusapp.com",
            "https://localhost:3000",
            "http://localhost:3000",
            "http://localhost",
            "http://127.0.0.1:3000",
            "http://127.0.0.1",
            "http://[::1]:3000",
            "http://[::1]",
        ] {
            assert!(is_transport_allowed(allowed), "{allowed} must be allowed");
        }

        for refused in [
            "http://api.nixusapp.com",
            "http://evil.example.com",
            "http://192.168.1.10:3000",
            "http://10.0.0.1",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "http://notlocalhost",
            "ws://localhost:3000",
            "ftp://localhost",
            "api.nixusapp.com",
            "",
        ] {
            assert!(!is_transport_allowed(refused), "{refused} must be refused");
        }
    }

    #[test]
    fn a_plaintext_override_disables_hosted_ai_rather_than_being_honoured() {
        assert!(
            base_url_with(Some("http://api.nixusapp.com")).is_none(),
            "a plaintext non-loopback override must not be used"
        );
    }

    #[test]
    fn a_loopback_override_is_honoured_for_local_development() {
        assert_eq!(
            base_url_with(Some("http://127.0.0.1:3000")).as_deref(),
            Some("http://127.0.0.1:3000")
        );
    }

    /// FR-11 and billing AD-12: entitled-with-quota is the only eligible state, exhaustion is told
    /// apart from a plan that does not include the capability, and the entitlement half comes in
    /// as the capability answer rather than being read off the quota body.
    #[test]
    fn eligibility_separates_an_unentitled_plan_from_an_exhausted_period() {
        let status = |premium, limit, charged| HostedAiStatus {
            premium,
            monthly_request_limit: limit,
            charged_count: charged,
            period: "2026-11".to_string(),
        };

        assert_eq!(
            classify_status(true, &status(true, 200, 3)),
            HostedEligibility::Eligible
        );
        assert_eq!(
            classify_status(true, &status(true, 200, 200)),
            HostedEligibility::QuotaExhausted
        );
        assert_eq!(
            classify_status(false, &status(true, 200, 0)),
            HostedEligibility::NotPremium
        );
        assert_eq!(
            classify_status(false, &status(false, 0, 0)),
            HostedEligibility::NotPremium
        );
    }

    /// The regression this exists for: a session minted before `nixus-api/billing` existed cannot
    /// be widened by a refresh (AD-9), so reporting it as a transient outage left the Home surface
    /// offering a "try again" button that could never work for as long as that session lasted.
    #[test]
    fn an_unestablished_entitlement_names_a_stale_scope_rather_than_an_outage() {
        assert_eq!(
            unestablished_refusal(&AccessTokenAuth::ReauthenticationRequired),
            HostedEligibility::ReauthenticationRequired
        );

        // Genuinely indeterminate: this session CAN carry a billing answer, so whatever stopped
        // the entitlement from being established may well clear on its own.
        assert_eq!(
            unestablished_refusal(&AccessTokenAuth::Ready {
                access_token: "token".to_string(),
                subject_sub: "subject".to_string(),
            }),
            HostedEligibility::Unavailable
        );
        assert_eq!(
            unestablished_refusal(&AccessTokenAuth::SignedOut),
            HostedEligibility::Unavailable
        );
    }

    /// This picks the copy a surface shows, never access. Two members it may never answer: one
    /// would grant hosted AI off an entitlement nothing established, and the other would invite an
    /// upgrade for a capability the account may already hold (AD-12).
    #[test]
    fn no_unestablished_refusal_grants_access_or_invites_an_upgrade() {
        for billing_auth in [
            AccessTokenAuth::ReauthenticationRequired,
            AccessTokenAuth::SignedOut,
            AccessTokenAuth::Ready {
                access_token: "token".to_string(),
                subject_sub: "subject".to_string(),
            },
        ] {
            let refusal = unestablished_refusal(&billing_auth);
            assert_ne!(refusal, HostedEligibility::Eligible);
            assert_ne!(refusal, HostedEligibility::NotPremium);
        }
    }

    /// The defect the tier split creates, closed as a property rather than as copy review: the
    /// quota body's `premium` field may not change the answer in either direction, so a Classic
    /// subscriber (entitled to sync, not to AI, and served `premium: true` by the deprecated
    /// route) is refused, and an Advance subscriber is not refused by a stale `premium: false`.
    #[test]
    fn the_quota_bodys_premium_field_cannot_decide_eligibility() {
        let status = |premium| HostedAiStatus {
            premium,
            monthly_request_limit: 200,
            charged_count: 0,
            period: "2026-11".to_string(),
        };

        for premium in [true, false] {
            assert_eq!(
                classify_status(false, &status(premium)),
                HostedEligibility::NotPremium,
                "an unentitled plan is refused whatever the quota route says"
            );
            assert_eq!(
                classify_status(true, &status(premium)),
                HostedEligibility::Eligible,
                "an entitled plan is eligible whatever the quota route says"
            );
        }
    }

    #[test]
    fn the_ndjson_line_ceiling_is_bounded_and_generous() {
        // Comfortably above the largest legitimate frame (a delta bounded by the
        // 8192-token output ceiling) and far below unbounded growth.
        assert_eq!(MAX_NDJSON_LINE_BYTES, 1024 * 1024);
    }

    #[test]
    fn the_production_url_is_the_architecture_mandated_host() {
        assert_eq!(PRODUCTION_BASE_URL, "https://api.nixusapp.com");
    }

    #[test]
    fn error_statuses_apply_the_architecture_cache_rules() {
        let _guard = crate::credentials::test_keyring_guard();
        let sub = "cache-rules-subject";

        for status in [403u16, 429] {
            hosted_state::store(
                sub,
                HostedAiStatus {
                    premium: true,
                    monthly_request_limit: 10,
                    charged_count: 0,
                    period: "2026-08".to_string(),
                },
            );
            apply_error_cache_rules(status, sub);
            assert!(
                hosted_state::get_fresh(sub).is_none(),
                "status {status} must invalidate the cached status"
            );
            assert!(!hosted_state::is_unavailable(sub));
        }

        hosted_state::clear();
        apply_error_cache_rules(503, sub);
        assert!(hosted_state::is_unavailable(sub));
        assert!(hosted_state::get_fresh(sub).is_none());
        hosted_state::clear();
    }

    #[test]
    fn a_success_status_touches_neither_cache() {
        let _guard = crate::credentials::test_keyring_guard();
        let sub = "success-subject";
        hosted_state::clear();

        let status = HostedAiStatus {
            premium: true,
            monthly_request_limit: 10,
            charged_count: 1,
            period: "2026-08".to_string(),
        };
        hosted_state::store(sub, status.clone());

        apply_error_cache_rules(200, sub);

        assert_eq!(hosted_state::get_fresh(sub), Some(status));
        assert!(!hosted_state::is_unavailable(sub));
        hosted_state::clear();
    }
}

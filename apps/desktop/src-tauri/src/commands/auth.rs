// Non-secret Cognito configuration, provisioned out-of-band in the AWS Console
// (see CONTRIBUTING.md § Account sign-in (Cognito)). These values are public by
// design: the client id, domain, and scopes travel in the browser's address bar
// on every /oauth2/authorize request. This feature currently involves no
// secret at all: the app client is public (no client secret) and Google
// federation is deferred, so no Google OAuth client secret exists yet. If
// Google is enabled later, its secret lives solely in the Cognito IdP config
// and must never enter this repository.
//
// DEVIATION from the story spec: this pool uses a CUSTOM domain
// (auth.nixusapp.com, Route53 + ACM) rather than a Cognito prefix domain, so
// COGNITO_HOSTED_UI_BASE_URL cannot be composed from a prefix + region. A
// prefix domain (us-east-17gfgq0emg.auth.us-east-1.amazoncognito.com) also
// exists as an unused fallback.

// WHY the allowance survives Story 26.4: the custom-domain deviation above means
// the region is never needed to compose an endpoint URL, so nothing in the app
// reads it. It stays as the recorded, human-readable pool region.
#[allow(dead_code)]
pub const COGNITO_REGION: &str = "us-east-1";

// WHY the allowance survives Story 26.4: read only by the drift-guard test below,
// which is #[cfg(test)]; COGNITO_HOSTED_UI_BASE_URL is what the app consumes.
#[allow(dead_code)]
pub const COGNITO_CUSTOM_DOMAIN: &str = "auth.nixusapp.com";

pub const COGNITO_CLIENT_ID: &str = "6525109r95las7odvuesf13joj";

// Pre-composed so Stories 26.4 and 26.5 never rebuild it and cannot disagree
// about the shape; the test below guarantees it stays in sync with the parts.
pub const COGNITO_HOSTED_UI_BASE_URL: &str = "https://auth.nixusapp.com";

// WHY changed from `nixus://auth/callback` (Story 26.3/26.4): a direct
// custom-scheme redirect leaves the browser tab stuck on Cognito's own page
// forever (we cannot inject a "you can close this tab" page into Cognito's
// Managed Login UI) and triggers an OS "Open Nixus?" prompt on Windows. The
// loopback redirect (RFC 8252 §7.3) is a plain HTTP navigation, so neither
// happens, and `auth_listener` can serve our own success page.
pub const COGNITO_REDIRECT_URI: &str = crate::commands::auth_listener::LOOPBACK_REDIRECT_URI;

// WHY kept: `tauri-plugin-deep-link` and the single-instance wiring in
// `lib.rs` stay registered as a fallback path, so a `nixus://auth/callback`
// URL is still recognized by `is_auth_callback_url` below even though Cognito
// is no longer configured to send one.
const LEGACY_DEEP_LINK_REDIRECT_URI: &str = "nixus://auth/callback";

#[allow(dead_code)] // WHY: registered on the app client, unused in v1 (sign-out is local-only, Story 26.5)
pub const COGNITO_SIGNOUT_URI: &str = "nixus://auth/signout";

/// Resource-server scope required by every `apps/api-bedrock` route (AD-3). A
/// session whose access token structurally lacks it can never gain it through an
/// ordinary refresh — the grant itself has to be reissued — so its absence is
/// classified as `reauthentication_required` rather than retried.
pub const HOSTED_AI_SCOPE: &str = "nixus-api/ai.invoke";

/// Resource-server scope required by every `apps/api-account` profile route (AD-3,
/// AD-9). Classified exactly like `HOSTED_AI_SCOPE`: the refresh grant replays the
/// originally granted scopes, so a pre-upgrade session can never acquire this one
/// and its absence is `reauthentication_required` rather than a retry.
pub(crate) const PROFILE_SCOPE: &str = "nixus-api/profile";

/// Resource-server scope required by every `apps/api-billing` authorized route
/// (billing AD-3, AD-7). Classified exactly like the two above: the refresh grant replays
/// the originally granted scopes, so a session granted before this scope existed can never
/// acquire it and its absence is `reauthentication_required` rather than a retry.
pub(crate) const BILLING_SCOPE: &str = "nixus-api/billing";

/// Resource-server scope required by every `apps/api-household` route (household HD-3, HD-4).
/// Classified exactly like the three above where it is used: the refresh grant replays the
/// originally granted scopes, so a session granted before this scope existed can never acquire
/// it and its absence is `reauthentication_required` rather than a retry.
///
/// WHY it is NOT in `REQUIRED_RESOURCE_SCOPES`: every session issued before this scope existed
/// lacks it, and listing it there would report every one of them as stale — pushing every user
/// through a sign-in for a feature they may never form a household with. The household client
/// verifies it at its own call sites instead (Story 36.3), which is where the re-sign-in copy
/// belongs.
#[allow(dead_code)] // WHY: Phase 0 requests the scope (below) before any caller exists; the first reader is the household client in Story 36.3
pub(crate) const HOUSEHOLD_SCOPE: &str = "nixus-api/household";

/// The one scope set every authorize request asks for. A caller's required scope is
/// only ever *verified* against the granted claim (AD-9) — narrowing a request to a
/// single scope would hand back a token that no longer satisfies the other callers.
///
/// Every scope is a member of this one set, billing included (billing AD-17): a client always
/// asks for the whole set, so no caller's grant can leave another caller unable to be served.
///
/// `nixus-api/household` is requested even though no code calls the household API yet
/// (household Phase 0): the scope must be on the grant before the first household build ships,
/// and a scope this app client is allowed to request costs nothing until it is used. It must
/// exist on the `nixus-api` resource server before a build carrying it is released — Cognito
/// refuses an authorize request naming an unknown scope with `invalid_scope`. See
/// `docs/runbooks/household-operations.md` §1.
pub const COGNITO_SCOPES: &str =
    "openid email profile nixus-api/ai.invoke nixus-api/profile nixus-api/billing nixus-api/household";

/// The resource-server scopes a session must carry to be fully usable. A session granted before
/// any of them existed keeps working for the callers whose scope it has and silently fails the
/// rest, so `get_auth_session` reports it as needing a fresh sign-in instead of looking healthy.
const REQUIRED_RESOURCE_SCOPES: [&str; 3] = [HOSTED_AI_SCOPE, PROFILE_SCOPE, BILLING_SCOPE];

/// Whether the session's access token lacks any scope in `REQUIRED_RESOURCE_SCOPES`.
///
/// An unreadable token is NOT reported as stale: that is a different fault, and it already has its
/// own handling where the token is actually used.
fn session_lacks_required_scope(session: &CognitoSession) -> bool {
    match access_token_scopes(&session.access_token) {
        Ok(granted) => REQUIRED_RESOURCE_SCOPES
            .iter()
            .any(|required| !granted.iter().any(|scope| scope == required)),
        Err(_) => false,
    }
}

/// Proactive refresh margin for call-time tokens (AD-10). Deliberately non-zero:
/// a token that passes an expiry check and then expires in flight would surface to
/// the user as a spurious hosted-AI failure. This replaces the previous zero-skew
/// behaviour, which was only ever safe because tokens were used for a local claim
/// read rather than an authenticated network call.
const SESSION_EXPIRY_SKEW_SECS: i64 = 120;

/// Upper bound on the token exchange so a stalled network cannot hang sign-in.
/// Deliberately stricter than the repo's other `reqwest` calls, which have no
/// timeout at all — Story 26.5's launch refresh needs this precedent.
const TOKEN_EXCHANGE_TIMEOUT_SECS: u64 = 15;

use std::sync::Mutex;
use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tracing::info;

use crate::credentials;
use crate::error::AppError;
use crate::models::{AuthState, CognitoSession};

/// What the completed sign-in should do with the tokens. Purely a local
/// instruction: it never reaches Cognito, the authorize URL, the token
/// exchange, or the keyring, so carrying it changes no OAuth mechanics.
///
/// Variants stay PascalCase behind an internal tag, matching `models::AuthState`:
/// a caller discriminates on the literals "Login" | "Migrate", so `rename_all`
/// must NOT be applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum LoginIntent {
    Login,
    Migrate { source_dataset_id: String },
}

/// Which Hosted UI page the browser lands on. Purely a path choice on the
/// authorize URL: the response type, client id, redirect URI, scope, PKCE pair,
/// challenge method and CSRF state are identical for both, and so are the
/// callback, the state check and the token exchange. One URL variant, never a
/// second flow — which is why nothing downstream of `build_authorize_url` reads
/// it and the pending attempt does not carry it.
///
/// Variants stay PascalCase for the same reason `LoginIntent`'s do: the webview
/// sends the literals "SignIn" | "SignUp", so `rename_all` must NOT be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthorizeEntry {
    SignIn,
    SignUp,
}

impl AuthorizeEntry {
    /// The one thing that differs between the two entries. `/signup` is the
    /// Hosted UI's own account-creation endpoint and takes the same query as
    /// `/oauth2/authorize`, so a user who finishes there returns through the
    /// identical redirect.
    fn path(self) -> &'static str {
        match self {
            Self::SignIn => "/oauth2/authorize",
            Self::SignUp => "/signup",
        }
    }

    /// Only the sign-in entry forces credentials. The Hosted UI keeps its own
    /// browser session cookie, which survives the app's local sign-out; without
    /// `prompt=login` that cookie silently re-authenticates the previous user.
    /// Every `start_login` happens with no usable local session (a live one is
    /// resumed by `continue_cloud_session` with no browser), so asking for
    /// credentials here never interrupts a session that was still good.
    fn query_suffix(self) -> &'static str {
        match self {
            Self::SignIn => "&prompt=login",
            Self::SignUp => "",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::SignIn => "sign_in",
            Self::SignUp => "sign_up",
        }
    }
}

/// PKCE + CSRF material for one in-flight sign-in. Deliberately does **not**
/// derive `Debug`: the verifier and state are secrets for the lifetime of the
/// attempt, so there must be no way to format this into a log line at all.
pub struct PendingAttempt {
    code_verifier: String,
    code_challenge: String,
    state: String,
    /// Shares the verifier's lifetime exactly: superseding, failure, completion,
    /// and sign-out clear the whole attempt, so a stale intent can never outlive
    /// the sign-in that requested it.
    intent: LoginIntent,
}

/// Managed state holding the single in-flight sign-in attempt. Memory only —
/// the verifier and state never reach the keyring, SQLite, a file, or a log.
#[derive(Default)]
pub struct PendingLogin(pub Mutex<Option<PendingAttempt>>);

struct CallbackParams {
    code: String,
    state: Option<String>,
}

/// Deliberately does **not** derive `Debug`: every field is a bearer credential.
#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    id_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: i64,
}

/// `error_description` is intentionally absent: Cognito-supplied free text must
/// never reach the UI or the log file, so only the stable code is deserialized.
#[derive(Deserialize)]
struct TokenErrorResponse {
    error: Option<String>,
}

fn generate_pkce(intent: LoginIntent) -> PendingAttempt {
    // 32 random bytes -> 43-char base64url-no-pad verifier, inside RFC 7636's
    // 43-128 range and using only PKCE's unreserved alphabet (no '=', '+', '/').
    // rand::random draws from ThreadRng, which implements CryptoRng.
    let code_verifier = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));
    // Drawn independently of the verifier: deriving one from the other would let
    // anyone holding the callback URL reconstruct the other half.
    let state = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());

    PendingAttempt {
        code_verifier,
        code_challenge,
        state,
        intent,
    }
}

fn build_authorize_url(entry: AuthorizeEntry, code_challenge: &str, state: &str) -> String {
    format!(
        "{}{}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}{}",
        COGNITO_HOSTED_UI_BASE_URL,
        entry.path(),
        urlencoding::encode(COGNITO_CLIENT_ID),
        urlencoding::encode(COGNITO_REDIRECT_URI),
        urlencoding::encode(COGNITO_SCOPES),
        urlencoding::encode(code_challenge),
        urlencoding::encode(state),
        entry.query_suffix(),
    )
}

/// OAuth error codes are spec-restricted to a narrow charset, but a crafted
/// `nixus://` deep link can carry anything. The value is bounded and filtered
/// before it reaches the log file so a hostile URL cannot forge log lines.
fn sanitize_error_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(40)
        .collect()
}

/// Maps an OAuth 2.0 `error` code to a fixed, user-presentable message and the
/// recoverable flag the UI acts on. Only the code is consulted — see
/// `TokenErrorResponse`. Unknown and absent codes stay recoverable so a user is
/// never told a retryable failure is permanent.
fn oauth_error_to_app_error(error_code: Option<&str>) -> AppError {
    let (message, recoverable) = match error_code {
        // Cognito codes live 5 minutes and are single-use, so this is routine.
        Some("invalid_grant") => (
            "Your sign-in link expired or was already used. Please sign in again.",
            true,
        ),
        Some("invalid_request") => (
            "The sign-in request was rejected. Please sign in again.",
            true,
        ),
        // App-client misconfiguration: retrying cannot help.
        Some("invalid_client") | Some("unauthorized_client") | Some("unsupported_grant_type") => (
            "Sign-in is not configured correctly for this app. Please contact support.",
            false,
        ),
        _ => ("Sign-in could not be completed. Please try again.", true),
    };

    AppError::Auth {
        message: message.to_string(),
        recoverable,
    }
}

/// Splits the OAuth parameters out of a callback URL. Pure, and never embeds a
/// query value in the returned message — `AppError::Auth`'s message crosses IPC
/// to the UI, and the query carries the authorization code.
fn parse_callback(url: &str) -> Result<CallbackParams, AppError> {
    let query = match url.split_once('?') {
        Some((_, query)) if !query.is_empty() => query,
        _ => {
            return Err(AppError::Auth {
                message: "The sign-in response was incomplete. Please sign in again.".to_string(),
                recoverable: true,
            })
        }
    };

    let mut code = None;
    let mut state = None;
    let mut error = None;

    for pair in query.split('&') {
        if let Some((name, raw_value)) = pair.split_once('=') {
            let value = urlencoding::decode(raw_value)
                .map(|decoded| decoded.into_owned())
                .unwrap_or_else(|_| raw_value.to_string());
            match name {
                "code" => code = Some(value),
                "state" => state = Some(value),
                "error" => error = Some(value),
                _ => {}
            }
        }
    }

    if let Some(error) = error {
        info!(
            "Auth callback carried an OAuth error (error={})",
            sanitize_error_code(&error)
        );
        return Err(oauth_error_to_app_error(Some(error.as_str())));
    }

    match code {
        Some(code) if !code.is_empty() => Ok(CallbackParams { code, state }),
        _ => Err(AppError::Auth {
            message:
                "The sign-in response was missing its authorization code. Please sign in again."
                    .to_string(),
            recoverable: true,
        }),
    }
}

/// AC #6's benign case, kept separate from `verify_state` so the two carry
/// opposite `recoverable` values: relaunching between `start_login` and the
/// redirect, or a cold start by the deep link, is always fixed by retrying.
fn no_pending_attempt_error() -> AppError {
    AppError::Auth {
        message: "This sign-in link is no longer valid. Please sign in again.".to_string(),
        recoverable: true,
    }
}

/// AC #5's CSRF-signal case: a pending attempt exists but the callback's `state`
/// does not match it (or is absent). Unlike a missing pending attempt this is
/// **not** recoverable — a retry cannot make a forged redirect legitimate — so
/// the message promises no retry. Split out to be unit-testable without an
/// `AppHandle`.
fn verify_state(pending_state: &str, callback_state: Option<&str>) -> Result<(), AppError> {
    if callback_state == Some(pending_state) {
        return Ok(());
    }

    Err(AppError::Auth {
        message: "This sign-in response could not be verified and was rejected for your security."
            .to_string(),
        recoverable: false,
    })
}

/// Only the callback URL triggers a token exchange; `nixus://auth/signout`
/// (Story 26.5) and any future scheme path must not reach it.
fn is_auth_callback_url(url: &str) -> bool {
    let path = url.split_once('?').map(|(path, _)| path).unwrap_or(url);
    let path = path.trim_end_matches('/');
    path.eq_ignore_ascii_case(COGNITO_REDIRECT_URI)
        || path.eq_ignore_ascii_case(LEGACY_DEEP_LINK_REDIRECT_URI)
}

/// How a callback reached this process. The *channel* decides whether the
/// pending intent may be honored, never the URL's shape: a URL is attacker-
/// supplied text, whereas the channel is chosen by our own call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackChannel {
    /// The RFC 8252 loopback listener this process bound for one specific
    /// attempt. The only channel tied to the browser round-trip it started.
    Loopback,
    /// OS-delivered `nixus://` deep link, app already running.
    DeepLinkOpenUrl,
    /// OS-delivered `nixus://` deep link that cold-started the app.
    DeepLinkColdStart,
    /// The `handle_auth_callback` IPC command, kept as a legacy seam.
    LegacyCommand,
}

impl CallbackChannel {
    fn label(self) -> &'static str {
        match self {
            Self::Loopback => "loopback",
            Self::DeepLinkOpenUrl => "on_open_url",
            Self::DeepLinkColdStart => "cold_start",
            Self::LegacyCommand => "command",
        }
    }

    /// Only the loopback listener is bound by this process for the attempt that
    /// opened the browser, so only it may honor a Migrate intent. Every other
    /// channel is an externally triggered URL that must degrade to plain Login.
    fn carries_intent(self) -> bool {
        matches!(self, Self::Loopback)
    }
}

fn resolve_callback_intent(channel: CallbackChannel, pending_intent: LoginIntent) -> LoginIntent {
    if channel.carries_intent() {
        pending_intent
    } else {
        LoginIntent::Login
    }
}

/// Composes the single in-flight attempt `start_login` stores. A caller that
/// predates the intent sends no argument at all, which Tauri delivers as `None`,
/// so an absent intent must keep meaning plain Login.
fn begin_attempt(intent: Option<LoginIntent>) -> PendingAttempt {
    generate_pkce(intent.unwrap_or(LoginIntent::Login))
}

/// `try_state` rather than `state` so a wiring mistake surfaces as a handled
/// error instead of a panic — a deep-link callback must never crash the app.
fn pending_login_state(app: &AppHandle) -> Result<State<'_, PendingLogin>, AppError> {
    app.try_state::<PendingLogin>()
        .ok_or_else(|| AppError::Auth {
            message: "Sign-in is unavailable. Please restart nixus.".to_string(),
            recoverable: false,
        })
}

/// Drops the in-flight attempt, taking its verifier, CSRF state, and intent with
/// it. Infallible on purpose: every caller is a cleanup path (sign-out, a failed
/// launch, the listener's timeout) where there is nothing better to do than
/// forget the attempt.
pub(crate) fn discard_pending_attempt(app: &AppHandle) {
    if let Ok(pending) = pending_login_state(app) {
        discard_attempt_in(&pending.0);
    }
}

fn discard_attempt_in(slot: &Mutex<Option<PendingAttempt>>) {
    if let Ok(mut slot) = slot.lock() {
        *slot = None;
    }
}

fn lock_poisoned() -> AppError {
    AppError::Auth {
        message: "Sign-in state is unavailable. Please restart nixus and try again.".to_string(),
        recoverable: false,
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn start_login(
    app: AppHandle,
    intent: Option<LoginIntent>,
    entry: AuthorizeEntry,
    listener: State<'_, crate::commands::auth_listener::LoopbackListener>,
) -> Result<(), AppError> {
    let attempt = begin_attempt(intent);
    let authorize_url = build_authorize_url(entry, &attempt.code_challenge, &attempt.state);

    // ORDER IS LOAD-BEARING: the listener is started (and any previous one
    // interrupted and joined) *before* the new attempt is stored. A superseded
    // listener thread discards the pending attempt as it exits, so storing
    // first would let the outgoing thread wipe the attempt this call just made.
    // Must also be bound before the browser opens: Cognito redirects here as
    // soon as the user finishes signing in, which can be faster than this
    // function returning if the listener started after `open_url`.
    crate::commands::auth_listener::start(app.clone(), &listener).inspect_err(|_| {
        // A listener that never bound cannot complete any attempt, including one
        // left over from an earlier click.
        discard_pending_attempt(&app);
    })?;

    {
        let pending = pending_login_state(&app)?;
        let mut slot = pending.0.lock().map_err(|_| lock_poisoned())?;
        // A second sign-in click supersedes the first: only the newest verifier
        // and intent can complete an exchange.
        *slot = Some(attempt);
    }

    info!(
        "Opening the Cognito Hosted UI in the system browser (entry={})",
        entry.label()
    );
    if app.opener().open_url(&authorize_url, None::<&str>).is_err() {
        // The opener error is discarded on purpose: `Error::ForbiddenUrl`'s
        // Display embeds the URL, which carries the code_challenge and state.
        tracing::error!("Failed to open the system browser for sign-in");
        discard_pending_attempt(&app);
        return Err(AppError::Auth {
            message: "Could not open your browser to sign in. Please try again.".to_string(),
            recoverable: true,
        });
    }

    Ok(())
}

async fn exchange_code_for_tokens(
    code: &str,
    code_verifier: &str,
) -> Result<TokenResponse, AppError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(TOKEN_EXCHANGE_TIMEOUT_SECS))
        .build()
        .map_err(|_| AppError::Auth {
            message: "Could not start the sign-in request. Please try again.".to_string(),
            recoverable: true,
        })?;

    // Public PKCE client: client_id travels in the body, and there is no
    // client_secret and no Authorization header.
    let form = [
        ("grant_type", "authorization_code"),
        ("client_id", COGNITO_CLIENT_ID),
        ("code", code),
        ("code_verifier", code_verifier),
        ("redirect_uri", COGNITO_REDIRECT_URI),
    ];

    let response = client
        .post(format!("{}/oauth2/token", COGNITO_HOSTED_UI_BASE_URL))
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            // Only a boolean is logged: reqwest's Display can carry request detail.
            tracing::error!(
                "Cognito token exchange transport failure (timeout={})",
                e.is_timeout()
            );
            AppError::Auth {
                message:
                    "Could not reach the sign-in service. Check your connection and try again."
                        .to_string(),
                recoverable: true,
            }
        })?;

    // reqwest does not error on 4xx/5xx, so the status is checked explicitly.
    let status = response.status();
    if !status.is_success() {
        let error_code = response
            .json::<TokenErrorResponse>()
            .await
            .ok()
            .and_then(|body| body.error);
        tracing::error!(
            "Cognito token exchange returned status {} (error={})",
            status.as_u16(),
            error_code
                .as_deref()
                .map(sanitize_error_code)
                .unwrap_or_else(|| "none".to_string())
        );
        return Err(oauth_error_to_app_error(error_code.as_deref()));
    }

    response.json::<TokenResponse>().await.map_err(|_| {
        tracing::error!(
            "Cognito token response could not be deserialized (status {})",
            status.as_u16()
        );
        AppError::Auth {
            message: "The sign-in service returned an unexpected response. Please try again."
                .to_string(),
            recoverable: true,
        }
    })
}

/// The post-session-store tail of the callback, with all three effects injected so
/// the ordering invariant is testable without an `AppHandle`.
///
/// The invariant, and the whole reason this is a separate function: `signal_success`
/// is reachable only *after* `activate` has resolved successfully. A failed
/// activation runs `roll_back_session` and reports the activation's own error
/// instead, so no path both rolls back and signals success, and no path signals
/// success before the dataset is active. Emitting first is exactly what let the
/// previous profile's data be shown under the new identity.
async fn settle_callback(
    activate: impl std::future::Future<Output = Result<(), AppError>>,
    roll_back_session: impl FnOnce(),
    signal_success: impl FnOnce(),
) -> Result<(), AppError> {
    if let Err(error) = activate.await {
        roll_back_session();
        return Err(error);
    }

    signal_success();
    Ok(())
}

/// The real callback logic, callable from both the Tauri command and Story
/// 26.3's synchronous deep-link seam. Returns the intent the completed attempt
/// carried, which is the seam Stories 35.2 and 35.3 branch on.
pub(crate) async fn complete_auth_callback(
    app: &AppHandle,
    callback_url: &str,
    channel: CallbackChannel,
) -> Result<LoginIntent, AppError> {
    // Taken, not borrowed: every return path below — success and failure — leaves
    // the slot empty, so a replayed callback URL cannot re-run the exchange.
    let pending = {
        let state = pending_login_state(app)?;
        let mut slot = state.0.lock().map_err(|_| lock_poisoned())?;
        slot.take()
    };

    let pending = match pending {
        Some(pending) => pending,
        None => {
            info!("Auth callback ignored: no pending sign-in attempt");
            return Err(no_pending_attempt_error());
        }
    };

    let params = parse_callback(callback_url)?;
    verify_state(&pending.state, params.state.as_deref())?;

    let tokens = exchange_code_for_tokens(&params.code, &pending.code_verifier).await?;

    // A session without a refresh token is unusable: Story 26.5's
    // grant_type=refresh_token call would fail permanently. Reject the whole
    // response rather than persisting an empty-string refresh token.
    let (id_token, refresh_token) = match (tokens.id_token, tokens.refresh_token) {
        (Some(id_token), Some(refresh_token))
            if !id_token.is_empty() && !refresh_token.is_empty() =>
        {
            (id_token, refresh_token)
        }
        _ => {
            tracing::error!("Cognito token response omitted the id_token or the refresh_token");
            return Err(AppError::Auth {
                message: "Sign-in completed but the session was incomplete. Please sign in again."
                    .to_string(),
                recoverable: true,
            });
        }
    };

    let session = CognitoSession {
        access_token: tokens.access_token,
        id_token,
        refresh_token,
        expires_at: Utc::now().timestamp() + tokens.expires_in,
    };

    // Sole accessor: the keyring is only ever reached through credentials.rs.
    credentials::store_cognito_session(&session)?;

    let intent = resolve_callback_intent(channel, pending.intent);

    settle_callback(
        crate::commands::cloud_link::resolve_intent(app, &intent, &session.id_token),
        || {
            // The activation error is what the caller reports, so a keyring fault
            // during cleanup must not replace it. `clear_cognito_session` drops the
            // in-process session cache even when the keyring delete fails, so a
            // discarded error here still cannot leave a usable session behind.
            let _ = credentials::clear_cognito_session();
            tracing::error!("Auth callback rolled back: the cloud profile could not be activated");
        },
        || {
            info!("Auth callback completed; session stored and its cloud profile activated");
            let _ = app.emit("auth:callback-received", &intent);
        },
    )
    .await?;

    Ok(intent)
}

/// The one copy every non-user-facing failure variant degrades to.
///
/// Deliberately does not claim the user is signed in: every callback failure rolls
/// the stored session back, so by the time this is read there is no session left
/// and "signed in but…" would send the user looking for an account state that does
/// not exist. Named so the wording lives in exactly one place and the tests below
/// assert which variants reach it rather than pinning the sentence twice.
const CLOUD_LINK_GENERIC_FAILURE: &str =
    "Your Nixus Cloud profile could not be prepared, so you have not been signed in. Please try again.";

/// What the UI is told when a callback fails, at any stage.
///
/// Only the variants whose `message` is written for a user are passed through:
/// `Validation` carries Migrate's own abort copy ("the profile you started
/// migrating is no longer open"), and `Auth`'s messages are user-presentable and
/// secret-free by construction — which covers every OAuth failure upstream of the
/// branch. Every other variant carries a path or a backend string, so it is
/// logged and reported generically.
fn cloud_link_failure_message(error: &AppError) -> String {
    match error {
        AppError::Validation { message, .. } | AppError::Auth { message, .. } => message.clone(),
        _ => CLOUD_LINK_GENERIC_FAILURE.to_string(),
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn handle_auth_callback(app: AppHandle, callback_url: String) -> Result<(), AppError> {
    // `LegacyCommand` forces plain Login regardless of what URL is passed or
    // which intent is pending, and the `()` return keeps this command's wire
    // shape unchanged.
    complete_auth_callback(&app, &callback_url, CallbackChannel::LegacyCommand)
        .await
        .map(|_| ())
}

/// Single entry point for every `nixus://` URL the OS hands to this app, plus
/// the loopback listener's own callback. `channel` records which of those
/// delivered it — the URL is never trusted to say so.
pub(crate) fn dispatch_deep_link_url(app: &AppHandle, url: &str, channel: CallbackChannel) {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let has = |name: &str| query.split('&').any(|p| p.starts_with(&format!("{name}=")));

    // Query values carry the single-use authorization code and CSRF state — never log them.
    info!(
        "Deep link received (source={}): {} [code={}, state={}, error={}]",
        channel.label(),
        path,
        has("code"),
        has("state"),
        has("error")
    );

    if !is_auth_callback_url(url) {
        info!("Deep link ignored: {} is not the auth callback", path);
        return;
    }

    // The plugin delivers URLs to a synchronous callback, so the exchange runs on
    // the Tauri runtime. This is the crate's ONE place that turns "the callback
    // failed" into a user-visible signal, and it is deliberately at the top level:
    // emitting from inside the post-session-store branch alone left every upstream
    // failure — a rejected state, a token exchange that could not reach Cognito, an
    // incomplete token response, a missing pending attempt — silent, which the
    // picker's Cloud button made a reachable dead end.
    let app = app.clone();
    let url = url.to_string();
    tauri::async_runtime::spawn(async move {
        match complete_auth_callback(&app, &url, channel).await {
            // Stories 35.2 and 35.3 branch on this intent; plumbing it is all
            // Story 35.1 does with it.
            Ok(_intent) => {}
            Err(e) => {
                // AppError::Auth's message is user-presentable and secret-free by construction.
                tracing::error!("Deep link auth callback failed: {}", e);
                let _ = app.emit("auth:cloud-link-failed", cloud_link_failure_message(&e));
            }
        }
    });
}

/// The `id_token` claims nixus reads. `serde` ignores unknown fields, so the
/// dozen other Cognito claims (`aud`, `iss`, `exp`, `token_use`, …) need no
/// representation here. Unlike `TokenResponse` this may derive `Debug`: claims
/// are profile data, never bearer credentials.
#[derive(Debug, Clone, Deserialize)]
struct IdTokenClaims {
    email: Option<String>,
    // This pool's only required attribute is `email` and Google federation is
    // deferred, so `name` is legitimately absent for email/password users.
    name: Option<String>,
    sub: String,
}

/// The two claims the cloud-profile branches need: the durable subject a
/// cloud-linked dataset records, and the email it takes its label from.
///
/// Read from the token in hand rather than from the keyring, so the branch cannot
/// resolve a different account than the callback just signed in as.
pub(crate) struct CloudIdentity {
    pub sub: String,
    pub email: String,
}

pub(crate) fn cloud_identity(id_token: &str) -> Result<CloudIdentity, AppError> {
    let claims = decode_id_token_claims(id_token)?;

    let email = claims
        .email
        .filter(|email| !email.is_empty())
        .ok_or_else(unreadable_session_error)?;

    if claims.sub.is_empty() {
        return Err(unreadable_session_error());
    }

    Ok(CloudIdentity {
        sub: claims.sub,
        email,
    })
}

/// Refresh-grant response. Deliberately does **not** derive `Debug`, matching
/// `TokenResponse`: every token field is a bearer credential and there must be
/// no way to format one into a log line at all.
#[derive(Deserialize)]
struct TokenRefreshResponse {
    access_token: String,
    id_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
}

/// `expires_at` is the single source of truth for expiry — the `exp` claim is
/// deliberately not consulted, which would create two competing sources.
///
/// Carries a deliberate `SESSION_EXPIRY_SKEW_SECS` (120s) buffer, changed from the
/// original zero-skew check when tokens started being used for authenticated
/// hosted-AI calls rather than only a local claim read (AD-10): a token treated as
/// live with 5 seconds left would be rejected mid-request by API Gateway.
/// `now_unix` is a parameter rather than an inner `Utc::now()` so this is pure.
fn is_session_expired(expires_at: i64, now_unix: i64) -> bool {
    now_unix + SESSION_EXPIRY_SKEW_SECS >= expires_at
}

/// One message for every malformed-session shape: the UI's affordance is the
/// same (sign in again), and naming the specific defect would risk echoing token
/// material back across IPC. Recoverable — a fresh sign-in always fixes it.
fn unreadable_session_error() -> AppError {
    AppError::Auth {
        message: "Your saved session could not be read. Please sign in again.".to_string(),
        recoverable: true,
    }
}

/// Decodes the `id_token` payload only. The signature is **not** verified, by
/// design: the token was obtained by this app directly from Cognito over TLS
/// (Story 26.4) and lives in the OS keyring, and no authorization decision is
/// made from these claims — they populate a display-only profile panel. A JWKS
/// fetch would add both a dependency (AC 13) and network I/O this story avoids.
fn decode_id_token_claims(id_token: &str) -> Result<IdTokenClaims, AppError> {
    let segments: Vec<&str> = id_token.split('.').collect();
    if segments.len() != 3 {
        return Err(unreadable_session_error());
    }

    // Cognito emits unpadded base64url, but padding is stripped rather than
    // assumed absent: `URL_SAFE_NO_PAD` rejects '=' outright, so a padded
    // payload would otherwise fail on an encoding detail that is not an error.
    let payload = URL_SAFE_NO_PAD
        .decode(segments[1].trim_end_matches('='))
        .map_err(|_| unreadable_session_error())?;

    serde_json::from_slice::<IdTokenClaims>(&payload).map_err(|_| unreadable_session_error())
}

/// Builds the profile half of `AuthState::LoggedIn` from the token in hand, at
/// request time — no profile field is ever persisted separately (AC 2).
fn logged_in_from_id_token(id_token: &str) -> Result<AuthState, AppError> {
    let claims = decode_id_token_claims(id_token)?;

    // `email` is the pool's one required attribute, so its absence means the
    // token is not one this app can have issued: a hard, recoverable error.
    let email = claims
        .email
        .filter(|email| !email.is_empty())
        .ok_or_else(unreadable_session_error)?;

    Ok(AuthState::LoggedIn {
        email,
        // Absent *and* empty both degrade to `None` so Story 27.3 falls back to
        // email-only rather than rendering a blank name.
        name: claims.name.filter(|name| !name.is_empty()),
    })
}

/// Split out so the exact wire body is drift-guarded by a unit test: a public
/// PKCE client sends no client secret, and a refresh grant sends no
/// `redirect_uri` and no `code_verifier`.
fn refresh_form(refresh_token: &str) -> [(&'static str, &str); 3] {
    [
        ("grant_type", "refresh_token"),
        ("client_id", COGNITO_CLIENT_ID),
        ("refresh_token", refresh_token),
    ]
}

/// Refresh-token rotation is disabled on this pool (Story 26.1), so a successful
/// response omits `refresh_token`. Carrying the previous one forward is
/// load-bearing: `CognitoSession::refresh_token` is a non-optional `String`, so
/// persisting `""` here would permanently brick every later refresh.
fn merge_refreshed_session(
    previous: &CognitoSession,
    response: TokenRefreshResponse,
    now_unix: i64,
) -> CognitoSession {
    CognitoSession {
        access_token: response.access_token,
        id_token: response.id_token,
        refresh_token: response
            .refresh_token
            .filter(|token| !token.is_empty())
            .unwrap_or_else(|| previous.refresh_token.clone()),
        expires_at: now_unix + response.expires_in,
    }
}

/// The Cognito token endpoint.
///
/// In a test build only, an override lets the hosted-AI end-to-end driver point the
/// refresh grant at its local stub gateway; the branch is `#[cfg(test)]`-gated, so a
/// release build compiles to the constant and nothing else.
fn token_endpoint() -> String {
    #[cfg(test)]
    {
        if let Ok(base) = std::env::var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL") {
            let base = base.trim().trim_end_matches('/');
            if !base.is_empty() {
                return format!("{}/oauth2/token", base);
            }
        }
    }

    format!("{}/oauth2/token", COGNITO_HOSTED_UI_BASE_URL)
}

/// How a refresh attempt ended.
///
/// `Rejected` is the one outcome that proves the session is finished: Cognito answered
/// `invalid_grant`, meaning the refresh token is expired or revoked and no later attempt can
/// succeed. Everything else that fails to complete (`Unreachable`) may well succeed on a later
/// launch, so the stored session must survive it - an offline launch must never end a session.
enum RefreshOutcome {
    Refreshed(CognitoSession),
    Rejected,
    Unreachable,
}

/// `Unreachable` means "the refresh did not complete" - transport failure, timeout, a non-2xx
/// that is not `invalid_grant`, or an unparseable body. It resolves to `SessionExpired` (AC 4),
/// never to an error that could block app startup, so each is logged here and then deliberately
/// swallowed. `Err` is reserved for the one local fault that is not a refresh outcome at all: the
/// HTTP client failing to build.
async fn refresh_session(previous: &CognitoSession) -> Result<RefreshOutcome, AppError> {
    // AC 6: the bound that keeps an offline launch from hanging startup. Reuses
    // Story 26.4's budget rather than introducing a second, competing timeout.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(TOKEN_EXCHANGE_TIMEOUT_SECS))
        .build()
        .map_err(|_| AppError::Auth {
            message: "Could not check your session. Please try again.".to_string(),
            recoverable: true,
        })?;

    let form = refresh_form(&previous.refresh_token);

    let response = match client.post(token_endpoint()).form(&form).send().await {
        Ok(response) => response,
        Err(e) => {
            // Only a boolean is logged: reqwest's Display can carry request detail.
            tracing::error!(
                "Cognito session refresh transport failure (timeout={})",
                e.is_timeout()
            );
            return Ok(RefreshOutcome::Unreachable);
        }
    };

    // reqwest does not error on 4xx/5xx, so the status is checked explicitly.
    // A rejected or expired refresh token arrives here as 400 invalid_grant.
    let status = response.status();
    if !status.is_success() {
        let error_code = response
            .json::<TokenErrorResponse>()
            .await
            .ok()
            .and_then(|body| body.error);
        tracing::error!(
            "Cognito session refresh returned status {} (error={})",
            status.as_u16(),
            error_code
                .as_deref()
                .map(sanitize_error_code)
                .unwrap_or_else(|| "none".to_string())
        );
        return Ok(if error_code.as_deref() == Some("invalid_grant") {
            RefreshOutcome::Rejected
        } else {
            RefreshOutcome::Unreachable
        });
    }

    match response.json::<TokenRefreshResponse>().await {
        Ok(refreshed) => {
            // Mirrors Story 26.4's callback-path guard: an empty id_token would
            // be persisted and then fail to decode on every later launch, so it
            // is treated as a refresh that did not complete, not as a session.
            if refreshed.id_token.is_empty() || refreshed.access_token.is_empty() {
                tracing::error!(
                    "Cognito session refresh returned an empty token (status {})",
                    status.as_u16()
                );
                return Ok(RefreshOutcome::Unreachable);
            }
            Ok(RefreshOutcome::Refreshed(merge_refreshed_session(
                previous,
                refreshed,
                Utc::now().timestamp(),
            )))
        }
        Err(_) => {
            tracing::error!(
                "Cognito session refresh response could not be deserialized (status {})",
                status.as_u16()
            );
            Ok(RefreshOutcome::Unreachable)
        }
    }
}

/// The outcome of the keyring-load-and-refresh path, extracted so
/// `get_auth_session` and `current_subject` cannot disagree about what "signed
/// in" means.
enum ResolvedSession {
    None,
    Live(CognitoSession),
    Refreshed(CognitoSession),
    /// The refresh did not complete and may yet on a later launch (offline, timeout, a Cognito
    /// outage). Unusable now, but the stored session is kept.
    Expired,
    /// Cognito rejected the refresh token outright. The session can never work again, and the
    /// stored copy is carried so the caller can end exactly that session and no other.
    Rejected(CognitoSession),
}

/// Whether `refreshed` would drop a scope the stored grant already carried.
///
/// Pure, and deliberately tolerant of an unreadable *previous* token (there is no grant
/// left to protect) while strict about an unreadable *refreshed* one: its scope set reads
/// as empty, so it narrows anything and is refused.
fn narrows_granted_scopes(previous_access_token: &str, refreshed_access_token: &str) -> bool {
    let previous = access_token_scopes(previous_access_token).unwrap_or_default();
    let refreshed = access_token_scopes(refreshed_access_token).unwrap_or_default();

    previous.iter().any(|scope| !refreshed.contains(scope))
}

/// Persists a refreshed session, unless adopting it would narrow the stored grant (AD-9).
///
/// `Ok(None)` means "not adopted", and every caller treats it exactly like a refresh that
/// did not complete: the stored session is left byte-identical so a later, correct refresh
/// can still succeed, and the user is sent through a fresh sign-in — which is the only
/// repair for a grant that lost a scope, since the refresh grant cannot add one back.
fn adopt_refreshed_session(
    previous: &CognitoSession,
    refreshed: CognitoSession,
) -> Result<Option<CognitoSession>, AppError> {
    if narrows_granted_scopes(&previous.access_token, &refreshed.access_token) {
        // Only the fact is logged: the scope claim is read off a bearer credential.
        tracing::error!("Refused a refreshed Cognito session that narrowed the granted scope set");
        return Ok(None);
    }

    // Same keyring service and account as the original entry, so this overwrites it
    // rather than creating a second one, and it goes through the sole accessor.
    credentials::store_cognito_session(&refreshed)?;

    Ok(Some(refreshed))
}

async fn resolve_session() -> Result<ResolvedSession, AppError> {
    // A malformed keyring blob propagates as a recoverable error (AC 12) rather
    // than being smoothed into `LoggedOut`, which would hide the real problem.
    let session = match credentials::load_cognito_session()? {
        Some(session) => session,
        None => return Ok(ResolvedSession::None),
    };

    if !is_session_expired(session.expires_at, Utc::now().timestamp()) {
        return Ok(ResolvedSession::Live(session));
    }

    let refreshed = match refresh_session(&session).await? {
        RefreshOutcome::Refreshed(refreshed) => refreshed,
        // Cognito itself said the refresh token is dead, so no later launch can revive it.
        RefreshOutcome::Rejected => return Ok(ResolvedSession::Rejected(session)),
        // The keyring entry is left in place on purpose: an offline launch must
        // still be able to refresh successfully on a later online launch.
        RefreshOutcome::Unreachable => return Ok(ResolvedSession::Expired),
    };

    match adopt_refreshed_session(&session, refreshed)? {
        Some(adopted) => Ok(ResolvedSession::Refreshed(adopted)),
        None => Ok(ResolvedSession::Expired),
    }
}

/// Resolves the session for the frontend. The network is touched only when the
/// stored token has already expired, which is what makes "refresh once on
/// launch" emergent rather than flag-driven: later invalidations (Story 26.4's
/// `auth:callback-received`, a `sign_out`) re-read the keyring with no network
/// call, so there is no launch guard, no `has_refreshed` flag, and no cached
/// `AuthState` to keep in sync. Takes no `State<DbState>` and writes no
/// audit-log row: auth performs no financial-data mutation.
#[tauri::command(rename_all = "snake_case")]
pub async fn get_auth_session(app: AppHandle) -> Result<AuthState, AppError> {
    match resolve_session().await? {
        ResolvedSession::None => {
            info!("Auth session resolved: LoggedOut");
            Ok(AuthState::LoggedOut)
        }
        ResolvedSession::Live(session) | ResolvedSession::Refreshed(session)
            if session_lacks_required_scope(&session) =>
        {
            // A refresh replays the scopes originally granted, so only a new sign-in can repair
            // this, and every paid feature fails without a word until then.
            info!("Auth session resolved: ended (granted before a required scope existed)");
            end_unusable_session(&app, &session)
        }
        ResolvedSession::Live(session) => {
            let state = logged_in_from_id_token(&session.id_token)?;
            info!("Auth session resolved: LoggedIn");
            Ok(state)
        }
        ResolvedSession::Rejected(session) => {
            info!("Auth session resolved: ended (the refresh token was rejected)");
            end_unusable_session(&app, &session)
        }
        ResolvedSession::Expired => {
            info!("Auth session resolved: SessionExpired");
            Ok(AuthState::SessionExpired)
        }
        ResolvedSession::Refreshed(session) => {
            let state = logged_in_from_id_token(&session.id_token)?;
            info!("Auth session resolved: LoggedIn (session refreshed)");
            Ok(state)
        }
    }
}

/// Event the webview listens for to leave the account's screens and say why.
const SESSION_ENDED_EVENT: &str = "auth:session-ended";

/// Whether `ended` is still the session in the keyring. A different one means a sign-in finished
/// while the check was in flight, and that newer session must be left alone.
fn is_still_the_stored_session(stored: Option<&CognitoSession>, ended: &CognitoSession) -> bool {
    stored.is_some_and(|stored| stored.refresh_token == ended.refresh_token)
}

/// Signs out a session that can never work again, exactly as the user clicking "Sign out" would,
/// and tells the webview so it can take the user to the picker to sign in.
///
/// Only `session` is ended: if the keyring already holds a different refresh token, a sign-in
/// completed while this check was in flight and that newer session must not be destroyed - the
/// caller re-reads instead of being told the account is signed out.
fn end_unusable_session(app: &AppHandle, session: &CognitoSession) -> Result<AuthState, AppError> {
    if !is_still_the_stored_session(credentials::load_cognito_session()?.as_ref(), session) {
        return Ok(AuthState::SessionExpired);
    }

    let cloud_profile_open = crate::commands::datasets::active_profile_is_cloud_linked(app);
    end_session(app, cloud_profile_open)?;
    if cloud_profile_open {
        let _ = app.emit(SESSION_ENDED_EVENT, ());
    }

    Ok(AuthState::LoggedOut)
}

/// The id token of a session that is usable right now, or the one recoverable
/// error every unusable shape degrades to.
///
/// Split from `continue_cloud_session` so the two rows of the matrix that must
/// never reach an activation — signed out and expired — are unit-testable without
/// a keyring. One message for both, because the affordance is identical: the
/// picker falls back to the ordinary browser sign-in.
fn continuable_id_token(resolved: ResolvedSession) -> Result<String, AppError> {
    match resolved {
        ResolvedSession::Live(session) | ResolvedSession::Refreshed(session) => {
            Ok(session.id_token)
        }
        ResolvedSession::None | ResolvedSession::Expired | ResolvedSession::Rejected(_) => {
            Err(AppError::Auth {
                message: "Your Nixus Cloud session is no longer valid. Please sign in again."
                    .to_string(),
                recoverable: true,
            })
        }
    }
}

/// Opens the persisted session's own cloud profile, with no browser round-trip.
///
/// Deliberately **not** a second sign-in: no PKCE attempt, no authorize URL, no
/// opener, no token exchange, and no pending attempt. It re-resolves the session
/// already in the keyring through the same `resolve_session` path
/// `get_auth_session` uses — so an expired token is refreshed exactly once, by the
/// existing grant — and hands its id token to the existing `LoginIntent::Login`
/// branch, which find-or-creates the subject's cloud-linked dataset, activates it
/// and latches the launch-picker gate.
///
/// Returns `()` on purpose: the identity is resolved from the token and consumed
/// entirely Rust-side, so neither the subject nor the dataset id ever crosses IPC.
///
/// A failed activation does **not** clear the stored session, which is the one
/// deliberate departure from the callback's `settle_callback` rollback. The
/// callback rolls back because it had just written a *new* session and a failure
/// there would leave the previous profile's data readable under the new identity;
/// here the session predates the click and nothing was opened, so signing the user
/// out over a transient local fault would be a logout the user never asked for.
#[tauri::command(rename_all = "snake_case")]
pub async fn continue_cloud_session(app: AppHandle) -> Result<(), AppError> {
    let id_token = continuable_id_token(resolve_session().await?)?;

    crate::commands::cloud_link::resolve_intent(&app, &LoginIntent::Login, &id_token).await?;

    info!("Continued the stored session; its cloud profile is now active");
    Ok(())
}

/// The durable identity key of the active account, resolved server-side so the
/// `sub` never crosses IPC as a parameter and account isolation stays an
/// invariant rather than a convention the webview could bypass.
///
/// The charset check deliberately lives in `profile_store`, not here, so there
/// is exactly one validation point regardless of caller.
pub(crate) async fn current_subject() -> Result<String, AppError> {
    subject_from_resolved(resolve_session().await?)
}

/// Split from `current_subject` so the mapping is unit-testable without a
/// keyring: every branch that decides "signed in" is pure once the session is
/// in hand.
fn subject_from_resolved(resolved: ResolvedSession) -> Result<String, AppError> {
    let session = match resolved {
        ResolvedSession::Live(session) | ResolvedSession::Refreshed(session) => session,
        ResolvedSession::None | ResolvedSession::Expired | ResolvedSession::Rejected(_) => {
            return Err(AppError::Auth {
                message: "You need to be signed in to view your profile.".to_string(),
                recoverable: true,
            })
        }
    };

    let claims = decode_id_token_claims(&session.id_token)?;

    // An empty claim is a session defect, not user input, so it reuses the
    // unreadable-session error rather than surfacing as a validation failure.
    if claims.sub.is_empty() {
        return Err(unreadable_session_error());
    }

    Ok(claims.sub)
}

/// The `scope` claim of a Cognito **access** token. Only the scope is read here:
/// identity still comes from the id token, so there is one subject source.
#[derive(Deserialize)]
struct AccessTokenClaims {
    scope: Option<String>,
}

/// Decodes an unverified JWT payload. Signature verification is deliberately
/// absent for the same reason as `decode_id_token_claims`: the token came from
/// Cognito over TLS into the OS keyring, and the server — not the desktop — is the
/// authorization decision point. This read only decides which local code path to
/// take, never whether access is granted.
fn decode_jwt_payload<T: serde::de::DeserializeOwned>(token: &str) -> Result<T, AppError> {
    let segments: Vec<&str> = token.split('.').collect();
    if segments.len() != 3 {
        return Err(unreadable_session_error());
    }

    let payload = URL_SAFE_NO_PAD
        .decode(segments[1].trim_end_matches('='))
        .map_err(|_| unreadable_session_error())?;

    serde_json::from_slice::<T>(&payload).map_err(|_| unreadable_session_error())
}

/// Cognito emits `scope` as a single space-delimited string, so an exact whole-token
/// match is required: a substring check would accept `nixus-api/ai.invoke.readonly`.
fn access_token_scopes(access_token: &str) -> Result<Vec<String>, AppError> {
    let claims: AccessTokenClaims = decode_jwt_payload(access_token)?;
    Ok(claims
        .scope
        .unwrap_or_default()
        .split_whitespace()
        .map(|scope| scope.to_string())
        .collect())
}

fn access_token_grants(access_token: &str, required_scope: &str) -> Result<bool, AppError> {
    Ok(access_token_scopes(access_token)?
        .iter()
        .any(|scope| scope == required_scope))
}

/// Outcome of resolving a call-time access token for one required scope (AD-9).
///
/// Scope-agnostic on purpose: this type carries no hosted-AI or profile semantics, so
/// the side effects either caller needs — clearing the hosted status cache, surfacing a
/// re-sign-in state on the Profile page — belong to that caller, not here.
pub(crate) enum AccessTokenAuth {
    Ready {
        access_token: String,
        subject_sub: String,
    },
    /// The token is valid but structurally lacks the required scope. Cognito's refresh
    /// grant replays the originally granted scopes and cannot add one, so this demands
    /// a full sign-in rather than a retry.
    ReauthenticationRequired,
    SignedOut,
}

/// The one call-time access-token accessor (AD-9), refreshed proactively at the
/// 120-second skew by `resolve_session`.
///
/// `required_scope` is **verified** against the granted `scope` claim and never
/// requested: every grant asks for the whole `COGNITO_SCOPES` set, so one caller can
/// never hand another a token it cannot use. Callers go through here and never touch
/// `credentials.rs`, which stays the sole keyring accessor.
pub(crate) async fn access_token(required_scope: &str) -> Result<AccessTokenAuth, AppError> {
    access_token_from_resolved(resolve_session().await?, required_scope)
}

/// Forces one refresh regardless of local expiry, for the single 401 retry each
/// caller allows. A `401` can mean the server rejected a token this device still
/// considers live, which a skew check alone cannot detect.
pub(crate) async fn refresh_access_token(
    required_scope: &str,
) -> Result<AccessTokenAuth, AppError> {
    let session = match credentials::load_cognito_session()? {
        Some(session) => session,
        None => return Ok(AccessTokenAuth::SignedOut),
    };

    let refreshed = match refresh_session(&session).await? {
        RefreshOutcome::Refreshed(refreshed) => refreshed,
        RefreshOutcome::Rejected | RefreshOutcome::Unreachable => {
            return Ok(AccessTokenAuth::SignedOut)
        }
    };

    match adopt_refreshed_session(&session, refreshed)? {
        Some(adopted) => {
            access_token_from_resolved(ResolvedSession::Refreshed(adopted), required_scope)
        }
        None => Ok(AccessTokenAuth::SignedOut),
    }
}

/// Split out so every branch is unit-testable without a keyring or network.
fn access_token_from_resolved(
    resolved: ResolvedSession,
    required_scope: &str,
) -> Result<AccessTokenAuth, AppError> {
    let session = match resolved {
        ResolvedSession::Live(session) | ResolvedSession::Refreshed(session) => session,
        ResolvedSession::None | ResolvedSession::Expired | ResolvedSession::Rejected(_) => {
            return Ok(AccessTokenAuth::SignedOut)
        }
    };

    if !access_token_grants(&session.access_token, required_scope)? {
        return Ok(AccessTokenAuth::ReauthenticationRequired);
    }

    let claims = decode_id_token_claims(&session.id_token)?;
    if claims.sub.is_empty() {
        return Err(unreadable_session_error());
    }

    Ok(AccessTokenAuth::Ready {
        access_token: session.access_token,
        subject_sub: claims.sub,
    })
}

/// Outcome of resolving a call-time **ID** token for sync (AD-7, inherited AD-10).
///
/// Separate from `AccessTokenAuth` because the two credentials differ: hosted AI presents
/// the *access* token to `apps/api-bedrock` and needs the `nixus-api/ai.invoke` scope,
/// while the identity pool consumes the *id* token and no scope applies to it. Folding
/// them together would make a missing AI scope block sync, which is wrong.
pub(crate) enum SyncIdToken {
    Ready {
        id_token: String,
        /// The `sub` claim of the same token, so the caller cannot pin an account
        /// against a `sub` read from a different (possibly older) session.
        subject_sub: String,
    },
    SignedOut,
}

/// Returns a call-time ID token, refreshed proactively at the existing 120-second
/// skew by `resolve_session`. `sync/auth.rs` goes through here and never touches the
/// sole OS-credential-store accessor itself (inherited AD-10).
pub(crate) async fn sync_id_token() -> Result<SyncIdToken, AppError> {
    sync_id_token_from_resolved(resolve_session().await?)
}

/// Split out so both branches are unit-testable without an OS credential store or a
/// network. Unlike the hosted-AI path this clears no AI cache: sync owns no state in
/// `ai/`, and clearing it here would couple two unrelated features.
fn sync_id_token_from_resolved(resolved: ResolvedSession) -> Result<SyncIdToken, AppError> {
    let session = match resolved {
        ResolvedSession::Live(session) | ResolvedSession::Refreshed(session) => session,
        ResolvedSession::None | ResolvedSession::Expired | ResolvedSession::Rejected(_) => {
            return Ok(SyncIdToken::SignedOut)
        }
    };

    let claims = decode_id_token_claims(&session.id_token)?;
    if claims.sub.is_empty() {
        return Err(unreadable_session_error());
    }

    Ok(SyncIdToken::Ready {
        id_token: session.id_token,
        subject_sub: claims.sub,
    })
}

/// Local-only by design: Cognito's `/oauth2/revoke` is deferred for v1 and
/// `COGNITO_SIGNOUT_URI` is deliberately never opened, so this performs no
/// network I/O and stays synchronous. Takes `AppHandle` rather than a
/// `State<PendingLogin>` parameter so that an unmanaged state cannot fail the
/// command *before* the keyring is cleared — clearing is the part AC 8 checks.
#[tauri::command(rename_all = "snake_case")]
pub fn sign_out(app: AppHandle) -> Result<(), AppError> {
    end_session(&app, true)
}

/// The whole of signing out, shared by the user's own click and by a session that can no longer
/// be used, so the two can never leave different things behind.
///
/// `rearm_picker` is what puts the launch picker back up; it is `false` only when the open profile
/// is a local one, which an account ending must never pull the user out of.
fn end_session(app: &AppHandle, rearm_picker: bool) -> Result<(), AppError> {
    // A sign-in that was launched but never completed leaves PKCE material in
    // memory; signing out must not leave it usable by a late callback. Reuses
    // Story 26.4's single store — there is no second one. Discarded BEFORE the
    // keyring call so a keyring fault cannot leave a usable verifier behind.
    discard_pending_attempt(app);

    // Before the keyring is cleared: the sync actor holds vended AWS credentials and an
    // open connection, and a signed-out process must keep neither (AD-7, AD-14).
    crate::commands::sync::stop(app);

    // Idempotent per Story 26.2: a missing entry is not an error.
    credentials::clear_cognito_session()?;

    // Hosted-AI status is process-local and subject-bound, so it has to go with the
    // session: a signed-out process must not keep a premium/quota answer that the
    // next user to sign in could be routed against (AD-9).
    crate::ai::hosted_state::clear();

    // Re-armed only after the keyring is provably clear, so the gate can never be
    // put back up for a session that is still usable. The active dataset itself is
    // left alone — a cloud-linked profile stays cloud-linked and simply reads as
    // signed-out (FR5) — but it is no longer authorized, so the picker has to be
    // the next thing the user sees rather than that profile's data.
    if rearm_picker {
        crate::commands::datasets::rearm_picker_gate();
    }

    info!("Sign-out completed; local session cleared (picker re-armed: {rearm_picker})");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_ui_base_url_matches_custom_domain() {
        assert_eq!(
            COGNITO_HOSTED_UI_BASE_URL,
            format!("https://{}", COGNITO_CUSTOM_DOMAIN)
        );
        assert!(!COGNITO_HOSTED_UI_BASE_URL.ends_with('/'));
    }

    #[test]
    fn redirect_uris_match_the_loopback_and_legacy_deep_link_constants() {
        assert_eq!(
            COGNITO_REDIRECT_URI,
            crate::commands::auth_listener::LOOPBACK_REDIRECT_URI
        );
        assert_eq!(LEGACY_DEEP_LINK_REDIRECT_URI, "nixus://auth/callback");
        assert_eq!(COGNITO_SIGNOUT_URI, "nixus://auth/signout");
    }

    #[test]
    fn scopes_include_openid_email_and_profile() {
        let scopes: Vec<&str> = COGNITO_SCOPES.split(' ').collect();
        assert!(scopes.contains(&"openid"));
        assert!(scopes.contains(&"email"));
        assert!(scopes.contains(&"profile"));
    }

    /// Without this scope on the grant, every hosted-AI route is rejected at the
    /// API Gateway authorizer and no refresh can repair it (AD-3).
    #[test]
    fn scopes_include_the_hosted_ai_resource_server_scope() {
        let scopes: Vec<&str> = COGNITO_SCOPES.split(' ').collect();
        assert!(scopes.contains(&HOSTED_AI_SCOPE));
        assert_eq!(HOSTED_AI_SCOPE, "nixus-api/ai.invoke");
    }

    /// Same reasoning as the hosted-AI scope one row up, for the profile API (AD-9).
    #[test]
    fn scopes_include_the_profile_resource_server_scope() {
        let scopes: Vec<&str> = COGNITO_SCOPES.split(' ').collect();
        assert!(scopes.contains(&PROFILE_SCOPE));
        assert_eq!(PROFILE_SCOPE, "nixus-api/profile");
    }

    /// Same reasoning again, for the billing API (billing AD-3). The statement the desktop
    /// gates every paid capability on is unreachable without it, and a session granted
    /// before it existed cannot acquire it through a refresh — only a fresh sign-in can.
    #[test]
    fn scopes_include_the_billing_resource_server_scope() {
        let scopes: Vec<&str> = COGNITO_SCOPES.split(' ').collect();
        assert!(scopes.contains(&BILLING_SCOPE));
        assert_eq!(BILLING_SCOPE, "nixus-api/billing");
    }

    /// Same reasoning again, for the household API (household HD-3, HD-4). The exact string is
    /// pinned here because it is not only ours: the identical literal has to exist as scope
    /// `household` on the `nixus-api` resource server, and Cognito refuses an authorize request
    /// naming a scope it does not know (`invalid_scope`) — so a typo here is a sign-in outage,
    /// not a household failure. Asserted on both the constant and the requested set, because
    /// the set is a literal and the two can drift apart.
    #[test]
    fn scopes_include_the_household_resource_server_scope() {
        let scopes: Vec<&str> = COGNITO_SCOPES.split(' ').collect();
        assert_eq!(HOUSEHOLD_SCOPE, "nixus-api/household");
        assert!(scopes.contains(&HOUSEHOLD_SCOPE));
        assert!(scopes.contains(&"nixus-api/household"));
    }

    /// Every resource-server scope travels on one grant, so no caller can be served by a
    /// token another cannot use (AD-9's "never narrows", billing AD-17's scope rollout).
    #[test]
    fn the_requested_scope_set_is_byte_exact() {
        assert_eq!(
            COGNITO_SCOPES,
            "openid email profile nixus-api/ai.invoke nixus-api/profile nixus-api/billing nixus-api/household"
        );
    }

    #[test]
    fn client_id_is_populated() {
        assert!(!COGNITO_CLIENT_ID.starts_with("REPLACE_WITH"));
        assert!(!COGNITO_CLIENT_ID.is_empty());
    }

    fn recoverable_of(error: &AppError) -> bool {
        match error {
            AppError::Auth { recoverable, .. } => *recoverable,
            other => panic!("expected AppError::Auth, got {:?}", other),
        }
    }

    fn message_of(error: &AppError) -> String {
        match error {
            AppError::Auth { message, .. } => message.clone(),
            other => panic!("expected AppError::Auth, got {:?}", other),
        }
    }

    /// `CallbackParams` has no `Debug` (it holds the authorization code), so
    /// `expect_err` is unavailable here.
    fn reject_callback(url: &str) -> AppError {
        match parse_callback(url) {
            Ok(_) => panic!("expected the callback URL to be rejected"),
            Err(error) => error,
        }
    }

    #[test]
    fn verifier_is_43_chars_and_uses_only_the_pkce_alphabet() {
        let attempt = generate_pkce(LoginIntent::Login);

        assert_eq!(attempt.code_verifier.len(), 43);
        assert!(!attempt.code_verifier.contains('='));
        assert!(!attempt.code_verifier.contains('+'));
        assert!(!attempt.code_verifier.contains('/'));
    }

    #[test]
    fn challenge_is_base64url_no_pad_sha256_of_the_verifier() {
        let attempt = generate_pkce(LoginIntent::Login);

        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(attempt.code_verifier.as_bytes()));
        assert_eq!(attempt.code_challenge, expected);
    }

    #[test]
    fn state_is_generated_independently_of_the_verifier() {
        let attempt = generate_pkce(LoginIntent::Login);

        assert_ne!(attempt.state, attempt.code_verifier);
        assert_eq!(attempt.state.len(), 43);
    }

    #[test]
    fn two_successive_generations_differ() {
        let first = generate_pkce(LoginIntent::Login);
        let second = generate_pkce(LoginIntent::Login);

        assert_ne!(first.code_verifier, second.code_verifier);
        assert_ne!(first.code_challenge, second.code_challenge);
        assert_ne!(first.state, second.state);
    }

    #[test]
    fn authorize_url_contains_every_required_param() {
        for entry in [AuthorizeEntry::SignIn, AuthorizeEntry::SignUp] {
            let url = build_authorize_url(entry, "test-challenge", "test-state");

            assert!(url.starts_with("https://auth.nixusapp.com/"), "{url}");
            assert!(url.contains("response_type=code"));
            assert!(url.contains(&format!("client_id={}", COGNITO_CLIENT_ID)));
            assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A52847%2Fcallback"));
            assert!(url.contains("scope=openid%20email%20profile"));
            assert!(url.contains("code_challenge=test-challenge"));
            assert!(url.contains("code_challenge_method=S256"));
            assert!(url.contains("state=test-state"));
        }
    }

    /// Byte-exact guard: locks the URL shape so a future edit can't silently
    /// change a param. The `redirect_uri` here requires
    /// `http://127.0.0.1:52847/callback` to be added to the Cognito app
    /// client's allowed callback URLs before a live sign-in can complete.
    #[test]
    fn authorize_url_is_byte_exact() {
        assert_eq!(
            build_authorize_url(AuthorizeEntry::SignIn, "CHALLENGE", "STATE"),
            "https://auth.nixusapp.com/oauth2/authorize\
             ?response_type=code\
             &client_id=6525109r95las7odvuesf13joj\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A52847%2Fcallback\
             &scope=openid%20email%20profile%20nixus-api%2Fai.invoke%20nixus-api%2Fprofile\
             %20nixus-api%2Fbilling%20nixus-api%2Fhousehold\
             &code_challenge=CHALLENGE\
             &code_challenge_method=S256\
             &state=STATE\
             &prompt=login"
        );
    }

    /// The signup entry's own byte-exact guard, spelled out in full rather than
    /// derived from the sign-in one: deriving it would let a rewrite of the
    /// shared parameter list change both at once and still pass.
    #[test]
    fn signup_authorize_url_is_byte_exact() {
        assert_eq!(
            build_authorize_url(AuthorizeEntry::SignUp, "CHALLENGE", "STATE"),
            "https://auth.nixusapp.com/signup\
             ?response_type=code\
             &client_id=6525109r95las7odvuesf13joj\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A52847%2Fcallback\
             &scope=openid%20email%20profile%20nixus-api%2Fai.invoke%20nixus-api%2Fprofile\
             %20nixus-api%2Fbilling%20nixus-api%2Fhousehold\
             &code_challenge=CHALLENGE\
             &code_challenge_method=S256\
             &state=STATE"
        );
    }

    /// The whole claim of the signup entry: one authorize-URL variant, not a
    /// second flow. The two URLs differ in the path segment and in nothing else,
    /// so a param that drifted onto only one of them fails here.
    #[test]
    fn the_two_entries_differ_only_in_the_path_segment() {
        let sign_in = build_authorize_url(AuthorizeEntry::SignIn, "CHALLENGE", "STATE");
        let sign_up = build_authorize_url(AuthorizeEntry::SignUp, "CHALLENGE", "STATE");

        assert_ne!(sign_in, sign_up);
        let (sign_in_path, sign_in_query) = sign_in.split_once('?').expect("has a query");
        let (sign_up_path, sign_up_query) = sign_up.split_once('?').expect("has a query");

        // Sign-in alone forces credentials; everything else is shared.
        assert_eq!(sign_in_query, format!("{sign_up_query}&prompt=login"));
        assert_eq!(sign_in_path, "https://auth.nixusapp.com/oauth2/authorize");
        assert_eq!(sign_up_path, "https://auth.nixusapp.com/signup");
    }

    /// The tag-free string literals are a cross-language contract: the webview
    /// sends them verbatim, so a `rename_all` or a renamed variant would fail
    /// the command's own deserialization rather than any test.
    #[test]
    fn the_entry_wire_shape_is_a_bare_pascal_case_string() {
        assert_eq!(
            serde_json::from_str::<AuthorizeEntry>(r#""SignIn""#).expect("SignIn parses"),
            AuthorizeEntry::SignIn
        );
        assert_eq!(
            serde_json::from_str::<AuthorizeEntry>(r#""SignUp""#).expect("SignUp parses"),
            AuthorizeEntry::SignUp
        );
        assert_eq!(
            serde_json::to_string(&AuthorizeEntry::SignIn).expect("SignIn serializes"),
            r#""SignIn""#
        );
        assert_eq!(
            serde_json::to_string(&AuthorizeEntry::SignUp).expect("SignUp serializes"),
            r#""SignUp""#
        );
    }

    #[test]
    fn entry_labels_stay_stable_for_the_log_line() {
        assert_eq!(AuthorizeEntry::SignIn.label(), "sign_in");
        assert_eq!(AuthorizeEntry::SignUp.label(), "sign_up");
    }

    #[test]
    fn authorize_url_never_emits_a_raw_space_or_a_forbidden_param() {
        for entry in [AuthorizeEntry::SignIn, AuthorizeEntry::SignUp] {
            let url = build_authorize_url(entry, "test-challenge", "test-state");

            assert!(!url.contains(' '));
            assert!(!url.contains("client_secret"));
            assert!(!url.contains("nonce"));
            assert!(!url.contains("identity_provider"));
            assert_eq!(
                url.contains("prompt=login"),
                entry == AuthorizeEntry::SignIn
            );
            assert!(!url.contains("resource"));
        }
    }

    #[test]
    fn callback_parsing_extracts_code_and_state() {
        let params =
            parse_callback("nixus://auth/callback?code=abc123&state=xyz789").expect("parses");

        assert_eq!(params.code, "abc123");
        assert_eq!(params.state.as_deref(), Some("xyz789"));
    }

    #[test]
    fn callback_parsing_percent_decodes_values() {
        let params =
            parse_callback("nixus://auth/callback?code=a%2Bb&state=c%2Fd").expect("parses");

        assert_eq!(params.code, "a+b");
        assert_eq!(params.state.as_deref(), Some("c/d"));
    }

    #[test]
    fn callback_parsing_surfaces_an_error_param() {
        let error = reject_callback(
            "nixus://auth/callback?error=invalid_request&error_description=Something%20broke",
        );

        assert!(recoverable_of(&error));
        // The Cognito-supplied description must not reach the user-facing message.
        assert!(!message_of(&error).contains("Something"));
    }

    #[test]
    fn callback_parsing_maps_a_misconfiguration_error_to_unrecoverable() {
        let error = reject_callback("nixus://auth/callback?error=unauthorized_client");

        assert!(!recoverable_of(&error));
    }

    #[test]
    fn callback_parsing_rejects_a_missing_code() {
        let error = reject_callback("nixus://auth/callback?state=xyz789");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn callback_parsing_rejects_a_url_with_no_query() {
        let error = reject_callback("nixus://auth/callback");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn state_verification_accepts_a_match() {
        assert!(verify_state("expected", Some("expected")).is_ok());
    }

    /// AC #5: a pending attempt exists but the callback's `state` does not match
    /// it. A retry cannot make a forged redirect legitimate.
    #[test]
    fn a_state_mismatch_is_unrecoverable() {
        let mismatched = verify_state("expected", Some("forged")).expect_err("rejects");
        assert!(!recoverable_of(&mismatched));

        let absent = verify_state("expected", None).expect_err("rejects");
        assert!(!recoverable_of(&absent));
    }

    /// AC #6: no pending attempt at all — the app relaunched between
    /// `start_login` and the redirect, or was cold-started by the deep link.
    /// Signing in again always fixes it, so this is the opposite of AC #5.
    #[test]
    fn an_absent_pending_attempt_is_recoverable() {
        let error = no_pending_attempt_error();

        assert!(recoverable_of(&error));
        assert!(message_of(&error).contains("sign in again"));
    }

    #[test]
    fn token_error_mapping_follows_the_recoverable_table() {
        assert!(recoverable_of(&oauth_error_to_app_error(Some(
            "invalid_grant"
        ))));
        assert!(recoverable_of(&oauth_error_to_app_error(Some(
            "invalid_request"
        ))));
        assert!(recoverable_of(&oauth_error_to_app_error(None)));
        assert!(!recoverable_of(&oauth_error_to_app_error(Some(
            "invalid_client"
        ))));
        assert!(!recoverable_of(&oauth_error_to_app_error(Some(
            "unauthorized_client"
        ))));
        assert!(!recoverable_of(&oauth_error_to_app_error(Some(
            "unsupported_grant_type"
        ))));
    }

    #[test]
    fn only_the_callback_path_is_treated_as_an_auth_callback() {
        assert!(is_auth_callback_url(
            "http://127.0.0.1:52847/callback?code=a&state=b"
        ));
        assert!(is_auth_callback_url("http://127.0.0.1:52847/callback"));
        assert!(is_auth_callback_url("http://127.0.0.1:52847/callback/"));
        // The legacy deep-link shape is still recognized (fallback path).
        assert!(is_auth_callback_url("nixus://auth/callback?code=a&state=b"));
        assert!(is_auth_callback_url("nixus://auth/callback"));
        assert!(!is_auth_callback_url(COGNITO_SIGNOUT_URI));
        assert!(!is_auth_callback_url("nixus://something/else?code=a"));
        assert!(!is_auth_callback_url("http://127.0.0.1:52847/other-path"));
    }

    fn migrate_to(source_dataset_id: &str) -> LoginIntent {
        LoginIntent::Migrate {
            source_dataset_id: source_dataset_id.to_string(),
        }
    }

    /// Drives the same composition `start_login` uses, so rewiring the start
    /// intent cannot leave these tests passing against a stale copy of it.
    /// Every caller that predates the intent invokes `start_login` with no
    /// payload at all, which Tauri delivers as `None`.
    #[test]
    fn an_omitted_intent_means_plain_login() {
        assert_eq!(begin_attempt(None).intent, LoginIntent::Login);
    }

    #[test]
    fn a_requested_intent_is_carried_verbatim() {
        assert_eq!(
            begin_attempt(Some(LoginIntent::Login)).intent,
            LoginIntent::Login
        );
        assert_eq!(
            begin_attempt(Some(migrate_to("a1b2c3"))).intent,
            migrate_to("a1b2c3")
        );
    }

    /// The intent must not disturb the OAuth material generated alongside it.
    #[test]
    fn an_attempt_carrying_a_migrate_intent_still_generates_valid_pkce() {
        let attempt = begin_attempt(Some(migrate_to("a1b2c3")));

        assert_eq!(attempt.code_verifier.len(), 43);
        assert_eq!(
            attempt.code_challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(attempt.code_verifier.as_bytes()))
        );
        assert_ne!(attempt.state, attempt.code_verifier);
    }

    /// The tag and variant literals are a cross-language contract in both
    /// directions now that the event payload carries an intent, so the wire
    /// shape is asserted rather than inferred from the derives.
    #[test]
    fn the_intent_wire_shape_is_an_internally_tagged_kind() {
        assert_eq!(
            serde_json::from_str::<LoginIntent>(r#"{"kind":"Login"}"#).expect("Login parses"),
            LoginIntent::Login
        );
        assert_eq!(
            serde_json::from_str::<LoginIntent>(
                r#"{"kind":"Migrate","source_dataset_id":"a1b2c3"}"#
            )
            .expect("Migrate parses"),
            migrate_to("a1b2c3")
        );
        assert_eq!(
            serde_json::from_str::<Option<LoginIntent>>("null").expect("null parses"),
            None
        );
        assert_eq!(
            serde_json::to_string(&LoginIntent::Login).expect("Login serializes"),
            r#"{"kind":"Login"}"#
        );
        assert_eq!(
            serde_json::to_string(&migrate_to("a1b2c3")).expect("Migrate serializes"),
            r#"{"kind":"Migrate","source_dataset_id":"a1b2c3"}"#
        );
    }

    #[test]
    fn only_the_loopback_channel_carries_the_pending_intent() {
        assert_eq!(
            resolve_callback_intent(CallbackChannel::Loopback, migrate_to("a1b2c3")),
            migrate_to("a1b2c3")
        );
        assert_eq!(
            resolve_callback_intent(CallbackChannel::Loopback, LoginIntent::Login),
            LoginIntent::Login
        );
    }

    /// A URL is attacker-supplied text, so the channel decides: every channel
    /// other than our own loopback listener degrades to plain Login even while
    /// a Migrate attempt is pending, and even when handed a loopback-shaped URL.
    #[test]
    fn every_other_channel_always_resolves_to_login() {
        for channel in [
            CallbackChannel::DeepLinkOpenUrl,
            CallbackChannel::DeepLinkColdStart,
            CallbackChannel::LegacyCommand,
        ] {
            assert_eq!(
                resolve_callback_intent(channel, migrate_to("a1b2c3")),
                LoginIntent::Login,
                "{} must resolve to Login",
                channel.label()
            );
        }
    }

    #[test]
    fn channel_labels_stay_stable_for_the_log_line() {
        assert_eq!(CallbackChannel::Loopback.label(), "loopback");
        assert_eq!(CallbackChannel::DeepLinkOpenUrl.label(), "on_open_url");
        assert_eq!(CallbackChannel::DeepLinkColdStart.label(), "cold_start");
        assert_eq!(CallbackChannel::LegacyCommand.label(), "command");
    }

    /// Mirrors `start_login`'s single-slot write followed by
    /// `complete_auth_callback`'s `take`: a second sign-in click must leave only
    /// the newest attempt, and completing it must leave no intent for a replay.
    #[test]
    fn a_superseding_attempt_replaces_the_previous_intent() {
        let pending = PendingLogin::default();
        let migrating = begin_attempt(Some(migrate_to("a1b2c3")));
        let superseding = begin_attempt(None);
        let superseding_verifier = superseding.code_verifier.clone();

        *pending.0.lock().expect("slot is unpoisoned") = Some(migrating);
        *pending.0.lock().expect("slot is unpoisoned") = Some(superseding);

        let taken = pending
            .0
            .lock()
            .expect("slot is unpoisoned")
            .take()
            .expect("an attempt is pending");

        assert_eq!(taken.code_verifier, superseding_verifier);
        assert_eq!(taken.intent, LoginIntent::Login);
        assert!(pending.0.lock().expect("slot is unpoisoned").is_none());
    }

    /// The seam the loopback listener's timeout branch calls, exercised directly
    /// so the 5-minute window does not have to elapse: nothing of the attempt —
    /// verifier, CSRF state, or intent — may survive it.
    #[test]
    fn discarding_an_attempt_clears_the_whole_slot() {
        let pending = PendingLogin::default();
        *pending.0.lock().expect("slot is unpoisoned") =
            Some(begin_attempt(Some(migrate_to("a1b2c3"))));

        discard_attempt_in(&pending.0);

        assert!(pending.0.lock().expect("slot is unpoisoned").is_none());
    }

    #[test]
    fn discarding_an_empty_slot_is_a_no_op() {
        let pending = PendingLogin::default();

        discard_attempt_in(&pending.0);

        assert!(pending.0.lock().expect("slot is unpoisoned").is_none());
    }

    #[test]
    fn error_codes_are_bounded_and_stripped_of_log_forging_characters() {
        assert_eq!(sanitize_error_code("invalid_grant"), "invalid_grant");
        assert_eq!(
            sanitize_error_code("bad\ninjected INFO line"),
            "badinjectedINFOline"
        );
        assert_eq!(sanitize_error_code(&"x".repeat(200)).len(), 40);
    }

    fn id_token_with_payload(payload: &str) -> String {
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","kid":"test"}"#),
            URL_SAFE_NO_PAD.encode(payload),
            "c2lnbmF0dXJl"
        )
    }

    fn sample_session() -> CognitoSession {
        CognitoSession {
            access_token: "previous-access".to_string(),
            id_token: "previous-id".to_string(),
            refresh_token: "previous-refresh".to_string(),
            expires_at: 1_000,
        }
    }

    fn email_of(state: &AuthState) -> String {
        match state {
            AuthState::LoggedIn { email, .. } => email.clone(),
            other => panic!("expected LoggedIn, got {:?}", other),
        }
    }

    fn name_of(state: &AuthState) -> Option<String> {
        match state {
            AuthState::LoggedIn { name, .. } => name.clone(),
            other => panic!("expected LoggedIn, got {:?}", other),
        }
    }

    /// A live session must have more than the 120-second refresh skew left. The
    /// assertion is expressed relative to `SESSION_EXPIRY_SKEW_SECS` so a future
    /// change to the skew cannot leave this test asserting the old behaviour.
    #[test]
    fn a_session_is_live_while_now_is_before_expires_at() {
        let expires_at = 1_700_000_000;
        assert!(!is_session_expired(
            expires_at,
            expires_at - SESSION_EXPIRY_SKEW_SECS - 1
        ));
    }

    /// AD-10's deliberate change from the original zero-skew check: a token inside
    /// the skew window is treated as already expired, so it is refreshed before a
    /// hosted-AI call rather than being rejected mid-request by API Gateway.
    #[test]
    fn a_session_inside_the_refresh_skew_is_treated_as_expired() {
        let expires_at = 1_700_000_000;

        assert_eq!(SESSION_EXPIRY_SKEW_SECS, 120);
        assert!(
            is_session_expired(expires_at, expires_at - SESSION_EXPIRY_SKEW_SECS),
            "exactly at the skew boundary counts as expired"
        );
        assert!(
            is_session_expired(expires_at, expires_at - SESSION_EXPIRY_SKEW_SECS + 1),
            "inside the skew window counts as expired"
        );
        assert!(
            !is_session_expired(expires_at, expires_at - SESSION_EXPIRY_SKEW_SECS - 1),
            "just outside the skew window is still live"
        );
    }

    /// The boundary itself counts as expired, and so does everything after it.
    #[test]
    fn expiry_is_inclusive_at_the_boundary() {
        assert!(is_session_expired(1_700_000_000, 1_700_000_000));
        assert!(is_session_expired(1_700_000_000, 1_700_000_001));
    }

    fn access_token_with_scope(scope: &str) -> String {
        id_token_with_payload(&format!(
            r#"{{"sub":"abc-123","token_use":"access","scope":"{}"}}"#,
            scope
        ))
    }

    fn hosted_session(access_scope: &str) -> CognitoSession {
        CognitoSession {
            access_token: access_token_with_scope(access_scope),
            id_token: id_token_with_payload(
                r#"{"sub":"abc-123","email":"user@example.com","token_use":"id"}"#,
            ),
            refresh_token: "refresh".to_string(),
            expires_at: 1_700_000_000,
        }
    }

    #[test]
    fn access_token_scopes_split_the_space_delimited_claim() {
        let scopes =
            access_token_scopes(&access_token_with_scope("openid email nixus-api/ai.invoke"))
                .unwrap();
        assert_eq!(scopes, vec!["openid", "email", "nixus-api/ai.invoke"]);
    }

    #[test]
    fn a_missing_scope_claim_yields_no_scopes_rather_than_an_error() {
        let token = id_token_with_payload(r#"{"sub":"abc-123","token_use":"access"}"#);
        assert_eq!(access_token_scopes(&token).unwrap(), Vec::<String>::new());
        assert!(!access_token_grants(&token, HOSTED_AI_SCOPE).unwrap());
        assert!(!access_token_grants(&token, PROFILE_SCOPE).unwrap());
    }

    #[test]
    fn scope_detection_requires_a_whole_token_match() {
        assert!(access_token_grants(
            &access_token_with_scope("nixus-api/ai.invoke"),
            HOSTED_AI_SCOPE
        )
        .unwrap());
        assert!(access_token_grants(
            &access_token_with_scope("openid nixus-api/ai.invoke profile"),
            HOSTED_AI_SCOPE
        )
        .unwrap());

        // A prefix match would wrongly accept a differently-scoped grant.
        assert!(!access_token_grants(
            &access_token_with_scope("nixus-api/ai.invoke.readonly"),
            HOSTED_AI_SCOPE
        )
        .unwrap());
        assert!(
            !access_token_grants(&access_token_with_scope("nixus-api/ai"), HOSTED_AI_SCOPE)
                .unwrap()
        );
        assert!(!access_token_grants(&access_token_with_scope("openid"), HOSTED_AI_SCOPE).unwrap());

        assert!(access_token_grants(
            &access_token_with_scope("openid nixus-api/profile"),
            PROFILE_SCOPE
        )
        .unwrap());
        assert!(!access_token_grants(
            &access_token_with_scope("nixus-api/profile.readonly"),
            PROFILE_SCOPE
        )
        .unwrap());
    }

    #[test]
    fn a_malformed_access_token_is_an_unreadable_session() {
        assert!(access_token_scopes("not-a-jwt").is_err());
        assert!(access_token_scopes("a.b").is_err());
    }

    #[test]
    fn a_scoped_live_session_yields_a_call_time_token_and_subject() {
        let _guard = credentials::test_keyring_guard();

        let resolved = ResolvedSession::Live(hosted_session("openid nixus-api/ai.invoke"));
        match access_token_from_resolved(resolved, HOSTED_AI_SCOPE).unwrap() {
            AccessTokenAuth::Ready {
                access_token,
                subject_sub,
            } => {
                assert_eq!(subject_sub, "abc-123");
                assert!(!access_token.is_empty());
            }
            _ => panic!("expected Ready"),
        }
    }

    #[test]
    fn a_refreshed_session_is_equally_usable() {
        let _guard = credentials::test_keyring_guard();

        let resolved = ResolvedSession::Refreshed(hosted_session("nixus-api/ai.invoke"));
        assert!(matches!(
            access_token_from_resolved(resolved, HOSTED_AI_SCOPE).unwrap(),
            AccessTokenAuth::Ready { .. }
        ));
    }

    /// A legacy session predating the scope must demand a full sign-in, because a
    /// refresh grant cannot add a scope that was never issued (AD-3).
    #[test]
    fn a_session_without_the_hosted_scope_requires_reauthentication() {
        let _guard = credentials::test_keyring_guard();

        let resolved = ResolvedSession::Live(hosted_session("openid email profile"));
        assert!(matches!(
            access_token_from_resolved(resolved, HOSTED_AI_SCOPE).unwrap(),
            AccessTokenAuth::ReauthenticationRequired
        ));
    }

    /// The pre-upgrade cohort (C1/C5): a grant issued before `nixus-api/profile` existed
    /// serves hosted AI exactly as before and refuses only the profile scope. One accessor
    /// must not let one caller's missing scope become the other caller's failure.
    #[test]
    fn a_missing_scope_is_refused_per_caller_and_not_for_the_whole_session() {
        let _guard = credentials::test_keyring_guard();

        let session = hosted_session("openid email profile nixus-api/ai.invoke");

        assert!(matches!(
            access_token_from_resolved(ResolvedSession::Live(session.clone()), PROFILE_SCOPE)
                .unwrap(),
            AccessTokenAuth::ReauthenticationRequired
        ));
        assert!(matches!(
            access_token_from_resolved(ResolvedSession::Live(session), HOSTED_AI_SCOPE).unwrap(),
            AccessTokenAuth::Ready { .. }
        ));
    }

    /// The regression: a session granted before `nixus-api/billing` existed looked healthy
    /// (`LoggedIn`) while every paid feature silently failed, and only signing out and in fixed it.
    #[test]
    fn a_session_granted_before_any_required_scope_existed_is_reported_as_stale() {
        let full = "openid email profile nixus-api/ai.invoke nixus-api/profile nixus-api/billing";
        assert!(!session_lacks_required_scope(&hosted_session(full)));

        for missing in [HOSTED_AI_SCOPE, PROFILE_SCOPE, BILLING_SCOPE] {
            let granted = full
                .split(' ')
                .filter(|scope| *scope != missing)
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                session_lacks_required_scope(&hosted_session(&granted)),
                "a session without {missing} must be reported as stale"
            );
        }
    }

    /// An unreadable token is a different fault with its own handling where the token is used,
    /// so it must not be relabelled as a stale session and push the user through a sign-in.
    #[test]
    fn an_unreadable_access_token_is_not_reported_as_a_stale_session() {
        let mut session = hosted_session("openid");
        session.access_token = "not-a-jwt".to_string();
        assert!(!session_lacks_required_scope(&session));
    }

    /// Every scope the app verifies somewhere must be one it asks for, or the check above could
    /// demand a sign-in that can never produce it.
    #[test]
    fn the_required_scopes_are_all_requested_on_every_grant() {
        let requested: Vec<&str> = COGNITO_SCOPES.split(' ').collect();
        for required in REQUIRED_RESOURCE_SCOPES {
            assert!(requested.contains(&required));
        }
    }

    /// The household scope is requested but deliberately NOT required: every session issued
    /// before it existed lacks it, so requiring it here would report all of them as stale and
    /// push every user through a sign-in for a feature they may never use. The household call
    /// sites classify its absence themselves (Story 36.3).
    #[test]
    fn a_session_without_the_household_scope_is_not_reported_as_stale() {
        assert!(!REQUIRED_RESOURCE_SCOPES.contains(&HOUSEHOLD_SCOPE));

        let session = hosted_session(
            "openid email profile nixus-api/ai.invoke nixus-api/profile nixus-api/billing",
        );
        assert!(!session_lacks_required_scope(&session));
    }

    /// The accessor is scope-agnostic: a profile-scope refusal must not take the hosted
    /// path's subject-bound premium/quota answer with it (AD-9). The hosted adapter owns
    /// that clearing, and `ai::hosted_bedrock` tests it.
    #[test]
    fn a_profile_scope_refusal_leaves_the_hosted_status_cache_alone() {
        let _guard = credentials::test_keyring_guard();

        crate::ai::hosted_state::store(
            "abc-123",
            crate::ai::hosted_state::HostedAiStatus {
                premium: true,
                monthly_request_limit: 100,
                charged_count: 0,
                period: "2026-08".to_string(),
            },
        );

        let session = hosted_session("openid email profile nixus-api/ai.invoke");
        access_token_from_resolved(ResolvedSession::Live(session), PROFILE_SCOPE).unwrap();

        assert!(crate::ai::hosted_state::get_fresh("abc-123").is_some());
        crate::ai::hosted_state::clear();
    }

    #[test]
    fn no_session_and_an_expired_session_both_read_as_signed_out() {
        let _guard = credentials::test_keyring_guard();

        assert!(matches!(
            access_token_from_resolved(ResolvedSession::None, HOSTED_AI_SCOPE).unwrap(),
            AccessTokenAuth::SignedOut
        ));
        assert!(matches!(
            access_token_from_resolved(ResolvedSession::Expired, PROFILE_SCOPE).unwrap(),
            AccessTokenAuth::SignedOut
        ));
    }

    #[test]
    fn claims_decode_from_an_unpadded_base64url_payload() {
        let token = id_token_with_payload(
            r#"{"sub":"abc-123","email":"user@example.com","name":"Nick","token_use":"id"}"#,
        );

        let claims = decode_id_token_claims(&token).expect("decodes");

        assert_eq!(claims.email.as_deref(), Some("user@example.com"));
        assert_eq!(claims.name.as_deref(), Some("Nick"));
        assert_eq!(claims.sub, "abc-123");
    }

    /// Real Cognito payloads are unpadded, but padding must not be assumed absent.
    #[test]
    fn claims_decode_from_a_padded_base64url_payload() {
        let payload = r#"{"sub":"abc-123","email":"user@example.com"}"#;
        let token = format!(
            "header.{}.signature",
            base64::engine::general_purpose::URL_SAFE.encode(payload)
        );

        let claims = decode_id_token_claims(&token).expect("decodes");

        assert_eq!(claims.email.as_deref(), Some("user@example.com"));
    }

    /// The `-` and `_` characters only base64url produces must survive decoding.
    #[test]
    fn claims_decode_a_payload_containing_base64url_specific_characters() {
        let payload = r#"{"sub":"a?b>c","email":"user@example.com"}"#;
        let encoded = URL_SAFE_NO_PAD.encode(payload);
        assert!(encoded.contains('-') || encoded.contains('_'));

        let claims =
            decode_id_token_claims(&format!("header.{}.signature", encoded)).expect("decodes");

        assert_eq!(claims.sub, "a?b>c");
    }

    #[test]
    fn a_two_segment_token_is_rejected_as_recoverable() {
        let error = decode_id_token_claims("header.payload").expect_err("rejects");

        assert!(recoverable_of(&error));
        assert!(message_of(&error).contains("sign in again"));
    }

    #[test]
    fn a_four_segment_token_is_rejected() {
        let error = decode_id_token_claims("a.b.c.d").expect_err("rejects");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn a_non_base64url_payload_is_rejected() {
        let error = decode_id_token_claims("header.not base64!.signature").expect_err("rejects");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn a_payload_that_decodes_but_is_not_json_is_rejected() {
        let error =
            decode_id_token_claims(&id_token_with_payload("not json at all")).expect_err("rejects");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn a_json_payload_without_sub_is_rejected() {
        let error = decode_id_token_claims(&id_token_with_payload(r#"{"email":"u@example.com"}"#))
            .expect_err("rejects");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn logged_in_state_carries_the_email_and_name_claims() {
        let token =
            id_token_with_payload(r#"{"sub":"abc","email":"user@example.com","name":"Nick"}"#);

        let state = logged_in_from_id_token(&token).expect("resolves");

        assert_eq!(email_of(&state), "user@example.com");
        assert_eq!(name_of(&state).as_deref(), Some("Nick"));
    }

    /// This pool's only required attribute is `email`, so an email/password user
    /// legitimately has no `name`. Story 27.3 then falls back to email-only.
    #[test]
    fn an_absent_name_claim_degrades_to_none() {
        let token = id_token_with_payload(r#"{"sub":"abc","email":"user@example.com"}"#);

        let state = logged_in_from_id_token(&token).expect("resolves");

        assert_eq!(name_of(&state), None);
    }

    #[test]
    fn an_empty_name_claim_degrades_to_none_rather_than_a_blank_string() {
        let token = id_token_with_payload(r#"{"sub":"abc","email":"user@example.com","name":""}"#);

        let state = logged_in_from_id_token(&token).expect("resolves");

        assert_eq!(name_of(&state), None);
    }

    #[test]
    fn a_missing_email_claim_is_a_recoverable_error() {
        let token = id_token_with_payload(r#"{"sub":"abc","name":"Nick"}"#);

        let error = logged_in_from_id_token(&token).expect_err("rejects");

        assert!(recoverable_of(&error));
    }

    #[test]
    fn an_empty_email_claim_is_a_recoverable_error() {
        let token = id_token_with_payload(r#"{"sub":"abc","email":""}"#);

        let error = logged_in_from_id_token(&token).expect_err("rejects");

        assert!(recoverable_of(&error));
    }

    /// `CloudIdentity` has no `Debug` — it holds the Cognito subject — so `expect_err`
    /// is unavailable here, exactly as for `CallbackParams` above.
    fn reject_identity(id_token: &str) -> AppError {
        match cloud_identity(id_token) {
            Ok(_) => panic!("expected the id_token to be rejected"),
            Err(error) => error,
        }
    }

    #[test]
    fn cloud_identity_reads_the_sub_and_email_claims() {
        let token =
            id_token_with_payload(r#"{"sub":"a1b2c3","email":"user@example.com","name":"Nick"}"#);

        let identity = cloud_identity(&token).expect("resolves");

        assert_eq!(identity.sub, "a1b2c3");
        assert_eq!(identity.email, "user@example.com");
    }

    #[test]
    fn cloud_identity_rejects_an_empty_sub_claim() {
        let error = reject_identity(&id_token_with_payload(
            r#"{"sub":"","email":"user@example.com"}"#,
        ));

        assert!(recoverable_of(&error));
    }

    /// The label a cloud-linked dataset takes comes from `email`, so an absent or
    /// blank one must abort the branch rather than name a profile after nothing.
    #[test]
    fn cloud_identity_rejects_a_missing_or_blank_email_claim() {
        for payload in [r#"{"sub":"a1b2c3"}"#, r#"{"sub":"a1b2c3","email":""}"#] {
            let error = reject_identity(&id_token_with_payload(payload));
            assert!(recoverable_of(&error), "{payload} must be rejected");
        }
    }

    /// The failure message crosses IPC and lands in a toast, so a variant that can
    /// carry a filesystem path must never be the thing the user is shown.
    #[test]
    fn a_file_failure_is_reported_generically_rather_than_by_its_own_message() {
        let message = cloud_link_failure_message(&AppError::File {
            message: "Failed to copy /Users/someone/Library/nixus/datasets/abc/nixus.db"
                .to_string(),
        });

        assert!(!message.contains('/'));
        assert!(!message.contains("nixus.db"));
        assert_eq!(message, CLOUD_LINK_GENERIC_FAILURE);
    }

    /// Every variant that cannot carry user-facing copy degrades to the one generic
    /// message, and that message never claims the user is signed in — the callback
    /// rolls the session back, so there is no account left to point them at.
    #[test]
    fn every_non_user_facing_variant_degrades_to_the_rollback_consistent_copy() {
        for error in [
            AppError::File {
                message: "disk full".to_string(),
            },
            AppError::Database {
                message: "no such table: expenses".to_string(),
            },
            AppError::NotConfigured,
            AppError::Unavailable,
        ] {
            assert_eq!(
                cloud_link_failure_message(&error),
                CLOUD_LINK_GENERIC_FAILURE
            );
        }

        assert!(!CLOUD_LINK_GENERIC_FAILURE.contains("You are signed in"));
    }

    #[test]
    fn a_validation_or_auth_failure_passes_its_own_message_through_verbatim() {
        assert_eq!(
            cloud_link_failure_message(&AppError::Validation {
                message: "The profile you started migrating is no longer open. Please try again."
                    .to_string(),
                field: Some("source_dataset_id".to_string()),
            }),
            "The profile you started migrating is no longer open. Please try again."
        );
        assert_eq!(
            cloud_link_failure_message(&AppError::Auth {
                message:
                    "Could not reach the sign-in service. Check your connection and try again."
                        .to_string(),
                recoverable: true,
            }),
            "Could not reach the sign-in service. Check your connection and try again."
        );
    }

    /// Records the callback tail's effects in the order they actually happen, which
    /// is the only thing the ordering invariant can be asserted against.
    fn settled_effects(
        activation: Result<(), AppError>,
    ) -> (Result<(), AppError>, Vec<&'static str>) {
        let effects = Mutex::new(Vec::<&'static str>::new());
        let log = |effect: &'static str| {
            effects
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(effect);
        };

        let outcome = tauri::async_runtime::block_on(settle_callback(
            async {
                log("activate");
                activation
            },
            || log("roll_back"),
            || log("signal_success"),
        ));

        (
            outcome,
            effects.into_inner().unwrap_or_else(|e| e.into_inner()),
        )
    }

    /// The success half of the invariant: the sign-in is announced only once the
    /// dataset it landed on is active, so `signal_success` may never precede
    /// activation and no rollback may run on a healthy login.
    #[test]
    fn a_successful_activation_signals_success_only_after_activating() {
        let (outcome, effects) = settled_effects(Ok(()));

        assert!(outcome.is_ok(), "got {outcome:?}");
        assert_eq!(effects, vec!["activate", "signal_success"]);
    }

    /// The failure half, and the regression this exists for: emitting
    /// `auth:callback-received` before activation succeeded is what let the previous
    /// profile's data be shown under the newly signed-in identity.
    #[test]
    fn a_failed_activation_rolls_back_signals_nothing_and_reports_its_own_error() {
        let (outcome, effects) = settled_effects(Err(AppError::Validation {
            message: "The profile you started migrating is no longer open. Please try again."
                .to_string(),
            field: Some("source_dataset_id".to_string()),
        }));

        // The activation's own error, not one invented by the rollback: the caller
        // turns this into the user-facing copy.
        match outcome {
            Err(AppError::Validation { field, .. }) => {
                assert_eq!(field.as_deref(), Some("source_dataset_id"))
            }
            other => panic!("expected the activation error to propagate, got {other:?}"),
        }

        // Rollback ran, strictly after activation, and success was never signalled.
        assert_eq!(effects, vec!["activate", "roll_back"]);
        assert!(!effects.contains(&"signal_success"));
    }

    /// Every stage upstream of the branch fails as `AppError::Auth`, so the
    /// consolidated top-level emission carries their own copy, not the fallback.
    #[test]
    fn a_pre_session_oauth_failure_reports_its_own_recoverable_copy() {
        let message = cloud_link_failure_message(&oauth_error_to_app_error(Some("invalid_grant")));

        assert_eq!(
            message,
            "Your sign-in link expired or was already used. Please sign in again."
        );
    }

    #[test]
    fn a_database_failure_is_reported_generically() {
        let message = cloud_link_failure_message(&AppError::Database {
            message: "no such table: expenses".to_string(),
        });

        assert!(!message.contains("expenses"));
    }

    /// Rotation is disabled on this pool, so the live response omits
    /// `refresh_token`. Dropping it would brick every later refresh.
    #[test]
    fn refresh_without_rotation_preserves_previous_refresh_token() {
        let merged = merge_refreshed_session(
            &sample_session(),
            TokenRefreshResponse {
                access_token: "new-access".to_string(),
                id_token: "new-id".to_string(),
                refresh_token: None,
                expires_in: 3_600,
            },
            5_000,
        );

        assert_eq!(merged.refresh_token, "previous-refresh");
        assert!(!merged.refresh_token.is_empty());
        assert_eq!(merged.access_token, "new-access");
        assert_eq!(merged.id_token, "new-id");
    }

    #[test]
    fn refresh_with_rotation_adopts_the_rotated_refresh_token() {
        let merged = merge_refreshed_session(
            &sample_session(),
            TokenRefreshResponse {
                access_token: "new-access".to_string(),
                id_token: "new-id".to_string(),
                refresh_token: Some("rotated-refresh".to_string()),
                expires_in: 3_600,
            },
            5_000,
        );

        assert_eq!(merged.refresh_token, "rotated-refresh");
    }

    #[test]
    fn an_empty_rotated_refresh_token_falls_back_to_the_previous_one() {
        let merged = merge_refreshed_session(
            &sample_session(),
            TokenRefreshResponse {
                access_token: "new-access".to_string(),
                id_token: "new-id".to_string(),
                refresh_token: Some(String::new()),
                expires_in: 3_600,
            },
            5_000,
        );

        assert_eq!(merged.refresh_token, "previous-refresh");
    }

    #[test]
    fn refreshed_expiry_is_now_plus_expires_in() {
        let merged = merge_refreshed_session(
            &sample_session(),
            TokenRefreshResponse {
                access_token: "new-access".to_string(),
                id_token: "new-id".to_string(),
                refresh_token: None,
                expires_in: 3_600,
            },
            5_000,
        );

        assert_eq!(merged.expires_at, 8_600);
        assert!(!is_session_expired(merged.expires_at, 5_000));
    }

    /// Drift guard on the live-verified refresh body: a public PKCE client sends
    /// no client secret, and a refresh grant carries no `redirect_uri` and no
    /// `code_verifier`.
    #[test]
    fn the_refresh_form_carries_only_the_three_required_fields() {
        let form = refresh_form("stored-refresh-token");

        assert_eq!(
            form,
            [
                ("grant_type", "refresh_token"),
                ("client_id", "6525109r95las7odvuesf13joj"),
                ("refresh_token", "stored-refresh-token"),
            ]
        );
        assert!(!form.iter().any(|(name, _)| *name == "client_secret"));
        assert!(!form.iter().any(|(name, _)| *name == "redirect_uri"));
        assert!(!form.iter().any(|(name, _)| *name == "code_verifier"));
    }

    /// The endpoint verified live against the pool: it returned
    /// `400 {"error":"invalid_grant"}` for a bogus refresh token.
    #[test]
    fn the_refresh_endpoint_is_the_hosted_ui_token_endpoint() {
        assert_eq!(
            format!("{}/oauth2/token", COGNITO_HOSTED_UI_BASE_URL),
            "https://auth.nixusapp.com/oauth2/token"
        );
    }

    /// With no override set — which is always the case in a release build, where the
    /// override branch does not exist at all — the accessor is the constant.
    #[test]
    fn the_token_endpoint_defaults_to_the_hosted_ui_constant() {
        let _guard = credentials::test_keyring_guard();
        let previous = std::env::var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL").ok();
        std::env::remove_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL");

        let resolved = token_endpoint();

        if let Some(value) = previous {
            std::env::set_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL", value);
        }

        assert_eq!(resolved, "https://auth.nixusapp.com/oauth2/token");
    }

    /// AD-9's never-narrow rule, as a pure check: the comparison is on the granted
    /// scope *set*, so reordering or widening is fine and dropping one is not.
    #[test]
    fn narrowing_is_detected_by_set_inclusion_rather_than_by_equality() {
        let full = access_token_with_scope("openid email nixus-api/ai.invoke nixus-api/profile");

        assert!(!narrows_granted_scopes(
            &full,
            &access_token_with_scope("nixus-api/profile nixus-api/ai.invoke openid email")
        ));
        assert!(!narrows_granted_scopes(
            &full,
            &access_token_with_scope("openid email profile nixus-api/ai.invoke nixus-api/profile")
        ));
        assert!(narrows_granted_scopes(
            &full,
            &access_token_with_scope("openid email nixus-api/profile")
        ));
        assert!(narrows_granted_scopes(
            &full,
            &access_token_with_scope("openid email nixus-api/ai.invoke")
        ));
    }

    /// An unreadable refreshed token narrows everything, so it is refused; an unreadable
    /// stored one leaves no grant to protect, so it does not block its own replacement.
    #[test]
    fn an_unreadable_token_narrows_only_in_the_direction_that_is_safe() {
        let full = access_token_with_scope("openid nixus-api/ai.invoke");

        assert!(narrows_granted_scopes(&full, "not-a-jwt"));
        assert!(!narrows_granted_scopes("not-a-jwt", &full));
    }

    /// GATE (AD-15, C5): a refreshed session may never replace the stored one with a
    /// narrower grant. The stored entry is left byte-identical so a later, correct
    /// refresh still works, and the outcome reads as "the refresh did not complete".
    #[test]
    fn a_narrower_refreshed_session_is_never_stored() {
        let _guard = credentials::test_keyring_guard();
        let _ = credentials::clear_cognito_session();

        let stored = hosted_session("openid email nixus-api/ai.invoke nixus-api/profile");
        credentials::store_cognito_session(&stored).expect("seeded");

        let narrowed = CognitoSession {
            access_token: access_token_with_scope("openid email nixus-api/profile"),
            ..stored.clone()
        };

        let adopted = adopt_refreshed_session(&stored, narrowed).expect("no local fault");

        assert!(adopted.is_none(), "a narrowed grant must not be adopted");
        let kept = credentials::load_cognito_session()
            .expect("readable")
            .expect("still present");
        assert_eq!(kept.access_token, stored.access_token);
        assert!(access_token_grants(&kept.access_token, HOSTED_AI_SCOPE).unwrap());
    }

    /// The same path's positive arm: a refresh that keeps the grant is stored in place.
    #[test]
    fn a_refresh_that_preserves_the_grant_is_stored_in_place() {
        let _guard = credentials::test_keyring_guard();
        let _ = credentials::clear_cognito_session();

        let stored = hosted_session("openid email nixus-api/ai.invoke nixus-api/profile");
        credentials::store_cognito_session(&stored).expect("seeded");

        let refreshed = CognitoSession {
            access_token: access_token_with_scope(
                "openid email nixus-api/ai.invoke nixus-api/profile",
            ),
            expires_at: stored.expires_at + 3600,
            ..stored.clone()
        };

        let adopted = adopt_refreshed_session(&stored, refreshed).expect("no local fault");

        assert!(adopted.is_some());
        let kept = credentials::load_cognito_session()
            .expect("readable")
            .expect("still present");
        assert_eq!(kept.expires_at, stored.expires_at + 3600);
        assert!(access_token_grants(&kept.access_token, HOSTED_AI_SCOPE).unwrap());
        assert!(access_token_grants(&kept.access_token, PROFILE_SCOPE).unwrap());
    }

    /// Answers exactly one `POST /oauth2/token` with `body`, then stops. Returns the base
    /// URL `token_endpoint`'s test override consumes, so the refresh grant this drives is
    /// the real one — `refresh_session`, `reqwest`, status handling and all.
    fn spawn_token_stub_with_status(status: u16, body: String) -> String {
        let server =
            std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").expect("stub binds"));
        let base = format!(
            "http://127.0.0.1:{}",
            server.server_addr().to_ip().expect("ip addr").port()
        );

        let thread_server = std::sync::Arc::clone(&server);
        std::thread::spawn(move || {
            if let Ok(request) = thread_server.recv() {
                let header =
                    tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                        .expect("header");
                let _ = request.respond(
                    tiny_http::Response::from_string(body)
                        .with_status_code(status)
                        .with_header(header),
                );
            }
        });

        base
    }

    fn with_token_stub<T>(body: String, run: impl FnOnce() -> T) -> T {
        with_token_stub_status(200, body, run)
    }

    fn with_token_stub_status<T>(status: u16, body: String, run: impl FnOnce() -> T) -> T {
        let previous = std::env::var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL").ok();
        std::env::set_var(
            "NIXUS_TEST_COGNITO_TOKEN_BASE_URL",
            spawn_token_stub_with_status(status, body),
        );

        let outcome = run();

        match previous {
            Some(value) => std::env::set_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL", value),
            None => std::env::remove_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL"),
        }

        outcome
    }

    /// GATE (AD-15): "after a profile refresh, the stored session still carries
    /// `ai.invoke`".
    ///
    /// Drives the whole accessor — expired stored session, real refresh grant against a
    /// local stub, keyring write — with `nixus-api/profile` as the required scope, which is
    /// the exact sequence C5 says silently breaks hosted AI for every premium user.
    #[test]
    fn a_profile_scope_refresh_keeps_the_stored_session_usable_for_hosted_ai() {
        let _guard = credentials::test_keyring_guard();
        let _ = credentials::clear_cognito_session();

        let full_scopes = "openid email profile nixus-api/ai.invoke nixus-api/profile";
        credentials::store_cognito_session(&CognitoSession {
            // Already past the skew, so the accessor must refresh rather than serve it.
            expires_at: Utc::now().timestamp() - 10,
            ..hosted_session(full_scopes)
        })
        .expect("seeded");

        let body = serde_json::json!({
            "access_token": access_token_with_scope(full_scopes),
            "id_token": id_token_with_payload(
                r#"{"sub":"abc-123","email":"user@example.com","token_use":"id"}"#,
            ),
            "expires_in": 3600,
        })
        .to_string();

        let resolved = with_token_stub(body, || {
            tauri::async_runtime::block_on(access_token(PROFILE_SCOPE))
        })
        .expect("no local fault");

        assert!(
            matches!(resolved, AccessTokenAuth::Ready { .. }),
            "the refreshed grant carries the profile scope"
        );

        let stored = credentials::load_cognito_session()
            .expect("readable")
            .expect("present");
        assert!(
            access_token_grants(&stored.access_token, HOSTED_AI_SCOPE).unwrap(),
            "the profile refresh must not cost the session its ai.invoke scope"
        );
        assert!(access_token_grants(&stored.access_token, PROFILE_SCOPE).unwrap());
    }

    /// The hostile half of the same gate: a server that answers the refresh with a
    /// narrowed grant leaves the stored session — and hosted AI — untouched.
    #[test]
    fn a_refresh_answered_with_a_narrowed_grant_leaves_hosted_ai_alone() {
        let _guard = credentials::test_keyring_guard();
        let _ = credentials::clear_cognito_session();

        let seeded = CognitoSession {
            expires_at: Utc::now().timestamp() - 10,
            ..hosted_session("openid email profile nixus-api/ai.invoke nixus-api/profile")
        };
        credentials::store_cognito_session(&seeded).expect("seeded");

        let body = serde_json::json!({
            "access_token": access_token_with_scope("openid email profile nixus-api/profile"),
            "id_token": id_token_with_payload(
                r#"{"sub":"abc-123","email":"user@example.com","token_use":"id"}"#,
            ),
            "expires_in": 3600,
        })
        .to_string();

        let resolved = with_token_stub(body, || {
            tauri::async_runtime::block_on(access_token(PROFILE_SCOPE))
        })
        .expect("no local fault");

        assert!(
            matches!(resolved, AccessTokenAuth::SignedOut),
            "a refusal to adopt reads as a refresh that did not complete"
        );

        let stored = credentials::load_cognito_session()
            .expect("readable")
            .expect("present");
        assert_eq!(stored.access_token, seeded.access_token);
        assert!(access_token_grants(&stored.access_token, HOSTED_AI_SCOPE).unwrap());
    }

    fn expired_full_session() -> CognitoSession {
        CognitoSession {
            expires_at: Utc::now().timestamp() - 10,
            ..hosted_session(
                "openid email profile nixus-api/ai.invoke nixus-api/profile nixus-api/billing",
            )
        }
    }

    /// The one answer that proves a session is finished: Cognito says the refresh token itself is
    /// expired or revoked. Reported distinctly so the app can sign the user out instead of
    /// leaving a dead login on screen.
    #[test]
    fn a_rejected_refresh_token_is_reported_as_rejected() {
        let _guard = credentials::test_keyring_guard();
        let outcome =
            with_token_stub_status(400, r#"{"error":"invalid_grant"}"#.to_string(), || {
                tauri::async_runtime::block_on(refresh_session(&expired_full_session()))
            })
            .expect("no local fault");

        assert!(matches!(outcome, RefreshOutcome::Rejected));
    }

    /// Everything else that fails to complete may succeed on a later launch, so none of it may
    /// end a session: an offline launch, a Cognito outage and a malformed answer all qualify.
    #[test]
    fn a_refresh_that_merely_failed_to_complete_is_never_reported_as_rejected() {
        let _guard = credentials::test_keyring_guard();
        for (status, body) in [
            (503, r#"{"error":"server_error"}"#),
            (500, "not json"),
            (400, r#"{"error":"invalid_request"}"#),
            (400, "not json"),
            (200, "not json"),
        ] {
            let outcome = with_token_stub_status(status, body.to_string(), || {
                tauri::async_runtime::block_on(refresh_session(&expired_full_session()))
            })
            .expect("no local fault");

            assert!(
                matches!(outcome, RefreshOutcome::Unreachable),
                "{status} {body} must not end the session"
            );
        }
    }

    #[test]
    fn an_unreachable_server_is_never_reported_as_rejected() {
        let _guard = credentials::test_keyring_guard();
        let previous = std::env::var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL").ok();
        // Nothing listens on port 1, so the connection is refused.
        std::env::set_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL", "http://127.0.0.1:1");

        let outcome = tauri::async_runtime::block_on(refresh_session(&expired_full_session()))
            .expect("no local fault");

        match previous {
            Some(value) => std::env::set_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL", value),
            None => std::env::remove_var("NIXUS_TEST_COGNITO_TOKEN_BASE_URL"),
        }

        assert!(matches!(outcome, RefreshOutcome::Unreachable));
    }

    /// Resolution keeps the two failures apart end to end, and an offline launch leaves the
    /// stored session exactly where it was so a later online launch can still refresh it.
    #[test]
    fn resolving_a_session_separates_a_dead_refresh_token_from_an_outage() {
        let _guard = credentials::test_keyring_guard();
        let _ = credentials::clear_cognito_session();
        let stored = expired_full_session();
        credentials::store_cognito_session(&stored).expect("seeded");

        let dead = with_token_stub_status(400, r#"{"error":"invalid_grant"}"#.to_string(), || {
            tauri::async_runtime::block_on(resolve_session())
        })
        .expect("no local fault");
        assert!(
            matches!(dead, ResolvedSession::Rejected(ref s) if s.refresh_token == stored.refresh_token)
        );

        let outage = with_token_stub_status(503, "{}".to_string(), || {
            tauri::async_runtime::block_on(resolve_session())
        })
        .expect("no local fault");
        assert!(matches!(outage, ResolvedSession::Expired));

        let kept = credentials::load_cognito_session()
            .expect("readable")
            .expect("an outage must leave the stored session in place");
        assert_eq!(kept.refresh_token, stored.refresh_token);
        let _ = credentials::clear_cognito_session();
    }

    /// A rejected session grants nothing to any caller, exactly like a signed-out one.
    #[test]
    fn a_rejected_session_is_treated_as_signed_out_everywhere() {
        let rejected = || ResolvedSession::Rejected(sample_session());

        assert!(matches!(
            access_token_from_resolved(rejected(), HOSTED_AI_SCOPE).unwrap(),
            AccessTokenAuth::SignedOut
        ));
        assert!(matches!(
            sync_id_token_from_resolved(rejected()).unwrap(),
            SyncIdToken::SignedOut
        ));
        assert!(subject_from_resolved(rejected()).is_err());
        assert!(continuable_id_token(rejected()).is_err());
    }

    /// Ending a session must never destroy one a sign-in has just stored in its place.
    #[test]
    fn only_the_session_that_was_judged_dead_may_be_ended() {
        let dead = sample_session();
        let newer = CognitoSession {
            refresh_token: "a-different-refresh-token".to_string(),
            ..sample_session()
        };

        assert!(is_still_the_stored_session(Some(&dead), &dead));
        assert!(!is_still_the_stored_session(Some(&newer), &dead));
        assert!(!is_still_the_stored_session(None, &dead));
    }

    fn session_with_claims(payload: &str) -> CognitoSession {
        CognitoSession {
            id_token: id_token_with_payload(payload),
            ..sample_session()
        }
    }

    #[test]
    fn current_subject_returns_the_sub_claim_of_a_live_session() {
        let resolved = ResolvedSession::Live(session_with_claims(
            r#"{"sub":"a1b2c3","email":"user@example.com"}"#,
        ));

        assert_eq!(subject_from_resolved(resolved).expect("resolves"), "a1b2c3");
    }

    #[test]
    fn current_subject_returns_the_sub_claim_of_a_refreshed_session() {
        let resolved = ResolvedSession::Refreshed(session_with_claims(
            r#"{"sub":"refreshed-sub","email":"user@example.com"}"#,
        ));

        assert_eq!(
            subject_from_resolved(resolved).expect("resolves"),
            "refreshed-sub"
        );
    }

    #[test]
    fn current_subject_maps_logged_out_to_a_recoverable_auth_error() {
        let error = subject_from_resolved(ResolvedSession::None).expect_err("rejects");
        assert!(recoverable_of(&error));
    }

    #[test]
    fn current_subject_maps_session_expired_to_a_recoverable_auth_error() {
        let error = subject_from_resolved(ResolvedSession::Expired).expect_err("rejects");
        assert!(recoverable_of(&error));
    }

    #[test]
    fn current_subject_rejects_an_empty_sub_claim_as_an_unreadable_session() {
        let resolved = ResolvedSession::Live(session_with_claims(
            r#"{"sub":"","email":"user@example.com"}"#,
        ));

        let error = subject_from_resolved(resolved).expect_err("rejects");
        assert!(recoverable_of(&error));
    }

    #[test]
    fn current_subject_does_not_require_the_email_claim() {
        // The `sub` is the identity key; `logged_in_from_id_token`'s email guard
        // is a display concern and must not gate profile storage.
        let resolved = ResolvedSession::Live(session_with_claims(r#"{"sub":"only-sub"}"#));

        assert_eq!(
            subject_from_resolved(resolved).expect("resolves"),
            "only-sub"
        );
    }

    /// The sync accessor and the hosted-AI accessor must disagree about one thing only:
    /// a session without the AI scope is unusable for hosted AI but perfectly usable
    /// for sync, which presents the id token to the identity pool.
    #[test]
    fn the_sync_accessor_returns_the_id_token_and_the_sub_of_that_same_token() {
        for resolved in [
            ResolvedSession::Live(session_with_claims(
                r#"{"sub":"a1b2c3","email":"user@example.com"}"#,
            )),
            ResolvedSession::Refreshed(session_with_claims(
                r#"{"sub":"a1b2c3","email":"user@example.com"}"#,
            )),
        ] {
            let expected = id_token_with_payload(r#"{"sub":"a1b2c3","email":"user@example.com"}"#);

            match sync_id_token_from_resolved(resolved) {
                Ok(SyncIdToken::Ready {
                    id_token,
                    subject_sub,
                }) => {
                    assert_eq!(id_token, expected);
                    assert_eq!(subject_sub, "a1b2c3");
                }
                Ok(SyncIdToken::SignedOut) => panic!("a live session is not signed out"),
                Err(_) => panic!("a live session resolves"),
            }
        }
    }

    #[test]
    fn the_sync_accessor_reports_no_session_rather_than_an_error() {
        for resolved in [ResolvedSession::None, ResolvedSession::Expired] {
            match sync_id_token_from_resolved(resolved) {
                Ok(SyncIdToken::SignedOut) => {}
                Ok(SyncIdToken::Ready { .. }) => panic!("there is no usable session"),
                Err(_) => panic!("an absent session is not a fault"),
            }
        }
    }

    #[test]
    fn the_sync_accessor_rejects_a_session_whose_sub_claim_is_empty() {
        let resolved = ResolvedSession::Live(session_with_claims(
            r#"{"sub":"","email":"user@example.com"}"#,
        ));

        // Matched rather than `expect_err`: `SyncIdToken` deliberately has no `Debug`,
        // because deriving one would put a bearer token in a panic message.
        match sync_id_token_from_resolved(resolved) {
            Err(error) => assert!(recoverable_of(&error)),
            Ok(_) => panic!("an empty sub claim is an unreadable session"),
        }
    }

    #[test]
    fn continuing_uses_the_id_token_of_a_live_session() {
        let session = session_with_claims(r#"{"sub":"a1b2c3","email":"user@example.com"}"#);
        let expected = session.id_token.clone();

        assert_eq!(
            continuable_id_token(ResolvedSession::Live(session)).expect("resolves"),
            expected
        );
    }

    /// The refreshed token, never the one it replaced: a refresh is what makes an
    /// expired-but-restorable session continuable at all, and handing the stale
    /// token to the Login branch would resolve the identity from a token this
    /// process has already superseded.
    #[test]
    fn continuing_uses_the_refreshed_id_token_rather_than_the_previous_one() {
        let session = session_with_claims(r#"{"sub":"refreshed-sub","email":"user@example.com"}"#);
        let expected = session.id_token.clone();

        let resolved = continuable_id_token(ResolvedSession::Refreshed(session)).expect("resolves");

        assert_eq!(resolved, expected);
        assert_ne!(resolved, sample_session().id_token);
    }

    /// Both unusable shapes reject, and this is the guard that keeps the picker's
    /// Continue path from ever activating a profile for an account that is not
    /// signed in — the frontend's own branch is a courtesy, not the boundary.
    #[test]
    fn continuing_refuses_a_signed_out_or_expired_session_recoverably() {
        for resolved in [ResolvedSession::None, ResolvedSession::Expired] {
            let error = continuable_id_token(resolved).expect_err("rejects");
            assert!(recoverable_of(&error));
            assert!(message_of(&error).contains("sign in again"));
        }
    }

    /// Every other guard in this module proves something about code that is already
    /// reachable. This one proves it is reachable at all: a command that exists,
    /// compiles and is fully unit-tested but was never added to `generate_handler!`
    /// passes all of them and then fails only at runtime, as the "Unknown command"
    /// rejection the picker's own `catch` turns into an ordinary Cloud-failure toast —
    /// so an unregistered Continue would read as merely broken rather than as missing.
    ///
    /// Mirrors `ai/backend.rs`'s `the_entitlement_command_is_registered_for_ipc`, and is
    /// scoped to the macro's own argument list rather than to the whole file, because
    /// that is the claim being made: a `use` or a commented-out line naming the same
    /// path would satisfy a bare file scan while leaving the command unregistered.
    #[test]
    fn the_continuation_command_is_registered_for_ipc() {
        let lib_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("lib.rs");
        let lib = std::fs::read_to_string(&lib_path).expect("lib.rs is readable");

        let after_macro = lib
            .split_once("generate_handler![")
            .expect("lib.rs registers its commands through generate_handler!")
            .1;
        let registered = after_macro
            .split_once("])")
            .expect("the generate_handler! argument list is closed")
            .0;

        // Comments stripped for the same reason the sibling guard strips them: a
        // commented-out registration must not satisfy the assertion.
        let registered: String = registered
            .lines()
            .map(str::trim_start)
            .filter(|line| !line.starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");

        // The trailing comma keeps this from matching a longer name that merely starts
        // with the same path.
        assert!(
            registered.contains("commands::auth::continue_cloud_session,"),
            "lib.rs must register the continuation command"
        );
    }
}

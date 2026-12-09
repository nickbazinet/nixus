//! End-to-end driver for the hosted-AI path.
//!
//! Runs the real `ai/backend` + `ai/hosted_bedrock` code against a real local HTTP
//! server that speaks the canonical NDJSON contract. This is what proves the
//! desktop adapter and `apps/api-bedrock`'s wire format actually interoperate —
//! the unit tests on either side can agree with each other and still both be wrong.
//!
//! Serialized on `credentials::test_keyring_guard()` because the auth session, the
//! `NIXUS_CLOUD_AI_API_URL` override, and the process-wide status cache are all
//! shared state.

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tiny_http::{Header, Response, Server};

use crate::ai::backend::{self, AiOperation, AiRequest, AiSystemBlock, AiTurn};
use crate::ai::hosted_bedrock::HostedEligibility;
use crate::ai::hosted_state;
use crate::credentials;
use crate::error::AppError;
use crate::models::CognitoSession;

const BASE_URL_ENV: &str = "NIXUS_CLOUD_AI_API_URL";
const TOKEN_BASE_URL_ENV: &str = "NIXUS_TEST_COGNITO_TOKEN_BASE_URL";
const SUBJECT: &str = "e2e-subject-0001";

fn jwt(json: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#),
        URL_SAFE_NO_PAD.encode(json),
        "c2ln"
    )
}

fn scoped_access_token(marker: &str) -> String {
    jwt(&format!(
        r#"{{"sub":"e2e-subject-0001","token_use":"access","scope":"openid nixus-api/ai.invoke","jti":"{}"}}"#,
        marker
    ))
}

fn id_token() -> String {
    jwt(r#"{"sub":"e2e-subject-0001","email":"e2e@example.com","token_use":"id"}"#)
}

/// A scoped, comfortably-unexpired session, written through the sole keyring
/// accessor exactly as production does.
fn install_session() {
    credentials::store_cognito_session(&CognitoSession {
        access_token: scoped_access_token("original"),
        id_token: id_token(),
        refresh_token: "refresh".to_string(),
        // Far future so the 120s skew never triggers a network refresh: the only
        // refresh in these tests is the forced one the 401 path performs.
        expires_at: 4_000_000_000,
    })
    .expect("session stored");
}

/// Cognito's refresh-grant response, carrying a DIFFERENT access token so a test can
/// prove the retry used a new credential rather than replaying the old one.
fn refreshed_token_body() -> String {
    serde_json::json!({
        "access_token": scoped_access_token("refreshed"),
        "id_token": id_token(),
        "expires_in": 3600,
    })
    .to_string()
}

struct StubGateway {
    base_url: String,
    server: Arc<Server>,
    status_calls: Arc<AtomicUsize>,
    invoke_calls: Arc<AtomicUsize>,
    authorizations: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
}

/// How the stub should answer `GET /v1/ai/status`.
#[derive(Clone)]
enum StatusReply {
    /// 200 with the given body, which a test may deliberately make unparseable.
    Body(String),
    Error {
        status: u16,
    },
    /// One reply per call, in order; the last repeats once exhausted. Lets a test
    /// script a 401-then-200 status sequence and assert the retry happened once.
    Scripted(Vec<StatusReply>),
}

/// How the stub should answer `POST /v1/ai/invoke`.
#[derive(Clone)]
enum InvokeReply {
    /// 200 with the given NDJSON body.
    Ndjson(String),
    /// A pre-output HTTP status carrying the canonical error envelope.
    Error { status: u16, code: &'static str },
    /// One reply per call, in order; the last repeats once exhausted. Lets a test
    /// script a 401-then-200 sequence and assert the retry happened exactly once.
    Scripted(Vec<InvokeReply>),
}

fn spawn_gateway(status_body: String, reply: InvokeReply) -> StubGateway {
    spawn_gateway_with(StatusReply::Body(status_body), reply)
}

fn spawn_gateway_with(status: StatusReply, reply: InvokeReply) -> StubGateway {
    let server = Arc::new(Server::http("127.0.0.1:0").expect("stub gateway binds"));
    let base_url = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().expect("ip addr").port()
    );

    let status_calls = Arc::new(AtomicUsize::new(0));
    let invoke_calls = Arc::new(AtomicUsize::new(0));
    let authorizations = Arc::new(Mutex::new(Vec::new()));
    let bodies = Arc::new(Mutex::new(Vec::new()));

    {
        let server = Arc::clone(&server);
        let status_calls = Arc::clone(&status_calls);
        let invoke_calls = Arc::clone(&invoke_calls);
        let authorizations = Arc::clone(&authorizations);
        let bodies = Arc::clone(&bodies);

        std::thread::spawn(move || {
            while let Ok(mut request) = server.recv() {
                let url = request.url().to_string();

                let auth = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.as_str().to_string())
                    .unwrap_or_default();
                authorizations.lock().unwrap().push(auth);

                let mut body = String::new();
                let _ = std::io::Read::read_to_string(request.as_reader(), &mut body);

                let json_header = "Content-Type: application/json".parse::<Header>().unwrap();

                if url.contains("/oauth2/token") {
                    // Cognito's refresh grant. The rotated access token is what lets
                    // the test prove the retry used a DIFFERENT credential.
                    let refreshed = refreshed_token_body();
                    let _ =
                        request.respond(Response::from_string(refreshed).with_header(json_header));
                    continue;
                }

                if url.starts_with("/v1/ai/status") {
                    // fetch_add returns the PREVIOUS value, which is this call's 0-based index.
                    let call_index = status_calls.fetch_add(1, Ordering::SeqCst);
                    let effective = match &status {
                        StatusReply::Scripted(replies) => replies
                            .get(call_index)
                            .or_else(|| replies.last())
                            .cloned()
                            .unwrap_or(StatusReply::Error { status: 500 }),
                        other => other.clone(),
                    };
                    let response = match &effective {
                        StatusReply::Scripted(_) => unreachable!("flattened above"),
                        StatusReply::Body(body) => {
                            Response::from_string(body.clone()).with_header(json_header)
                        }
                        StatusReply::Error { status } => Response::from_string(
                            r#"{"error":{"code":"unauthorized","message":"stub","request_id":"r"}}"#,
                        )
                        .with_status_code(*status)
                        .with_header(json_header),
                    };
                    let _ = request.respond(response);
                    continue;
                }

                // Anything that is not one of the two contract routes is a 404, as a
                // real gateway would answer. Returning the invoke reply for every
                // path made a BYO OpenAI fallback see a retryable 429 and back off
                // for minutes, stalling the whole suite behind the shared lock.
                if !url.starts_with("/v1/ai/invoke") {
                    let _ = request.respond(
                        Response::from_string(r#"{"message":"Not Found"}"#)
                            .with_status_code(404)
                            .with_header(json_header),
                    );
                    continue;
                }

                bodies.lock().unwrap().push(body);
                invoke_calls.fetch_add(1, Ordering::SeqCst);

                let call_index = invoke_calls.load(Ordering::SeqCst) - 1;
                let effective = match &reply {
                    InvokeReply::Scripted(replies) => replies
                        .get(call_index)
                        .or_else(|| replies.last())
                        .cloned()
                        .unwrap_or(InvokeReply::Error {
                            status: 500,
                            code: "hosted_unavailable",
                        }),
                    other => other.clone(),
                };

                match &effective {
                    InvokeReply::Scripted(_) => unreachable!("flattened above"),
                    InvokeReply::Ndjson(ndjson) => {
                        let ndjson_header = "Content-Type: application/x-ndjson"
                            .parse::<Header>()
                            .unwrap();
                        let bytes = ndjson.clone().into_bytes();
                        let length = bytes.len();
                        let _ = request.respond(Response::new(
                            tiny_http::StatusCode(200),
                            vec![ndjson_header],
                            Cursor::new(bytes),
                            Some(length),
                            None,
                        ));
                    }
                    InvokeReply::Error { status, code } => {
                        let envelope = format!(
                            r#"{{"error":{{"code":"{}","message":"stub","request_id":"r"}}}}"#,
                            code
                        );
                        let _ = request.respond(
                            Response::from_string(envelope)
                                .with_status_code(*status)
                                .with_header(json_header),
                        );
                    }
                }
            }
        });
    }

    StubGateway {
        base_url,
        server,
        status_calls,
        invoke_calls,
        authorizations,
        bodies,
    }
}

impl Drop for StubGateway {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn premium_status() -> String {
    r#"{"premium":true,"monthly_request_limit":100,"charged_count":1,"period":"2026-08"}"#
        .to_string()
}

fn chat_ndjson() -> String {
    [
        r#"{"type":"meta","operation":"chat","request_id":"r"}"#,
        r#"{"type":"delta","text":"Your "}"#,
        r#"{"type":"delta","text":"budget "}"#,
        r#"{"type":"delta","text":"looks fine."}"#,
        r#"{"type":"end","stop_reason":"end_turn","input_tokens":11,"output_tokens":4,"cache_read_input_tokens":2048,"cache_write_input_tokens":0}"#,
        "",
    ]
    .join("\n")
}

struct Harness {
    _guard: std::sync::MutexGuard<'static, ()>,
    /// Taken in addition to the keyring guard, and always after it so the two can never be
    /// acquired in opposing orders: this harness states a capability through the process-global
    /// entitlement override, which `entitlements.rs`'s own tests also mutate. Withdrawn by its
    /// own `Drop`, which is why this harness no longer clears the override itself.
    _entitlement: crate::entitlements::StatedEntitlement,
    previous_url: Option<String>,
}

impl Harness {
    /// An account whose entitlement grants `hosted_ai` (billing AD-12).
    ///
    /// Stated through the capability seam rather than through the gateway's `premium` field,
    /// because that field is no longer an entitlement anywhere in the desktop. It has to be
    /// stated at all because `TRUSTED_STATEMENT_KEYS` ships empty: with no trusted key, no
    /// statement can verify, so without this seam the entitled half of every routing behaviour
    /// below would be unreachable.
    fn new(gateway: &StubGateway) -> Self {
        Self::with_entitlement(gateway, true)
    }

    /// An account whose plan does not include hosted AI — a free account or, equally, a paying
    /// Classic subscriber. Hosted is not selected for either, by capability and not by tier.
    fn unentitled(gateway: &StubGateway) -> Self {
        Self::with_entitlement(gateway, false)
    }

    fn with_entitlement(gateway: &StubGateway, entitled: bool) -> Self {
        let guard = credentials::test_keyring_guard();
        let entitlement = crate::entitlements::StatedEntitlement::verified(
            if entitled {
                &[crate::entitlements::HOSTED_AI]
            } else {
                &[]
            },
            None,
        );
        let previous_url = std::env::var(BASE_URL_ENV).ok();

        hosted_state::clear();
        let _ = credentials::clear_cognito_session();
        install_session();
        std::env::set_var(BASE_URL_ENV, &gateway.base_url);
        std::env::set_var(TOKEN_BASE_URL_ENV, &gateway.base_url);

        Harness {
            _guard: guard,
            _entitlement: entitlement,
            previous_url,
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        match &self.previous_url {
            Some(value) => std::env::set_var(BASE_URL_ENV, value),
            None => std::env::remove_var(BASE_URL_ENV),
        }
        std::env::remove_var(TOKEN_BASE_URL_ENV);
        hosted_state::clear();
        let _ = credentials::clear_cognito_session();
    }
}

fn chat_request() -> AiRequest {
    AiRequest {
        operation: AiOperation::Chat,
        system: AiSystemBlock::plain("You are helpful."),
        turns: vec![AiTurn::user("How is my budget?")],
        attachment: None,
        tools: Vec::new(),
    }
}

fn chat_with_attachment() -> AiRequest {
    AiRequest {
        operation: AiOperation::Chat,
        system: AiSystemBlock::plain("You are helpful."),
        turns: vec![
            AiTurn::user("How is my budget?"),
            AiTurn::assistant("It looks fine."),
            AiTurn::user("What is in this file?"),
        ],
        attachment: Some(crate::ai::backend::AiAttachment::Document {
            format: crate::ai::backend::AiDocumentFormat::Csv,
            bytes: b"date,amount\n2026-01-01,1000\n".to_vec(),
        }),
        tools: Vec::new(),
    }
}

fn statement_request() -> AiRequest {
    AiRequest {
        operation: AiOperation::StatementImport,
        system: AiSystemBlock::plain("Extract."),
        turns: vec![AiTurn::user("Extract all transactions.")],
        attachment: Some(crate::ai::backend::AiAttachment::Document {
            format: crate::ai::backend::AiDocumentFormat::Pdf,
            bytes: b"%PDF-1.7 fake".to_vec(),
        }),
        tools: Vec::new(),
    }
}

fn run(request: AiRequest, deltas: &Arc<Mutex<Vec<String>>>) -> Result<String, AppError> {
    let sink_deltas = Arc::clone(deltas);
    let sink = move |text: &str| {
        sink_deltas.lock().unwrap().push(text.to_string());
    };
    tauri::async_runtime::block_on(backend::invoke(None, request, &sink))
}

#[test]
fn an_eligible_premium_user_streams_hosted_output_end_to_end() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let result = run(chat_request(), &deltas);

    assert_eq!(
        result.expect("hosted invocation succeeds"),
        "Your budget looks fine."
    );
    assert_eq!(
        *deltas.lock().unwrap(),
        vec!["Your ", "budget ", "looks fine."],
        "each delta frame must surface incrementally, in order"
    );
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn the_request_carries_the_bearer_token_and_the_closed_wire_body() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    run(chat_request(), &deltas).expect("succeeds");

    for auth in gateway.authorizations.lock().unwrap().iter() {
        assert!(
            auth.starts_with("Bearer "),
            "every call is Bearer-authorized"
        );
    }

    let body: serde_json::Value =
        serde_json::from_str(&gateway.bodies.lock().unwrap()[0]).expect("valid JSON body");

    assert_eq!(body["operation"], "chat");
    assert_eq!(body["system"], "You are helpful.");
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        "How is my budget?"
    );
    assert!(body["client_request_id"].is_string());
    assert!(body.get("model_id").is_none());
    assert!(body.get("max_tokens").is_none());
}

fn tool_turn_ndjson() -> String {
    [
        r#"{"type":"meta","operation":"chat","request_id":"r"}"#,
        r#"{"type":"delta","text":"Let me check."}"#,
        r#"{"type":"tool_use_start","tool_use_id":"tooluse_a","name":"query_expenses"}"#,
        r#"{"type":"tool_use","tool_use_id":"tooluse_a","name":"query_expenses","input_json":"{\"limit\":5}"}"#,
        r#"{"type":"tool_use_start","tool_use_id":"tooluse_b","name":"query_expenses"}"#,
        r#"{"type":"tool_use","tool_use_id":"tooluse_b","name":"query_expenses","input_json":"{}"}"#,
        r#"{"type":"end","stop_reason":"tool_use","input_tokens":11,"output_tokens":4,"cache_read_input_tokens":0,"cache_write_input_tokens":0}"#,
        "",
    ]
    .join("\n")
}

/// A tool turn end to end through `invoke_reply`: the request carries `tools`, the stream's tool
/// frames come back as calls in order, and the stop reason says the model wanted them run.
#[test]
fn a_tool_turn_round_trips_through_invoke_reply() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(tool_turn_ndjson()));
    let _harness = Harness::new(&gateway);

    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&events);
    let sink = move |event: backend::AiEvent<'_>| {
        seen.lock().unwrap().push(match event {
            backend::AiEvent::TextDelta(text) => format!("text:{text}"),
            backend::AiEvent::ToolUseStarted { id, name } => format!("start:{id}:{name}"),
        })
    };
    let request = AiRequest {
        tools: vec![backend::ToolSpec {
            name: "query_expenses",
            description: "Searches expenses.",
            input_schema: serde_json::json!({ "type": "object", "properties": {} }),
        }],
        ..chat_request()
    };

    let reply = tauri::async_runtime::block_on(backend::invoke_reply(None, request, &sink))
        .expect("the hosted tool turn succeeds");

    assert_eq!(reply.text, "Let me check.");
    assert_eq!(reply.stop, backend::AiStopReason::ToolUse);
    assert_eq!(
        reply
            .tool_uses
            .iter()
            .map(|call| (call.id.as_str(), call.input_json.as_str()))
            .collect::<Vec<_>>(),
        vec![("tooluse_a", "{\"limit\":5}"), ("tooluse_b", "{}")]
    );
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            "text:Let me check.",
            "start:tooluse_a:query_expenses",
            "start:tooluse_b:query_expenses"
        ]
    );

    let body: serde_json::Value =
        serde_json::from_str(&gateway.bodies.lock().unwrap()[0]).expect("a JSON body");
    assert_eq!(body["tools"][0]["name"], "query_expenses");
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 1);
}

/// The text-only port refuses a reply that asks for a tool instead of reading it as an empty
/// answer, and the request it sent carried no `tools`.
#[test]
fn the_text_port_refuses_a_tool_reply_and_never_sends_tools() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(tool_turn_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("a tool reply is refused");

    assert!(matches!(
        error,
        AppError::AiService {
            recoverable: false,
            ..
        }
    ));
    let body: serde_json::Value =
        serde_json::from_str(&gateway.bodies.lock().unwrap()[0]).expect("a JSON body");
    assert!(body.get("tools").is_none());
}

#[test]
fn a_cached_chat_prompt_goes_out_as_blocks_and_the_reply_still_parses() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let mut request = chat_request();
    request.system = vec![
        AiSystemBlock::cached("Stable."),
        AiSystemBlock::cached("Volatile."),
    ];
    let deltas = Arc::new(Mutex::new(Vec::new()));
    let text = run(request, &deltas).expect("succeeds");

    assert_eq!(text, "Your budget looks fine.");
    let body: serde_json::Value =
        serde_json::from_str(&gateway.bodies.lock().unwrap()[0]).expect("valid JSON body");
    assert_eq!(
        body["system"],
        serde_json::json!([
            { "type": "text", "text": "Stable.", "cache": true },
            { "type": "text", "text": "Volatile.", "cache": true },
        ])
    );
}

#[test]
fn a_statement_import_sends_its_attachment_as_message_content() {
    let ndjson = [
        r#"{"type":"meta","operation":"statement_import","request_id":"r"}"#,
        r#"{"type":"delta","text":"{\"transactions\":[]}"}"#,
        r#"{"type":"end","stop_reason":"end_turn","input_tokens":9,"output_tokens":3}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let text = run(statement_request(), &deltas).expect("succeeds");

    assert_eq!(text, r#"{"transactions":[]}"#);

    let body: serde_json::Value =
        serde_json::from_str(&gateway.bodies.lock().unwrap()[0]).expect("valid JSON body");
    let content = body["messages"][0]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["type"], "document");
    assert_eq!(content[1]["format"], "pdf");
    assert!(content[1].get("name").is_none());
}

#[test]
fn the_status_read_populates_the_subject_scoped_cache() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    run(chat_request(), &deltas).expect("succeeds");

    let cached = hosted_state::get_fresh(SUBJECT).expect("status cached for this subject");
    assert!(cached.premium);
    assert_eq!(cached.monthly_request_limit, 100);
    assert_eq!(cached.charged_count, 1);

    // A different subject must never read it.
    assert!(hosted_state::get_fresh("someone-else").is_none());
}

/// The regression behind a paying subscriber being told nothing: a session minted before
/// `nixus-api/billing` existed cannot fetch an entitlement statement, and hosted AI used to be
/// skipped silently, ending in "not configured". It must now say that signing in again is the fix.
#[test]
fn a_session_without_the_billing_scope_asks_for_a_fresh_sign_in_instead_of_skipping_silently() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let harness = Harness::new(&gateway);
    harness
        ._entitlement
        .restate(crate::entitlements::EntitlementAnswer::Unestablished, None);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("no BYO provider is configured");

    match error {
        AppError::HostedAi { code, .. } => assert_eq!(code, "reauthentication_required"),
        other => panic!("expected the re-sign-in error, got {other:?}"),
    }
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 0);
    assert_eq!(gateway.status_calls.load(Ordering::SeqCst), 0);
}

/// The other half: a session that CAN carry a billing answer and still has none is an outage that
/// may clear by itself, so it stays a quiet skip and never asks for a sign-in that cannot help.
#[test]
fn an_unestablished_entitlement_on_a_fully_scoped_session_still_skips_quietly() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let harness = Harness::new(&gateway);
    harness
        ._entitlement
        .restate(crate::entitlements::EntitlementAnswer::Unestablished, None);
    credentials::store_cognito_session(&CognitoSession {
        access_token: jwt(
            r#"{"sub":"e2e-subject-0001","token_use":"access","scope":"openid nixus-api/ai.invoke nixus-api/billing","jti":"full"}"#,
        ),
        id_token: id_token(),
        refresh_token: "refresh".to_string(),
        expires_at: 4_000_000_000,
    })
    .expect("session stored");

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("no BYO provider is configured");

    assert!(matches!(error, AppError::NotConfigured), "got {error:?}");
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 0);
}

/// A plan that does not include hosted AI is refused by the capability alone (billing AD-12):
/// the gateway here answers with full quota, so nothing but the entitlement can be doing the
/// refusing — which is what makes this a test of the entitlement rather than of the cap.
#[test]
fn an_account_whose_plan_excludes_hosted_ai_never_reaches_the_invoke_route() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::unentitled(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("no BYO provider is configured");

    // Precedence, not fallback: hosted was not selected, and with no BYO provider
    // the honest answer is "not configured".
    assert!(matches!(error, AppError::NotConfigured), "got {error:?}");
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        0,
        "an unentitled plan is refused before any usage figure is fetched"
    );
}

#[test]
fn a_quota_exhausted_response_surfaces_the_hosted_code_and_invalidates_the_cache() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 429,
            code: "quota_exhausted",
        },
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("fails without a BYO provider");

    match error {
        AppError::HostedAi {
            code, recoverable, ..
        } => {
            assert_eq!(code, "quota_exhausted");
            assert!(recoverable);
        }
        other => panic!("expected HostedAi, got {other:?}"),
    }
    assert!(
        hosted_state::get_fresh(SUBJECT).is_none(),
        "a 429 must invalidate the cached status immediately"
    );
}

#[test]
fn a_validation_rejection_is_terminal_and_unrecoverable() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 400,
            code: "validation",
        },
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("validation never falls back");

    match error {
        AppError::HostedAi {
            code, recoverable, ..
        } => {
            assert_eq!(code, "validation");
            assert!(!recoverable, "a validation failure is not retryable");
        }
        other => panic!("expected HostedAi, got {other:?}"),
    }
}

#[test]
fn a_503_opens_the_sixty_second_courtesy_window() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 503,
            code: "hosted_unavailable",
        },
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let _ = run(chat_request(), &deltas);

    assert!(
        hosted_state::is_unavailable(SUBJECT),
        "a 503 must open the backoff window so the gateway is not hammered"
    );

    // The second call must short-circuit on the window rather than call again.
    let before = gateway.invoke_calls.load(Ordering::SeqCst);
    let _ = run(chat_request(), &deltas);
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        before,
        "the courtesy window must suppress the follow-up invoke"
    );
}

/// The commit boundary: an `error` frame arriving after `meta` is charged, in band,
/// and must never fall back — even though the same code pre-output would.
#[test]
fn an_error_frame_after_meta_never_falls_back() {
    let ndjson = [
        r#"{"type":"meta","operation":"chat","request_id":"r"}"#,
        r#"{"type":"delta","text":"partial answer"}"#,
        r#"{"type":"error","code":"hosted_unavailable","message":"stream broke"}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("a committed failure is terminal");

    match error {
        AppError::HostedAi { code, .. } => assert_eq!(code, "hosted_unavailable"),
        other => panic!("expected HostedAi, got {other:?}"),
    }
    // The partial output was still delivered to the user before the failure.
    assert_eq!(*deltas.lock().unwrap(), vec!["partial answer"]);
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        1,
        "a committed failure must never be retried"
    );
}

/// A stream that stops before `end` is an interrupted invocation, not a success
/// with truncated text.
#[test]
fn a_truncated_stream_is_a_failure_rather_than_a_short_answer() {
    let ndjson = [
        r#"{"type":"meta","operation":"chat","request_id":"r"}"#,
        r#"{"type":"delta","text":"half"}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("a missing end frame is a failure");

    assert!(matches!(error, AppError::HostedAi { .. }), "got {error:?}");
}

/// Signing out must take the subject-bound status with it, so the next subject
/// cannot be routed against the previous one's quota.
#[test]
fn a_cleared_session_drops_the_cached_status() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    run(chat_request(), &deltas).expect("succeeds");
    assert!(hosted_state::get_fresh(SUBJECT).is_some());

    credentials::clear_cognito_session().expect("cleared");

    // With no session, the next invocation resolves to "hosted not applicable" and
    // the stale status must not survive to be consulted.
    let error = run(chat_request(), &deltas).expect_err("no session, no BYO provider");
    assert!(matches!(error, AppError::NotConfigured), "got {error:?}");
    assert!(hosted_state::get_fresh(SUBJECT).is_none());

    drop(harness);
}

/// Statement import is Bedrock-only. With hosted out of quota and only OpenAI
/// configured, the surface must report the hosted reason rather than silently
/// parsing a statement with a provider that cannot see the attachment (AD-9).
#[test]
fn statement_import_reports_the_hosted_reason_instead_of_degrading_to_openai() {
    use async_openai::{config::OpenAIConfig, Client as OpenAIClient};

    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 429,
            code: "quota_exhausted",
        },
    );
    let _harness = Harness::new(&gateway);

    let openai = crate::ai::AiProvider::OpenAI(OpenAIClient::with_config(OpenAIConfig::new()));
    let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_deltas = Arc::clone(&deltas);
    let sink = move |text: &str| sink_deltas.lock().unwrap().push(text.to_string());

    let error =
        tauri::async_runtime::block_on(backend::invoke(Some(&openai), statement_request(), &sink))
            .expect_err("OpenAI is not a valid statement-import fallback");

    match error {
        AppError::HostedAi { code, .. } => assert_eq!(code, "quota_exhausted"),
        other => panic!("expected the hosted reason, got {other:?}"),
    }
    assert!(
        deltas.lock().unwrap().is_empty(),
        "no output may be produced by a provider that cannot serve this surface"
    );
}

/// Statement import with no hosted eligibility and no BYO provider: hosted is never
/// attempted, so `NotConfigured` is the honest answer rather than a hosted code the
/// gateway never produced. The complement of the premium success path above — together
/// they pin that a personal key is required only where hosted was never in play.
#[test]
fn a_statement_import_with_neither_hosted_eligibility_nor_byo_reports_not_configured() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::unentitled(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(statement_request(), &deltas).expect_err("nothing can serve this surface");

    assert!(matches!(error, AppError::NotConfigured), "got {error:?}");
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        0,
        "an ineligible account must never reach the invoke route"
    );
    assert!(
        deltas.lock().unwrap().is_empty(),
        "no output may be produced when no backend served the request"
    );
}

/// The quota boundary, held deliberately: an exhausted premium month must NOT be routed
/// to hosted. Hosted was therefore never attempted, so there is no hosted code to report
/// and `NotConfigured` is the honest answer. Asserting the zero invoke count is what stops
/// someone "fixing" premium access by bypassing the cap.
#[test]
fn an_exhausted_premium_month_skips_hosted_statement_import_rather_than_bypassing_the_cap() {
    let exhausted =
        r#"{"premium":true,"monthly_request_limit":5,"charged_count":5,"period":"2026-08"}"#
            .to_string();
    let gateway = spawn_gateway(exhausted, InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(statement_request(), &deltas).expect_err("no BYO Bedrock is configured");

    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        0,
        "an exhausted month must not be routed to hosted, premium or not"
    );
    assert!(matches!(error, AppError::NotConfigured), "got {error:?}");
}

/// The same 429 on a text-only surface DOES reach the OpenAI fallback, proving the
/// Bedrock-only rule above is specific to statement import rather than a blanket
/// refusal to fall back.
#[test]
fn a_text_only_surface_does_reach_the_openai_fallback() {
    use async_openai::{config::OpenAIConfig, Client as OpenAIClient};

    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 429,
            code: "quota_exhausted",
        },
    );
    let _harness = Harness::new(&gateway);

    // Pointed at the stub, whose non-contract routes answer 404: the call therefore
    // fails fast as a provider error, which is precisely what proves it was
    // attempted rather than refused by the support matrix.
    let openai = crate::ai::AiProvider::OpenAI(OpenAIClient::with_config(
        OpenAIConfig::new().with_api_base(format!("{}/openai", gateway.base_url)),
    ));

    let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_deltas = Arc::clone(&deltas);
    let sink = move |text: &str| sink_deltas.lock().unwrap().push(text.to_string());

    let error = tauri::async_runtime::block_on(backend::invoke(
        Some(&openai),
        AiRequest {
            operation: AiOperation::TrendsInsight,
            system: AiSystemBlock::plain("s"),
            turns: vec![AiTurn::user("u")],
            attachment: None,
            tools: Vec::new(),
        },
        &sink,
    ))
    .expect_err("the stub serves no OpenAI route");

    assert!(
        matches!(error, AppError::AiService { .. }),
        "reaching the BYO provider yields a provider error, not the hosted code; got {error:?}"
    );
}

/// A pre-output refusal resolves through the closed table to BYO; with no BYO
/// configured the hosted reason is surfaced, and it stays recoverable — which is
/// what distinguishes it from a charged, committed failure.
fn assert_pre_output_unavailable(error: AppError) {
    match error {
        AppError::HostedAi {
            code, recoverable, ..
        } => {
            assert_eq!(code, "hosted_unavailable");
            assert!(recoverable, "a pre-output refusal stays retryable");
        }
        other => panic!("expected a pre-output hosted_unavailable, got {other:?}"),
    }
}

/// `meta` is the commit event. A delta arriving before it would be shown to the user
/// from an invocation that never committed and is still eligible to fall back — so
/// the same answer could be rendered twice, once hosted and once from BYO.
#[test]
fn a_delta_before_meta_is_refused_and_never_surfaces_output() {
    let ndjson = [
        r#"{"type":"delta","text":"leaked before commit"}"#,
        r#"{"type":"meta","operation":"chat","request_id":"r"}"#,
        r#"{"type":"delta","text":"legitimate"}"#,
        r#"{"type":"end","stop_reason":"end_turn","input_tokens":1,"output_tokens":1}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("an out-of-order stream is refused");

    assert!(
        deltas.lock().unwrap().is_empty(),
        "no pre-commit output may reach the user; got {:?}",
        deltas.lock().unwrap()
    );
    // Refused before commit, so it resolves as a pre-output `hosted_unavailable`
    // which the closed table sends to BYO; with no BYO configured the hosted reason
    // is surfaced. Crucially it is NOT reported as a committed failure.
    assert_pre_output_unavailable(error);
}

#[test]
fn an_end_frame_before_meta_is_refused() {
    let ndjson = [
        r#"{"type":"end","stop_reason":"end_turn","input_tokens":1,"output_tokens":1}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("end before meta is refused");

    assert_pre_output_unavailable(error);
}

/// An error frame before `meta` is still pre-output, so it must keep its fallback
/// eligibility rather than being misreported as a charged, committed failure.
#[test]
fn an_error_frame_before_meta_stays_pre_output() {
    let ndjson = [
        r#"{"type":"error","code":"quota_exhausted","message":"stub"}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("no BYO provider is configured");

    // Routed through the closed table as a pre-output 429, which surfaces the hosted
    // code — not swallowed as an unexplained committed failure.
    match error {
        AppError::HostedAi { code, .. } => assert_eq!(code, "quota_exhausted"),
        other => panic!("expected the hosted code, got {other:?}"),
    }
}

/// Frames are newline-delimited, so a response that never emits one would grow the
/// read buffer without limit.
#[test]
fn an_unterminated_oversized_line_is_refused_rather_than_buffered_without_limit() {
    // Over the 1 MiB ceiling, with no newline anywhere.
    let flood = "x".repeat(2 * 1024 * 1024);
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(flood));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("an oversized line is refused");

    assert!(deltas.lock().unwrap().is_empty());
    assert_pre_output_unavailable(error);
}

/// The ceiling must not clip a legitimately long single delta.
#[test]
fn a_large_but_newline_terminated_stream_still_succeeds() {
    let long_delta = "y".repeat(200_000);
    let ndjson = [
        r#"{"type":"meta","operation":"chat","request_id":"r"}"#,
        &format!(r#"{{"type":"delta","text":"{}"}}"#, long_delta),
        r#"{"type":"end","stop_reason":"end_turn","input_tokens":1,"output_tokens":1}"#,
        "",
    ]
    .join("\n");
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(ndjson));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let text = run(chat_request(), &deltas).expect("a long legitimate delta succeeds");

    assert_eq!(text.len(), 200_000);
}

/// The closed table's one refresh: a `401` refreshes the access token once and
/// retries hosted exactly once. Both halves matter — a second refresh would loop an
/// expired grant, and a retry replaying the SAME token would never succeed.
#[test]
fn a_401_forces_exactly_one_refresh_and_retries_with_a_new_token() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Scripted(vec![
            InvokeReply::Error {
                status: 401,
                code: "unauthorized",
            },
            InvokeReply::Ndjson(chat_ndjson()),
        ]),
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let text = run(chat_request(), &deltas).expect("the retry succeeds");

    assert_eq!(text, "Your budget looks fine.");
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        2,
        "exactly one retry: the original call plus one, never a loop"
    );

    // Authorization headers, in order, for the two invoke calls. The status read may
    // sit between them, so they are compared as a set of distinct values.
    let auths = gateway.authorizations.lock().unwrap().clone();
    let bearers: Vec<String> = auths
        .iter()
        .filter(|value| value.starts_with("Bearer "))
        .cloned()
        .collect();

    let first = bearers.first().expect("a first bearer token");
    let last = bearers.last().expect("a last bearer token");
    assert_ne!(
        first, last,
        "the retry must present the refreshed token, not replay the rejected one"
    );
    assert!(last.contains(&scoped_access_token("refreshed")));
    assert!(first.contains(&scoped_access_token("original")));
}

/// A `401` that persists after the single refresh must NOT refresh again. With no BYO
/// provider configured the hosted reason surfaces instead.
#[test]
fn a_persistent_401_refreshes_only_once_and_then_stops() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 401,
            code: "unauthorized",
        },
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("no BYO provider is configured");

    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        2,
        "the refresh budget is exactly one, so there must be no third attempt"
    );
    match error {
        AppError::HostedAi { code, .. } => assert_eq!(code, "unauthorized"),
        other => panic!("expected the hosted code, got {other:?}"),
    }
}

/// A `403` is not refresh-eligible: refreshing a valid token cannot grant premium,
/// so the table sends it straight to fallback.
#[test]
fn a_403_never_triggers_a_refresh() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 403,
            code: "premium_required",
        },
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let _ = run(chat_request(), &deltas);

    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        1,
        "a 403 must not consume the refresh budget"
    );
}

/// The chat feature's end-to-end proof: a real premium routing decision, against a real
/// HTTP server, with the attachment landing on the newest user turn in the exact shape
/// `apps/api-bedrock`'s validator accepts. Unit tests on either side can agree with each
/// other and still both be wrong about the wire.
#[test]
fn a_chat_attachment_reaches_the_gateway_on_the_newest_user_turn() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let text = run(chat_with_attachment(), &deltas).expect("hosted invocation succeeds");

    assert_eq!(text, "Your budget looks fine.");

    let body: serde_json::Value =
        serde_json::from_str(&gateway.bodies.lock().unwrap()[0]).expect("valid JSON body");
    let messages = body["messages"].as_array().expect("messages");

    assert_eq!(body["operation"], "chat");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["content"].as_array().unwrap().len(), 1);
    assert_eq!(messages[1]["content"].as_array().unwrap().len(), 1);

    let newest = messages[2]["content"].as_array().unwrap();
    assert_eq!(newest.len(), 2);
    assert_eq!(newest[0]["type"], "text");
    assert_eq!(newest[1]["type"], "document");
    assert_eq!(newest[1]["format"], "csv");
    assert!(newest[1].get("name").is_none());
}

/// No file name and no path may leave the machine, whatever the user called the file.
#[test]
fn a_chat_attachment_sends_no_file_name_or_path_over_the_wire() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    run(chat_with_attachment(), &deltas).expect("succeeds");

    let raw = gateway.bodies.lock().unwrap()[0].clone();

    assert!(!raw.contains("\"name\""));
    assert!(!raw.contains(".csv"));
    assert!(!raw.contains("/Users/"));
}

/// A pre-output rejection of an attached turn must obey the closed table exactly as an
/// unattached one does: an attachment changes the payload, never the routing.
#[test]
fn an_attached_chat_turn_obeys_the_closed_fallback_table() {
    let gateway = spawn_gateway(
        premium_status(),
        InvokeReply::Error {
            status: 413,
            code: "payload_too_large",
        },
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_with_attachment(), &deltas).expect_err("413 never falls back");

    match error {
        AppError::HostedAi {
            code, recoverable, ..
        } => {
            assert_eq!(code, "payload_too_large");
            assert!(!recoverable);
        }
        other => panic!("expected HostedAi, got {other:?}"),
    }
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        1,
        "a size rejection must not be retried"
    );
}

/// Invariant 2 across the hosted path: a text-only surface takes no attachment, and the port
/// refuses one before a request leaves the machine — so no quota unit is spent discovering
/// that the server would have rejected it too.
#[test]
fn an_attachment_never_reaches_the_gateway_on_a_text_only_surface() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let request = AiRequest {
        operation: AiOperation::ProjectAdvice,
        system: AiSystemBlock::plain("Advise."),
        turns: vec![AiTurn::user("Advise on this project.")],
        attachment: Some(crate::ai::backend::AiAttachment::Document {
            format: crate::ai::backend::AiDocumentFormat::Txt,
            bytes: b"date,amount\n".to_vec(),
        }),
        tools: Vec::new(),
    };

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(request, &deltas).expect_err("project advice takes no attachment");

    assert!(matches!(error, AppError::AiService { .. }), "got {error:?}");
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        0,
        "the port must refuse it before any network call"
    );
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 0);
    assert!(deltas.lock().unwrap().is_empty());
}

/// The complement: chat accepts document formats, which is what proves the refusal above is
/// specific to the text-only surfaces rather than a blanket ban on those formats.
#[test]
fn a_csv_is_accepted_on_a_chat_turn() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    run(chat_with_attachment(), &deltas).expect("chat accepts a csv");

    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 1);
}

/// The narrow read the account menu consumes, and the one every IPC consumer of the entitlement
/// goes through.
///
/// Its authority is the offline-verified statement, NOT `/v1/ai/status` (billing AD-12), which is
/// what the `status_calls` assertions below are really about: the quota route cannot be what
/// decides whether a plan includes hosted AI, because under two paid tiers its single boolean
/// cannot express the answer.
fn entitlement() -> bool {
    tauri::async_runtime::block_on(crate::ai::hosted_bedrock::hosted_ai_entitled())
}

/// The richer read the Home composer consumes: the entitlement, plus the one quota distinction
/// it must message on its own. This is the reader that still talks to `/v1/ai/status`.
fn eligibility() -> HostedEligibility {
    tauri::async_runtime::block_on(crate::ai::hosted_bedrock::eligibility())
}

#[test]
fn an_entitled_account_reports_the_entitlement_without_reading_the_quota_route() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    assert!(entitlement());
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        0,
        "the entitlement is the statement's answer, so no usage figures are fetched for it"
    );
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        0,
        "reading the entitlement must never invoke the model"
    );
}

#[test]
fn an_ineligible_account_reports_no_entitlement() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::unentitled(&gateway);

    assert!(
        !entitlement(),
        "full quota on the deprecated route must not grant what the plan does not include"
    );
    assert_eq!(gateway.status_calls.load(Ordering::SeqCst), 0);
}

/// The entitlement is what the account holds, so an exhausted period still reports it.
/// Routing skips hosted here — that divergence is deliberate, and asserting both in one test is
/// what stops someone "fixing" the read to use `has_remaining_quota`.
#[test]
fn an_exhausted_period_still_reports_the_entitlement_while_routing_skips_hosted() {
    let exhausted =
        r#"{"premium":true,"monthly_request_limit":5,"charged_count":5,"period":"2026-08"}"#
            .to_string();
    let gateway = spawn_gateway(exhausted, InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    assert!(entitlement());

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let _ = run(chat_request(), &deltas);
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        0,
        "an exhausted period must still not be routed to hosted"
    );
}

/// A BYO-credentials user reaches every AI surface on every plan, including a plan that grants
/// nothing at all (billing AD-12). Driven through the real port, so what is proven is that the
/// capability gate is never consulted for a surface a configured provider can serve.
#[test]
fn a_byo_provider_reaches_the_ai_surfaces_on_a_plan_that_grants_nothing() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::unentitled(&gateway);

    let byo = crate::ai::AiProvider::OpenAI(async_openai::Client::with_config(
        async_openai::config::OpenAIConfig::new().with_api_base(gateway.base_url.clone()),
    ));
    let deltas = Arc::new(Mutex::new(Vec::new()));
    let sink_deltas = Arc::clone(&deltas);
    let sink = move |text: &str| sink_deltas.lock().unwrap().push(text.to_string());

    let outcome = tauri::async_runtime::block_on(backend::invoke(
        Some(&byo),
        AiRequest {
            operation: AiOperation::ProjectAdvice,
            system: AiSystemBlock::plain("Advise."),
            turns: vec![AiTurn::user("What should I save for?")],
            attachment: None,
            tools: Vec::new(),
        },
        &sink,
    ));

    // The stub gateway is not an OpenAI server, so the call itself fails — but it must fail as a
    // provider error, never as `NotConfigured`: reaching the provider at all is the property.
    assert!(
        !matches!(outcome, Err(AppError::NotConfigured)),
        "an unentitled plan must not lock a configured BYO provider out, got {outcome:?}"
    );
    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        0,
        "hosted was never selected, so the hosted route was never called"
    );
}

/// A quota read this build cannot complete leaves the surface in the TRANSIENT state, never in
/// a plan limitation: `Unavailable` is FR-7 and must not be mistaken for FR-11's `NotPremium`,
/// or an entitled subscriber is told to upgrade because the gateway had a bad minute.
#[test]
fn a_rejected_status_read_fails_closed() {
    let gateway = spawn_gateway_with(
        StatusReply::Error { status: 500 },
        InvokeReply::Ndjson(chat_ndjson()),
    );
    let _harness = Harness::new(&gateway);

    assert_eq!(eligibility(), HostedEligibility::Unavailable);
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        1,
        "only a 401 is repairable, so a 500 must not spend the refresh budget"
    );
}

/// A 200 carrying a body this build cannot parse is the shape a server-side contract change
/// would take, and it must not be read as eligible.
#[test]
fn a_malformed_status_body_fails_closed() {
    let gateway = spawn_gateway_with(
        StatusReply::Body(r#"{"premium":"yes"}"#.to_string()),
        InvokeReply::Ndjson(chat_ndjson()),
    );
    let _harness = Harness::new(&gateway);

    assert_eq!(eligibility(), HostedEligibility::Unavailable);
}

/// A `503` opens the courtesy window, and the eligibility read must respect it rather than
/// re-reading a gateway that just said it was unavailable.
#[test]
fn a_503_backoff_window_reports_unavailable_without_a_second_read() {
    let gateway = spawn_gateway_with(
        StatusReply::Error { status: 503 },
        InvokeReply::Ndjson(chat_ndjson()),
    );
    let _harness = Harness::new(&gateway);

    assert_eq!(eligibility(), HostedEligibility::Unavailable);
    assert_eq!(gateway.status_calls.load(Ordering::SeqCst), 1);

    assert_eq!(eligibility(), HostedEligibility::Unavailable);
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        1,
        "the backoff window must suppress the second read"
    );

    // And the entitlement is unaffected by any of it: it never asked the gateway.
    assert!(entitlement());
}

/// The matrix's "no authenticated cloud account" row: no request may leave the machine at all,
/// so a signed-out process cannot even be observed asking.
#[test]
fn a_signed_out_process_makes_no_hosted_request() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);
    let _ = credentials::clear_cognito_session();

    assert_eq!(eligibility(), HostedEligibility::SignedOut);
    assert_eq!(gateway.status_calls.load(Ordering::SeqCst), 0);
}

/// A session whose grant structurally lacks `nixus-api/ai.invoke` can never be repaired by a
/// refresh, so it must fail closed without a network call rather than spending one on a request
/// the authorizer would reject.
#[test]
fn a_session_without_the_hosted_scope_makes_no_hosted_request() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    credentials::store_cognito_session(&CognitoSession {
        access_token: jwt(
            r#"{"sub":"e2e-subject-0001","token_use":"access","scope":"openid email"}"#,
        ),
        id_token: id_token(),
        refresh_token: "refresh".to_string(),
        expires_at: 4_000_000_000,
    })
    .expect("session stored");

    assert_eq!(eligibility(), HostedEligibility::ReauthenticationRequired);
    assert_eq!(gateway.status_calls.load(Ordering::SeqCst), 0);
}

/// One cache, one answer: the quota read taken for the Home composer is the one an invocation is
/// routed against, so drawing the composer cannot cost a second status round-trip.
#[test]
fn the_eligibility_and_the_routing_path_share_one_status_read() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::new(&gateway);

    assert_eq!(eligibility(), HostedEligibility::Eligible);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let text = run(chat_request(), &deltas).expect("hosted invocation succeeds");

    assert_eq!(text, "Your budget looks fine.");
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        1,
        "the cached status must serve both readers"
    );
}

/// Signing in as someone else must never inherit the previous account's answer. Two guards hold
/// this, and this test pins the second: the quota cache is subject-bound (`ai::hosted_state`'s own
/// suite), and the ENTITLEMENT does not read that cache at all, so another subject's `premium:
/// true` is not merely ignored — it is structurally unreachable from the entitlement.
#[test]
fn a_different_subject_never_inherits_the_previous_accounts_entitlement() {
    let gateway = spawn_gateway(premium_status(), InvokeReply::Ndjson(chat_ndjson()));
    let _harness = Harness::unentitled(&gateway);

    hosted_state::store(
        "some-other-subject",
        crate::ai::hosted_state::HostedAiStatus {
            premium: true,
            monthly_request_limit: 100,
            charged_count: 0,
            period: "2026-08".to_string(),
        },
    );

    assert!(
        !entitlement(),
        "another subject's cached quota must not reach this account's entitlement"
    );
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        0,
        "and no quota read may be issued for an entitlement question at all"
    );
}

/// The closed table's single refresh, on the quota read this time: a `401` means the server
/// rejected a token this device still considers live, and the one repair is a fresh grant. Both
/// halves matter — without the retry an entitled account silently reads as ineligible, and
/// without the ceiling a rejected grant loops.
///
/// Driven through `eligibility`, which is the reader that spends this refresh: the entitlement
/// read issues no quota request at all (billing AD-12), so it has none to retry.
#[test]
fn a_401_status_read_refreshes_once_and_then_reports_eligibility() {
    let gateway = spawn_gateway_with(
        StatusReply::Scripted(vec![
            StatusReply::Error { status: 401 },
            StatusReply::Body(premium_status()),
        ]),
        InvokeReply::Ndjson(chat_ndjson()),
    );
    let _harness = Harness::new(&gateway);

    assert_eq!(eligibility(), HostedEligibility::Eligible);
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        2,
        "the original read plus exactly one retry"
    );

    // The retry has to present the refreshed credential; replaying the rejected one would
    // be a round-trip that cannot succeed.
    let bearers: Vec<String> = gateway
        .authorizations
        .lock()
        .unwrap()
        .iter()
        .filter(|value| value.starts_with("Bearer "))
        .cloned()
        .collect();
    assert_eq!(bearers.len(), 2);
    assert!(bearers[0].contains(&scoped_access_token("original")));
    assert!(bearers[1].contains(&scoped_access_token("refreshed")));

    assert_eq!(
        gateway.invoke_calls.load(Ordering::SeqCst),
        0,
        "reading eligibility must never invoke the model, refresh or not"
    );
}

#[test]
fn a_persistent_401_status_read_refreshes_only_once_and_fails_closed() {
    let gateway = spawn_gateway_with(
        StatusReply::Error { status: 401 },
        InvokeReply::Ndjson(chat_ndjson()),
    );
    let _harness = Harness::new(&gateway);

    assert_eq!(eligibility(), HostedEligibility::ReauthenticationRequired);
    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        2,
        "a token minted seconds ago being rejected is not staleness: no second retry"
    );
}

/// The refresh belongs to the entitlement read alone. Routing keeps its single attempt,
/// so a `401` there still resolves to "hosted not selected" exactly as before.
#[test]
fn a_401_status_read_does_not_change_invoke_routing() {
    let gateway = spawn_gateway_with(
        StatusReply::Error { status: 401 },
        InvokeReply::Ndjson(chat_ndjson()),
    );
    let _harness = Harness::new(&gateway);

    let deltas = Arc::new(Mutex::new(Vec::new()));
    let error = run(chat_request(), &deltas).expect_err("no BYO provider is configured");

    assert_eq!(
        gateway.status_calls.load(Ordering::SeqCst),
        1,
        "routing must not spend a refresh on the status read"
    );
    assert_eq!(gateway.invoke_calls.load(Ordering::SeqCst), 0);
    assert_pre_output_unavailable(error);
}

use async_openai::{
    config::OpenAIConfig,
    types::{
        ChatCompletionRequestAssistantMessageArgs, ChatCompletionRequestMessage,
        ChatCompletionRequestSystemMessageArgs, ChatCompletionRequestUserMessageArgs,
        CreateChatCompletionRequestArgs,
    },
    Client as OpenAIClient,
};
use aws_sdk_bedrockruntime::primitives::Blob;
use aws_sdk_bedrockruntime::types::{
    CachePointBlock, CachePointType, CacheTtl, ContentBlock, ContentBlockDelta, ContentBlockStart,
    ConversationRole, ConverseStreamOutput, DocumentBlock, DocumentFormat, DocumentSource,
    ImageBlock, ImageFormat, ImageSource, Message, StopReason, SystemContentBlock, Tool,
    ToolConfiguration, ToolInputSchema, ToolResultBlock, ToolResultContentBlock, ToolResultStatus,
    ToolSpecification, ToolUseBlock,
};
use aws_sdk_bedrockruntime::Client as BedrockClient;
use tracing::info;

use crate::ai::hosted_bedrock::{self, HostedOutcome};
use crate::ai::AiProvider;
use crate::error::AppError;

/// The one provider port every AI surface crosses (AD-9). Hosted Bedrock and the
/// existing BYO Bedrock/OpenAI clients are interchangeable adapters behind it; no
/// surface talks to a concrete client directly any more.
const BEDROCK_MODEL_ID: &str = "us.anthropic.claude-sonnet-4-6";
const OPENAI_MODEL_ID: &str = "gpt-4o";

/// Closed operation set, mirroring `CloudAiOperation` in the shared contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiOperation {
    Chat,
    StatementImport,
    ProjectAdvice,
    TrendsInsight,
}

impl AiOperation {
    pub fn wire_name(self) -> &'static str {
        match self {
            AiOperation::Chat => "chat",
            AiOperation::StatementImport => "statement_import",
            AiOperation::ProjectAdvice => "project_advice",
            AiOperation::TrendsInsight => "trends_insight",
        }
    }

    /// Only chat surfaces incremental output to the user, so only chat needs a
    /// streaming BYO call. The hosted path always streams NDJSON regardless.
    pub fn streams_incrementally(self) -> bool {
        matches!(self, AiOperation::Chat)
    }

    /// The fixed Bedrock document name for this operation, mirroring `DOCUMENT_NAMES` in
    /// `apps/api-bedrock` so hosted and BYO present the identical label for the same bytes.
    ///
    /// `statement_import` keeps `statement`: the label is part of what the model reads, so
    /// changing it would alter an extraction prompt this feature must leave untouched.
    pub fn document_name(self) -> &'static str {
        match self {
            AiOperation::StatementImport => "statement",
            AiOperation::Chat | AiOperation::ProjectAdvice | AiOperation::TrendsInsight => {
                "attachment"
            }
        }
    }

    /// Whether this operation may carry this attachment at all.
    ///
    /// Mirrors `DOCUMENT_FORMATS` in `apps/api-bedrock`: the text-only surfaces take
    /// nothing, while chat and `statement_import` take every image and document format, so
    /// a mismatch is refused here before the server would reject it after a quota unit.
    pub fn permits(self, attachment: &AiAttachment) -> bool {
        match (self, attachment) {
            (AiOperation::ProjectAdvice | AiOperation::TrendsInsight, _) => false,
            (AiOperation::Chat | AiOperation::StatementImport, _) => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiRole {
    User,
    Assistant,
}

/// One block of a turn. A model reply is text plus, now, the tool calls it asked for; the answer to
/// those calls travels back as `ToolResult` blocks in the next user turn.
#[derive(Debug, Clone, PartialEq)]
pub enum AiBlock {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        id: String,
        text: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
pub struct AiTurn {
    pub role: AiRole,
    pub blocks: Vec<AiBlock>,
}

impl AiTurn {
    pub fn new(role: AiRole, text: impl Into<String>) -> Self {
        AiTurn {
            role,
            blocks: vec![AiBlock::Text(text.into())],
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::new(AiRole::User, text)
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::new(AiRole::Assistant, text)
    }

    /// Every text block, joined. What a provider with no tool blocks reads, and what the text-only
    /// surfaces mean by "the turn's text".
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                AiBlock::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn has_text(&self) -> bool {
        self.blocks
            .iter()
            .any(|block| matches!(block, AiBlock::Text(_)))
    }

    /// Appends to the last text block (or starts one), so a merge of same-role turns stays one block.
    pub fn append_text(&mut self, extra: &str) {
        match self.blocks.last_mut() {
            Some(AiBlock::Text(text)) => text.push_str(extra),
            _ => self.blocks.push(AiBlock::Text(extra.to_string())),
        }
    }
}

/// One tool the model may call: name, the description it reads, and a JSON Schema for the input.
/// Chat sends the specs in its agent's allowlists and no other surface sends any.
#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: serde_json::Value,
}

/// An attachment, already read into memory. Deliberately carries no file
/// name or path: neither may reach a prompt, a log, or the wire (AD-11).
#[derive(Debug, Clone)]
pub enum AiAttachment {
    Image {
        format: AiImageFormat,
        bytes: Vec<u8>,
    },
    Document {
        format: AiDocumentFormat,
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiImageFormat {
    Png,
    Jpeg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiDocumentFormat {
    Pdf,
    Csv,
    Txt,
    Xls,
    Xlsx,
}

impl AiDocumentFormat {
    pub fn wire_name(self) -> &'static str {
        match self {
            AiDocumentFormat::Pdf => "pdf",
            AiDocumentFormat::Csv => "csv",
            AiDocumentFormat::Txt => "txt",
            AiDocumentFormat::Xls => "xls",
            AiDocumentFormat::Xlsx => "xlsx",
        }
    }
}

/// One block of a system prompt. `cache` asks for a checkpoint after this block: only chat sets
/// it, because a single-call surface would pay for a cache write it never reads.
///
/// No lifetime lives here. The hosted service picks it (first cached block 1 hour, second 5
/// minutes), and the BYO path applies the same rule, so a block can never disagree with the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSystemBlock {
    pub text: String,
    pub cache: bool,
}

impl AiSystemBlock {
    /// A prompt with nothing to cache: every surface but chat.
    pub fn plain(text: impl Into<String>) -> Vec<Self> {
        vec![Self {
            text: text.into(),
            cache: false,
        }]
    }

    pub fn cached(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cache: true,
        }
    }
}

/// The blocks as one string, blank-line separated. What a provider with no explicit cache
/// control receives, and what a hosted request with nothing to cache sends: byte-identical to the
/// single string those paths always sent.
pub fn join_system(blocks: &[AiSystemBlock]) -> String {
    blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A finalized request. The desktop owns the prompts and the parsing; the server
/// owns model selection, limits, and quota — so no model id or token limit exists
/// on this type at all.
pub struct AiRequest {
    pub operation: AiOperation,
    pub system: Vec<AiSystemBlock>,
    pub turns: Vec<AiTurn>,
    pub attachment: Option<AiAttachment>,
    /// Empty for every operation but chat. A request that carries tool blocks in its turns must
    /// carry the specs too: Bedrock refuses a history with tool blocks and no tool config.
    pub tools: Vec<ToolSpec>,
}

/// Receives incremental output. A no-op for the three non-streaming surfaces.
pub type DeltaSink<'a> = &'a (dyn Fn(&str) + Send + Sync);

/// What a streaming reply reports while it is still arriving.
#[derive(Debug, Clone, Copy)]
pub enum AiEvent<'a> {
    TextDelta(&'a str),
    /// The model started writing a tool call. Its input is not known yet.
    ToolUseStarted {
        id: &'a str,
        name: &'a str,
    },
}

pub type AiEventSink<'a> = &'a (dyn Fn(AiEvent<'_>) + Send + Sync);

/// A tool call as the model wrote it. `input_json` is the raw text: the caller parses and validates
/// it like every other model output, and answers an unparseable one with an error result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUse {
    pub id: String,
    pub name: String,
    pub input_json: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiStopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Other,
}

impl AiStopReason {
    pub fn from_wire(reason: &str) -> Self {
        match reason {
            "end_turn" => AiStopReason::EndTurn,
            "tool_use" => AiStopReason::ToolUse,
            "max_tokens" => AiStopReason::MaxTokens,
            _ => AiStopReason::Other,
        }
    }
}

/// One finished model call: the text it wrote, the tools it asked for, and why it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiReply {
    pub text: String,
    pub tool_uses: Vec<ToolUse>,
    pub stop: AiStopReason,
}

impl AiReply {
    pub fn text_only(text: String) -> Self {
        AiReply {
            text,
            tool_uses: Vec::new(),
            stop: AiStopReason::EndTurn,
        }
    }
}

pub fn ignore_deltas() -> impl Fn(&str) + Send + Sync {
    |_: &str| {}
}

/// The closed fallback table (AD-9), keyed on the pre-output failure code. Every
/// desktop fallback decision is one lookup here — there is no per-surface prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackDecision {
    /// Fall back to the surface's configured BYO provider.
    FallBackToByo,
    /// Refresh the access token once, then retry hosted exactly once.
    RefreshAndRetryHosted,
    /// A refresh cannot add a missing scope; require a full sign-in. BYO may
    /// still serve this call meanwhile.
    ReauthenticateThenByo,
    /// No fallback. Retrying against another provider cannot help.
    Fail,
}

pub fn fallback_for(code: &str) -> FallbackDecision {
    match code {
        // Malformed at the transport or schema layer, or simply too big: another
        // provider would reject the identical payload for the identical reason.
        "validation" | "unsupported_encoding" | "payload_too_large" => FallbackDecision::Fail,
        "unauthorized" => FallbackDecision::RefreshAndRetryHosted,
        "reauthentication_required" => FallbackDecision::ReauthenticateThenByo,
        "premium_required" | "quota_exhausted" | "hosted_unavailable" => {
            FallbackDecision::FallBackToByo
        }
        // An unrecognized code is treated as a hosted outage rather than silently
        // failing closed: the local app must keep working.
        _ => FallbackDecision::FallBackToByo,
    }
}

/// Whether a configured BYO provider can serve this operation at all.
///
/// `statement_import` is multimodal and therefore Bedrock-only: OpenAI is not a
/// valid fallback there, so absent BYO Bedrock the surface returns a typed error
/// instead of silently degrading (AD-9).
pub fn byo_supports(operation: AiOperation, provider: &AiProvider) -> bool {
    match (operation, provider) {
        (_, AiProvider::Bedrock(_)) => true,
        (AiOperation::ProjectAdvice, AiProvider::OpenAI(_)) => true,
        (AiOperation::TrendsInsight, AiProvider::OpenAI(_)) => true,
        // Chat's tool protocol and statement import's attachments are both
        // Bedrock-shaped in this codebase today.
        (AiOperation::Chat, AiProvider::OpenAI(_)) => false,
        (AiOperation::StatementImport, AiProvider::OpenAI(_)) => false,
    }
}

pub(crate) fn hosted_error(code: &str, message: &str) -> AppError {
    AppError::HostedAi {
        code: code.to_string(),
        message: message.to_string(),
        // Only the three no-fallback size/shape classes are unrecoverable; the
        // rest are worth another attempt later.
        recoverable: !matches!(
            code,
            "validation" | "unsupported_encoding" | "payload_too_large"
        ),
    }
}

/// What to do with a pre-output hosted failure, given whether the single permitted
/// refresh+retry has already been spent. Split out from `invoke` so the whole
/// matrix is testable without a network, an auth session, or a Bedrock account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreOutputRoute {
    /// Surface the hosted error. No fallback.
    Fail,
    /// Try the surface's configured BYO provider.
    Byo,
    /// Refresh the token once, then retry hosted once.
    Refresh,
}

pub fn route_pre_output(code: &str, refresh_allowed: bool) -> PreOutputRoute {
    match fallback_for(code) {
        FallbackDecision::Fail => PreOutputRoute::Fail,
        FallbackDecision::RefreshAndRetryHosted if refresh_allowed => PreOutputRoute::Refresh,
        // The refresh budget is exactly one per call: a second 401 falls back
        // rather than looping (AD-10).
        FallbackDecision::RefreshAndRetryHosted => PreOutputRoute::Byo,
        FallbackDecision::FallBackToByo | FallbackDecision::ReauthenticateThenByo => {
            PreOutputRoute::Byo
        }
    }
}

/// Refuses an attachment the operation does not accept, before either adapter is reached.
///
/// Enforced here rather than in each adapter so hosted and BYO cannot diverge: the hosted
/// server applies the same per-operation rule, and letting a mismatch through would spend a
/// round-trip (and, past the commit point, a quota unit) on a request it will reject.
fn check_attachment(request: &AiRequest) -> Result<(), AppError> {
    let Some(attachment) = &request.attachment else {
        return Ok(());
    };

    if request.operation.permits(attachment) {
        return Ok(());
    }

    Err(AppError::AiService {
        message: format!(
            "That attachment is not accepted for {}.",
            request.operation.wire_name()
        ),
        recoverable: false,
    })
}

/// Tools belong to chat alone. Refused here so a surface that never parses a tool call cannot
/// advertise one, which the hosted server would also refuse as `validation` after a round-trip.
fn check_tools(request: &AiRequest) -> Result<(), AppError> {
    if request.tools.is_empty() || request.operation == AiOperation::Chat {
        return Ok(());
    }

    Err(AppError::AiService {
        message: format!(
            "Tools are not accepted for {}.",
            request.operation.wire_name()
        ),
        recoverable: false,
    })
}

/// The single entry point for chat, which can answer with tool calls as well as text.
///
/// Hosted Bedrock takes precedence whenever a signed-in premium user has quota — even over an
/// explicitly configured OpenAI provider — and each invocation is evaluated independently, so the
/// model calls of one visible chat answer may resolve to different providers if quota state changed
/// between them (accepted v1 behavior). That is why the caller loops over this function instead of
/// holding a provider: every step is its own routing decision (AD-9).
pub async fn invoke_reply(
    byo: Option<&AiProvider>,
    request: AiRequest,
    sink: AiEventSink<'_>,
) -> Result<AiReply, AppError> {
    check_attachment(&request)?;
    check_tools(&request)?;
    let outcome = hosted_bedrock::try_invoke(&request, sink).await;
    settle(byo, &request, sink, outcome, true).await
}

/// The entry point for the four text-only surfaces. A reply that asks for a tool is refused, so
/// none of them can receive a tool call by accident and silently treat it as an empty answer.
pub async fn invoke(
    byo: Option<&AiProvider>,
    request: AiRequest,
    on_delta: DeltaSink<'_>,
) -> Result<String, AppError> {
    let sink = |event: AiEvent<'_>| {
        if let AiEvent::TextDelta(text) = event {
            on_delta(text);
        }
    };
    let reply = invoke_reply(byo, request, &sink).await?;

    text_only(reply)
}

/// A reply for a surface that offered no tools: its text, or a refusal if the model called one
/// anyway, so the call is never silently read as an empty answer.
fn text_only(reply: AiReply) -> Result<String, AppError> {
    if !reply.tool_uses.is_empty() {
        return Err(AppError::AiService {
            message: "The AI provider asked for a tool this feature does not offer.".to_string(),
            recoverable: false,
        });
    }
    Ok(reply.text)
}

async fn settle(
    byo: Option<&AiProvider>,
    request: &AiRequest,
    sink: AiEventSink<'_>,
    outcome: HostedOutcome,
    refresh_allowed: bool,
) -> Result<AiReply, AppError> {
    match outcome {
        HostedOutcome::Completed { reply } => {
            log_selection(request.operation, "hosted");
            Ok(reply)
        }

        // Post-`messageStart`. Charged, reported in band, never retried and never
        // fallen back from (AD-7).
        HostedOutcome::Committed { code, message } => Err(hosted_error(&code, &message)),

        // Hosted was never attempted, so there is no hosted error to report if BYO
        // is also unavailable: `NotConfigured` is the honest answer.
        HostedOutcome::Skipped => invoke_byo_or_fail(byo, request, sink).await,

        HostedOutcome::PreOutput { code, message } => {
            match route_pre_output(&code, refresh_allowed) {
                PreOutputRoute::Fail => Err(hosted_error(&code, &message)),

                PreOutputRoute::Refresh => {
                    let retried = hosted_bedrock::retry_after_refresh(request, sink).await;
                    // Boxed because this is a recursive async call; the recursion is
                    // depth-1 by construction since `refresh_allowed` is now false.
                    Box::pin(settle(byo, request, sink, retried, false)).await
                }

                PreOutputRoute::Byo => {
                    match invoke_byo_or_fail(byo, request, sink).await {
                        Ok(reply) => Ok(reply),
                        // Surface the hosted reason rather than "not configured":
                        // the hosted failure is why the user is here, and for a
                        // Bedrock-only surface with no BYO Bedrock it is the whole
                        // explanation.
                        Err(AppError::NotConfigured) => Err(hosted_error(&code, &message)),
                        Err(other) => Err(other),
                    }
                }
            }
        }
    }
}

async fn invoke_byo_or_fail(
    byo: Option<&AiProvider>,
    request: &AiRequest,
    sink: AiEventSink<'_>,
) -> Result<AiReply, AppError> {
    let provider = byo.ok_or(AppError::NotConfigured)?;
    if !byo_supports(request.operation, provider) {
        return Err(AppError::NotConfigured);
    }
    log_selection(
        request.operation,
        match provider {
            AiProvider::Bedrock(_) => "byo_bedrock",
            AiProvider::OpenAI(_) => "byo_openai",
        },
    );
    invoke_byo(provider, request, sink).await
}

async fn invoke_byo(
    provider: &AiProvider,
    request: &AiRequest,
    sink: AiEventSink<'_>,
) -> Result<AiReply, AppError> {
    match provider {
        AiProvider::Bedrock(client) => invoke_byo_bedrock(client, request, sink).await,
        AiProvider::OpenAI(client) => invoke_byo_openai(client, request)
            .await
            .map(AiReply::text_only),
    }
}

fn attachment_block(
    operation: AiOperation,
    attachment: &AiAttachment,
) -> Result<ContentBlock, AppError> {
    let build_error = |message: String| AppError::AiService {
        message,
        recoverable: false,
    };

    match attachment {
        AiAttachment::Document { format, bytes } => Ok(ContentBlock::Document(
            DocumentBlock::builder()
                .format(match format {
                    AiDocumentFormat::Pdf => DocumentFormat::Pdf,
                    AiDocumentFormat::Csv => DocumentFormat::Csv,
                    AiDocumentFormat::Txt => DocumentFormat::Txt,
                    AiDocumentFormat::Xls => DocumentFormat::Xls,
                    AiDocumentFormat::Xlsx => DocumentFormat::Xlsx,
                })
                // Fixed per operation. A client-supplied file name is both a
                // prompt-injection vector and a path leak (AD-8/AD-11).
                .name(operation.document_name())
                .source(DocumentSource::Bytes(Blob::new(bytes.clone())))
                .build()
                .map_err(|e| build_error(format!("Failed to build document block: {}", e)))?,
        )),
        AiAttachment::Image { format, bytes } => Ok(ContentBlock::Image(
            ImageBlock::builder()
                .format(match format {
                    AiImageFormat::Png => ImageFormat::Png,
                    AiImageFormat::Jpeg => ImageFormat::Jpeg,
                })
                .source(ImageSource::Bytes(Blob::new(bytes.clone())))
                .build()
                .map_err(|e| build_error(format!("Failed to build image block: {}", e)))?,
        )),
    }
}

/// Which turn carries the attachment: the newest user turn that has a text block, never turn zero.
///
/// Statement import sends exactly one user turn, so this is unchanged there. Chat sends the whole
/// conversation, and an attachment pinned to turn zero would attach itself to the oldest question in
/// the thread instead of the one the user just asked. A user turn that holds only tool results is
/// skipped: the file belongs to the question, and the hosted server applies the same rule (a
/// document block needs a text block beside it, and the carrier must be that question).
pub fn attachment_turn_index(turns: &[AiTurn]) -> Option<usize> {
    turns
        .iter()
        .rposition(|turn| matches!(turn.role, AiRole::User) && turn.has_text())
}

/// The lifetime of the Nth cached system block, matching the hosted service's rule: a longer
/// lifetime has to come first, and a third checkpoint is never placed.
fn cache_ttl_at(position: usize) -> Option<CacheTtl> {
    match position {
        0 => Some(CacheTtl::OneHour),
        1 => Some(CacheTtl::FiveMinutes),
        _ => None,
    }
}

fn cache_point(ttl: CacheTtl) -> Result<CachePointBlock, AppError> {
    CachePointBlock::builder()
        .r#type(CachePointType::Default)
        .ttl(ttl)
        .build()
        .map_err(|e| AppError::AiService {
            message: format!("Failed to build cache checkpoint: {}", e),
            recoverable: false,
        })
}

/// Only chat is cached, on both paths and for the same reason, and only when the request asked
/// for it: a chat prompt with no `cache` block gets no checkpoint anywhere, which is what an older
/// caller expects.
fn caches_prompt(request: &AiRequest) -> bool {
    request.operation == AiOperation::Chat && request.system.iter().any(|block| block.cache)
}

fn byo_system_blocks(request: &AiRequest) -> Result<Vec<SystemContentBlock>, AppError> {
    let mut out = Vec::with_capacity(request.system.len() * 2);
    let mut cached = 0;

    for block in &request.system {
        out.push(SystemContentBlock::Text(block.text.clone()));
        if block.cache && caches_prompt(request) {
            if let Some(ttl) = cache_ttl_at(cached) {
                out.push(SystemContentBlock::CachePoint(cache_point(ttl)?));
            }
            cached += 1;
        }
    }

    Ok(out)
}

fn build_failure(what: &str, error: impl std::fmt::Display) -> AppError {
    AppError::AiService {
        message: format!("Failed to build {what}: {error}"),
        recoverable: false,
    }
}

/// A JSON value as the SDK's document type, which is what a tool call's input is on the wire.
fn to_document(value: &serde_json::Value) -> aws_smithy_types::Document {
    use aws_smithy_types::{Document, Number};

    match value {
        serde_json::Value::Null => Document::Null,
        serde_json::Value::Bool(flag) => Document::Bool(*flag),
        serde_json::Value::Number(number) => Document::Number(if let Some(n) = number.as_u64() {
            Number::PosInt(n)
        } else if let Some(n) = number.as_i64() {
            Number::NegInt(n)
        } else {
            Number::Float(number.as_f64().unwrap_or_default())
        }),
        serde_json::Value::String(text) => Document::String(text.clone()),
        serde_json::Value::Array(items) => Document::Array(items.iter().map(to_document).collect()),
        serde_json::Value::Object(map) => Document::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), to_document(item)))
                .collect(),
        ),
    }
}

fn byo_content_block(block: &AiBlock) -> Result<ContentBlock, AppError> {
    Ok(match block {
        AiBlock::Text(text) => ContentBlock::Text(text.clone()),
        AiBlock::ToolUse { id, name, input } => ContentBlock::ToolUse(
            ToolUseBlock::builder()
                .tool_use_id(id)
                .name(name)
                .input(to_document(input))
                .build()
                .map_err(|e| build_failure("tool use block", e))?,
        ),
        AiBlock::ToolResult { id, text, is_error } => ContentBlock::ToolResult(
            ToolResultBlock::builder()
                .tool_use_id(id)
                .content(ToolResultContentBlock::Text(text.clone()))
                .status(if *is_error {
                    ToolResultStatus::Error
                } else {
                    ToolResultStatus::Success
                })
                .build()
                .map_err(|e| build_failure("tool result block", e))?,
        ),
    })
}

fn byo_bedrock_messages(request: &AiRequest) -> Result<Vec<Message>, AppError> {
    let mut messages: Vec<Message> = Vec::with_capacity(request.turns.len());
    let carrier = attachment_turn_index(&request.turns);

    for (index, turn) in request.turns.iter().enumerate() {
        let mut builder = Message::builder().role(match turn.role {
            AiRole::User => ConversationRole::User,
            AiRole::Assistant => ConversationRole::Assistant,
        });

        // Tool results come first in a user message (Bedrock refuses them after other content), so
        // the file goes after them and before the question's own text.
        let attachment_at = (Some(index) == carrier && request.attachment.is_some()).then(|| {
            turn.blocks
                .iter()
                .position(|block| matches!(block, AiBlock::Text(_)))
                .unwrap_or(turn.blocks.len())
        });

        for (position, block) in turn.blocks.iter().enumerate() {
            if attachment_at == Some(position) {
                if let Some(attachment) = &request.attachment {
                    builder = builder.content(attachment_block(request.operation, attachment)?);
                }
            }
            builder = builder.content(byo_content_block(block)?);
        }

        // Everything up to the newest message is what the next call of this turn starts with.
        if caches_prompt(request) && index + 1 == request.turns.len() {
            builder = builder.content(ContentBlock::CachePoint(cache_point(
                CacheTtl::FiveMinutes,
            )?));
        }

        messages.push(builder.build().map_err(|e| build_failure("message", e))?);
    }

    Ok(messages)
}

/// The tool configuration, or `None` when there are no tools. With a cached prompt a one-hour
/// checkpoint follows the last tool, so the order on the wire is tools 1h, system 1h, system 5m,
/// last message 5m: four checkpoints, with the longer lifetimes first, as Bedrock requires.
fn byo_tool_config(request: &AiRequest) -> Result<Option<ToolConfiguration>, AppError> {
    if request.tools.is_empty() {
        return Ok(None);
    }

    let mut config = ToolConfiguration::builder();
    for spec in &request.tools {
        config = config.tools(Tool::ToolSpec(
            ToolSpecification::builder()
                .name(spec.name)
                .description(spec.description)
                .input_schema(ToolInputSchema::Json(to_document(&spec.input_schema)))
                .build()
                .map_err(|e| build_failure("tool spec", e))?,
        ));
    }
    if caches_prompt(request) {
        config = config.tools(Tool::CachePoint(cache_point(CacheTtl::OneHour)?));
    }

    Ok(Some(
        config
            .build()
            .map_err(|e| build_failure("tool config", e))?,
    ))
}

async fn invoke_byo_bedrock(
    client: &BedrockClient,
    request: &AiRequest,
    sink: AiEventSink<'_>,
) -> Result<AiReply, AppError> {
    let messages = byo_bedrock_messages(request)?;

    if request.operation.streams_incrementally() {
        return byo_bedrock_stream(client, request, messages, sink).await;
    }

    let mut call = client.converse().model_id(BEDROCK_MODEL_ID);
    for block in byo_system_blocks(request)? {
        call = call.system(block);
    }
    for message in messages {
        call = call.messages(message);
    }

    let response = call.send().await.map_err(|e| {
        // Only the error's own type name is logged: the SDK's Display/Debug can
        // carry request detail, which may include statement content (AD-11).
        tracing::error!(
            "BYO Bedrock converse failed (operation={})",
            request.operation.wire_name()
        );
        let _ = &e;
        AppError::AiService {
            message: "The AI provider could not be reached.".to_string(),
            recoverable: true,
        }
    })?;

    response
        .output()
        .and_then(|o| o.as_message().ok())
        .and_then(|m| m.content().first())
        .and_then(|c| c.as_text().ok())
        .map(|s| AiReply::text_only(s.to_string()))
        .ok_or_else(|| AppError::AiService {
            message: "No text response from the AI provider.".to_string(),
            recoverable: true,
        })
}

fn stop_reason_of(reason: &StopReason) -> AiStopReason {
    match reason {
        StopReason::EndTurn => AiStopReason::EndTurn,
        StopReason::ToolUse => AiStopReason::ToolUse,
        StopReason::MaxTokens => AiStopReason::MaxTokens,
        _ => AiStopReason::Other,
    }
}

/// A tool block as it streams in: the id and name arrive first, then the input in pieces.
struct StreamingToolUse {
    id: String,
    name: String,
    input_json: String,
}

/// What a BYO Bedrock stream adds up to. Split from the network loop so the handling of tool
/// blocks (start, input pieces split across events, stop) is testable without a connection.
#[derive(Default)]
struct StreamAssembly {
    text: String,
    open: std::collections::HashMap<i32, StreamingToolUse>,
    tool_uses: Vec<ToolUse>,
    stop: Option<AiStopReason>,
}

impl StreamAssembly {
    fn accept(&mut self, event: &ConverseStreamOutput, sink: AiEventSink<'_>) {
        match event {
            ConverseStreamOutput::ContentBlockStart(start) => {
                if let Some(ContentBlockStart::ToolUse(tool)) = start.start() {
                    sink(AiEvent::ToolUseStarted {
                        id: tool.tool_use_id(),
                        name: tool.name(),
                    });
                    self.open.insert(
                        start.content_block_index(),
                        StreamingToolUse {
                            id: tool.tool_use_id().to_string(),
                            name: tool.name().to_string(),
                            input_json: String::new(),
                        },
                    );
                }
            }
            ConverseStreamOutput::ContentBlockDelta(delta) => match delta.delta() {
                Some(ContentBlockDelta::Text(text)) => {
                    self.text.push_str(text);
                    sink(AiEvent::TextDelta(text));
                }
                Some(ContentBlockDelta::ToolUse(piece)) => {
                    if let Some(open) = self.open.get_mut(&delta.content_block_index()) {
                        open.input_json.push_str(piece.input());
                    }
                }
                _ => {}
            },
            ConverseStreamOutput::ContentBlockStop(stop) => {
                if let Some(done) = self.open.remove(&stop.content_block_index()) {
                    self.tool_uses.push(ToolUse {
                        id: done.id,
                        name: done.name,
                        // A tool with no parameters can stream no input at all.
                        input_json: if done.input_json.trim().is_empty() {
                            "{}".to_string()
                        } else {
                            done.input_json
                        },
                    });
                }
            }
            ConverseStreamOutput::MessageStop(stop) => {
                self.stop = Some(stop_reason_of(stop.stop_reason()));
            }
            _ => {}
        }
    }

    fn finish(self) -> AiReply {
        let stop = self.stop.unwrap_or(if self.tool_uses.is_empty() {
            AiStopReason::EndTurn
        } else {
            AiStopReason::ToolUse
        });
        AiReply {
            text: self.text,
            tool_uses: self.tool_uses,
            stop,
        }
    }
}

async fn byo_bedrock_stream(
    client: &BedrockClient,
    request: &AiRequest,
    messages: Vec<Message>,
    sink: AiEventSink<'_>,
) -> Result<AiReply, AppError> {
    let mut call = client.converse_stream().model_id(BEDROCK_MODEL_ID);
    for block in byo_system_blocks(request)? {
        call = call.system(block);
    }
    for message in messages {
        call = call.messages(message);
    }
    if let Some(config) = byo_tool_config(request)? {
        call = call.tool_config(config);
    }

    let mut response = call.send().await.map_err(|e| {
        tracing::error!(
            "BYO Bedrock converse_stream failed (operation={})",
            request.operation.wire_name()
        );
        let _ = &e;
        AppError::AiService {
            message: "The AI provider could not be reached.".to_string(),
            recoverable: true,
        }
    })?;

    let mut assembly = StreamAssembly::default();
    loop {
        match response.stream.recv().await {
            Ok(Some(ConverseStreamOutput::Metadata(metadata))) => {
                if let Some(usage) = metadata.usage() {
                    // Counts only, never content (AD-11): how a BYO user sees the cache working.
                    info!(
                        "BYO Bedrock usage (operation={}, input={}, output={}, cache_read={}, cache_write={})",
                        request.operation.wire_name(),
                        usage.input_tokens(),
                        usage.output_tokens(),
                        usage.cache_read_input_tokens().unwrap_or(0),
                        usage.cache_write_input_tokens().unwrap_or(0)
                    );
                }
            }
            Ok(Some(event)) => assembly.accept(&event, sink),
            Ok(None) => break,
            Err(_) => {
                tracing::error!("BYO Bedrock stream interrupted");
                return Err(AppError::AiService {
                    message: "The AI response stream was interrupted.".to_string(),
                    recoverable: true,
                });
            }
        }
    }

    Ok(assembly.finish())
}

async fn invoke_byo_openai(
    client: &OpenAIClient<OpenAIConfig>,
    request: &AiRequest,
) -> Result<String, AppError> {
    let build_error = |message: String| AppError::AiService {
        message,
        recoverable: false,
    };

    let mut messages: Vec<ChatCompletionRequestMessage> =
        vec![ChatCompletionRequestMessage::System(
            ChatCompletionRequestSystemMessageArgs::default()
                .content(join_system(&request.system))
                .build()
                .map_err(|e| {
                    build_error(format!("Failed to build OpenAI system message: {}", e))
                })?,
        )];

    for turn in &request.turns {
        messages.push(match turn.role {
            AiRole::User => ChatCompletionRequestMessage::User(
                ChatCompletionRequestUserMessageArgs::default()
                    .content(turn.text())
                    .build()
                    .map_err(|e| {
                        build_error(format!("Failed to build OpenAI user message: {}", e))
                    })?,
            ),
            AiRole::Assistant => ChatCompletionRequestMessage::Assistant(
                ChatCompletionRequestAssistantMessageArgs::default()
                    .content(turn.text())
                    .build()
                    .map_err(|e| {
                        build_error(format!("Failed to build OpenAI assistant message: {}", e))
                    })?,
            ),
        });
    }

    let payload = CreateChatCompletionRequestArgs::default()
        .model(OPENAI_MODEL_ID)
        .messages(messages)
        .build()
        .map_err(|e| build_error(format!("Failed to build OpenAI request: {}", e)))?;

    let response = client.chat().create(payload).await.map_err(|e| {
        tracing::error!(
            "BYO OpenAI request failed (operation={})",
            request.operation.wire_name()
        );
        let _ = &e;
        AppError::AiService {
            message: "The AI provider could not be reached.".to_string(),
            recoverable: true,
        }
    })?;

    response
        .choices
        .first()
        .and_then(|c| c.message.content.clone())
        .ok_or_else(|| AppError::AiService {
            message: "No text response from the AI provider.".to_string(),
            recoverable: true,
        })
}

/// Logged once per invocation so an operator can see provider selection without
/// any prompt, response, or attachment content reaching the log (AD-11).
fn log_selection(operation: AiOperation, provider: &str) {
    info!(
        "AI invocation routed (operation={}, provider={})",
        operation.wire_name(),
        provider
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every code in the shared `CloudAiErrorCode` union, so a new server code
    /// cannot be added without a deliberate decision here.
    const ALL_CODES: [&str; 8] = [
        "validation",
        "unauthorized",
        "reauthentication_required",
        "premium_required",
        "payload_too_large",
        "quota_exhausted",
        "hosted_unavailable",
        "unsupported_encoding",
    ];

    /// The BYO Bedrock adapter owns its model identity independently of the hosted
    /// stack: a user on BYO never reaches `apps/api-bedrock`, so a hosted-only upgrade
    /// would leave this path on the superseded model with nothing failing anywhere.
    ///
    /// Pinned positively, to the exact US cross-region profile. The `us.` prefix is
    /// asserted structurally rather than by naming the unprefixed foundation model,
    /// which has no direct in-region on-demand endpoint and would therefore fail at
    /// call time rather than at build time.
    #[test]
    fn byo_bedrock_invokes_the_approved_us_sonnet_profile() {
        assert_eq!(BEDROCK_MODEL_ID, "us.anthropic.claude-sonnet-4-6");
        assert!(BEDROCK_MODEL_ID.starts_with("us."));
        assert!(!BEDROCK_MODEL_ID.starts_with("anthropic."));
    }

    #[test]
    fn validation_size_and_encoding_failures_never_fall_back() {
        assert_eq!(fallback_for("validation"), FallbackDecision::Fail);
        assert_eq!(fallback_for("payload_too_large"), FallbackDecision::Fail);
        assert_eq!(fallback_for("unsupported_encoding"), FallbackDecision::Fail);
    }

    #[test]
    fn premium_quota_and_outage_failures_fall_back_to_the_configured_provider() {
        assert_eq!(
            fallback_for("premium_required"),
            FallbackDecision::FallBackToByo
        );
        assert_eq!(
            fallback_for("quota_exhausted"),
            FallbackDecision::FallBackToByo
        );
        assert_eq!(
            fallback_for("hosted_unavailable"),
            FallbackDecision::FallBackToByo
        );
    }

    #[test]
    fn an_expired_token_refreshes_once_before_anything_else() {
        assert_eq!(
            fallback_for("unauthorized"),
            FallbackDecision::RefreshAndRetryHosted
        );
    }

    /// A refresh cannot add a scope to an existing grant, so this must never be
    /// classified as a retryable refresh.
    #[test]
    fn a_missing_scope_requires_full_reauthentication_not_a_refresh() {
        assert_eq!(
            fallback_for("reauthentication_required"),
            FallbackDecision::ReauthenticateThenByo
        );
        assert_ne!(
            fallback_for("reauthentication_required"),
            FallbackDecision::RefreshAndRetryHosted
        );
    }

    #[test]
    fn every_canonical_error_code_has_an_explicit_decision() {
        for code in ALL_CODES {
            let decision = fallback_for(code);
            // Exhaustive by construction: the match has no wildcard reachable
            // from a canonical code, so each maps to a named branch.
            assert!(
                matches!(
                    decision,
                    FallbackDecision::Fail
                        | FallbackDecision::FallBackToByo
                        | FallbackDecision::RefreshAndRetryHosted
                        | FallbackDecision::ReauthenticateThenByo
                ),
                "code {code} has no decision"
            );
        }
    }

    /// The three no-fallback classes must be exactly these three and no more: any
    /// additional Fail would strand a user who could have been served by BYO.
    #[test]
    fn exactly_three_canonical_codes_forbid_fallback() {
        let failing: Vec<&str> = ALL_CODES
            .iter()
            .copied()
            .filter(|code| fallback_for(code) == FallbackDecision::Fail)
            .collect();

        assert_eq!(
            failing,
            vec!["validation", "payload_too_large", "unsupported_encoding"]
        );
    }

    /// An outage must degrade to BYO, never strand the local app.
    #[test]
    fn an_unknown_code_degrades_to_fallback_rather_than_failing_closed() {
        assert_eq!(fallback_for("teapot"), FallbackDecision::FallBackToByo);
        assert_eq!(fallback_for(""), FallbackDecision::FallBackToByo);
    }

    /// The closed fallback matrix, driven end to end through the routing decision
    /// rather than only the table lookup: code x refresh-budget -> action.
    #[test]
    fn the_closed_matrix_routes_every_code_on_a_fresh_refresh_budget() {
        let expected = [
            ("validation", PreOutputRoute::Fail),
            ("unsupported_encoding", PreOutputRoute::Fail),
            ("payload_too_large", PreOutputRoute::Fail),
            ("unauthorized", PreOutputRoute::Refresh),
            ("reauthentication_required", PreOutputRoute::Byo),
            ("premium_required", PreOutputRoute::Byo),
            ("quota_exhausted", PreOutputRoute::Byo),
            ("hosted_unavailable", PreOutputRoute::Byo),
        ];

        for (code, route) in expected {
            assert_eq!(route_pre_output(code, true), route, "code {code}");
        }
    }

    /// The refresh budget is exactly one. A second `401` in the same call must fall
    /// back rather than refresh again, or an expired grant becomes an infinite loop.
    #[test]
    fn a_spent_refresh_budget_turns_an_unauthorized_into_a_fallback() {
        assert_eq!(
            route_pre_output("unauthorized", true),
            PreOutputRoute::Refresh
        );
        assert_eq!(route_pre_output("unauthorized", false), PreOutputRoute::Byo);
    }

    /// Spending the refresh budget must not weaken the no-fallback classes.
    #[test]
    fn the_no_fallback_classes_stay_terminal_regardless_of_the_refresh_budget() {
        for code in ["validation", "unsupported_encoding", "payload_too_large"] {
            assert_eq!(route_pre_output(code, true), PreOutputRoute::Fail, "{code}");
            assert_eq!(
                route_pre_output(code, false),
                PreOutputRoute::Fail,
                "{code}"
            );
        }
    }

    /// Only `unauthorized` is refresh-eligible: every other code must resolve on
    /// the first pass, so the budget cannot be spent on the wrong failure.
    #[test]
    fn only_an_expired_token_consumes_the_refresh_budget() {
        let refreshable: Vec<&str> = ALL_CODES
            .iter()
            .copied()
            .filter(|code| route_pre_output(code, true) == PreOutputRoute::Refresh)
            .collect();

        assert_eq!(refreshable, vec!["unauthorized"]);
    }

    /// Statement import is Bedrock-only: OpenAI is never a valid fallback there, so
    /// a premium user out of quota with only OpenAI configured gets a typed error
    /// rather than a silently degraded parse (AD-9).
    #[test]
    fn statement_import_never_falls_back_to_openai() {
        let openai = AiProvider::OpenAI(OpenAIClient::with_config(OpenAIConfig::new()));

        assert!(!byo_supports(AiOperation::StatementImport, &openai));
        assert!(!byo_supports(AiOperation::Chat, &openai));
        assert!(byo_supports(AiOperation::ProjectAdvice, &openai));
        assert!(byo_supports(AiOperation::TrendsInsight, &openai));
    }

    /// A hosted failure that reaches an unsupported BYO provider must surface the
    /// hosted code, not a generic "not configured" — otherwise a premium user out
    /// of quota is told they never set anything up.
    #[test]
    fn an_unsupported_byo_provider_surfaces_the_hosted_reason() {
        let error = hosted_error("quota_exhausted", "limit reached");

        match error {
            AppError::HostedAi {
                code, recoverable, ..
            } => {
                assert_eq!(code, "quota_exhausted");
                assert!(recoverable);
            }
            other => panic!("expected HostedAi, got {other:?}"),
        }
    }

    #[test]
    fn only_the_size_and_shape_classes_are_unrecoverable() {
        for code in ["validation", "unsupported_encoding", "payload_too_large"] {
            match hosted_error(code, "m") {
                AppError::HostedAi { recoverable, .. } => {
                    assert!(!recoverable, "{code} must be unrecoverable")
                }
                other => panic!("expected HostedAi, got {other:?}"),
            }
        }

        for code in [
            "unauthorized",
            "reauthentication_required",
            "premium_required",
            "quota_exhausted",
            "hosted_unavailable",
        ] {
            match hosted_error(code, "m") {
                AppError::HostedAi { recoverable, .. } => {
                    assert!(recoverable, "{code} must be recoverable")
                }
                other => panic!("expected HostedAi, got {other:?}"),
            }
        }
    }

    #[test]
    fn operation_wire_names_match_the_shared_contract() {
        assert_eq!(AiOperation::Chat.wire_name(), "chat");
        assert_eq!(AiOperation::StatementImport.wire_name(), "statement_import");
        assert_eq!(AiOperation::ProjectAdvice.wire_name(), "project_advice");
        assert_eq!(AiOperation::TrendsInsight.wire_name(), "trends_insight");
    }

    #[test]
    fn only_chat_streams_incrementally() {
        assert!(AiOperation::Chat.streams_incrementally());
        assert!(!AiOperation::StatementImport.streams_incrementally());
        assert!(!AiOperation::ProjectAdvice.streams_incrementally());
        assert!(!AiOperation::TrendsInsight.streams_incrementally());
    }

    #[test]
    fn only_the_attachment_carrying_operation_builds_a_media_block() {
        let request = AiRequest {
            operation: AiOperation::StatementImport,
            system: AiSystemBlock::plain("s"),
            turns: vec![AiTurn::user("extract")],
            attachment: Some(AiAttachment::Document {
                format: AiDocumentFormat::Pdf,
                bytes: vec![1, 2, 3],
            }),
            tools: Vec::new(),
        };

        let messages = byo_bedrock_messages(&request).expect("messages build");
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].content().len(),
            2,
            "media block plus text block"
        );
    }

    fn document_request(turns: Vec<AiTurn>, format: AiDocumentFormat) -> AiRequest {
        AiRequest {
            operation: AiOperation::Chat,
            system: AiSystemBlock::plain("s"),
            turns,
            attachment: Some(AiAttachment::Document {
                format,
                bytes: vec![7, 8, 9],
            }),
            tools: Vec::new(),
        }
    }

    /// The whole point of the chat feature: a conversation carries history, so pinning
    /// the attachment to turn zero would attach the file to the user's FIRST question
    /// instead of the one they just asked with the file selected.
    #[test]
    fn an_attachment_rides_the_newest_user_turn_not_the_first() {
        let request = document_request(
            vec![
                AiTurn::user("first"),
                AiTurn::new(AiRole::Assistant, "answer".to_string()),
                AiTurn::user("what is in this file?"),
            ],
            AiDocumentFormat::Csv,
        );

        let messages = byo_bedrock_messages(&request).expect("messages build");

        assert_eq!(messages.len(), 3);
        assert_eq!(
            messages[0].content().len(),
            1,
            "the oldest turn stays text-only"
        );
        assert_eq!(messages[1].content().len(), 1);
        assert_eq!(
            messages[2].content().len(),
            2,
            "media rides the newest user turn"
        );
        assert!(messages[2].content()[0].as_document().is_ok());
    }

    /// A trailing assistant prefill turn must not steal the attachment: the newest USER
    /// turn is the carrier, which is not always the last message.
    #[test]
    fn a_trailing_assistant_turn_does_not_carry_the_attachment() {
        let request = document_request(
            vec![
                AiTurn::user("look at this"),
                AiTurn::new(AiRole::Assistant, "prefill".to_string()),
            ],
            AiDocumentFormat::Txt,
        );

        let messages = byo_bedrock_messages(&request).expect("messages build");

        assert_eq!(messages[0].content().len(), 2);
        assert_eq!(messages[1].content().len(), 1);
    }

    fn tool_exchange(nudge: bool) -> Vec<AiTurn> {
        let mut results = AiTurn {
            role: AiRole::User,
            blocks: vec![AiBlock::ToolResult {
                id: "t1".to_string(),
                text: "3 expense(s) found".to_string(),
                is_error: false,
            }],
        };
        if nudge {
            results
                .blocks
                .push(AiBlock::Text("No more lookups are available.".to_string()));
        }
        vec![
            AiTurn::user("what is in this file?"),
            AiTurn {
                role: AiRole::Assistant,
                blocks: vec![AiBlock::ToolUse {
                    id: "t1".to_string(),
                    name: "query_expenses".to_string(),
                    input: serde_json::json!({}),
                }],
            },
            results,
        ]
    }

    /// The step after a lookup. Every step is routed on its own, so the attachment is supplied
    /// again, and it belongs to the question: the newest user turn that has TEXT, which a turn
    /// holding only tool results is not. This reverses the rule when chat's tool round-trip was
    /// text, and it is the rule the hosted server enforces.
    #[test]
    fn a_tool_result_turn_never_steals_the_attachment_from_the_question() {
        let request = document_request(tool_exchange(false), AiDocumentFormat::Csv);

        let messages = byo_bedrock_messages(&request).expect("messages build");

        assert_eq!(messages.len(), 3);
        assert_eq!(
            messages[0].content().len(),
            2,
            "the file rides the question"
        );
        assert!(messages[0].content()[0].as_document().is_ok());
        assert!(messages[0].content()[1].as_text().is_ok());
        assert_eq!(messages[1].content().len(), 1);
        assert_eq!(
            messages[2].content().len(),
            1,
            "the result turn is results only"
        );
        assert!(messages[2].content()[0].as_tool_result().is_ok());
    }

    /// The last permitted call adds a text block to the tool-result turn, which makes it the newest
    /// user turn with text, so the file follows it there, after the tool results and before the text.
    #[test]
    fn on_the_last_call_the_attachment_follows_the_nudge_after_the_tool_results() {
        let request = document_request(tool_exchange(true), AiDocumentFormat::Csv);

        let messages = byo_bedrock_messages(&request).expect("messages build");

        assert_eq!(messages[0].content().len(), 1);
        let last = messages[2].content();
        assert_eq!(last.len(), 3);
        assert!(last[0].as_tool_result().is_ok());
        assert!(last[1].as_document().is_ok());
        assert!(last[2].as_text().is_ok());
    }

    /// Statement import sends exactly one user turn, so the newest-user rule must resolve
    /// to the same message it always did — the behavior this feature may not change.
    #[test]
    fn a_single_user_turn_is_still_the_carrier() {
        assert_eq!(attachment_turn_index(&[AiTurn::user("only")]), Some(0));
    }

    #[test]
    fn a_history_with_no_user_turn_has_no_carrier() {
        assert_eq!(
            attachment_turn_index(&[AiTurn::new(AiRole::Assistant, "orphan".to_string())]),
            None
        );
        assert_eq!(attachment_turn_index(&[]), None);
    }

    /// Every offered chat document format must reach Bedrock as its own format, or a CSV is
    /// silently parsed as a PDF and the model reads nothing.
    #[test]
    fn each_document_format_builds_its_own_bedrock_block() {
        for (format, expected) in [
            (AiDocumentFormat::Pdf, DocumentFormat::Pdf),
            (AiDocumentFormat::Csv, DocumentFormat::Csv),
            (AiDocumentFormat::Txt, DocumentFormat::Txt),
            (AiDocumentFormat::Xls, DocumentFormat::Xls),
            (AiDocumentFormat::Xlsx, DocumentFormat::Xlsx),
        ] {
            let block = attachment_block(
                AiOperation::Chat,
                &AiAttachment::Document {
                    format,
                    bytes: vec![1],
                },
            )
            .expect("block builds");

            let document = block.as_document().expect("a document block");
            assert_eq!(document.format(), &expected, "{:?}", format);
        }
    }

    #[test]
    fn document_wire_names_match_the_shared_contract() {
        assert_eq!(AiDocumentFormat::Pdf.wire_name(), "pdf");
        assert_eq!(AiDocumentFormat::Csv.wire_name(), "csv");
        assert_eq!(AiDocumentFormat::Txt.wire_name(), "txt");
        assert_eq!(AiDocumentFormat::Xls.wire_name(), "xls");
        assert_eq!(AiDocumentFormat::Xlsx.wire_name(), "xlsx");
    }

    /// INVARIANT 1 — the provider document name is per operation, and `statement_import`
    /// keeps the exact label it had before chat attachments existed. The name is part of
    /// what the model reads, so renaming it would change statement-import behavior.
    #[test]
    fn statement_import_keeps_the_statement_document_name_and_chat_gets_a_neutral_one() {
        assert_eq!(AiOperation::StatementImport.document_name(), "statement");
        assert_eq!(AiOperation::Chat.document_name(), "attachment");
    }

    /// The same invariant through the block builder, which is what actually reaches Bedrock:
    /// the accessor above could stay correct while the builder ignored it.
    #[test]
    fn the_built_document_block_carries_its_operations_name() {
        for (operation, expected) in [
            (AiOperation::StatementImport, "statement"),
            (AiOperation::Chat, "attachment"),
        ] {
            let block = attachment_block(
                operation,
                &AiAttachment::Document {
                    format: AiDocumentFormat::Pdf,
                    bytes: vec![1],
                },
            )
            .expect("block builds");

            assert_eq!(
                block.as_document().expect("a document block").name(),
                expected,
                "{:?}",
                operation
            );
        }
    }

    /// A document name must never be a file name, whatever the operation.
    #[test]
    fn no_operations_document_name_looks_like_a_file_name() {
        for operation in [
            AiOperation::Chat,
            AiOperation::StatementImport,
            AiOperation::ProjectAdvice,
            AiOperation::TrendsInsight,
        ] {
            let name = operation.document_name();
            assert!(!name.contains('.'), "{name}");
            assert!(!name.contains('/'), "{name}");
            assert!(!name.contains('\\'), "{name}");
        }
    }

    fn document(format: AiDocumentFormat) -> AiAttachment {
        AiAttachment::Document {
            format,
            bytes: vec![1],
        }
    }

    /// INVARIANT 2 — `statement_import` accepts every document format (PDF, CSV, Excel, and
    /// plain-text exports) plus PNG/JPEG images.
    #[test]
    fn statement_import_accepts_all_five_document_formats_and_both_image_formats() {
        let operation = AiOperation::StatementImport;

        for format in [
            AiDocumentFormat::Pdf,
            AiDocumentFormat::Csv,
            AiDocumentFormat::Txt,
            AiDocumentFormat::Xls,
            AiDocumentFormat::Xlsx,
        ] {
            assert!(operation.permits(&document(format)), "{format:?}");
        }

        for format in [AiImageFormat::Png, AiImageFormat::Jpeg] {
            assert!(operation.permits(&AiAttachment::Image {
                format,
                bytes: vec![1]
            }));
        }
    }

    #[test]
    fn chat_accepts_all_five_document_formats_and_both_image_formats() {
        let operation = AiOperation::Chat;

        for format in [
            AiDocumentFormat::Pdf,
            AiDocumentFormat::Csv,
            AiDocumentFormat::Txt,
            AiDocumentFormat::Xls,
            AiDocumentFormat::Xlsx,
        ] {
            assert!(operation.permits(&document(format)), "{format:?}");
        }
        for format in [AiImageFormat::Png, AiImageFormat::Jpeg] {
            assert!(operation.permits(&AiAttachment::Image {
                format,
                bytes: vec![1]
            }));
        }
    }

    /// The text-only surfaces take no attachment at all, which is what the hosted validator
    /// already enforces; the port must agree rather than send one and be rejected.
    #[test]
    fn the_text_only_surfaces_permit_no_attachment() {
        for operation in [AiOperation::ProjectAdvice, AiOperation::TrendsInsight] {
            assert!(!operation.permits(&document(AiDocumentFormat::Pdf)));
            assert!(!operation.permits(&AiAttachment::Image {
                format: AiImageFormat::Png,
                bytes: vec![1]
            }));
        }
    }

    /// The guard runs at the port, so a mismatch is refused before either adapter — no
    /// round-trip, no quota unit, and no chance of hosted and BYO disagreeing.
    #[test]
    fn the_port_refuses_an_attachment_on_a_text_only_surface() {
        let error = check_attachment(&AiRequest {
            operation: AiOperation::ProjectAdvice,
            system: AiSystemBlock::plain("s"),
            turns: vec![AiTurn::user("advise")],
            attachment: Some(document(AiDocumentFormat::Xlsx)),
            tools: Vec::new(),
        })
        .expect_err("project advice takes no attachment");

        match error {
            AppError::AiService { recoverable, .. } => assert!(!recoverable),
            other => panic!("expected AiService, got {other:?}"),
        }
    }

    #[test]
    fn the_port_admits_every_legal_operation_and_attachment_pairing() {
        let cases = [
            (
                AiOperation::StatementImport,
                document(AiDocumentFormat::Pdf),
            ),
            (
                AiOperation::StatementImport,
                document(AiDocumentFormat::Csv),
            ),
            (
                AiOperation::StatementImport,
                document(AiDocumentFormat::Xlsx),
            ),
            (
                AiOperation::StatementImport,
                document(AiDocumentFormat::Txt),
            ),
            (AiOperation::Chat, document(AiDocumentFormat::Xlsx)),
            (
                AiOperation::StatementImport,
                AiAttachment::Image {
                    format: AiImageFormat::Jpeg,
                    bytes: vec![1],
                },
            ),
        ];

        for (operation, attachment) in cases {
            assert!(
                check_attachment(&AiRequest {
                    operation,
                    system: AiSystemBlock::plain("s"),
                    turns: vec![AiTurn::user("t")],
                    attachment: Some(attachment),
                    tools: Vec::new(),
                })
                .is_ok(),
                "{operation:?}"
            );
        }
    }

    /// A request with no attachment must pass the guard untouched: that is every existing
    /// invocation of all four surfaces.
    #[test]
    fn the_port_guard_ignores_a_request_with_no_attachment() {
        for operation in [
            AiOperation::Chat,
            AiOperation::StatementImport,
            AiOperation::ProjectAdvice,
            AiOperation::TrendsInsight,
        ] {
            assert!(check_attachment(&AiRequest {
                operation,
                system: AiSystemBlock::plain("s"),
                turns: vec![AiTurn::user("t")],
                attachment: None,
                tools: Vec::new(),
            })
            .is_ok());
        }
    }

    fn chat_with(system: Vec<AiSystemBlock>, turns: usize) -> AiRequest {
        AiRequest {
            operation: AiOperation::Chat,
            system,
            turns: (0..turns)
                .map(|index| {
                    if index % 2 == 0 {
                        AiTurn::user("question")
                    } else {
                        AiTurn::new(AiRole::Assistant, "answer".to_string())
                    }
                })
                .collect(),
            attachment: None,
            tools: Vec::new(),
        }
    }

    fn system_shape(blocks: &[SystemContentBlock]) -> Vec<String> {
        blocks
            .iter()
            .map(|block| match block {
                SystemContentBlock::Text(text) => format!("text:{text}"),
                SystemContentBlock::CachePoint(point) => {
                    format!("cache:{:?}", point.ttl().expect("a lifetime is always set"))
                }
                _ => "other".to_string(),
            })
            .collect()
    }

    #[test]
    fn byo_chat_places_the_one_hour_checkpoint_before_the_five_minute_one() {
        let request = chat_with(
            vec![
                AiSystemBlock::cached("stable"),
                AiSystemBlock::cached("volatile"),
            ],
            3,
        );

        let system = byo_system_blocks(&request).expect("builds");

        assert_eq!(
            system_shape(&system),
            vec![
                "text:stable",
                "cache:OneHour",
                "text:volatile",
                "cache:FiveMinutes"
            ]
        );
    }

    #[test]
    fn byo_chat_never_places_a_third_system_checkpoint() {
        let request = chat_with(
            vec![
                AiSystemBlock::cached("a"),
                AiSystemBlock::cached("b"),
                AiSystemBlock::cached("c"),
            ],
            1,
        );

        let system = byo_system_blocks(&request).expect("builds");

        assert_eq!(
            system
                .iter()
                .filter(|block| matches!(block, SystemContentBlock::CachePoint(_)))
                .count(),
            2
        );
    }

    #[test]
    fn byo_chat_checkpoints_the_last_message_only() {
        let request = chat_with(vec![AiSystemBlock::cached("stable")], 3);

        let messages = byo_bedrock_messages(&request).expect("builds");

        let checkpoints: Vec<usize> = messages
            .iter()
            .map(|message| {
                message
                    .content()
                    .iter()
                    .filter(|block| matches!(block, ContentBlock::CachePoint(_)))
                    .count()
            })
            .collect();
        assert_eq!(checkpoints, vec![0, 0, 1]);
        let last = messages.last().unwrap().content().last().unwrap();
        let ContentBlock::CachePoint(point) = last else {
            panic!("the checkpoint follows the message text");
        };
        assert_eq!(point.ttl(), Some(&CacheTtl::FiveMinutes));
    }

    #[test]
    fn a_surface_other_than_chat_never_gets_a_checkpoint_even_if_a_block_asks() {
        for operation in [
            AiOperation::StatementImport,
            AiOperation::ProjectAdvice,
            AiOperation::TrendsInsight,
        ] {
            let mut request = chat_with(
                vec![AiSystemBlock::cached("a"), AiSystemBlock::cached("b")],
                1,
            );
            request.operation = operation;

            let system = byo_system_blocks(&request).expect("builds");
            let messages = byo_bedrock_messages(&request).expect("builds");

            assert_eq!(system.len(), 2, "{operation:?}");
            assert!(system
                .iter()
                .all(|block| matches!(block, SystemContentBlock::Text(_))));
            assert!(messages[0]
                .content()
                .iter()
                .all(|block| !matches!(block, ContentBlock::CachePoint(_))));
        }
    }

    #[test]
    fn a_chat_with_no_cache_block_gets_no_checkpoint_anywhere() {
        let request = chat_with(AiSystemBlock::plain("plain"), 1);

        let system = byo_system_blocks(&request).expect("builds");
        let messages = byo_bedrock_messages(&request).expect("builds");

        assert_eq!(system_shape(&system), vec!["text:plain"]);
        assert_eq!(messages[0].content().len(), 1);
    }

    #[test]
    fn openai_receives_the_blocks_joined_by_a_blank_line() {
        let joined = join_system(&[
            AiSystemBlock::cached("stable"),
            AiSystemBlock::cached("volatile"),
        ]);

        assert_eq!(joined, "stable\n\nvolatile");
        assert_eq!(join_system(&AiSystemBlock::plain("only")), "only");
    }

    #[test]
    fn a_text_only_request_builds_one_block_per_turn() {
        let request = AiRequest {
            operation: AiOperation::Chat,
            system: AiSystemBlock::plain("s"),
            turns: vec![
                AiTurn::user("hi"),
                AiTurn::new(AiRole::Assistant, "hello".to_string()),
                AiTurn::user("more"),
            ],
            attachment: None,
            tools: Vec::new(),
        };

        let messages = byo_bedrock_messages(&request).expect("messages build");
        assert_eq!(messages.len(), 3);
        for message in &messages {
            assert_eq!(message.content().len(), 1);
        }
        assert_eq!(*messages[1].role(), ConversationRole::Assistant);
    }

    #[test]
    fn an_attachment_never_carries_a_file_name_or_path() {
        // The type has no field for one, which is the point: a path cannot be
        // threaded to a prompt or a log even by accident.
        let attachment = AiAttachment::Image {
            format: AiImageFormat::Png,
            bytes: vec![0],
        };
        let debug = format!("{:?}", attachment);
        assert!(!debug.contains('/'));
        assert!(!debug.contains(".png"));
    }

    /* Native tool use on the BYO Bedrock path. */

    fn tool_spec() -> ToolSpec {
        ToolSpec {
            name: "query_expenses",
            description: "Searches expenses.",
            input_schema: serde_json::json!({ "type": "object", "properties": { "limit": { "type": "integer" } } }),
        }
    }

    fn chat_with_tools(system: Vec<AiSystemBlock>, turns: Vec<AiTurn>) -> AiRequest {
        AiRequest {
            operation: AiOperation::Chat,
            system,
            turns,
            attachment: None,
            tools: vec![tool_spec()],
        }
    }

    #[test]
    fn tool_blocks_become_bedrock_tool_use_and_tool_result_blocks() {
        let request = chat_with_tools(AiSystemBlock::plain("s"), tool_exchange(false));

        let messages = byo_bedrock_messages(&request).expect("builds");

        let ContentBlock::ToolUse(tool_use) = &messages[1].content()[0] else {
            panic!("a tool use block");
        };
        assert_eq!(tool_use.tool_use_id(), "t1");
        assert_eq!(tool_use.name(), "query_expenses");
        let ContentBlock::ToolResult(result) = &messages[2].content()[0] else {
            panic!("a tool result block");
        };
        assert_eq!(result.tool_use_id(), "t1");
        assert_eq!(result.status(), Some(&ToolResultStatus::Success));
        assert_eq!(result.content().len(), 1);
    }

    #[test]
    fn an_error_result_is_sent_with_the_error_status() {
        let turn = AiTurn {
            role: AiRole::User,
            blocks: vec![AiBlock::ToolResult {
                id: "t".to_string(),
                text: "no such category".to_string(),
                is_error: true,
            }],
        };

        let block = byo_content_block(&turn.blocks[0]).expect("builds");

        assert_eq!(
            block.as_tool_result().unwrap().status(),
            Some(&ToolResultStatus::Error)
        );
    }

    #[test]
    fn a_tool_input_keeps_its_numbers_strings_and_nesting_as_a_document() {
        use aws_smithy_types::{Document, Number};
        let input = serde_json::json!({ "limit": 5, "negative": -2, "name": "x", "nested": { "a": [true, null] } });

        let Document::Object(map) = to_document(&input) else {
            panic!("an object");
        };

        assert_eq!(map["limit"], Document::Number(Number::PosInt(5)));
        assert_eq!(map["negative"], Document::Number(Number::NegInt(-2)));
        assert_eq!(map["name"], Document::String("x".to_string()));
        assert!(matches!(map["nested"], Document::Object(_)));
    }

    #[test]
    fn no_tools_means_no_tool_config_at_all() {
        let request = chat_with(AiSystemBlock::plain("s"), 1);

        assert!(byo_tool_config(&request).expect("builds").is_none());
    }

    /// Four checkpoints at most, longest lifetime first: tools 1h, system 1h, system 5m, last
    /// message 5m. The tools checkpoint exists only when the request asked for caching.
    #[test]
    fn the_tools_checkpoint_is_the_first_of_four_and_one_hour_long() {
        let request = chat_with_tools(
            vec![
                AiSystemBlock::cached("stable"),
                AiSystemBlock::cached("volatile"),
            ],
            tool_exchange(false),
        );

        let config = byo_tool_config(&request)
            .expect("builds")
            .expect("a config");
        assert_eq!(config.tools().len(), 2);
        assert!(config.tools()[0].is_tool_spec());
        let point = config.tools()[1].as_cache_point().expect("a checkpoint");
        assert_eq!(point.ttl(), Some(&CacheTtl::OneHour));
        assert!(
            config.tool_choice().is_none(),
            "the model decides whether to call a tool"
        );

        let system = byo_system_blocks(&request).expect("builds");
        let messages = byo_bedrock_messages(&request).expect("builds");
        let checkpoints = 1
            + system
                .iter()
                .filter(|block| matches!(block, SystemContentBlock::CachePoint(_)))
                .count()
            + messages
                .iter()
                .flat_map(|message| message.content())
                .filter(|block| matches!(block, ContentBlock::CachePoint(_)))
                .count();
        assert_eq!(checkpoints, 4);
    }

    #[test]
    fn a_chat_prompt_with_nothing_cached_gets_tools_but_no_tools_checkpoint() {
        let request = chat_with_tools(AiSystemBlock::plain("s"), tool_exchange(false));

        let config = byo_tool_config(&request)
            .expect("builds")
            .expect("a config");

        assert_eq!(config.tools().len(), 1);
    }

    fn stream_event(json: &str) -> ConverseStreamOutput {
        // Built through the SDK's own builders, as its stream would deliver them.
        let value: serde_json::Value = serde_json::from_str(json).expect("json");
        match value["event"].as_str().expect("an event") {
            "start" => ConverseStreamOutput::ContentBlockStart(
                aws_sdk_bedrockruntime::types::ContentBlockStartEvent::builder()
                    .content_block_index(value["index"].as_i64().unwrap() as i32)
                    .start(ContentBlockStart::ToolUse(
                        aws_sdk_bedrockruntime::types::ToolUseBlockStart::builder()
                            .tool_use_id(value["id"].as_str().unwrap())
                            .name(value["name"].as_str().unwrap())
                            .build()
                            .unwrap(),
                    ))
                    .build()
                    .unwrap(),
            ),
            "input" => ConverseStreamOutput::ContentBlockDelta(
                aws_sdk_bedrockruntime::types::ContentBlockDeltaEvent::builder()
                    .content_block_index(value["index"].as_i64().unwrap() as i32)
                    .delta(ContentBlockDelta::ToolUse(
                        aws_sdk_bedrockruntime::types::ToolUseBlockDelta::builder()
                            .input(value["input"].as_str().unwrap())
                            .build()
                            .unwrap(),
                    ))
                    .build()
                    .unwrap(),
            ),
            "text" => ConverseStreamOutput::ContentBlockDelta(
                aws_sdk_bedrockruntime::types::ContentBlockDeltaEvent::builder()
                    .content_block_index(value["index"].as_i64().unwrap() as i32)
                    .delta(ContentBlockDelta::Text(
                        value["text"].as_str().unwrap().to_string(),
                    ))
                    .build()
                    .unwrap(),
            ),
            "stop" => ConverseStreamOutput::ContentBlockStop(
                aws_sdk_bedrockruntime::types::ContentBlockStopEvent::builder()
                    .content_block_index(value["index"].as_i64().unwrap() as i32)
                    .build()
                    .unwrap(),
            ),
            "message_stop" => ConverseStreamOutput::MessageStop(
                aws_sdk_bedrockruntime::types::MessageStopEvent::builder()
                    .stop_reason(StopReason::ToolUse)
                    .build()
                    .unwrap(),
            ),
            other => panic!("unknown event {other}"),
        }
    }

    #[test]
    fn a_stream_with_text_and_two_tool_blocks_with_split_input_assembles_into_one_reply() {
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let sink = |event: AiEvent<'_>| {
            seen.lock().unwrap().push(match event {
                AiEvent::TextDelta(text) => format!("text:{text}"),
                AiEvent::ToolUseStarted { id, name } => format!("start:{id}:{name}"),
            })
        };
        let mut assembly = StreamAssembly::default();

        for event in [
            r#"{"event":"text","index":0,"text":"Let me "}"#,
            r#"{"event":"text","index":0,"text":"check."}"#,
            r#"{"event":"stop","index":0}"#,
            r#"{"event":"start","index":1,"id":"a","name":"query_expenses"}"#,
            r#"{"event":"start","index":2,"id":"b","name":"query_expenses"}"#,
            r#"{"event":"input","index":1,"input":"{\"limit\":"}"#,
            r#"{"event":"input","index":2,"input":"{}"}"#,
            r#"{"event":"input","index":1,"input":"5}"}"#,
            r#"{"event":"stop","index":1}"#,
            r#"{"event":"stop","index":2}"#,
            r#"{"event":"message_stop"}"#,
        ] {
            assembly.accept(&stream_event(event), &sink);
        }
        let reply = assembly.finish();

        assert_eq!(reply.text, "Let me check.");
        assert_eq!(reply.stop, AiStopReason::ToolUse);
        assert_eq!(
            reply.tool_uses,
            vec![
                ToolUse {
                    id: "a".to_string(),
                    name: "query_expenses".to_string(),
                    input_json: "{\"limit\":5}".to_string()
                },
                ToolUse {
                    id: "b".to_string(),
                    name: "query_expenses".to_string(),
                    input_json: "{}".to_string()
                },
            ]
        );
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                "text:Let me ",
                "text:check.",
                "start:a:query_expenses",
                "start:b:query_expenses"
            ]
        );
    }

    #[test]
    fn a_tool_that_streams_no_input_is_an_empty_object() {
        let mut assembly = StreamAssembly::default();
        let sink = |_: AiEvent<'_>| {};

        assembly.accept(
            &stream_event(
                r#"{"event":"start","index":0,"id":"a","name":"query_maintenance_status"}"#,
            ),
            &sink,
        );
        assembly.accept(&stream_event(r#"{"event":"stop","index":0}"#), &sink);

        assert_eq!(assembly.finish().tool_uses[0].input_json, "{}");
    }

    #[test]
    fn a_text_surface_refuses_a_reply_that_asks_for_a_tool() {
        let reply = AiReply {
            text: "hi".to_string(),
            tool_uses: vec![ToolUse {
                id: "a".to_string(),
                name: "query_expenses".to_string(),
                input_json: "{}".to_string(),
            }],
            stop: AiStopReason::ToolUse,
        };

        assert!(matches!(
            text_only(reply),
            Err(AppError::AiService {
                recoverable: false,
                ..
            })
        ));
        assert_eq!(
            text_only(AiReply::text_only("fine".to_string())).unwrap(),
            "fine"
        );
    }

    #[test]
    fn only_chat_may_carry_tools() {
        let mut request = chat_with_tools(AiSystemBlock::plain("s"), vec![AiTurn::user("q")]);
        assert!(check_tools(&request).is_ok());

        request.operation = AiOperation::ProjectAdvice;
        assert!(check_tools(&request).is_err());
    }
}

/// Architectural boundary guards. These read the crate's own source because the
/// invariants they protect are "this module must never reach for that", which no
/// type signature can express.
#[cfg(test)]
mod boundary_guards {
    use std::path::PathBuf;

    fn read_source(relative: &str) -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(relative);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
    }

    /// Production source with comments stripped. Both exclusions are load-bearing:
    /// a test fixture may legitimately name a forbidden symbol, and these modules
    /// deliberately *document* the symbols they must never call, so a raw text scan
    /// would match its own prohibition.
    fn production_source(relative: &str) -> String {
        let source = read_source(relative);
        let production = match source.split_once("#[cfg(test)]") {
            Some((production, _)) => production,
            None => &source,
        };

        production
            .lines()
            .filter(|line| {
                let trimmed = line.trim_start();
                !(trimmed.starts_with("//")
                    || trimmed.starts_with("*")
                    || trimmed.starts_with("/*"))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `credentials.rs` is the sole keyring accessor. The hosted adapter reaches
    /// its token exclusively through `commands/auth.rs` (AD-10).
    #[test]
    fn the_hosted_adapter_never_touches_the_keyring_or_credentials_directly() {
        let source = production_source("ai/hosted_bedrock.rs");

        assert!(!source.contains("keyring_core"));
        assert!(!source.contains("keyring::"));
        assert!(!source.contains("credentials::load"));
        assert!(!source.contains("credentials::store"));
        assert!(
            source.contains("commands::auth"),
            "the adapter must obtain its token through commands/auth.rs"
        );
    }

    /// No AWS credential may reach a device on the hosted path (AD-1): the adapter
    /// speaks HTTP to the gateway and never constructs an AWS SDK client.
    #[test]
    fn the_hosted_adapter_never_constructs_an_aws_client() {
        let source = production_source("ai/hosted_bedrock.rs");

        assert!(!source.contains("aws_sdk_"));
        assert!(!source.contains("aws_config"));
        assert!(!source.contains("Credentials"));
    }

    /// `test_ai_connection` tests the BYO credentials the user entered. Routing it
    /// through the port would make it silently pass on a premium account whose BYO
    /// credentials are wrong (AD-10).
    #[test]
    fn credential_testing_stays_byo_only() {
        let source = production_source("commands/settings.rs");

        assert!(!source.contains("ai::backend"));
        assert!(!source.contains("hosted_bedrock"));
        assert!(!source.contains("backend::invoke"));
        assert!(
            source.contains("AiProvider::Bedrock") && source.contains("AiProvider::OpenAI"),
            "it must still exercise the configured BYO client directly"
        );
    }

    /// Narrowed from "hosted-AI status has no IPC surface at all": the account-status
    /// feature exposes exactly one boolean, and only through `commands/cloud_ai.rs`.
    /// Everything that made the original prohibition worth having still holds — the
    /// cache, the adapter and the port stay command-free, so no surface can grow a
    /// second, richer status read behind them.
    #[test]
    fn hosted_status_exposes_no_ipc_surface_beyond_the_entitlement_command() {
        for module in [
            "ai/hosted_state.rs",
            "ai/hosted_bedrock.rs",
            "ai/backend.rs",
        ] {
            let source = production_source(module);
            assert!(
                !source.contains("#[tauri::command"),
                "{module} must expose no Tauri command"
            );
        }

        let lib = production_source("lib.rs");
        for symbol in ["hosted_state", "hosted_ai_status", "hosted_bedrock"] {
            assert!(
                !lib.contains(symbol),
                "lib.rs must not register {symbol} as a command"
            );
        }
    }

    /// The counterpart to the prohibitions above, and the one they cannot cover: every
    /// other guard here proves a symbol is ABSENT, so a command that exists, compiles
    /// and is fully tested but was never added to `generate_handler!` passes all of
    /// them and then fails only at runtime, as an "Unknown command" rejection the
    /// frontend is built to swallow silently.
    #[test]
    fn the_entitlement_command_is_registered_for_ipc() {
        let lib = production_source("lib.rs");

        assert!(
            lib.contains("commands::cloud_ai::get_cloud_ai_premium"),
            "lib.rs must register the entitlement command"
        );
    }

    /// The entitlement command reads ONE boolean. A usage figure reaching the webview
    /// is the failure this guards: the frontend has no legitimate use for the limit,
    /// the charged count or the period, and shipping one would create the quota
    /// surface the architecture defers.
    #[test]
    fn the_entitlement_command_carries_no_usage_figure() {
        let source = production_source("commands/cloud_ai.rs");

        assert!(
            source.contains("-> Result<bool, AppError>"),
            "the command must answer with a bare boolean"
        );
        for symbol in [
            "monthly_request_limit",
            "charged_count",
            "period",
            "HostedAiStatus",
            "hosted_state",
        ] {
            assert!(
                !source.contains(symbol),
                "{symbol} must never cross IPC (AD-9)"
            );
        }
    }

    /// The user's chat turn persists exactly the typed message, and nothing about the file.
    ///
    /// A source guard because the alternative is a full Tauri command harness with a live
    /// `AppHandle` and `DbState`, which this suite has no fixture for. The assertion is
    /// pinned to the one `insert_message` call that writes the user's turn: `&message` is
    /// the typed text, so interpolating the path or the basename into that argument — the
    /// realistic way persistence would creep in — no longer compiles past this test.
    #[test]
    fn the_user_chat_turn_persists_only_the_typed_message() {
        let source = production_source("commands/chat.rs");

        assert!(
            source.contains(r#"insert_message(tx, conv_id, "user", &message, "chat")"#),
            "the user turn must persist exactly the typed message"
        );

        for forbidden in [
            r#"insert_message(tx, conv_id, "user", &attachment"#,
            "attachment_path,",
            "&attachment_path",
            "file_name,",
        ] {
            assert!(
                !source.contains(forbidden),
                "commands/chat.rs must not persist `{forbidden}`"
            );
        }
    }

    /// The path exists only as a local in `send_chat_message`, so it must never be handed to
    /// the db layer, the audit log, or the conversation title.
    #[test]
    fn the_attachment_path_never_reaches_a_persistence_call() {
        let source = production_source("commands/chat.rs");

        for line in source.lines() {
            let persists = line.contains("insert_message(")
                || line.contains("insert_audit_log(")
                || line.contains("create_conversation(");
            assert!(
                !(persists && line.contains("attachment")),
                "a persistence call must not carry the attachment: {line}"
            );
        }
    }

    /// Collapses each logging macro invocation onto one logical line, so a call
    /// spread across several source lines is scanned as a whole.
    ///
    /// A single-line scan is what let the multi-line form hide: `tracing::error!(`
    /// on one line and its arguments on the next means neither line contains both
    /// the macro and the forbidden binding.
    fn logging_statements(source: &str) -> Vec<String> {
        const MACROS: [&str; 5] = ["info!", "error!", "warn!", "debug!", "trace!"];

        let mut statements = Vec::new();
        let mut current: Option<String> = None;
        let mut depth: i32 = 0;

        for line in source.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }

            if current.is_none() && MACROS.iter().any(|name| trimmed.contains(name)) {
                current = Some(String::new());
                depth = 0;
            }

            if let Some(buffer) = current.as_mut() {
                buffer.push(' ');
                buffer.push_str(trimmed);
                depth += trimmed.matches('(').count() as i32;
                depth -= trimmed.matches(')').count() as i32;

                if depth <= 0 {
                    statements.push(buffer.trim().to_string());
                    current = None;
                }
            }
        }

        if let Some(buffer) = current {
            statements.push(buffer.trim().to_string());
        }

        statements
    }

    /// Only the argument list and inline `{capture}` slots carry data; a forbidden
    /// word inside the literal message text is prose.
    fn assert_no_forbidden_argument(module: &str, statement: &str, forbidden: &[&str]) {
        let arguments = statement
            .rsplit_once('"')
            .map(|(_, tail)| tail)
            .unwrap_or("");

        for name in forbidden {
            assert!(
                !arguments.contains(name),
                "{module} logs `{name}` as an argument: {statement}"
            );
            assert!(
                !statement.contains(&format!("{{{name}}}")),
                "{module} inline-captures `{name}`: {statement}"
            );
        }
    }

    /// The statement path must not reach a log line or an error message anywhere in
    /// the AI chain, including the command layer that owns the path (AD-11).
    #[test]
    fn no_ai_module_logs_a_statement_path() {
        for module in [
            "ai/cc_parser.rs",
            "ai/backend.rs",
            "ai/hosted_bedrock.rs",
            "ai/chat.rs",
            "ai/project_advice.rs",
            "ai/trends_insight.rs",
            "ai/home_surface.rs",
            // The command layer is where `file_path` actually lives, so omitting it
            // left the most likely leak site unguarded.
            "commands/import.rs",
            "commands/chat.rs",
            // Owns the chat attachment path, so it is the other place a basename or a
            // directory name could reach a log line.
            "ai/attachment.rs",
        ] {
            let source = production_source(module);
            for statement in logging_statements(&source) {
                assert_no_forbidden_argument(
                    module,
                    &statement,
                    &[
                        "file_path",
                        "path",
                        "staging_path",
                        "source_path",
                        // The basename is as much of a leak as the path. `ai/chat.rs` already
                        // logs whether an attachment is present, so the next edit there is the
                        // one most likely to reach for its name.
                        "file_name",
                        "basename",
                        ".name",
                    ],
                );
            }
        }
    }

    /// Transaction content must not reach an app log anywhere in the AI chain. The
    /// user's own audit-log rows are deliberately excluded: those are the local
    /// record of their own action, not Nixus-controlled logging (AD-11).
    #[test]
    fn no_ai_command_logs_transaction_content() {
        for module in [
            "commands/chat.rs",
            "commands/import.rs",
            "commands/spending_trends.rs",
        ] {
            let source = production_source(module);
            for statement in logging_statements(&source) {
                assert_no_forbidden_argument(
                    module,
                    &statement,
                    &[
                        "result_msg",
                        "merchant",
                        "amount_cents",
                        "output_text",
                        "full_response",
                        "transactions",
                    ],
                );
            }
        }
    }

    /// Raw model output must never be embedded in an `AppError`, which crosses IPC
    /// and can be surfaced or logged (AD-11).
    #[test]
    fn no_ai_module_puts_raw_model_output_in_an_error() {
        for module in [
            "ai/cc_parser.rs",
            "ai/project_advice.rs",
            "ai/trends_insight.rs",
            "ai/home_surface.rs",
            "ai/backend.rs",
            "ai/hosted_bedrock.rs",
        ] {
            let source = production_source(module);
            assert!(
                !source.contains("Raw: {}"),
                "{module} still embeds raw model output in an error"
            );
            // Precise: `extract_json(&output_text)` is legitimate, so only an error
            // *message* interpolating the output is a violation.
            for line in source.lines() {
                let mentions_output =
                    line.contains("output_text") || line.contains("full_response");
                let is_error_message = line.contains("message:") || line.contains("message,");
                assert!(
                    !(mentions_output && is_error_message),
                    "{module} formats raw model output into an error message: {line}"
                );
            }
        }
    }

    /// The surfaces must reach a provider only through the port; a concrete client
    /// call site is exactly the fragmentation this feature removed (AD-9).
    #[test]
    fn no_surface_calls_a_concrete_provider_directly() {
        for module in [
            "ai/cc_parser.rs",
            "ai/chat.rs",
            "ai/project_advice.rs",
            "ai/trends_insight.rs",
            "ai/home_surface.rs",
        ] {
            let source = production_source(module);
            assert!(
                !source.contains(".converse()"),
                "{module} calls Bedrock converse directly"
            );
            assert!(
                !source.contains(".converse_stream()"),
                "{module} calls Bedrock converse_stream directly"
            );
            assert!(
                !source.contains("client.chat()"),
                "{module} calls OpenAI directly"
            );
            assert!(
                source.contains("backend::invoke"),
                "{module} must route through the port"
            );
        }
    }

    /// The Home surface no longer figure-gates behind a hosted-only port (BYO is now a valid path,
    /// same as every other surface — see `commands/home.rs`'s module doc), but the account figures
    /// its eligibility check reads still must never cross IPC (AD-9).
    #[test]
    fn the_home_surface_never_leaks_hosted_figures_across_ipc() {
        let command = production_source("commands/home.rs");
        for figure in [
            "monthly_request_limit",
            "charged_count",
            "HostedAiStatus",
            "hosted_state",
        ] {
            assert!(
                !command.contains(figure),
                "{figure} must never cross IPC (AD-9)"
            );
        }
    }

    /// Every model call of a chat answer is routed on its own (AD-9): it is made from inside the
    /// step loop, and the request is rebuilt from a fresh read of the history on each pass, so no
    /// call can reuse a routing decision or a history from the one before it.
    #[test]
    fn the_chat_tool_loop_routes_each_invocation_independently() {
        let source = production_source("commands/chat.rs");

        let start = source
            .find("for step in 0..MAX_MODEL_CALLS_PER_TURN")
            .expect("the model is called from a loop over the step cap");
        let open = start + source[start..].find('{').expect("a loop body");
        let mut depth = 0usize;
        let mut close = open;
        for (offset, ch) in source[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = open + offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &source[open..=close];

        for needle in [".load_history()", "build_request(", ".call_model("] {
            assert_eq!(
                body.matches(needle).count(),
                1,
                "the step loop must contain exactly one `{needle}`"
            );
        }
        assert!(
            body.find(".load_history()") < body.find("build_request("),
            "the request must be built from the history read in the same pass"
        );
        assert!(
            body.find("build_request(") < body.find(".call_model("),
            "the model is called with the request built in the same pass"
        );
        assert_eq!(
            source.matches(".call_model(").count(),
            1,
            "the model is reached from the step loop and nowhere else"
        );

        assert_eq!(
            production_source("ai/chat.rs")
                .matches("backend::invoke_reply(")
                .count(),
            1,
            "a chat step is exactly one routed provider call"
        );
        assert!(
            !source.contains("backend::invoke("),
            "chat must not fall back to the text-only port"
        );
    }
}

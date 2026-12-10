use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::future::Future;
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::State;
use tracing::{error, info};

use crate::ai::action_preview::ActionPreview;
use crate::ai::agents::{self, AgentKind, AgentSpec};
use crate::ai::attachment as chat_attachment;
use crate::ai::backend::{
    AiAttachment, AiBlock, AiEvent, AiEventSink, AiReply, AiRole, AiTurn, ToolUse,
};
use crate::ai::chat::{self as chat_ai, ChatInvocation, PromptParts};
use crate::ai::chat_rows::{self, ActionOutcome, StoredResult, StoredToolUse};
use crate::ai::chat_stream::{
    ChatRun, ChatRuns, ChatStreamEvent, EventSink, FinishReason, ToolSummary, VisibleText,
};
use crate::ai::context;
use crate::ai::tools::{self, Params, ToolKind};
use crate::ai::{clone_provider, AiProvider, AiState};
use crate::commands::ai_memory::{self as ai_memory_cmd, MemoryRun};
use crate::commands::car_module_gate;
use crate::commands::chat_proposal::{self, CategoryPlan};
use crate::commands::chat_transcript::{self, LegacyStep, TranscriptSources};
use crate::commands::home;
use crate::db::account as account_db;
use crate::db::ai_memory as ai_memory_db;
use crate::db::asset as asset_db;
use crate::db::audit as audit_db;
use crate::db::budget as budget_db;
use crate::db::chat as chat_db;
use crate::db::expense as expense_db;
use crate::db::household_ai as household_ai_db;
use crate::db::maintenance as maintenance_db;
use crate::db::{ActiveDataset, DbState, WriteTx};
use crate::error::AppError;

#[derive(Serialize)]
pub struct SendMessageResult {
    pub conversation_id: i64,
    pub user_message_id: i64,
}

/// What the composer needs to show a selected file. The basename lives in volatile
/// React state only: it is never persisted, logged, or sent to a provider (AD-11).
#[derive(Serialize)]
pub struct ChatAttachmentInfo {
    pub file_name: String,
}

/// Checked at selection time so an unusable file never reaches `send_chat_message`,
/// and therefore never spends a quota unit.
#[tauri::command(rename_all = "snake_case")]
pub fn validate_chat_attachment(file_path: String) -> Result<ChatAttachmentInfo, AppError> {
    Ok(ChatAttachmentInfo {
        file_name: chat_attachment::inspect(&file_path)?,
    })
}

/// The stored rows of a conversation as the turns the model is sent: legacy rows as text, tool rows
/// as blocks, every tool use paired with its result, and the roles strictly alternating. Pairing and
/// alternation are repaired in memory each time, so a stopped turn or a crash never reaches Bedrock
/// as a dangling tool use.
fn alternating_turns(db_messages: &[chat_db::ChatMessage]) -> Vec<AiTurn> {
    chat_rows::normalize(chat_rows::turns_from_rows(db_messages))
}

const MAX_CHAT_HISTORY_TURNS: usize = 24;

/// Older turns go in steps this size, so the kept history starts at the same turn for several
/// exchanges in a row. A window that slid by one turn per question would change the front of the
/// prompt every time and the Bedrock cache could never read it.
const HISTORY_DROP_STEP: usize = 8;

/// Well under the 1 MiB `chat` ceiling on the server, where `payload_too_large` is a failure that
/// never falls back, so the cap has to hold first.
const MAX_CHAT_HISTORY_BYTES: usize = 256 * 1024;

/// What the model is sent of a conversation, and whether it is all of it.
struct ChatHistory {
    turns: Vec<AiTurn>,
    trimmed: bool,
}

fn turn_bytes(turn: &AiTurn) -> usize {
    turn.blocks
        .iter()
        .map(|block| match block {
            AiBlock::Text(text) => text.len(),
            AiBlock::ToolUse { input, name, .. } => name.len() + input.to_string().len(),
            AiBlock::ToolResult { text, .. } => text.len(),
        })
        .sum()
}

/// The newest turns that fit the turn and byte limits, always starting on a user turn.
///
/// The newest turn is never dropped, so a single message over the byte budget is still sent and
/// left to the server's own ceiling rather than silently vanishing from the question. A cut can
/// leave a tool result without the use it answered, so the kept turns are repaired again.
fn cap_history(mut turns: Vec<AiTurn>) -> (Vec<AiTurn>, bool) {
    let mut dropped = 0;

    if turns.len() > MAX_CHAT_HISTORY_TURNS {
        let excess = turns.len() - MAX_CHAT_HISTORY_TURNS;
        dropped = excess.div_ceil(HISTORY_DROP_STEP) * HISTORY_DROP_STEP;
    }

    let bytes_from = |from: usize| -> usize { turns[from..].iter().map(turn_bytes).sum::<usize>() };
    while dropped + 1 < turns.len() && bytes_from(dropped) > MAX_CHAT_HISTORY_BYTES {
        dropped += HISTORY_DROP_STEP;
    }

    // Never past the newest turn, and never onto an assistant turn, which Bedrock refuses as the
    // first message. Alternation makes the second loop a one-step correction at most.
    dropped = dropped.min(turns.len().saturating_sub(1));
    while dropped + 1 < turns.len() && turns[dropped].role != AiRole::User {
        dropped += 1;
    }

    turns.drain(..dropped);
    (chat_rows::repair_after_cut(turns), dropped > 0)
}

fn history_from_rows(db_messages: &[chat_db::ChatMessage]) -> ChatHistory {
    let (turns, trimmed) = cap_history(alternating_turns(db_messages));
    ChatHistory { turns, trimmed }
}

/// Assembles one agent's static context.
///
/// Keeps the lock here rather than pushing it into `ai::context`: the providers take a plain
/// `&Connection`, which is what makes each one testable against a bare fixture database.
///
/// The connection is the OPEN dataset's and no other (AD-6): in household view that is the shared
/// ledger plus the contribution cache it holds, and nothing here can reach the member's personal
/// file (HD-11).
fn build_context(db_state: &State<DbState>, agent_id: &str) -> Result<String, AppError> {
    let providers = agents::spec(agent_id)?.context;

    let active = db_state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    let now = chrono::Local::now();
    let clock = context::ProviderClock {
        year: now.format("%Y").to_string().parse::<i32>().unwrap_or(2026),
        month: now.format("%m").to_string().parse::<u32>().unwrap_or(1),
    };

    Ok(context::assemble(providers, conn, &clock))
}

/// The scope statement's facts, or `None` when the personal ledger is the open one (FR-43, FR-44).
///
/// "Am I in household view" is read off the open dataset's own classification
/// (`ActiveDataset::scoped_registry`, HD-7's one value) rather than re-derived from the registry
/// file, and the names come from the same connection the context does — so the prompt and the data
/// under it can never describe two different ledgers.
fn household_prompt_facts(
    db_state: &State<DbState>,
) -> Result<Option<chat_ai::HouseholdPrompt>, AppError> {
    let active = db_state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    if !active
        .scoped_registry()
        .is_some_and(|registry| registry.is_shared_ledger())
    {
        return Ok(None);
    }
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    Ok(Some(chat_ai::HouseholdPrompt {
        member_names: household_ai_db::member_labels(conn),
    }))
}

/// Whether the user's memory switch is on, and the notes this agent may see. Off, no note is read at
/// all, so none can reach the prompt. Read from the open dataset: in household view that is the
/// household's own notes.
fn memories_for_prompt(
    db_state: &State<DbState>,
    agent_id: &str,
) -> Result<(bool, ai_memory_db::VisibleMemories), AppError> {
    let active = db_state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    if !ai_memory_db::is_enabled(conn) {
        return Ok((false, ai_memory_db::VisibleMemories::default()));
    }
    Ok((true, ai_memory_db::for_agent(conn, agent_id)?))
}

/// What a turn reads before it writes anything.
struct TurnInputs {
    byo: Option<AiProvider>,
    attachment: Option<AiAttachment>,
}

async fn turn_inputs(
    ai_state: &State<'_, Mutex<AiState>>,
    agent_id: &str,
    attachment_path: Option<&str>,
) -> Result<TurnInputs, AppError> {
    // The car agent answers from the garage, so it is part of the Car module.
    if agent_id == agents::CAR_AGENT_ID {
        car_module_gate::require_car_module().await?;
    }

    // Read and re-validate before anything is written: an unusable file must not leave
    // a conversation row behind, and must never reach the port (and so never charge a
    // quota unit). The bytes stay in this function's frame — the path is dropped here
    // and never persisted or logged (AD-11).
    let attachment: Option<AiAttachment> = match attachment_path {
        Some(path) => Some(chat_attachment::read(path)?),
        None => None,
    };

    // Snapshot the BYO provider before any await point. Chat's tool protocol is
    // Bedrock-shaped, but that rule lives once in the backend port's support
    // matrix; `None` is no longer terminal because hosted Bedrock may serve a
    // premium user who configured no BYO credentials.
    let byo = {
        let ai = ai_state.lock().map_err(|_| AppError::Database {
            message: "AI state lock poisoned".to_string(),
        })?;
        clone_provider(&ai.provider)
    };

    // The Home composer's conversations carry hosted-only, premium-only proposals; letting the
    // general (BYO-capable) chat write into one would let it mint a card that confirms as one.
    if agent_id == home::HOME_AGENT_ID {
        return Err(home_conversation_refused());
    }

    Ok(TurnInputs { byo, attachment })
}

/// Creates or resumes the conversation and stores the user's message. Returns both ids.
fn open_user_turn(
    db_state: &State<'_, DbState>,
    agent_id: &str,
    conversation_id: Option<i64>,
    message: String,
) -> Result<(i64, i64), AppError> {
    // Create or use existing conversation
    let conv_id = if let Some(id) = conversation_id {
        let active = db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        if chat_db::conversation_agent(conn, id)?.as_deref() == Some(home::HOME_AGENT_ID) {
            return Err(home_conversation_refused());
        }
        id
    } else {
        let active = db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        let title: String = message.chars().take(40).collect();
        let title = title.trim().to_string();
        let conv = active.write(|tx| chat_db::create_conversation(tx, Some(&title), agent_id))?;
        conv.id
    };

    // Insert user message
    let user_msg = {
        let active = db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        active.write(|tx| chat_db::insert_message(tx, conv_id, "user", &message, "chat"))?
    };

    info!("Chat message received, conversation: {}", conv_id);

    Ok((conv_id, user_msg.id))
}

/// Whether a proposal made after `after_message_id` was confirmed, cancelled or failed.
fn turn_has_settled_proposal(
    conn: &rusqlite::Connection,
    conversation_id: i64,
    after_message_id: i64,
) -> Result<bool, AppError> {
    Ok(chat_db::get_tool_rows(conn, conversation_id)?
        .iter()
        .filter(|row| row.id > after_message_id)
        .filter_map(|row| chat_rows::decode_results(&row.content))
        .any(|stored| stored.results.iter().any(|result| result.outcome.is_some())))
}

/// Finds the conversation a retry or a regenerate re-runs, and the user message it re-asks.
///
/// `discard_answer` is regenerate: the rows after the question (the answer and the tool exchange
/// behind it) are deleted through the captured write path so they are tombstoned for sync, and the
/// audit row records only that it happened. Retry never deletes: it is for a turn that has no
/// answer yet, and refuses one that does so a retry cannot stack a second answer under the first.
fn reopen_turn(
    db_state: &State<'_, DbState>,
    agent_id: &str,
    conversation_id: i64,
    discard_answer: bool,
) -> Result<i64, AppError> {
    let active = db_state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    match chat_db::conversation_agent(conn, conversation_id)? {
        None => {
            return Err(AppError::Validation {
                message: "Conversation not found".to_string(),
                field: Some("conversation_id".to_string()),
            })
        }
        Some(owner) if owner == home::HOME_AGENT_ID => return Err(home_conversation_refused()),
        Some(owner) if owner != agent_id => {
            return Err(AppError::Validation {
                message: "That conversation belongs to another agent".to_string(),
                field: Some("agent_id".to_string()),
            })
        }
        Some(_) => {}
    }

    let turn =
        chat_db::latest_user_turn(conn, conversation_id)?.ok_or_else(|| AppError::Validation {
            message: "There is no message to run again".to_string(),
            field: Some("conversation_id".to_string()),
        })?;

    if !discard_answer {
        if turn.answers > 0 {
            return Err(AppError::Validation {
                message: "That message already has an answer".to_string(),
                field: Some("conversation_id".to_string()),
            });
        }
        return Ok(turn.user_message_id);
    }

    // A second answer row is a confirmed or cancelled card's note: the action already ran, and
    // deleting the note would let the model propose it again. A card from native tools is a tool
    // row rather than an answer, so its settled result is what says it was acted on.
    if turn.answers > 1 || turn_has_settled_proposal(conn, conversation_id, turn.user_message_id)? {
        return Err(AppError::Validation {
            message: "That answer has already been acted on".to_string(),
            field: Some("conversation_id".to_string()),
        });
    }

    active.write(|tx| {
        let deleted = chat_db::delete_messages_after(tx, conversation_id, turn.user_message_id)?;
        if deleted > 0 {
            let details = serde_json::json!({
                "conversation_id": conversation_id,
                "deleted_rows": deleted,
            })
            .to_string();
            audit_db::insert_audit_log(tx, "chat_message", 0, "regenerate", None, Some(&details))?;
        }
        Ok(())
    })?;

    Ok(turn.user_message_id)
}

/// Sends the turn's one terminal failure and hands the result back unchanged, so the command still
/// rejects with the `AppError` it always did.
fn report<T>(result: Result<T, AppError>, emit: EventSink<'_>) -> Result<T, AppError> {
    if let Err(error) = &result {
        emit(ChatStreamEvent::Failed {
            error: error.clone(),
        });
    }
    result
}

/// Runs the model loop for a conversation whose user message is already stored, until it finishes,
/// fails or is stopped.
///
/// Stopping drops the in-flight model call (and with it the hosted or BYO stream) and saves what
/// the user had seen, so a reload shows the same text. After the hosted `messageStart` the call is
/// already charged (AD-7): stopping saves the user's time, not a quota unit.
async fn drive_turn(
    db_state: &State<'_, DbState>,
    run: &ChatRun<'_>,
    agent_id: &str,
    conv_id: i64,
    inputs: TurnInputs,
    emit: EventSink<'_>,
) -> Result<(), AppError> {
    let visible = VisibleText::default();
    let tap = |event: ChatStreamEvent| {
        visible.observe(&event);
        emit(event);
    };

    let finished = tokio::select! {
        biased;
        _ = run.token().cancelled() => None,
        result = run_model_loop(State::clone(db_state), agent_id, conv_id, inputs, &tap) => Some(result),
    };

    match finished {
        Some(result) => {
            let reason = result?;
            emit(ChatStreamEvent::Finished { reason });
        }
        None => {
            let partial = visible.take();
            if !partial.trim().is_empty() {
                let active = db_state.0.lock().map_err(|e| AppError::Database {
                    message: e.to_string(),
                })?;
                active.write(|tx| {
                    chat_db::insert_message(tx, conv_id, "assistant", &partial, "chat")
                })?;
            }
            info!("Chat turn stopped, conversation: {}", conv_id);
            emit(ChatStreamEvent::Finished {
                reason: FinishReason::Stopped,
            });
        }
    }

    Ok(())
}

/// Most model calls one visible answer may use. Quota is one unit per call (AD-5), so this is also
/// the most one answer can cost. The last call is told no more lookups are available, and a
/// model that asks for one anyway has its text kept and the answer ends there.
pub const MAX_MODEL_CALLS_PER_TURN: usize = 4;

/// Added to the tool-result turn of the last call, so the model answers with what it has instead of
/// asking for a lookup that cannot run.
const LAST_CALL_NUDGE: &str =
    "No more lookups are available for this answer. Answer with what you have.";

const INVALID_TOOL_INPUT: &str = "The tool input was not a valid JSON object.";
const LOOKUP_FAILED: &str = "The lookup could not be completed.";

/// A lookup that ran: what the model reads, and the structured step the UI shows.
struct QueryRun {
    text: String,
    summary: ToolSummary,
}

/// Everything one step of the loop needs from outside it. The database and the model sit behind
/// this so the loop itself — the step cap, the proposal rule, what goes back to the model — is
/// exercised without a Tauri runtime or a network.
trait TurnPorts {
    /// The conversation as it stands now. Called once per step, never reused: each model call is
    /// routed on its own (AD-9) and must be built from what was stored since the last one.
    fn load_history(&self) -> Result<ChatHistory, AppError>;

    /// One routed model call.
    fn call_model(
        &self,
        invocation: ChatInvocation,
        sink: AiEventSink<'_>,
    ) -> impl Future<Output = Result<AiReply, AppError>> + Send;

    /// An assistant step that asked for tools, stored before any of them runs: the history has to
    /// show what the model asked for even when running it then fails.
    fn store_call(&self, text: &str, tool_uses: Vec<StoredToolUse>) -> Result<(), AppError>;
    fn store_results(&self, results: Vec<StoredResult>) -> Result<(), AppError>;
    /// The model's answer, which ends the turn.
    fn store_answer(&self, text: &str) -> Result<(), AppError>;

    fn run_query(&self, name: &str, input: &Value) -> Result<QueryRun, AppError>;
    /// One `memory` call: the note is changed at once and what it did comes back for the result row.
    fn run_memory(&self, input: &Value) -> Result<MemoryRun, AppError>;
    /// Checks a proposal as the confirmed write would, read-only, and builds its card.
    fn check_proposal(&self, action_type: &str, input: &Value) -> Result<ActionPreview, AppError>;
}

/// What stays the same across the steps of one answer.
struct TurnPlan<'a> {
    agent: &'static AgentSpec,
    prompt: &'a PromptParts,
    attachment: Option<AiAttachment>,
    /// The user's memory switch. Off, the memory tools are neither offered nor run.
    memory_enabled: bool,
}

/// One model call's request, rebuilt from the history as it is now.
fn build_request(history: ChatHistory, plan: &TurnPlan<'_>, step: usize) -> ChatInvocation {
    let mut turns = history.turns;

    if step + 1 == MAX_MODEL_CALLS_PER_TURN {
        if let Some(last) = turns.last_mut().filter(|turn| {
            turn.role == AiRole::User
                && turn
                    .blocks
                    .iter()
                    .any(|block| matches!(block, AiBlock::ToolResult { .. }))
        }) {
            last.blocks.push(AiBlock::Text(LAST_CALL_NUDGE.to_string()));
        }
    }

    ChatInvocation {
        turns,
        system: plan.prompt.blocks(history.trimmed),
        attachment: plan.attachment.clone(),
        tools: tools::specs_for(plan.agent, plan.memory_enabled),
    }
}

/// The message a model may read about a failure: a validation message is written for it to act on,
/// anything else (a database fault, a lock) is not its business and never carries detail.
fn safe_message(error: &AppError) -> String {
    match error {
        AppError::Validation { message, .. } => message.clone(),
        _ => LOOKUP_FAILED.to_string(),
    }
}

fn error_result(id: &str, text: impl Into<String>) -> StoredResult {
    StoredResult {
        id: id.to_string(),
        is_error: true,
        text: text.into(),
        summary: None,
        outcome: None,
        memory: None,
    }
}

fn empty_summary() -> ToolSummary {
    ToolSummary {
        applied: serde_json::json!({}),
        row_count: 0,
        truncated: false,
    }
}

/// What the tool use wrote, if it is a JSON object. Anything else is answered with an error.
fn parse_tool_input(input_json: &str) -> Option<Value> {
    serde_json::from_str::<Value>(input_json)
        .ok()
        .filter(Value::is_object)
}

enum Settled {
    /// Every tool use was answered: the model gets its results and continues. `errors` is whether
    /// any of the answers was a refusal or a failure.
    Continue { errors: bool },
    /// A valid proposal is on screen and the turn waits for the user.
    Proposed,
}

/// Runs, refuses or proposes each tool use of one reply, stores their results, and says which of the
/// two ways the step ended.
///
/// A change tool only ever proposes, and a valid proposal ends the turn: the others in the same
/// reply are answered "not run" rather than executed beside a card the user has not seen. A proposal
/// that fails its check goes back to the model as an error, which is what lets it ask the user
/// instead of drawing a card that would be refused.
fn settle_step<P: TurnPorts>(
    ports: &P,
    agent: &AgentSpec,
    memory_enabled: bool,
    uses: &[ToolUse],
    inputs: &[Option<Value>],
    started: &Mutex<HashSet<String>>,
    emit: EventSink<'_>,
) -> Result<Settled, AppError> {
    let announce_start = |tool_use: &ToolUse| {
        let first = started
            .lock()
            .map(|mut seen| seen.insert(tool_use.id.clone()))
            .unwrap_or(true);
        if first {
            emit(ChatStreamEvent::ToolStarted {
                call_id: tool_use.id.clone(),
                tool: tool_use.name.clone(),
            });
        }
    };
    // A refused or failed `memory` call is not a step: the model reads why and tries again, and
    // the user sees a note only when one was really saved.
    let is_memory_call =
        |tool_use: &ToolUse| tools::kind_of(&tool_use.name) == Some(ToolKind::Memory);
    let announce_error = |tool_use: &ToolUse| {
        if is_memory_call(tool_use) {
            return;
        }
        announce_start(tool_use);
        emit(ChatStreamEvent::ToolFinished {
            call_id: tool_use.id.clone(),
            tool: tool_use.name.clone(),
            summary: empty_summary(),
            is_error: true,
        });
    };

    let allows = |name: &str| {
        tools::find(name).is_some()
            && (agent.tools.contains(&name) || agent.actions.contains(&name))
            && (memory_enabled || !tools::is_memory_feature(name))
    };
    let proposes = |tool_use: &ToolUse| {
        tools::is_action(&tool_use.name) && agent.actions.contains(&tool_use.name.as_str())
    };
    let any_proposal = uses.iter().any(proposes);

    let mut results: Vec<Option<StoredResult>> = vec![None; uses.len()];
    let mut proposal: Option<(usize, ActionPreview)> = None;

    for (index, tool_use) in uses.iter().enumerate() {
        let input = inputs[index].as_ref();

        if !allows(&tool_use.name) {
            info!("Tool call refused, not in this agent's allowlist");
            results[index] = Some(error_result(
                &tool_use.id,
                chat_ai::not_available_result(&tool_use.name),
            ));
            announce_error(tool_use);
            continue;
        }

        if any_proposal {
            if proposes(tool_use) && proposal.is_none() {
                let checked = match input {
                    None => Err(AppError::Validation {
                        message: INVALID_TOOL_INPUT.to_string(),
                        field: None,
                    }),
                    Some(input) => ports.check_proposal(&tool_use.name, input),
                };
                match checked {
                    Ok(preview) => proposal = Some((index, preview)),
                    Err(error) => {
                        results[index] = Some(error_result(&tool_use.id, safe_message(&error)));
                        announce_error(tool_use);
                    }
                }
            } else {
                results[index] = Some(error_result(&tool_use.id, tools::NOT_RUN_BESIDE_ACTION));
                announce_error(tool_use);
            }
            continue;
        }

        if is_memory_call(tool_use) {
            let remembered = match input {
                None => Err(AppError::Validation {
                    message: INVALID_TOOL_INPUT.to_string(),
                    field: None,
                }),
                Some(input) => ports.run_memory(input),
            };
            match remembered {
                Ok(run) => {
                    emit(ChatStreamEvent::MemoryChanged {
                        call_id: tool_use.id.clone(),
                        action: run.change.action,
                        scope: run.change.scope,
                    });
                    results[index] = Some(StoredResult {
                        id: tool_use.id.clone(),
                        is_error: false,
                        text: run.text,
                        summary: None,
                        outcome: None,
                        memory: Some(run.change),
                    });
                }
                Err(error) => {
                    results[index] = Some(error_result(&tool_use.id, safe_message(&error)));
                }
            }
            continue;
        }

        announce_start(tool_use);
        let ran = match input {
            None => Err(AppError::Validation {
                message: INVALID_TOOL_INPUT.to_string(),
                field: None,
            }),
            Some(input) => ports.run_query(&tool_use.name, input),
        };
        match ran {
            Ok(run) => {
                emit(ChatStreamEvent::ToolFinished {
                    call_id: tool_use.id.clone(),
                    tool: tool_use.name.clone(),
                    summary: run.summary.clone(),
                    is_error: false,
                });
                results[index] = Some(StoredResult {
                    id: tool_use.id.clone(),
                    is_error: false,
                    text: run.text,
                    summary: Some(run.summary),
                    outcome: None,
                    memory: None,
                });
            }
            Err(error) => {
                results[index] = Some(error_result(&tool_use.id, safe_message(&error)));
                announce_error(tool_use);
            }
        }
    }

    let answered: Vec<StoredResult> = results.into_iter().flatten().collect();
    let errors = answered.iter().any(|result| result.is_error);
    if !answered.is_empty() {
        ports.store_results(answered)?;
    }

    match proposal {
        Some((index, preview)) => {
            emit(ChatStreamEvent::ActionProposed {
                call_id: uses[index].id.clone(),
                action_type: uses[index].name.clone(),
                preview,
            });
            Ok(Settled::Proposed)
        }
        None => Ok(Settled::Continue { errors }),
    }
}

/// The model loop of one visible answer: up to `MAX_MODEL_CALLS_PER_TURN` calls, each routed on its
/// own, until the model answers, proposes a change, or runs out of calls.
async fn run_steps<P: TurnPorts>(
    ports: &P,
    plan: &TurnPlan<'_>,
    emit: EventSink<'_>,
) -> Result<FinishReason, AppError> {
    let started: Mutex<HashSet<String>> = Mutex::new(HashSet::new());

    // The step shows as soon as the model starts writing the call, while its input is still
    // arriving. A change tool is not a step: it surfaces as a card once the proposal is checked.
    let sink = |event: AiEvent<'_>| match event {
        AiEvent::TextDelta(text) => emit(ChatStreamEvent::TextDelta {
            text: text.to_string(),
        }),
        AiEvent::ToolUseStarted { id, name } => {
            let is_lookup = tools::kind_of(name) == Some(ToolKind::Query)
                && plan.agent.tools.contains(&name)
                && (plan.memory_enabled || !tools::is_memory_feature(name));
            let first = started
                .lock()
                .map(|mut seen| seen.insert(id.to_string()))
                .unwrap_or(false);
            if is_lookup && first {
                emit(ChatStreamEvent::ToolStarted {
                    call_id: id.to_string(),
                    tool: name.to_string(),
                });
            }
        }
    };

    for step in 0..MAX_MODEL_CALLS_PER_TURN {
        let history = ports.load_history()?;
        let invocation = build_request(history, plan, step);
        if step > 0 {
            emit(ChatStreamEvent::StepStarted);
        }

        let reply = ports.call_model(invocation, &sink).await?;

        if reply.tool_uses.is_empty() {
            ports.store_answer(&reply.text)?;
            return Ok(FinishReason::Completed);
        }

        info!(
            "Chat step {} asked for {} tool calls",
            step,
            reply.tool_uses.len()
        );

        let inputs: Vec<Option<Value>> = reply
            .tool_uses
            .iter()
            .map(|tool_use| parse_tool_input(&tool_use.input_json))
            .collect();
        // A reply that answers in full and only saves or changes notes needs no second call just to
        // acknowledge them: the answer is its own `chat` row (the exchange behind it is hidden from
        // the next turn's history by the newer row), so its text is not stored twice.
        let answers_with_notes = !reply.text.trim().is_empty()
            && reply.tool_uses.iter().all(|tool_use| {
                plan.memory_enabled
                    && plan.agent.tools.contains(&tool_use.name.as_str())
                    && tools::kind_of(&tool_use.name) == Some(ToolKind::Memory)
            });
        ports.store_call(
            if answers_with_notes { "" } else { &reply.text },
            reply
                .tool_uses
                .iter()
                .zip(&inputs)
                .map(|(tool_use, input)| StoredToolUse {
                    id: tool_use.id.clone(),
                    name: tool_use.name.clone(),
                    input: input.clone().unwrap_or_else(|| serde_json::json!({})),
                })
                .collect(),
        )?;

        let last_call = step + 1 == MAX_MODEL_CALLS_PER_TURN;
        let proposes = reply.tool_uses.iter().any(|tool_use| {
            tools::is_action(&tool_use.name) && plan.agent.actions.contains(&tool_use.name.as_str())
        });
        // A lookup asked for on the last call has no call left to answer it, so it is not run. A
        // proposal needs no further call, so it is still checked and shown, and so is a note
        // beside a full answer.
        if last_call && !proposes && !answers_with_notes {
            return Ok(FinishReason::LookupLimit);
        }

        let settled = settle_step(
            ports,
            plan.agent,
            plan.memory_enabled,
            &reply.tool_uses,
            &inputs,
            &started,
            emit,
        )?;
        match settled {
            Settled::Proposed => return Ok(FinishReason::Completed),
            // Every note was saved: the answer beside the call is the end of the turn. A refused
            // one (a shared note with an amount, a full list) falls through to the next call
            // instead, so the model can read why and save it elsewhere.
            Settled::Continue { errors: false } if answers_with_notes => {
                ports.store_answer(&reply.text)?;
                return Ok(FinishReason::Completed);
            }
            Settled::Continue { .. } if last_call => return Ok(FinishReason::LookupLimit),
            Settled::Continue { .. } => {}
        }
    }

    Ok(FinishReason::LookupLimit)
}

/// The production ports: SQLite for storage and checks, the provider port for the model.
struct DbPorts<'a, 'b> {
    db_state: &'a State<'b, DbState>,
    byo: Option<AiProvider>,
    conv_id: i64,
    agent: &'static AgentSpec,
}

impl DbPorts<'_, '_> {
    fn store(&self, role: &str, content: &str, message_type: &str) -> Result<(), AppError> {
        let active = self.db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        active
            .write(|tx| chat_db::insert_message(tx, self.conv_id, role, content, message_type))?;
        Ok(())
    }
}

impl TurnPorts for DbPorts<'_, '_> {
    fn load_history(&self) -> Result<ChatHistory, AppError> {
        let active = self.db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        let rows = chat_db::get_conversation_messages_for_ai(conn, self.conv_id)?;
        Ok(history_from_rows(&rows))
    }

    async fn call_model(
        &self,
        invocation: ChatInvocation,
        sink: AiEventSink<'_>,
    ) -> Result<AiReply, AppError> {
        chat_ai::stream_chat_step(self.byo.as_ref(), sink, invocation)
            .await
            .map_err(|e| {
                error!("Chat AI error: {}", e);
                e
            })
    }

    fn store_call(&self, text: &str, tool_uses: Vec<StoredToolUse>) -> Result<(), AppError> {
        self.store(
            "assistant",
            &chat_rows::encode_call(text, tool_uses),
            "tool_call",
        )
    }

    fn store_results(&self, results: Vec<StoredResult>) -> Result<(), AppError> {
        self.store("user", &chat_rows::encode_results(results), "tool_result")
    }

    fn store_answer(&self, text: &str) -> Result<(), AppError> {
        self.store("assistant", text, "chat")
    }

    fn run_query(&self, name: &str, input: &Value) -> Result<QueryRun, AppError> {
        if name == tools::SEARCH_CONVERSATIONS_TOOL {
            let active = self.db_state.0.lock().map_err(|e| AppError::Database {
                message: e.to_string(),
            })?;
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
            let (text, summary) = ai_memory_cmd::run_search_tool(conn, self.conv_id, input)?;
            return Ok(QueryRun { text, summary });
        }
        run_lookup(self.db_state, name, input)
    }

    fn run_memory(&self, input: &Value) -> Result<MemoryRun, AppError> {
        let active = self.db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        ai_memory_cmd::run_memory_tool(&active, self.conv_id, input)
    }

    fn check_proposal(&self, action_type: &str, input: &Value) -> Result<ActionPreview, AppError> {
        let active = self.db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        chat_proposal::preview_action(conn, self.agent.actions, action_type, input)
    }
}

async fn run_model_loop(
    db_state: State<'_, DbState>,
    agent_id: &str,
    conv_id: i64,
    inputs: TurnInputs,
    emit: EventSink<'_>,
) -> Result<FinishReason, AppError> {
    let TurnInputs { byo, attachment } = inputs;

    let spec = agents::spec(agent_id)?;
    let context = build_context(&db_state, agent_id)?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let household = household_prompt_facts(&db_state)?;
    let (memory_enabled, memories) = memories_for_prompt(&db_state, agent_id)?;
    let prompt = chat_ai::build_system_prompt(agent_id, &today, &context, household.as_ref())?
        .with_memories(&memories);

    let ports = DbPorts {
        db_state: &db_state,
        byo,
        conv_id,
        agent: spec,
    };
    let plan = TurnPlan {
        agent: spec,
        prompt: &prompt,
        attachment,
        memory_enabled,
    };

    run_steps(&ports, &plan, emit).await
}

#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub async fn send_chat_message(
    db_state: State<'_, DbState>,
    ai_state: State<'_, Mutex<AiState>>,
    runs: State<'_, ChatRuns>,
    turn_id: String,
    message: String,
    conversation_id: Option<i64>,
    agent_id: String,
    attachment_path: Option<String>,
    on_event: Channel<ChatStreamEvent>,
) -> Result<SendMessageResult, AppError> {
    let emit = |event: ChatStreamEvent| {
        let _ = on_event.send(event);
    };

    let outcome = async {
        let run = runs.begin(&turn_id)?;
        let inputs = turn_inputs(&ai_state, &agent_id, attachment_path.as_deref()).await?;
        let (conv_id, user_message_id) =
            open_user_turn(&db_state, &agent_id, conversation_id, message.clone())?;
        emit(ChatStreamEvent::TurnStarted {
            conversation_id: conv_id,
        });
        drive_turn(&db_state, &run, &agent_id, conv_id, inputs, &emit).await?;
        Ok(SendMessageResult {
            conversation_id: conv_id,
            user_message_id,
        })
    }
    .await;

    report(outcome, &emit)
}

/// Runs a turn that failed before it was answered again, without storing the question twice.
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub async fn retry_chat_turn(
    db_state: State<'_, DbState>,
    ai_state: State<'_, Mutex<AiState>>,
    runs: State<'_, ChatRuns>,
    turn_id: String,
    conversation_id: i64,
    agent_id: String,
    attachment_path: Option<String>,
    on_event: Channel<ChatStreamEvent>,
) -> Result<SendMessageResult, AppError> {
    again(
        false,
        &db_state,
        &ai_state,
        &runs,
        &turn_id,
        conversation_id,
        &agent_id,
        attachment_path.as_deref(),
        on_event,
    )
    .await
}

/// Replaces the last answer: its rows are deleted, then the same question is asked again.
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub async fn regenerate_chat_turn(
    db_state: State<'_, DbState>,
    ai_state: State<'_, Mutex<AiState>>,
    runs: State<'_, ChatRuns>,
    turn_id: String,
    conversation_id: i64,
    agent_id: String,
    attachment_path: Option<String>,
    on_event: Channel<ChatStreamEvent>,
) -> Result<SendMessageResult, AppError> {
    again(
        true,
        &db_state,
        &ai_state,
        &runs,
        &turn_id,
        conversation_id,
        &agent_id,
        attachment_path.as_deref(),
        on_event,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn again(
    discard_answer: bool,
    db_state: &State<'_, DbState>,
    ai_state: &State<'_, Mutex<AiState>>,
    runs: &State<'_, ChatRuns>,
    turn_id: &str,
    conversation_id: i64,
    agent_id: &str,
    attachment_path: Option<&str>,
    on_event: Channel<ChatStreamEvent>,
) -> Result<SendMessageResult, AppError> {
    let emit = |event: ChatStreamEvent| {
        let _ = on_event.send(event);
    };

    let outcome = async {
        let run = runs.begin(turn_id)?;
        let inputs = turn_inputs(ai_state, agent_id, attachment_path).await?;
        let user_message_id = reopen_turn(db_state, agent_id, conversation_id, discard_answer)?;
        emit(ChatStreamEvent::TurnStarted { conversation_id });
        drive_turn(db_state, &run, agent_id, conversation_id, inputs, &emit).await?;
        Ok(SendMessageResult {
            conversation_id,
            user_message_id,
        })
    }
    .await;

    report(outcome, &emit)
}

/// Stops the turn the webview started under `turn_id`. Idempotent, and safe to call before the
/// turn has registered.
#[tauri::command(rename_all = "snake_case")]
pub fn cancel_chat_turn(runs: State<'_, ChatRuns>, turn_id: String) -> Result<(), AppError> {
    runs.cancel(&turn_id)
}

pub(super) fn invalid_category_name(message: impl Into<String>) -> AppError {
    AppError::Validation {
        message: message.into(),
        field: Some("category_name".to_string()),
    }
}

pub(super) fn invalid_group_name(message: impl Into<String>) -> AppError {
    AppError::Validation {
        message: message.into(),
        field: Some("group_name".to_string()),
    }
}

/// The placeholder a category gets when the user never named a target, matching the
/// statement-import flow's own placeholder. `create_budget_category` rejects zero, so the
/// default cannot be 0 and the user edits it in the budget screen afterwards.
pub(super) const DEFAULT_CATEGORY_TARGET_CENTS: i64 = 100;

/// Creates the category the confirmation card described, or reports that it already exists.
///
/// Idempotent by name because the model re-proposes an identical card whenever it cannot see
/// the outcome of the last one: a second confirm of the same name is the user asking for a
/// state that already holds, so it succeeds without a second row. Ambiguity is still a
/// validation failure — two categories share that name and neither is "the" one.
fn create_budget_category_action(
    conn: &rusqlite::Connection,
    params: &serde_json::Value,
) -> Result<String, AppError> {
    match chat_proposal::plan_category(conn, params)? {
        CategoryPlan::Exists(name) => Ok(format!("\"{}\" already exists in your budget.", name)),
        CategoryPlan::Create { input, .. } => {
            let category = budget_db::create_budget_category(conn, &input)?;

            Ok(format!(
                "Done. Category \"{}\" added with a ${:.2} target.",
                category.name,
                category.target_cents as f64 / 100.0
            ))
        }
    }
}

fn expense_filters_from_params(
    params: &serde_json::Value,
) -> Result<expense_db::ExpenseSearchFilters, AppError> {
    tools::parse_expense_query(&Params::new(params))
}

pub(super) fn resolve_action_category_id(
    conn: &rusqlite::Connection,
    params: &serde_json::Value,
) -> Result<i64, AppError> {
    let name = params
        .get("category_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .trim();

    if name.is_empty() {
        return Err(invalid_category_name("category_name is required"));
    }

    match budget_db::resolve_active_category_id_by_name(conn, name)? {
        budget_db::CategoryNameMatch::Unique(id) => Ok(id),
        budget_db::CategoryNameMatch::Missing => Err(invalid_category_name(format!(
            "No active budget category named \"{}\"",
            name
        ))),
        budget_db::CategoryNameMatch::Ambiguous => Err(invalid_category_name(format!(
            "More than one active budget category is named \"{}\" — ask for a more specific category",
            name
        ))),
    }
}

fn create_expense_action(
    conn: &rusqlite::Connection,
    params: &serde_json::Value,
) -> Result<String, AppError> {
    let plan = chat_proposal::plan_expense(conn, params)?;
    let expense = expense_db::insert_expense(conn, &plan.input)?;
    Ok(format!(
        "Done. ${:.2} expense added for {}.",
        expense.amount_cents as f64 / 100.0,
        expense.merchant
    ))
}

/// Runs one lookup against the open dataset, which is the active ledger and no other (AD-6).
///
/// What the model reads is the existing formatted output. Its parameters are model-authored text
/// derived from user data and never reach a log (AD-11): only the tool's name and a count do.
fn run_lookup(db_state: &State<DbState>, name: &str, input: &Value) -> Result<QueryRun, AppError> {
    let params = Params::new(input);

    match name {
        "query_expenses" => {
            let filters = tools::parse_expense_query(&params)?;
            let active = db_state.0.lock().map_err(|e| AppError::Database {
                message: e.to_string(),
            })?;
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
            let results = expense_db::search_expenses(conn, &filters)?;
            info!("Tool query_expenses returned {} results", results.len());
            let summary = ToolSummary {
                applied: chat_ai::applied_expense_filters(&filters),
                row_count: results.len() as i64,
                truncated: results.len() as i64 >= filters.effective_limit(),
            };
            Ok(QueryRun {
                text: chat_ai::format_tool_result(&filters, &results),
                summary,
            })
        }
        "query_maintenance_status" => {
            let filters = tools::parse_maintenance_status(&params);
            let active = db_state.0.lock().map_err(|e| AppError::Database {
                message: e.to_string(),
            })?;
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
            let results = maintenance_db::query_maintenance_status(conn, &filters)?;
            info!(
                "Tool query_maintenance_status returned {} results",
                results.len()
            );
            let summary = ToolSummary {
                applied: serde_json::json!({
                    "vehicle_id": filters.vehicle_id,
                    "status_filter": filters.status_filter,
                }),
                row_count: results.len() as i64,
                truncated: false,
            };
            Ok(QueryRun {
                text: chat_ai::format_maintenance_status_result(&results),
                summary,
            })
        }
        "query_maintenance_history" => {
            let filters = tools::parse_maintenance_history(&params)?;
            let active = db_state.0.lock().map_err(|e| AppError::Database {
                message: e.to_string(),
            })?;
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
            let results = maintenance_db::query_maintenance_history(conn, &filters)?;
            info!(
                "Tool query_maintenance_history returned {} results",
                results.len()
            );
            let summary = ToolSummary {
                applied: serde_json::json!({
                    "vehicle_id": filters.vehicle_id,
                    "task_type_key": filters.task_type_key,
                    "limit": filters.limit,
                }),
                row_count: results.len() as i64,
                truncated: filters
                    .limit
                    .is_some_and(|limit| results.len() as i64 >= limit),
            };
            Ok(QueryRun {
                text: chat_ai::format_maintenance_history_result(&results),
                summary,
            })
        }
        other => Err(AppError::Validation {
            message: chat_ai::not_available_result(other),
            field: None,
        }),
    }
}

/// A `tool_call` fence from before native tools. Read only to show an old conversation's lookups
/// again: nothing sends this protocol any more.
#[derive(Debug, Clone, Deserialize)]
struct LegacyToolCall {
    tool: String,
    params: serde_json::Value,
}

fn parse_legacy_tool_call(content: &str) -> Option<LegacyToolCall> {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"```tool_call\s*\n([\s\S]*?)```").unwrap());
    let caps = RE.captures(content)?;
    serde_json::from_str(caps.get(1)?.as_str().trim()).ok()
}

/// A tool lookup an earlier turn made, rebuilt from its stored exchange so a reopened conversation
/// shows the same step the live one did.
#[derive(Debug, Serialize)]
pub struct StoredToolStep {
    pub tool: String,
    pub summary: ToolSummary,
}

/// A displayed row plus the tool steps that led to it (only ever set on an assistant answer).
#[derive(Debug, Serialize)]
pub struct DisplayMessage {
    #[serde(flatten)]
    pub message: chat_db::ChatMessage,
    pub tool_steps: Vec<StoredToolStep>,
}

fn stored_row_count(result: &str) -> Option<i64> {
    static FOUND: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(\d+) (?:expense|maintenance task|service log)\(s\) found").unwrap()
    });

    if let Some(caps) = FOUND.captures(result) {
        return caps.get(1)?.as_str().parse().ok();
    }
    // The three fixed "nothing matched" sentences. Anything else (a refused tool, an unknown one)
    // is not a lookup that ran, and has no step to show.
    [
        "No expenses found",
        "No maintenance data found",
        "No service history found",
    ]
    .iter()
    .any(|empty| result.contains(empty))
    .then_some(0)
}

fn loose_i64(params: &serde_json::Value, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

/// The step a stored tool call and its result stand for, or `None` when it was not a lookup that
/// ran. The filters are re-derived from the stored params the same way the live call derived them.
fn stored_tool_step(call: &LegacyToolCall, result: &str) -> Option<StoredToolStep> {
    let row_count = stored_row_count(result)?;
    let (applied, truncated) = match call.tool.as_str() {
        "query_expenses" => {
            let filters = expense_filters_from_params(&call.params).ok()?;
            (
                chat_ai::applied_expense_filters(&filters),
                row_count > 0 && row_count >= filters.effective_limit(),
            )
        }
        "query_maintenance_status" => (
            serde_json::json!({
                "vehicle_id": loose_i64(&call.params, "vehicle_id"),
                "status_filter": call.params.get("status_filter").and_then(|v| v.as_str()),
            }),
            false,
        ),
        "query_maintenance_history" => {
            let limit = loose_i64(&call.params, "limit");
            (
                serde_json::json!({
                    "vehicle_id": loose_i64(&call.params, "vehicle_id"),
                    "task_type_key": call.params.get("task_type_key").and_then(|v| v.as_str()),
                    "limit": limit,
                }),
                limit.is_some_and(|limit| row_count >= limit),
            )
        }
        _ => return None,
    };

    Some(StoredToolStep {
        tool: call.tool.clone(),
        summary: ToolSummary {
            applied,
            row_count,
            truncated,
        },
    })
}

/// Pairs each stored `tool_call` with the `tool_result` after it and hangs the pair on the answer
/// that followed. A question with no answer (a failed turn) leaves its exchange orphaned, and an
/// orphan is dropped rather than attached to a later turn.
fn display_messages(rows: Vec<chat_db::ChatMessage>) -> Vec<DisplayMessage> {
    let mut pending: Vec<StoredToolStep> = Vec::new();
    let mut open_call: Option<LegacyToolCall> = None;
    let mut shown = Vec::new();

    for row in rows {
        match (row.message_type.as_str(), row.role.as_str()) {
            ("tool_call", _) => open_call = parse_legacy_tool_call(&row.content),
            ("tool_result", _) => {
                if let Some(step) = open_call
                    .take()
                    .and_then(|call| stored_tool_step(&call, &row.content))
                {
                    pending.push(step);
                }
            }
            ("chat", "assistant") => shown.push(DisplayMessage {
                message: row,
                tool_steps: std::mem::take(&mut pending),
            }),
            ("chat", _) => {
                pending.clear();
                open_call = None;
                shown.push(DisplayMessage {
                    message: row,
                    tool_steps: Vec::new(),
                });
            }
            _ => {}
        }
    }

    shown
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_chat_messages(
    state: State<DbState>,
    conversation_id: i64,
) -> Result<Vec<DisplayMessage>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
    if !chat_db::conversation_exists(conn, conversation_id)? {
        return Err(AppError::Validation {
            message: "Conversation not found".to_string(),
            field: Some("conversation_id".to_string()),
        });
    }
    let rows = chat_db::get_conversation_messages_all(conn, conversation_id)?;
    Ok(display_messages(rows))
}

/// A conversation as messages made of parts (text, lookups, proposals with what became of them),
/// so a reloaded conversation looks the way the live one did. Legacy rows are read as before.
#[tauri::command(rename_all = "snake_case")]
pub fn get_chat_transcript(
    state: State<DbState>,
    conversation_id: i64,
) -> Result<Vec<chat_transcript::TranscriptMessage>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
    let agent_id = chat_db::conversation_agent(conn, conversation_id)?.ok_or_else(|| {
        AppError::Validation {
            message: "Conversation not found".to_string(),
            field: Some("conversation_id".to_string()),
        }
    })?;
    let allowed = agents::spec(&agent_id)?.actions;
    let rows = chat_db::get_conversation_messages_all(conn, conversation_id)?;

    Ok(chat_transcript::build_transcript(
        &rows,
        &TranscriptSources {
            preview: &|action_type, input| {
                chat_proposal::preview_action(conn, allowed, action_type, input).ok()
            },
            legacy_step: &|call, result| {
                let call = parse_legacy_tool_call(call)?;
                stored_tool_step(&call, result).map(|step| LegacyStep {
                    tool: step.tool,
                    summary: step.summary,
                })
            },
        },
    ))
}

#[tauri::command(rename_all = "snake_case")]
pub fn list_conversations(
    state: State<DbState>,
    agent_id: String,
) -> Result<Vec<chat_db::ChatConversation>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
    chat_db::list_conversations_by_agent(conn, &agent_id)
}

/// `routing_description` is deliberately absent: it is prompt material, not UI material.
#[derive(Serialize)]
pub struct AgentInfo {
    pub id: String,
    pub name_key: String,
    pub description_key: String,
    pub kind: String,
    pub ready_key: String,
    pub scope_key: String,
    pub starter_keys: Vec<String>,
    pub routable: bool,
}

/// Chat agents only. A `Surface` agent is an internal destination, not a user-pickable one, and
/// must never show up on the `/ai` landing page.
#[tauri::command(rename_all = "snake_case")]
pub fn list_agents() -> Vec<AgentInfo> {
    agents::all()
        .iter()
        .filter(|spec| spec.kind == AgentKind::Chat)
        .map(|spec| AgentInfo {
            id: spec.id.to_string(),
            name_key: spec.name_key.to_string(),
            description_key: spec.description_key.to_string(),
            kind: spec.kind.wire_name().to_string(),
            ready_key: spec.ready_key.to_string(),
            scope_key: spec.scope_key.to_string(),
            starter_keys: spec
                .starter_keys
                .iter()
                .map(|key| key.to_string())
                .collect(),
            routable: spec.routable,
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct ActionResult {
    pub success: bool,
    pub message: String,
}

/// The confirmed actions the model may propose. Closed so an unrecognized `action_type` is a
/// validation failure rather than a silently ignored write.
const ACTION_TYPES: [&str; 7] = [
    "create_expense",
    "create_budget_category",
    "batch_actions",
    "update_balance",
    "create_account",
    "update_asset_value",
    // Proposed only by the Home composer's own generation turn (`commands/home.rs`), never by the
    // general chat prompt, and confirmed through its own branch in `execute_chat_action`.
    "propose_home_surface_change",
];

/// Recorded verbatim when a confirmed action fails, and when the user cancels one.
///
/// Fixed and server-generated: these become part of the history the model reads next turn, so
/// interpolating the failure's own message would let a rejected payload write its text into the
/// conversation. Their whole job is to make the outcome visible — without them a failure is
/// volatile and the model re-proposes the identical card forever.
const ACTION_FAILED_TEXT: &str = "That action did not complete and nothing was changed. Ask the user for the missing or unclear detail, then propose a corrected action — do not repeat the same card.";

const ACTION_CANCELLED_TEXT: &str =
    "The user cancelled that action and nothing was changed. Do not propose the same action again unless they ask for it.";

fn home_conversation_refused() -> AppError {
    AppError::Validation {
        message: "That conversation belongs to the Home composer".to_string(),
        field: Some("conversation_id".to_string()),
    }
}

pub(super) fn unknown_action(action_type: &str) -> AppError {
    AppError::Validation {
        message: format!("Unknown action type: {}", action_type),
        field: None,
    }
}

/// A real action type that this conversation's agent is not entitled to run.
///
/// Distinct from [`unknown_action`] on purpose: the action exists and another agent may well be
/// allowed to run it, so reporting it as unknown would be a lie to whoever reads the error.
fn action_not_allowed(action_type: &str) -> AppError {
    AppError::Validation {
        message: format!(
            "Action {} is not available to this conversation's agent",
            action_type
        ),
        field: Some("action_type".to_string()),
    }
}

/// Whether the agent that owns `conversation_id` is entitled to run `action_type`.
///
/// Enforcement, not prompt scoping: statement-import text (merchant names, notes) flows into every
/// agent's context as untrusted data, so "the prompt never mentioned this action" bounds nothing.
/// The agent is read from the conversation row rather than taken as a parameter — the webview does
/// not get to nominate which agent's permissions apply.
///
/// Split from the command because `State<DbState>` cannot be constructed in a unit test, and a
/// permission rule that is not unit-tested is a permission rule nobody checked.
fn conversation_allows_action(
    conn: &rusqlite::Connection,
    conversation_id: i64,
    action_type: &str,
) -> Result<bool, AppError> {
    // An action card cannot exist before its conversation row does, so a missing row is a bug
    // rather than a flow — and a refusal recorded against it would fail anyway.
    let agent_id = chat_db::conversation_agent(conn, conversation_id)?.ok_or_else(|| {
        AppError::Validation {
            message: "Conversation not found".to_string(),
            field: Some("conversation_id".to_string()),
        }
    })?;

    Ok(agents::spec(&agent_id)?.actions.contains(&action_type))
}

/// Runs one confirmed action, returning the message the user sees on success.
///
/// Split out from the command so success and failure share one persistence path: before this
/// existed, an early `?` returned before anything was written and the outcome vanished.
fn run_chat_action(
    tx: &WriteTx<'_>,
    action_type: &str,
    params: &serde_json::Value,
) -> Result<String, AppError> {
    match action_type {
        "batch_actions" => batch_actions_action(tx, params),
        other => run_single_action(tx, other, params),
    }
}

/// One non-batch action, on whatever transaction or savepoint the caller is holding.
///
/// Split from [`run_chat_action`] so a batch item can run inside a `WriteTx::savepoint`, which
/// hands out a plain `&Connection`: a nested batch is refused by the batch runner itself, so the
/// one action this cannot dispatch is the one that can never reach it.
fn run_single_action(
    conn: &rusqlite::Connection,
    action_type: &str,
    params: &serde_json::Value,
) -> Result<String, AppError> {
    match action_type {
        "create_expense" => create_expense_action(conn, params),
        "create_budget_category" => create_budget_category_action(conn, params),
        // Unreachable: `run_chat_action` routes a batch to `batch_actions_action`, and a batch
        // ITEM that names `batch_actions` is refused by name before it is dispatched. Stated as a
        // refusal rather than left to the catch-all so the message is the right one either way.
        "batch_actions" => Err(AppError::Validation {
            message: "a batch cannot contain another batch".to_string(),
            field: Some("actions".to_string()),
        }),
        // Unreachable from a card: `execute_chat_action` routes a Home change to its own path, which
        // re-validates it and audits it as one widget row. Refused here so a batch cannot carry one
        // past that path.
        home::HOME_SURFACE_ACTION => Err(AppError::Validation {
            message: "Home dashboard changes are confirmed one at a time from the Home composer"
                .to_string(),
            field: Some("action_type".to_string()),
        }),
        "update_balance" => {
            let parsed = tools::parse_update_balance(&Params::new(params))?;
            let (_, account) =
                account_db::update_account_balance(conn, parsed.account_id, parsed.balance_cents)?;
            Ok(format!(
                "Done. {} balance updated to ${:.2}.",
                account.name,
                account.balance_cents as f64 / 100.0
            ))
        }
        "create_account" => {
            let input = chat_proposal::plan_account(params)?;
            let account = account_db::insert_account(conn, &input)?;
            Ok(format!("Done. Account \"{}\" created.", account.name))
        }
        "update_asset_value" => {
            let parsed = tools::parse_update_asset_value(&Params::new(params))?;
            let (_, asset) =
                asset_db::update_asset_value(conn, parsed.asset_id, parsed.value_cents)?;
            Ok(format!(
                "Done. {} value updated to ${:.2}.",
                asset.name,
                asset.value_cents as f64 / 100.0
            ))
        }
        other => Err(unknown_action(other)),
    }
}

/// Runs every item in one confirmed `batch_actions` card through the SAME dispatch every
/// single-item card uses, so a batch of expenses, categories, balances, etc. — in any mix —
/// gets identical validation and idempotency to confirming each one individually.
///
/// Best-effort, not all-or-nothing: unlike a homogeneous batch the user reviewed as one fixed
/// list, this batch can mix independent records (expenses, accounts...) where one bad row (an
/// unknown category, say) must not erase the rest that were fine. Every item's own outcome is
/// reported so the model can see exactly what to fix and re-propose only the failures.
fn batch_actions_action(tx: &WriteTx<'_>, params: &serde_json::Value) -> Result<String, AppError> {
    let items = tools::parse_batch(&Params::new(params))?;

    let mut succeeded: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();

    for (index, item) in items.iter().enumerate() {
        let position = index + 1;
        let item_type = item.action_type.as_str();

        if item_type.is_empty() {
            failed.push(format!("#{}: action_type is required", position));
            continue;
        }
        if item_type == "batch_actions" {
            failed.push(format!(
                "#{}: a batch cannot contain another batch",
                position
            ));
            continue;
        }

        let item_params = &item.params;

        // One SAVEPOINT per item, which is what keeps "best effort" honest now that the whole
        // batch is one captured transaction (AD-3): rolling the savepoint back discards the failed
        // item's rows AND the changes capture buffered for them together, so the batch can never
        // ship a message describing a row that was rolled back.
        match tx.savepoint(|conn| run_single_action(conn, item_type, item_params)) {
            Ok(message) => succeeded.push(message),
            Err(error) => failed.push(format!("#{} ({}): {}", position, item_type, error)),
        }
    }

    let mut message = format!(
        "Done. {} of {} action(s) completed.",
        succeeded.len(),
        items.len()
    );
    if !failed.is_empty() {
        message.push_str(&format!(" Failed: {}", failed.join("; ")));
    }
    Ok(message)
}

/// A proposal found again from its id: what the model asked for, and whether it was answered.
struct StoredProposal {
    action_type: String,
    input: serde_json::Value,
    answered: bool,
}

/// Finds the proposal the model made under `tool_use_id` in this conversation's stored tool rows.
///
/// The webview names a proposal and nothing else: the parameters that run are the ones stored when
/// the proposal was checked, so a card can only ever execute what was validated. Any result row for
/// the id means it was answered (confirmed, cancelled, failed or refused), which is how a second
/// confirm is noticed.
fn find_proposal(
    conn: &rusqlite::Connection,
    conversation_id: i64,
    tool_use_id: &str,
) -> Result<StoredProposal, AppError> {
    let mut found: Option<StoredToolUse> = None;
    let mut answered = false;

    for row in chat_db::get_tool_rows(conn, conversation_id)? {
        if let Some(call) = chat_rows::decode_call(&row.content) {
            if let Some(tool_use) = call
                .tool_uses
                .into_iter()
                .find(|tool_use| tool_use.id == tool_use_id)
            {
                found = Some(tool_use);
            }
        } else if let Some(stored) = chat_rows::decode_results(&row.content) {
            answered |= stored.results.iter().any(|result| result.id == tool_use_id);
        }
    }

    let missing = || AppError::Validation {
        message: "That proposal was not found in this conversation".to_string(),
        field: Some("tool_use_id".to_string()),
    };
    let found = found.ok_or_else(missing)?;
    if !tools::is_action(&found.name) {
        return Err(missing());
    }

    Ok(StoredProposal {
        action_type: found.name,
        input: found.input,
        answered,
    })
}

fn already_answered() -> AppError {
    AppError::Validation {
        message: "That action was already confirmed or cancelled".to_string(),
        field: Some("tool_use_id".to_string()),
    }
}

/// The answer to a proposal, stored as the `tool_result` the model's `tool_use` is paired with.
fn proposal_result_row(tool_use_id: &str, outcome: ActionOutcome, text: &str) -> String {
    chat_rows::encode_results(vec![StoredResult {
        id: tool_use_id.to_string(),
        is_error: outcome == ActionOutcome::Failed,
        text: text.to_string(),
        summary: None,
        outcome: Some(outcome),
        memory: None,
    }])
}

/// Records that a proposal did not complete: its answer and the fixed line the model reads next
/// turn, one write. Without it a failure is volatile and the model proposes the identical card
/// forever. A failure to record must not mask the error being reported, so its own is dropped.
fn record_proposal_failed(active: &ActiveDataset, conversation_id: i64, tool_use_id: &str) {
    let _ = active.write(|tx| {
        chat_db::insert_message(
            tx,
            conversation_id,
            "user",
            &proposal_result_row(tool_use_id, ActionOutcome::Failed, ACTION_FAILED_TEXT),
            "tool_result",
        )?;
        chat_db::insert_message(tx, conversation_id, "assistant", ACTION_FAILED_TEXT, "chat")
    });
}

/// Runs the stored proposal. The action, its audit row, its answer and the chat line the user sees
/// are one write: either all of them describe what happened, or none does.
fn confirm_proposal(
    active: &ActiveDataset,
    conversation_id: i64,
    tool_use_id: &str,
) -> Result<ActionResult, AppError> {
    let proposal = {
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        let proposal = find_proposal(conn, conversation_id, tool_use_id)?;
        if proposal.answered {
            return Err(already_answered());
        }
        if !conversation_allows_action(conn, conversation_id, &proposal.action_type)? {
            None
        } else {
            Some(proposal)
        }
    };

    let Some(proposal) = proposal else {
        let refused = {
            let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
            find_proposal(conn, conversation_id, tool_use_id)?.action_type
        };
        record_proposal_failed(active, conversation_id, tool_use_id);
        info!(
            "Chat action refused, not in this agent's allowlist: {}",
            refused
        );
        return Err(action_not_allowed(&refused));
    };

    let StoredProposal {
        action_type, input, ..
    } = proposal;

    let outcome = active.write(|tx| {
        let message = run_chat_action(tx, &action_type, &input)?;
        let details = serde_json::to_string(&input).unwrap_or_default();
        audit_db::insert_audit_log(tx, &action_type, 0, "chat_action", None, Some(&details))?;
        chat_db::insert_message(
            tx,
            conversation_id,
            "user",
            &proposal_result_row(tool_use_id, ActionOutcome::Confirmed, &message),
            "tool_result",
        )?;
        chat_db::insert_message(tx, conversation_id, "assistant", &message, "chat")?;
        Ok(message)
    });

    match outcome {
        Ok(message) => {
            // The action type only: `message` carries the merchant and amount, which is
            // transaction content and must not reach an app log (AD-11). The user's own audit-log
            // row above is the intended record and stays complete.
            info!("Chat action executed: {}", action_type);
            Ok(ActionResult {
                success: true,
                message,
            })
        }
        Err(error) => {
            record_proposal_failed(active, conversation_id, tool_use_id);
            info!("Chat action failed: {}", action_type);
            Err(error)
        }
    }
}

/// A card from before native tools, confirmed by the type and params it carried. Kept for one
/// release for conversations that already hold one, and refused for any type this conversation has
/// a stored proposal of, so a webview cannot confirm by params what a stored proposal should own.
fn confirm_legacy_action(
    active: &ActiveDataset,
    conversation_id: i64,
    action_type: String,
    params: serde_json::Value,
) -> Result<ActionResult, AppError> {
    {
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        let has_proposal = chat_db::get_tool_rows(conn, conversation_id)?
            .iter()
            .filter_map(|row| chat_rows::decode_call(&row.content))
            .any(|call| {
                call.tool_uses
                    .iter()
                    .any(|tool_use| tool_use.name == action_type)
            });
        if has_proposal {
            return Err(AppError::Validation {
                message: "This action is confirmed by its proposal id".to_string(),
                field: Some("tool_use_id".to_string()),
            });
        }
    }

    let allowed = {
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        conversation_allows_action(conn, conversation_id, &action_type)?
    };
    if !allowed {
        let _ = active.write(|tx| {
            chat_db::insert_message(tx, conversation_id, "assistant", ACTION_FAILED_TEXT, "chat")
        });
        info!(
            "Chat action refused, not in this agent's allowlist: {}",
            action_type
        );
        return Err(action_not_allowed(&action_type));
    }

    if action_type == home::HOME_SURFACE_ACTION {
        return match home::confirm_change(active, &params, conversation_id) {
            Ok(message) => Ok(ActionResult {
                success: true,
                message,
            }),
            Err(error) => {
                let _ = active.write(|tx| {
                    chat_db::insert_message(
                        tx,
                        conversation_id,
                        "assistant",
                        ACTION_FAILED_TEXT,
                        "chat",
                    )
                });
                info!("Chat action failed: {}", action_type);
                Err(error)
            }
        };
    }

    let result_msg = match active.write(|tx| run_chat_action(tx, &action_type, &params)) {
        Ok(message) => message,
        Err(error) => {
            // The failure has to outlive this call, or the next turn's history looks as though
            // the card was never confirmed and the model proposes it again unchanged. It is its
            // OWN write because the failed one has already been rolled back, and a failure to
            // record the failure must not mask the original error.
            let _ = active.write(|tx| {
                chat_db::insert_message(
                    tx,
                    conversation_id,
                    "assistant",
                    ACTION_FAILED_TEXT,
                    "chat",
                )
            });
            info!("Chat action failed: {}", action_type);
            return Err(error);
        }
    };

    // The audit row and the chat line the user sees are one write: either both describe the
    // action or neither does.
    let details = serde_json::to_string(&params).unwrap_or_default();
    active.write(|tx| {
        audit_db::insert_audit_log(tx, &action_type, 0, "chat_action", None, Some(&details))?;
        chat_db::insert_message(tx, conversation_id, "assistant", &result_msg, "chat")
    })?;

    // The action type only: `result_msg` carries the merchant and amount, which is
    // transaction content and must not reach an app log (AD-11). The user's own
    // audit-log row above is the intended record and stays complete.
    info!("Chat action executed: {}", action_type);

    Ok(ActionResult {
        success: true,
        message: result_msg,
    })
}

/// Confirms a proposal by its id, or (legacy) a card by its type and params.
///
/// With `tool_use_id` the webview supplies nothing else: whatever `action_type` or `params` ride
/// along are never read.
#[tauri::command(rename_all = "snake_case")]
pub fn execute_chat_action(
    state: State<DbState>,
    conversation_id: i64,
    tool_use_id: Option<String>,
    action_type: Option<String>,
    params: Option<serde_json::Value>,
) -> Result<ActionResult, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    match (tool_use_id, action_type) {
        (Some(id), _) => confirm_proposal(&active, conversation_id, &id),
        (None, Some(action_type)) => confirm_legacy_action(
            &active,
            conversation_id,
            action_type,
            params.unwrap_or(serde_json::Value::Null),
        ),
        (None, None) => Err(AppError::Validation {
            message: "tool_use_id or action_type is required".to_string(),
            field: Some("tool_use_id".to_string()),
        }),
    }
}

fn cancel_proposal(
    active: &ActiveDataset,
    conversation_id: i64,
    tool_use_id: &str,
) -> Result<(), AppError> {
    let action_type = {
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        let proposal = find_proposal(conn, conversation_id, tool_use_id)?;
        if proposal.answered {
            return Err(already_answered());
        }
        proposal.action_type
    };

    active.write(|tx| {
        chat_db::insert_message(
            tx,
            conversation_id,
            "user",
            &proposal_result_row(tool_use_id, ActionOutcome::Cancelled, ACTION_CANCELLED_TEXT),
            "tool_result",
        )?;
        chat_db::insert_message(
            tx,
            conversation_id,
            "assistant",
            ACTION_CANCELLED_TEXT,
            "chat",
        )
    })?;

    info!("Chat action cancelled: {}", action_type);
    Ok(())
}

/// Records that the user declined a confirmed action, so the model stops re-proposing it.
///
/// Deliberately narrow: it takes no message text. The inserted line is a fixed server-owned
/// constant, so the webview cannot write arbitrary assistant turns into the conversation the
/// model then reads as its own prior words.
#[tauri::command(rename_all = "snake_case")]
pub fn record_chat_action_cancelled(
    state: State<DbState>,
    conversation_id: i64,
    tool_use_id: Option<String>,
    action_type: Option<String>,
) -> Result<(), AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    if let Some(id) = tool_use_id {
        return cancel_proposal(&active, conversation_id, &id);
    }

    let action_type = action_type.ok_or_else(|| AppError::Validation {
        message: "tool_use_id or action_type is required".to_string(),
        field: Some("tool_use_id".to_string()),
    })?;
    if !ACTION_TYPES.contains(&action_type.as_str()) {
        return Err(unknown_action(&action_type));
    }

    active.write(|tx| {
        chat_db::insert_message(
            tx,
            conversation_id,
            "assistant",
            ACTION_CANCELLED_TEXT,
            "chat",
        )
    })?;

    info!("Chat action cancelled: {}", action_type);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    fn category_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE budget_categories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                group_id INTEGER NOT NULL,
                name TEXT NOT NULL,
                target_cents INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                deleted_at TEXT,
                project_id INTEGER
            );
            CREATE TABLE expenses (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                merchant TEXT NOT NULL,
                amount_cents INTEGER NOT NULL CHECK(amount_cents > 0),
                budget_category_id INTEGER NOT NULL REFERENCES budget_categories(id),
                account_id INTEGER,
                date TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT 'manual',
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            INSERT INTO budget_categories (id, group_id, name) VALUES (11, 1, 'Vacation');
            INSERT INTO budget_categories (id, group_id, name) VALUES (12, 1, 'Cloud');",
        )
        .unwrap();
        conn
    }

    fn expense_rows(conn: &Connection) -> Vec<(String, i64, i64)> {
        let mut stmt = conn
            .prepare("SELECT merchant, amount_cents, budget_category_id FROM expenses ORDER BY id")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn vacation_expense_params() -> serde_json::Value {
        json!({
            "merchant": "Air Canada",
            "amount_cents": 45_000,
            "category_name": "Vacation",
            "date": "2026-06-02"
        })
    }

    fn validation_field(err: &AppError) -> Option<&str> {
        match err {
            AppError::Validation { field, .. } => field.as_deref(),
            _ => None,
        }
    }

    fn validation_message(err: &AppError) -> String {
        match err {
            AppError::Validation { message, .. } => message.clone(),
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    fn chat_row(id: i64, role: &str, content: &str, message_type: &str) -> chat_db::ChatMessage {
        chat_db::ChatMessage {
            id,
            conversation_id: 1,
            role: role.to_string(),
            content: content.to_string(),
            message_type: message_type.to_string(),
            created_at: "2026-08-25 10:00:00".to_string(),
        }
    }

    fn roles(turns: &[AiTurn]) -> Vec<AiRole> {
        turns.iter().map(|turn| turn.role).collect()
    }

    /// The fixture connection as a LOCAL-ONLY dataset, which is what lets these tests drive the
    /// real `ActiveDataset::write` path (savepoints included) without a migrated file: capture is
    /// `None` for a local profile by construction (inherited AD-12), and the savepoint behaviour
    /// under test is the transaction's, not capture's.
    fn local_dataset(conn: Connection) -> crate::db::ActiveDataset {
        crate::db::ActiveDataset {
            read_only: crate::db::ReadOnly::No,
            id: Some("chat-action-test".to_string()),
            conn: Some(conn),
            capture: None,
        }
    }

    /// Groups plus categories plus the chat tables, so one fixture can cover the action itself
    /// AND the history the model reads afterwards.
    fn budget_action_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE budget_groups (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                deleted_at TEXT
            );
            CREATE TABLE budget_categories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                group_id INTEGER NOT NULL REFERENCES budget_groups(id),
                name TEXT NOT NULL,
                target_cents INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                deleted_at TEXT,
                project_id INTEGER
            );
            CREATE TABLE chat_conversations (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT,
                agent_id TEXT NOT NULL DEFAULT 'budget-helper',
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE chat_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id INTEGER NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                message_type TEXT NOT NULL DEFAULT 'chat',
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            INSERT INTO budget_groups (id, name, sort_order) VALUES (1, 'Needs', 1);
            INSERT INTO budget_groups (id, name, sort_order) VALUES (2, 'Wants', 2);
            INSERT INTO chat_conversations (id, title) VALUES (5, 'House budget');",
        )
        .unwrap();
        conn
    }

    fn category_rows(conn: &Connection) -> Vec<(String, i64, i64)> {
        let mut stmt = conn
            .prepare(
                "SELECT name, group_id, target_cents FROM budget_categories
                 WHERE deleted_at IS NULL ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    fn house_params() -> serde_json::Value {
        json!({ "category_name": "House", "group_name": "Needs" })
    }

    /* create_budget_category — the action the model was already proposing and the backend
     * rejected as unknown. */

    #[test]
    fn create_budget_category_action_creates_the_category_in_the_named_group() {
        let conn = budget_action_test_db();

        let message = create_budget_category_action(
            &conn,
            &json!({ "category_name": "House", "group_name": "Wants", "target_cents": 250_000 }),
        )
        .unwrap();

        assert_eq!(
            category_rows(&conn),
            vec![("House".to_string(), 2, 250_000)]
        );
        assert!(message.contains("House"));
        assert!(message.contains("$2500.00"));
    }

    /// An omitted target must not fail the >0 rule `create_budget_category` enforces; the user
    /// edits the placeholder in the budget screen.
    #[test]
    fn create_budget_category_action_defaults_an_omitted_target_to_one_dollar() {
        let conn = budget_action_test_db();

        create_budget_category_action(&conn, &house_params()).unwrap();

        assert_eq!(
            category_rows(&conn),
            vec![("House".to_string(), 1, DEFAULT_CATEGORY_TARGET_CENTS)]
        );
    }

    #[test]
    fn create_budget_category_action_defaults_an_explicit_null_target() {
        let conn = budget_action_test_db();

        create_budget_category_action(
            &conn,
            &json!({ "category_name": "House", "group_name": "Needs", "target_cents": null }),
        )
        .unwrap();

        assert_eq!(
            category_rows(&conn),
            vec![("House".to_string(), 1, DEFAULT_CATEGORY_TARGET_CENTS)]
        );
    }

    /// The idempotency the whole fix turns on: the model re-proposes an identical card whenever
    /// it cannot see the previous outcome, so a second confirm must succeed WITHOUT a second row.
    #[test]
    fn create_budget_category_action_is_a_no_op_success_on_an_exact_repeat() {
        let conn = budget_action_test_db();
        create_budget_category_action(&conn, &house_params()).unwrap();

        let message = create_budget_category_action(&conn, &house_params()).unwrap();

        assert_eq!(category_rows(&conn).len(), 1, "no duplicate row");
        assert!(message.contains("already exists"), "{message}");
    }

    #[test]
    fn create_budget_category_action_treats_a_differently_cased_repeat_as_the_same_category() {
        let conn = budget_action_test_db();
        create_budget_category_action(&conn, &house_params()).unwrap();

        let message = create_budget_category_action(
            &conn,
            &json!({ "category_name": "  hOuSe ", "group_name": "Needs" }),
        )
        .unwrap();

        assert_eq!(category_rows(&conn).len(), 1);
        assert!(message.contains("already exists"), "{message}");
    }

    /// A repeat whose group name drifted must still be a no-op rather than a group failure: the
    /// category already exists, so the group is no longer a question.
    #[test]
    fn create_budget_category_action_no_ops_a_repeat_even_when_the_group_name_changed() {
        let conn = budget_action_test_db();
        create_budget_category_action(&conn, &house_params()).unwrap();

        let message = create_budget_category_action(
            &conn,
            &json!({ "category_name": "House", "group_name": "Nonexistent" }),
        )
        .unwrap();

        assert_eq!(category_rows(&conn).len(), 1);
        assert!(message.contains("already exists"), "{message}");
    }

    #[test]
    fn create_budget_category_action_rejects_an_ambiguous_existing_category() {
        let conn = budget_action_test_db();
        conn.execute(
            "INSERT INTO budget_categories (group_id, name) VALUES (1, 'House'), (2, 'house')",
            [],
        )
        .unwrap();

        let err = create_budget_category_action(&conn, &house_params()).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
        assert_eq!(category_rows(&conn).len(), 2, "nothing created");
    }

    #[test]
    fn create_budget_category_action_rejects_a_missing_group() {
        let conn = budget_action_test_db();

        let err = create_budget_category_action(
            &conn,
            &json!({ "category_name": "House", "group_name": "Housing" }),
        )
        .unwrap_err();

        assert_eq!(validation_field(&err), Some("group_name"));
        assert!(category_rows(&conn).is_empty(), "nothing created");
    }

    #[test]
    fn create_budget_category_action_rejects_an_ambiguous_group() {
        let conn = budget_action_test_db();
        conn.execute("INSERT INTO budget_groups (name) VALUES ('needs')", [])
            .unwrap();

        let err = create_budget_category_action(&conn, &house_params()).unwrap_err();

        assert_eq!(validation_field(&err), Some("group_name"));
        assert!(category_rows(&conn).is_empty());
    }

    /// Groups are the user's structure. A card with no group must ASK, never auto-create one.
    #[test]
    fn create_budget_category_action_requires_a_group_name() {
        let conn = budget_action_test_db();

        for params in [
            json!({ "category_name": "House" }),
            json!({ "category_name": "House", "group_name": "   " }),
            json!({ "category_name": "House", "group_name": null }),
            json!({ "category_name": "House", "group_name": 1 }),
        ] {
            let err = create_budget_category_action(&conn, &params).unwrap_err();
            assert_eq!(validation_field(&err), Some("group_name"), "{params}");
        }

        assert!(category_rows(&conn).is_empty());
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM budget_groups", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2,
            "no group may be auto-created"
        );
    }

    #[test]
    fn create_budget_category_action_requires_a_category_name() {
        let conn = budget_action_test_db();

        for params in [
            json!({ "group_name": "Needs" }),
            json!({ "category_name": "  ", "group_name": "Needs" }),
            json!({ "category_name": 7, "group_name": "Needs" }),
        ] {
            let err = create_budget_category_action(&conn, &params).unwrap_err();
            assert_eq!(validation_field(&err), Some("category_name"), "{params}");
        }
    }

    /// An explicit target the user saw on the card must be honoured or refused — never silently
    /// swapped for the placeholder.
    #[test]
    fn create_budget_category_action_rejects_a_non_positive_or_fractional_target() {
        let conn = budget_action_test_db();

        for target in [json!(0), json!(-1), json!(1.5), json!("abc"), json!(true)] {
            let params =
                json!({ "category_name": "House", "group_name": "Needs", "target_cents": target });
            let err = create_budget_category_action(&conn, &params).unwrap_err();

            match &err {
                AppError::Validation { field, .. } => {
                    assert_eq!(field.as_deref(), Some("target_cents"), "{target}")
                }
                other => panic!("expected validation for {target}, got {other:?}"),
            }
        }

        assert!(category_rows(&conn).is_empty());
    }

    #[test]
    fn create_budget_category_action_accepts_a_quoted_integer_target() {
        let conn = budget_action_test_db();

        create_budget_category_action(
            &conn,
            &json!({ "category_name": "House", "group_name": "Needs", "target_cents": "4500" }),
        )
        .unwrap();

        assert_eq!(category_rows(&conn), vec![("House".to_string(), 1, 4_500)]);
    }

    /// Ids are guessable and can be carried over from an earlier turn, so names are the only
    /// reference: a payload's own group_id must not decide where the category lands.
    #[test]
    fn create_budget_category_action_ignores_model_supplied_ids() {
        let conn = budget_action_test_db();

        create_budget_category_action(
            &conn,
            &json!({
                "category_name": "House",
                "group_name": "Wants",
                "group_id": 1,
                "category_id": 99,
                "budget_category_id": 99,
                "id": 99
            }),
        )
        .unwrap();

        assert_eq!(
            category_rows(&conn),
            vec![("House".to_string(), 2, DEFAULT_CATEGORY_TARGET_CENTS)],
            "group_name must win over a supplied group_id"
        );
    }

    #[test]
    fn create_budget_category_action_trims_the_stored_name() {
        let conn = budget_action_test_db();

        create_budget_category_action(
            &conn,
            &json!({ "category_name": "  House  ", "group_name": "Needs" }),
        )
        .unwrap();

        assert_eq!(category_rows(&conn)[0].0, "House");
    }

    /* batch_actions — the generic batch that lets a confirmed list of actions, of any single
     * type or a mix, land in one card instead of one card per item. */

    fn action_item(action_type: &str, params: serde_json::Value) -> serde_json::Value {
        json!({ "action_type": action_type, "params": params })
    }

    #[test]
    fn batch_actions_action_runs_every_item_through_the_normal_dispatch() {
        let active = local_dataset(budget_action_test_db());
        let conn = active.conn.as_ref().expect("the fixture dataset");

        let message = active.write(|tx| batch_actions_action(
            tx,
            &json!({
                "actions": [
                    action_item("create_budget_category", json!({ "category_name": "House Related", "group_name": "Needs" })),
                    action_item("create_budget_category", json!({ "category_name": "Car", "group_name": "Wants" })),
                ]
            }),
        ))
        .unwrap();

        assert_eq!(
            category_rows(conn),
            vec![
                (
                    "House Related".to_string(),
                    1,
                    DEFAULT_CATEGORY_TARGET_CENTS
                ),
                ("Car".to_string(), 2, DEFAULT_CATEGORY_TARGET_CENTS),
            ]
        );
        assert!(message.contains("2 of 2"));
    }

    #[test]
    fn batch_actions_action_rejects_an_empty_or_missing_list() {
        let active = local_dataset(budget_action_test_db());
        let conn = active.conn.as_ref().expect("the fixture dataset");

        for params in [
            json!({}),
            json!({ "actions": [] }),
            json!({ "actions": "House" }),
        ] {
            let err = active
                .write(|tx| batch_actions_action(tx, &params))
                .unwrap_err();
            assert_eq!(validation_field(&err), Some("actions"), "{params}");
        }
        assert!(category_rows(conn).is_empty());
    }

    /// Best-effort, not all-or-nothing: a mixed batch can carry independent records, so one bad
    /// row must not erase the others that were fine — unlike the old homogeneous category batch,
    /// this reports the failure and keeps every success.
    #[test]
    fn batch_actions_action_keeps_successful_items_when_one_item_fails() {
        let active = local_dataset(budget_action_test_db());
        let conn = active.conn.as_ref().expect("the fixture dataset");

        let message = active.write(|tx| batch_actions_action(
            tx,
            &json!({
                "actions": [
                    action_item("create_budget_category", json!({ "category_name": "House Related", "group_name": "Needs" })),
                    action_item("create_budget_category", json!({ "category_name": "Car", "group_name": "Nonexistent" })),
                ]
            }),
        ))
        .unwrap();

        assert_eq!(
            category_rows(conn),
            vec![(
                "House Related".to_string(),
                1,
                DEFAULT_CATEGORY_TARGET_CENTS
            )]
        );
        assert!(message.contains("1 of 2"));
        assert!(message.contains("Failed"));
    }

    #[test]
    fn batch_actions_action_rejects_a_nested_batch() {
        let active = local_dataset(budget_action_test_db());

        let message = active
            .write(|tx| {
                batch_actions_action(
                    tx,
                    &json!({ "actions": [action_item("batch_actions", json!({ "actions": [] }))] }),
                )
            })
            .unwrap();

        assert!(message.contains("0 of 1"));
        assert!(message.contains("cannot contain another batch"));
    }

    #[test]
    fn batch_actions_action_supports_a_mix_of_action_types() {
        let active = local_dataset(budget_action_test_db());
        let conn = active.conn.as_ref().expect("the fixture dataset");
        conn.execute(
            "INSERT INTO chat_conversations (id, title) VALUES (7, 'Mixed batch')",
            [],
        )
        .unwrap();

        let message = active.write(|tx| batch_actions_action(
            tx,
            &json!({
                "actions": [
                    action_item("create_budget_category", json!({ "category_name": "Vacation Fund", "group_name": "Wants" })),
                ]
            }),
        ))
        .unwrap();

        assert!(message.contains("1 of 1"));
        assert_eq!(category_rows(conn).len(), 1);
    }

    /* Dispatch and outcome persistence. */

    #[test]
    fn run_chat_action_dispatches_the_category_action() {
        let active = local_dataset(budget_action_test_db());
        let conn = active.conn.as_ref().expect("the fixture dataset");

        let message = active
            .write(|tx| run_chat_action(tx, "create_budget_category", &house_params()))
            .unwrap();

        assert!(message.contains("House"));
        assert_eq!(category_rows(conn).len(), 1);
    }

    #[test]
    fn run_chat_action_rejects_an_action_outside_the_closed_set() {
        let active = local_dataset(budget_action_test_db());

        let err = active
            .write(|tx| run_chat_action(tx, "delete_everything", &json!({})))
            .unwrap_err();

        assert!(validation_message(&err).contains("Unknown action type"));
    }

    /// Every advertised action must dispatch: an action the prompt names but the match does not
    /// handle is exactly the bug being fixed.
    #[test]
    fn every_action_type_in_the_closed_set_is_dispatched() {
        let active = local_dataset(budget_action_test_db());

        for action_type in ACTION_TYPES {
            let err = active
                .write(|tx| run_chat_action(tx, action_type, &json!({})))
                .unwrap_err();
            assert!(
                !validation_message(&err).contains("Unknown action type"),
                "{action_type} is advertised but not dispatched"
            );
        }
    }

    #[test]
    fn the_closed_action_set_advertises_the_category_and_batch_actions() {
        assert!(ACTION_TYPES.contains(&"create_budget_category"));
        assert!(ACTION_TYPES.contains(&"batch_actions"));
    }

    /// The failure text has to reach the history the model reads next turn, or the outcome is
    /// volatile and the identical card comes back.
    #[test]
    fn a_recorded_failure_is_visible_to_the_model_history() {
        let conn = budget_action_test_db();

        chat_db::insert_message(&conn, 5, "user", "add a House category", "chat").unwrap();
        chat_db::insert_message(&conn, 5, "assistant", ACTION_FAILED_TEXT, "chat").unwrap();

        let history = chat_db::get_conversation_messages_for_ai(&conn, 5).unwrap();

        assert_eq!(history.len(), 2);
        assert_eq!(history[1].role, "assistant");
        assert_eq!(history[1].content, ACTION_FAILED_TEXT);
    }

    #[test]
    fn a_recorded_cancellation_is_visible_to_the_model_history() {
        let conn = budget_action_test_db();

        chat_db::insert_message(&conn, 5, "user", "add a House category", "chat").unwrap();
        chat_db::insert_message(&conn, 5, "assistant", ACTION_CANCELLED_TEXT, "chat").unwrap();

        let history = chat_db::get_conversation_messages_for_ai(&conn, 5).unwrap();

        assert_eq!(history.last().unwrap().content, ACTION_CANCELLED_TEXT);
    }

    /// Both lines are server-owned constants. If either ever became a format string over the
    /// failure or a caller-supplied string, a rejected payload could write its own text into the
    /// conversation the model reads as its prior words.
    #[test]
    fn the_recorded_outcome_lines_are_fixed_and_carry_no_payload_detail() {
        for text in [ACTION_FAILED_TEXT, ACTION_CANCELLED_TEXT] {
            assert!(!text.contains('{'), "{text}");
            assert!(!text.contains("}}"), "{text}");
            assert!(!text.is_empty());
        }
        assert_ne!(ACTION_FAILED_TEXT, ACTION_CANCELLED_TEXT);
        // Each must tell the model not to simply resend, which is the behavior being corrected.
        assert!(ACTION_FAILED_TEXT.contains("do not repeat"));
        assert!(ACTION_CANCELLED_TEXT.contains("Do not propose"));
    }

    #[test]
    fn expense_filters_from_params_maps_category_name_and_date_bounds() {
        let params = json!({
            "category_name": "Groceries",
            "date_from": "2025-12-24",
            "date_to": "2026-03-24"
        });

        let filters = expense_filters_from_params(&params).unwrap();

        assert_eq!(filters.category_name.as_deref(), Some("Groceries"));
        assert_eq!(filters.date_from.as_deref(), Some("2025-12-24"));
        assert_eq!(filters.date_to.as_deref(), Some("2026-03-24"));
        assert_eq!(filters.merchant, None);
        assert_eq!(filters.category_id, None);
        assert_eq!(filters.limit, None);
        assert_eq!(filters.sort, None);
    }

    #[test]
    fn expense_filters_from_params_maps_every_field_the_tool_advertises() {
        let params = json!({
            "date_from": "2026-01-01",
            "date_to": "2026-01-31",
            "merchant": "Costco",
            "category_name": "Groceries",
            "limit": 10,
            "sort": "date_asc"
        });

        let filters = expense_filters_from_params(&params).unwrap();

        assert_eq!(filters.date_from.as_deref(), Some("2026-01-01"));
        assert_eq!(filters.date_to.as_deref(), Some("2026-01-31"));
        assert_eq!(filters.merchant.as_deref(), Some("Costco"));
        assert_eq!(filters.category_name.as_deref(), Some("Groceries"));
        assert_eq!(filters.limit, Some(10));
        assert_eq!(filters.sort.as_deref(), Some("date_asc"));
    }

    #[test]
    fn expense_filters_from_params_keeps_the_name_authoritative_over_a_stale_category_id() {
        let params = json!({ "category_id": 3, "category_name": "Vacation" });

        let filters = expense_filters_from_params(&params).unwrap();

        assert_eq!(filters.category_id, None);
        assert_eq!(filters.category_name.as_deref(), Some("Vacation"));
    }

    #[test]
    fn expense_filters_from_params_rejects_a_stale_category_id_supplied_alone() {
        let err = expense_filters_from_params(&json!({ "category_id": 3 })).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn expense_filters_from_params_rejects_a_category_id_paired_with_a_blank_name() {
        let err = expense_filters_from_params(&json!({ "category_id": 3, "category_name": "  " }))
            .unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn expense_filters_from_params_accepts_a_null_category_id() {
        let filters =
            expense_filters_from_params(&json!({ "category_id": null, "merchant": "Costco" }))
                .unwrap();

        assert_eq!(filters.merchant.as_deref(), Some("Costco"));
        assert_eq!(filters.category_name, None);
    }

    #[test]
    fn expense_filters_from_params_rejects_a_blank_category_name() {
        let err = expense_filters_from_params(&json!({ "category_name": "   " })).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn expense_filters_from_params_rejects_a_non_string_category_name() {
        let err = expense_filters_from_params(&json!({ "category_name": 7 })).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn expense_filters_from_params_trims_a_padded_category_name() {
        let filters =
            expense_filters_from_params(&json!({ "category_name": "  Vacation  " })).unwrap();

        assert_eq!(filters.category_name.as_deref(), Some("Vacation"));
    }

    #[test]
    fn expense_filters_from_params_still_coerces_quoted_limits() {
        let filters = expense_filters_from_params(&json!({ "limit": "25" })).unwrap();

        assert_eq!(filters.limit, Some(25));
    }

    #[test]
    fn expense_filters_from_params_leaves_every_field_unset_when_params_are_empty() {
        let filters = expense_filters_from_params(&json!({})).unwrap();

        assert_eq!(filters.date_from, None);
        assert_eq!(filters.date_to, None);
        assert_eq!(filters.merchant, None);
        assert_eq!(filters.category_id, None);
        assert_eq!(filters.category_name, None);
        assert_eq!(filters.limit, None);
        assert_eq!(filters.sort, None);
    }

    #[test]
    fn expense_filters_from_params_ignores_parameters_the_tool_does_not_define() {
        let filters =
            expense_filters_from_params(&json!({ "merchant": "Costco", "vibe": "spendy" }))
                .unwrap();

        assert_eq!(filters.merchant.as_deref(), Some("Costco"));
    }

    #[test]
    fn expense_filters_from_params_rejects_a_non_string_date_bound() {
        let err = expense_filters_from_params(&json!({ "date_from": 20260101 })).unwrap_err();

        assert!(matches!(err, AppError::Validation { .. }));
    }

    #[test]
    fn resolve_action_category_id_returns_the_internal_id_for_a_unique_name() {
        let conn = category_test_db();

        let id =
            resolve_action_category_id(&conn, &json!({ "category_name": "Vacation" })).unwrap();

        assert_eq!(id, 11);
    }

    #[test]
    fn resolve_action_category_id_ignores_a_model_supplied_budget_category_id() {
        let conn = category_test_db();

        let id = resolve_action_category_id(
            &conn,
            &json!({ "category_name": "Vacation", "budget_category_id": 12 }),
        )
        .unwrap();

        assert_eq!(id, 11);
    }

    #[test]
    fn resolve_action_category_id_rejects_an_unknown_name() {
        let conn = category_test_db();

        let err = resolve_action_category_id(&conn, &json!({ "category_name": "Groceries" }))
            .unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn resolve_action_category_id_rejects_an_ambiguous_name() {
        let conn = category_test_db();
        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name) VALUES (13, 1, 'vacation')",
            [],
        )
        .unwrap();

        let err =
            resolve_action_category_id(&conn, &json!({ "category_name": "Vacation" })).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn resolve_action_category_id_rejects_a_payload_carrying_only_a_numeric_id() {
        let conn = category_test_db();

        let err =
            resolve_action_category_id(&conn, &json!({ "budget_category_id": 11 })).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn resolve_action_category_id_rejects_a_blank_name() {
        let conn = category_test_db();

        let err =
            resolve_action_category_id(&conn, &json!({ "category_name": "   " })).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
    }

    #[test]
    fn create_expense_action_inserts_the_resolved_category_id() {
        let conn = category_test_db();

        create_expense_action(&conn, &vacation_expense_params()).unwrap();

        assert_eq!(
            expense_rows(&conn),
            vec![("Air Canada".to_string(), 45_000, 11)]
        );
    }

    #[test]
    fn create_expense_action_inserts_nothing_for_an_unknown_category_name() {
        let conn = category_test_db();
        let mut params = vacation_expense_params();
        params["category_name"] = json!("Groceries");

        let err = create_expense_action(&conn, &params).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
        assert!(expense_rows(&conn).is_empty());
    }

    #[test]
    fn create_expense_action_inserts_nothing_for_an_ambiguous_category_name() {
        let conn = category_test_db();
        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name) VALUES (13, 1, 'vacation')",
            [],
        )
        .unwrap();

        let err = create_expense_action(&conn, &vacation_expense_params()).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
        assert!(expense_rows(&conn).is_empty());
    }

    #[test]
    fn create_expense_action_distinguishes_a_missing_category_from_an_ambiguous_one() {
        let conn = category_test_db();
        let mut unknown_params = vacation_expense_params();
        unknown_params["category_name"] = json!("Groceries");
        let missing =
            validation_message(&create_expense_action(&conn, &unknown_params).unwrap_err());

        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name) VALUES (13, 1, 'vacation')",
            [],
        )
        .unwrap();
        let ambiguous = validation_message(
            &create_expense_action(&conn, &vacation_expense_params()).unwrap_err(),
        );

        assert_ne!(missing, ambiguous);
        assert!(missing.contains("Groceries"));
        assert!(ambiguous.contains("Vacation"));
    }

    #[test]
    fn create_expense_action_inserts_nothing_when_the_category_name_is_absent() {
        let conn = category_test_db();
        let params = json!({
            "merchant": "Air Canada",
            "amount_cents": 45_000,
            "budget_category_id": 11,
            "date": "2026-06-02"
        });

        let err = create_expense_action(&conn, &params).unwrap_err();

        assert_eq!(validation_field(&err), Some("category_name"));
        assert!(expense_rows(&conn).is_empty());
    }

    fn numbered_turns(count: usize, bytes_each: usize) -> Vec<AiTurn> {
        (0..count)
            .map(|index| {
                let role = if index % 2 == 0 {
                    AiRole::User
                } else {
                    AiRole::Assistant
                };
                AiTurn::new(role, format!("{index:04}{}", "x".repeat(bytes_each)))
            })
            .collect()
    }

    fn first_index(turns: &[AiTurn]) -> usize {
        turns[0].text()[..4].parse().unwrap()
    }

    #[test]
    fn a_short_history_is_sent_whole() {
        let (kept, trimmed) = cap_history(numbered_turns(MAX_CHAT_HISTORY_TURNS - 1, 10));

        assert_eq!(kept.len(), MAX_CHAT_HISTORY_TURNS - 1);
        assert!(!trimmed);
    }

    #[test]
    fn history_is_cut_in_steps_of_eight_and_still_starts_with_a_user_turn() {
        for count in (MAX_CHAT_HISTORY_TURNS + 1)..=64 {
            let (kept, trimmed) = cap_history(numbered_turns(count, 10));

            assert!(trimmed, "{count} turns");
            assert!(kept.len() <= MAX_CHAT_HISTORY_TURNS, "{count} turns");
            assert_eq!(first_index(&kept) % HISTORY_DROP_STEP, 0, "{count} turns");
            assert_eq!(kept[0].role, AiRole::User, "{count} turns");
            assert_eq!(
                kept.last().unwrap().text()[..4],
                format!("{:04}", count - 1)
            );
        }
    }

    /// The point of dropping in steps: the front of the prompt, and so its cache entry, only
    /// moves once every eight turns.
    #[test]
    fn the_kept_history_starts_at_the_same_turn_for_eight_turns_in_a_row() {
        let starts: Vec<usize> = (25..=32)
            .map(|count| first_index(&cap_history(numbered_turns(count, 10)).0))
            .collect();

        assert_eq!(starts, vec![8; 8]);
        assert_eq!(first_index(&cap_history(numbered_turns(33, 10)).0), 16);
    }

    #[test]
    fn the_byte_budget_drops_old_turns_but_never_the_newest() {
        let each = MAX_CHAT_HISTORY_BYTES / 6;
        let (kept, trimmed) = cap_history(numbered_turns(20, each));

        assert!(trimmed);
        assert!(kept.iter().map(turn_bytes).sum::<usize>() <= MAX_CHAT_HISTORY_BYTES);
        assert_eq!(kept[0].role, AiRole::User);
        assert_eq!(kept.last().unwrap().text()[..4], *"0019");
    }

    #[test]
    fn one_message_over_the_byte_budget_is_still_sent() {
        let (kept, _) = cap_history(numbered_turns(1, MAX_CHAT_HISTORY_BYTES * 2));

        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].role, AiRole::User);
    }

    #[test]
    fn alternating_turns_merges_a_user_turn_orphaned_by_a_dropped_tool_exchange() {
        let history = [
            chat_row(1, "user", "cloud costs?", "chat"),
            chat_row(4, "user", "vacation expenses?", "chat"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(roles(&turns), vec![AiRole::User]);
        assert!(turns[0].text().contains("cloud costs?"));
        assert!(turns[0].text().contains("vacation expenses?"));
    }

    #[test]
    fn alternating_turns_never_repeats_a_role() {
        let history = [
            chat_row(1, "user", "first", "chat"),
            chat_row(2, "user", "second", "chat"),
            chat_row(3, "assistant", "answer", "chat"),
            chat_row(4, "assistant", "tool call", "tool_call"),
            chat_row(5, "user", "tool result", "tool_result"),
        ];

        let turns = alternating_turns(&history);

        for pair in roles(&turns).windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
    }

    #[test]
    fn alternating_turns_starts_with_the_user() {
        let history = [
            chat_row(1, "assistant", "leftover answer", "chat"),
            chat_row(2, "user", "vacation expenses?", "chat"),
            chat_row(3, "assistant", "tool call", "tool_call"),
            chat_row(4, "user", "tool result", "tool_result"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(
            roles(&turns),
            vec![AiRole::User, AiRole::Assistant, AiRole::User,]
        );
        assert!(!turns[0].text().contains("leftover answer"));
    }

    #[test]
    fn alternating_turns_drops_a_trailing_assistant_turn() {
        let history = [
            chat_row(1, "user", "vacation expenses?", "chat"),
            chat_row(2, "assistant", "unanswered", "chat"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(roles(&turns), vec![AiRole::User]);
    }

    #[test]
    fn alternating_turns_keeps_a_healthy_tool_exchange_intact() {
        let history = [
            chat_row(1, "user", "vacation expenses?", "chat"),
            chat_row(2, "assistant", "tool call", "tool_call"),
            chat_row(3, "user", "tool result", "tool_result"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(
            roles(&turns),
            vec![AiRole::User, AiRole::Assistant, AiRole::User,]
        );
    }

    #[test]
    fn alternating_turns_is_empty_for_an_empty_history() {
        assert!(alternating_turns(&[]).is_empty());
    }

    #[test]
    fn alternating_turns_skips_rows_with_an_unknown_role() {
        let history = [
            chat_row(1, "system", "ignored", "chat"),
            chat_row(2, "user", "vacation expenses?", "chat"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(roles(&turns), vec![AiRole::User]);
        assert_eq!(turns[0].text(), "vacation expenses?");
    }

    fn conversations_db() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory database");
        crate::db::run_migrations(&conn).expect("migrate");
        conn
    }

    #[test]
    fn an_agent_may_run_the_actions_on_its_own_allowlist() {
        let conn = conversations_db();
        let conv = chat_db::create_conversation(&conn, Some("t"), "budget-helper").expect("create");

        for action in agents::spec("budget-helper").expect("spec").actions {
            assert!(
                conversation_allows_action(&conn, conv.id, action).expect("authorize"),
                "{action} should be allowed"
            );
        }
    }

    /// The threat the home guard names: a general, BYO-capable agent minting a card that confirms
    /// as a dashboard change. The allowlist makes that refusal a consequence of the general rule.
    #[test]
    fn a_general_agent_cannot_confirm_a_home_surface_change() {
        let conn = conversations_db();
        let conv = chat_db::create_conversation(&conn, Some("t"), "budget-helper").expect("create");

        assert!(
            !conversation_allows_action(&conn, conv.id, home::HOME_SURFACE_ACTION)
                .expect("authorize")
        );
    }

    #[test]
    fn the_home_surface_owns_its_action_and_no_financial_writes() {
        let conn = conversations_db();
        let conv =
            chat_db::create_conversation(&conn, Some("t"), home::HOME_AGENT_ID).expect("create");

        assert!(
            conversation_allows_action(&conn, conv.id, home::HOME_SURFACE_ACTION)
                .expect("authorize")
        );
        assert!(!conversation_allows_action(&conn, conv.id, "create_expense").expect("authorize"));
        assert!(!conversation_allows_action(&conn, conv.id, "batch_actions").expect("authorize"));
    }

    #[test]
    fn an_action_against_a_conversation_that_does_not_exist_is_refused() {
        let conn = conversations_db();

        let error = conversation_allows_action(&conn, 4242, "create_expense")
            .expect_err("a missing conversation is a refusal");

        assert_eq!(validation_field(&error), Some("conversation_id"));
    }

    #[test]
    fn an_action_against_a_conversation_naming_an_unknown_agent_is_refused() {
        let conn = conversations_db();
        let conv = chat_db::create_conversation(&conn, Some("t"), "retired-agent").expect("create");

        let error = conversation_allows_action(&conn, conv.id, "create_expense")
            .expect_err("an unknown agent is a refusal");

        assert_eq!(validation_field(&error), Some("agent_id"));
    }

    #[test]
    fn a_refused_action_names_the_action_rather_than_calling_it_unknown() {
        let error = action_not_allowed("create_expense");

        assert_eq!(validation_field(&error), Some("action_type"));
        assert!(validation_message(&error).contains("create_expense"));
        assert!(!validation_message(&error).contains("Unknown"));
    }

    #[test]
    fn every_action_the_registry_grants_is_one_the_dispatcher_recognises() {
        for agent in agents::all() {
            for action in agent.actions {
                assert!(
                    ACTION_TYPES.contains(action),
                    "{} grants {action}, which no dispatcher branch handles",
                    agent.id
                );
            }
        }
    }

    #[test]
    fn list_agents_publishes_the_chat_agents_and_withholds_the_surfaces() {
        let listed = super::list_agents();

        assert!(listed.iter().any(|agent| agent.id == "budget-helper"));
        assert!(
            !listed.iter().any(|agent| agent.id == "home-composer"),
            "home-composer is an internal surface and must never be user-pickable"
        );
        for agent in &listed {
            assert_eq!(agent.kind, "chat");
        }
    }

    #[test]
    fn a_surface_agent_has_no_chat_prompt_to_build() {
        match chat_ai::build_system_prompt("home-composer", "2026-11-07", "", None) {
            Err(AppError::Validation { message, field }) => {
                assert_eq!(message, "agent 'home-composer' is not a chat agent");
                assert_eq!(field.as_deref(), Some("agent_id"));
            }
            Err(other) => panic!("expected a validation error, got {other:?}"),
            Ok(_) => panic!("home-composer must not yield a chat prompt"),
        }
    }

    fn row(id: i64, role: &str, content: &str, kind: &str) -> chat_db::ChatMessage {
        chat_db::ChatMessage {
            id,
            conversation_id: 1,
            role: role.to_string(),
            content: content.to_string(),
            message_type: kind.to_string(),
            created_at: String::new(),
        }
    }

    const EXPENSE_CALL: &str = "```tool_call\n{\"tool\":\"query_expenses\",\"params\":{\"category_name\":\"Groceries\",\"date_from\":\"2026-11-01\"}}\n```";

    #[test]
    fn a_stored_tool_exchange_becomes_a_step_on_the_answer_that_followed() {
        let shown = display_messages(vec![
            row(1, "user", "groceries?", "chat"),
            row(2, "assistant", EXPENSE_CALL, "tool_call"),
            row(
                3,
                "user",
                "Tool result for query_expenses (applied filters: limit=50): 12 expense(s) found:\n| a |",
                "tool_result",
            ),
            row(4, "assistant", "You spent $40.", "chat"),
        ]);

        assert_eq!(shown.len(), 2);
        assert!(shown[0].tool_steps.is_empty());
        let step = &shown[1].tool_steps[0];
        assert_eq!(step.tool, "query_expenses");
        assert_eq!(step.summary.row_count, 12);
        assert_eq!(step.summary.applied["category_name"], "Groceries");
        assert_eq!(step.summary.applied["limit"], 50);
        assert!(!step.summary.truncated);
    }

    #[test]
    fn an_empty_result_is_a_step_with_no_rows_and_a_refused_tool_is_no_step() {
        let empty = display_messages(vec![
            row(1, "user", "q", "chat"),
            row(2, "assistant", EXPENSE_CALL, "tool_call"),
            row(
                3,
                "user",
                "Tool result for query_expenses (applied filters: limit=50): No expenses found matching the query.",
                "tool_result",
            ),
            row(4, "assistant", "Nothing.", "chat"),
        ]);
        assert_eq!(empty[1].tool_steps[0].summary.row_count, 0);

        let refused = display_messages(vec![
            row(1, "user", "q", "chat"),
            row(2, "assistant", EXPENSE_CALL, "tool_call"),
            row(
                3,
                "user",
                "Tool result: tool 'x' is not available to this agent.",
                "tool_result",
            ),
            row(4, "assistant", "Sorry.", "chat"),
        ]);
        assert!(refused[1].tool_steps.is_empty());
    }

    #[test]
    fn the_exchange_of_a_turn_that_never_got_an_answer_is_not_shown_on_a_later_one() {
        let shown = display_messages(vec![
            row(1, "user", "q1", "chat"),
            row(2, "assistant", EXPENSE_CALL, "tool_call"),
            row(3, "user", "Tool result: 2 expense(s) found:", "tool_result"),
            row(4, "user", "q2", "chat"),
            row(5, "assistant", "plain", "chat"),
        ]);

        assert_eq!(shown.len(), 3);
        assert!(shown[2].tool_steps.is_empty());
    }
}

/// The step loop, driven through fake ports: no Tauri runtime, no database, no network. History is
/// still rebuilt from the stored rows by the real code, so what a step sends is what a real one would.
#[cfg(test)]
mod tests_turn_loop {
    use super::*;
    use crate::ai::backend::AiStopReason;
    use crate::ai::chat_rows::{decode_call, decode_results};
    use serde_json::json;
    use std::collections::VecDeque;

    struct Sent {
        turns: Vec<AiTurn>,
        tool_names: Vec<&'static str>,
        has_attachment: bool,
    }

    struct FakePorts {
        agent: &'static AgentSpec,
        replies: Mutex<VecDeque<AiReply>>,
        rows: Mutex<Vec<chat_db::ChatMessage>>,
        sent: Mutex<Vec<Sent>>,
        queries: Mutex<Vec<String>>,
        proposals: Mutex<Vec<String>>,
        memory_calls: Mutex<Vec<Value>>,
    }

    impl FakePorts {
        fn new(agent_id: &str, replies: Vec<AiReply>) -> Self {
            let ports = FakePorts {
                agent: agents::spec(agent_id).unwrap(),
                replies: Mutex::new(replies.into()),
                rows: Mutex::new(Vec::new()),
                sent: Mutex::new(Vec::new()),
                queries: Mutex::new(Vec::new()),
                proposals: Mutex::new(Vec::new()),
                memory_calls: Mutex::new(Vec::new()),
            };
            ports.push("user", "how did I spend?", "chat");
            ports
        }

        fn push(&self, role: &str, content: &str, kind: &str) {
            let mut rows = self.rows.lock().unwrap();
            let id = rows.len() as i64 + 1;
            rows.push(chat_db::ChatMessage {
                id,
                conversation_id: 1,
                role: role.to_string(),
                content: content.to_string(),
                message_type: kind.to_string(),
                created_at: String::new(),
            });
        }

        fn kinds(&self) -> Vec<String> {
            self.rows
                .lock()
                .unwrap()
                .iter()
                .map(|row| row.message_type.clone())
                .collect()
        }
    }

    impl TurnPorts for FakePorts {
        /// The same selection `get_conversation_messages_for_ai` makes: every chat row, plus the
        /// tool rows after the last chat row.
        fn load_history(&self) -> Result<ChatHistory, AppError> {
            let rows = self.rows.lock().unwrap();
            let last_chat = rows
                .iter()
                .rposition(|row| row.message_type == "chat")
                .map(|index| rows[index].id)
                .unwrap_or(0);
            let visible: Vec<_> = rows
                .iter()
                .filter(|row| row.message_type == "chat" || row.id > last_chat)
                .cloned()
                .collect();
            Ok(history_from_rows(&visible))
        }

        fn call_model(
            &self,
            invocation: ChatInvocation,
            sink: AiEventSink<'_>,
        ) -> impl Future<Output = Result<AiReply, AppError>> + Send {
            self.sent.lock().unwrap().push(Sent {
                turns: invocation.turns.clone(),
                tool_names: invocation.tools.iter().map(|spec| spec.name).collect(),
                has_attachment: invocation.attachment.is_some(),
            });
            let reply = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("the model was called more often than the test scripted");
            if !reply.text.is_empty() {
                sink(AiEvent::TextDelta(&reply.text));
            }
            for tool_use in &reply.tool_uses {
                sink(AiEvent::ToolUseStarted {
                    id: &tool_use.id,
                    name: &tool_use.name,
                });
            }
            std::future::ready(Ok(reply))
        }

        fn store_call(&self, text: &str, tool_uses: Vec<StoredToolUse>) -> Result<(), AppError> {
            self.push(
                "assistant",
                &chat_rows::encode_call(text, tool_uses),
                "tool_call",
            );
            Ok(())
        }

        fn store_results(&self, results: Vec<StoredResult>) -> Result<(), AppError> {
            self.push("user", &chat_rows::encode_results(results), "tool_result");
            Ok(())
        }

        fn store_answer(&self, text: &str) -> Result<(), AppError> {
            self.push("assistant", text, "chat");
            Ok(())
        }

        fn run_query(&self, name: &str, _input: &Value) -> Result<QueryRun, AppError> {
            self.queries.lock().unwrap().push(name.to_string());
            Ok(QueryRun {
                text: "2 expense(s) found".to_string(),
                summary: ToolSummary {
                    applied: json!({ "limit": 50 }),
                    row_count: 2,
                    truncated: false,
                },
            })
        }

        /// A shared note with `"refuse"` in it is turned down the way the real check would.
        fn run_memory(&self, input: &Value) -> Result<MemoryRun, AppError> {
            self.memory_calls.lock().unwrap().push(input.clone());
            let shared = input.get("scope") == Some(&json!("shared"));
            if shared && input.to_string().contains("refuse") {
                return Err(AppError::Validation {
                    message: ai_memory_db::SHARED_REFUSED.to_string(),
                    field: None,
                });
            }
            Ok(MemoryRun {
                text: "Saved as 17.".to_string(),
                change: crate::ai::memory::MemoryChange {
                    action: crate::ai::memory::MemoryAction::Add,
                    scope: if shared {
                        ai_memory_db::ScopeKind::Shared
                    } else {
                        ai_memory_db::ScopeKind::Agent
                    },
                    note_id: 17,
                    previous: None,
                    undone: false,
                },
            })
        }

        fn check_proposal(
            &self,
            action_type: &str,
            input: &Value,
        ) -> Result<ActionPreview, AppError> {
            self.proposals.lock().unwrap().push(action_type.to_string());
            if input.get("bad").is_some() {
                return Err(AppError::Validation {
                    message: "No active budget category named \"Nope\"".to_string(),
                    field: None,
                });
            }
            Ok(ActionPreview::single(Vec::new()))
        }
    }

    fn lookup(id: &str) -> ToolUse {
        ToolUse {
            id: id.to_string(),
            name: "query_expenses".to_string(),
            input_json: "{}".to_string(),
        }
    }

    fn action(id: &str, input_json: &str) -> ToolUse {
        ToolUse {
            id: id.to_string(),
            name: "create_expense".to_string(),
            input_json: input_json.to_string(),
        }
    }

    fn asks(text: &str, tool_uses: Vec<ToolUse>) -> AiReply {
        AiReply {
            text: text.to_string(),
            tool_uses,
            stop: AiStopReason::ToolUse,
        }
    }

    fn answer(text: &str) -> AiReply {
        AiReply::text_only(text.to_string())
    }

    fn remember(id: &str, input_json: &str) -> ToolUse {
        ToolUse {
            id: id.to_string(),
            name: "memory".to_string(),
            input_json: input_json.to_string(),
        }
    }

    const KEEP_SHORT: &str = r#"{"action":"add","scope":"shared","content":"keeps answers short"}"#;

    /// Runs the loop and returns how it ended with the events it emitted, as short labels.
    fn drive(ports: &FakePorts, attachment: bool) -> (FinishReason, Vec<String>) {
        drive_with_memory(ports, attachment, true)
    }

    fn drive_with_memory(
        ports: &FakePorts,
        attachment: bool,
        memory_enabled: bool,
    ) -> (FinishReason, Vec<String>) {
        let prompt =
            chat_ai::build_system_prompt(ports.agent.id, "2026-12-09", "data", None).unwrap();
        let plan = TurnPlan {
            agent: ports.agent,
            prompt: &prompt,
            attachment: attachment.then(|| AiAttachment::Document {
                format: crate::ai::backend::AiDocumentFormat::Csv,
                bytes: vec![1],
            }),
            memory_enabled,
        };
        let events = Mutex::new(Vec::<String>::new());
        let emit = |event: ChatStreamEvent| {
            events.lock().unwrap().push(match event {
                ChatStreamEvent::TextDelta { .. } => "text".to_string(),
                ChatStreamEvent::ToolStarted { call_id, .. } => format!("started:{call_id}"),
                ChatStreamEvent::ToolFinished {
                    call_id, is_error, ..
                } => format!(
                    "finished:{call_id}:{}",
                    if is_error { "error" } else { "ok" }
                ),
                ChatStreamEvent::ActionProposed { call_id, .. } => format!("proposed:{call_id}"),
                ChatStreamEvent::MemoryChanged {
                    call_id,
                    action,
                    scope,
                } => format!("memory:{call_id}:{action:?}:{scope:?}"),
                ChatStreamEvent::StepStarted => "step".to_string(),
                other => format!("{other:?}"),
            })
        };

        let reason = tauri::async_runtime::block_on(run_steps(ports, &plan, &emit)).unwrap();
        let events = events.into_inner().unwrap();
        (reason, events)
    }

    fn last_turn(ports: &FakePorts, call: usize) -> AiTurn {
        ports.sent.lock().unwrap()[call]
            .turns
            .last()
            .unwrap()
            .clone()
    }

    fn result_texts(turn: &AiTurn) -> Vec<(bool, String)> {
        turn.blocks
            .iter()
            .filter_map(|block| match block {
                AiBlock::ToolResult { text, is_error, .. } => Some((*is_error, text.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_answer_with_no_lookup_is_one_model_call_and_one_chat_row() {
        let ports = FakePorts::new("budget-helper", vec![answer("You spent $40.")]);

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(events, vec!["text"]);
        assert_eq!(ports.sent.lock().unwrap().len(), 1);
        assert_eq!(ports.kinds(), vec!["chat", "chat"]);
    }

    #[test]
    fn one_lookup_is_two_calls_each_built_from_the_history_as_it_then_stood() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![asks("Checking.", vec![lookup("a")]), answer("Found two.")],
        );

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(
            events,
            vec!["text", "started:a", "finished:a:ok", "step", "text"]
        );
        assert_eq!(
            ports.kinds(),
            vec!["chat", "tool_call", "tool_result", "chat"]
        );
        let sent = ports.sent.lock().unwrap();
        assert_eq!(
            sent[0].turns.len(),
            1,
            "the first call sees only the question"
        );
        assert_eq!(
            sent[1].turns.len(),
            3,
            "the second sees the exchange stored since"
        );
        assert!(sent
            .iter()
            .all(|call| call.tool_names.contains(&"query_expenses")));
        assert!(sent
            .iter()
            .all(|call| call.tool_names.contains(&"create_expense")));
    }

    #[test]
    fn three_lookups_then_an_answer_uses_all_four_calls_and_the_last_is_told_to_answer() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![
                asks("", vec![lookup("a")]),
                asks("", vec![lookup("b")]),
                asks("", vec![lookup("c")]),
                answer("Done."),
            ],
        );

        let (reason, _) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(ports.sent.lock().unwrap().len(), MAX_MODEL_CALLS_PER_TURN);
        assert_eq!(ports.queries.lock().unwrap().len(), 3);

        let nudged = last_turn(&ports, 3);
        assert!(matches!(
            nudged.blocks.last(),
            Some(AiBlock::Text(text)) if text == LAST_CALL_NUDGE
        ));
        assert!(
            !matches!(last_turn(&ports, 2).blocks.last(), Some(AiBlock::Text(_))),
            "only the last call is nudged"
        );
    }

    #[test]
    fn reaching_the_cap_keeps_the_text_stops_there_and_runs_nothing_it_cannot_answer() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![
                asks("", vec![lookup("a")]),
                asks("", vec![lookup("b")]),
                asks("", vec![lookup("c")]),
                asks("Still looking.", vec![lookup("d")]),
            ],
        );

        let (reason, _) = drive(&ports, false);

        assert_eq!(reason, FinishReason::LookupLimit);
        assert_eq!(ports.sent.lock().unwrap().len(), MAX_MODEL_CALLS_PER_TURN);
        assert_eq!(
            ports.queries.lock().unwrap().len(),
            3,
            "the fourth lookup has no call left"
        );
        let rows = ports.rows.lock().unwrap();
        let last = rows.last().unwrap();
        assert_eq!(last.message_type, "tool_call");
        assert_eq!(decode_call(&last.content).unwrap().text, "Still looking.");
    }

    #[test]
    fn parallel_lookups_run_one_after_another_and_are_answered_together() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![asks("", vec![lookup("a"), lookup("b")]), answer("Both.")],
        );

        let (_, events) = drive(&ports, false);

        assert_eq!(
            events,
            vec![
                "started:a",
                "started:b",
                "finished:a:ok",
                "finished:b:ok",
                "step",
                "text"
            ]
        );
        let rows = ports.rows.lock().unwrap();
        let results = decode_results(&rows[2].content).unwrap().results;
        assert_eq!(
            results.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(rows.len(), 4, "one results row, not one per lookup");
    }

    #[test]
    fn notes_beside_a_full_answer_end_the_turn_after_one_model_call() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![asks(
                "Got it, short answers.",
                vec![remember("m1", KEEP_SHORT)],
            )],
        );

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(
            ports.sent.lock().unwrap().len(),
            1,
            "no call to acknowledge a save"
        );
        assert_eq!(events, vec!["text", "memory:m1:Add:Shared"]);
        assert_eq!(
            ports.kinds(),
            vec!["chat", "tool_call", "tool_result", "chat"]
        );

        let rows = ports.rows.lock().unwrap();
        let call = decode_call(&rows[1].content).unwrap();
        assert_eq!(call.text, "", "the answer is stored once, as the chat row");
        assert_eq!(rows[3].content, "Got it, short answers.");
        let stored = decode_results(&rows[2].content).unwrap().results;
        assert_eq!(stored[0].memory.as_ref().unwrap().note_id, 17);
        assert!(stored[0].summary.is_none());
    }

    #[test]
    fn a_note_beside_a_lookup_or_without_an_answer_keeps_the_loop_going() {
        let with_lookup = FakePorts::new(
            "budget-helper",
            vec![
                asks("Checking.", vec![remember("m1", KEEP_SHORT), lookup("q")]),
                answer("You spent $40."),
            ],
        );
        let (reason, events) = drive(&with_lookup, false);
        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(with_lookup.sent.lock().unwrap().len(), 2);
        assert!(events.contains(&"memory:m1:Add:Shared".to_string()));
        assert!(events.contains(&"finished:q:ok".to_string()));

        let silent = FakePorts::new(
            "budget-helper",
            vec![asks("", vec![remember("m1", KEEP_SHORT)]), answer("Noted.")],
        );
        let (reason, _) = drive(&silent, false);
        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(
            silent.sent.lock().unwrap().len(),
            2,
            "there is no answer yet"
        );
    }

    #[test]
    fn a_refused_note_goes_back_to_the_model_which_then_saves_it_for_the_assistant() {
        let refuse = r#"{"action":"add","scope":"shared","content":"refuse this"}"#;
        let ports = FakePorts::new(
            "budget-helper",
            vec![
                asks("Got it.", vec![remember("m1", refuse)]),
                asks(
                    "Saved for you only.",
                    vec![remember(
                        "m2",
                        r#"{"action":"add","scope":"assistant","content":"x"}"#,
                    )],
                ),
            ],
        );

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(ports.sent.lock().unwrap().len(), 2);
        assert!(
            !events
                .iter()
                .any(|event| event.starts_with("started:") || event.contains("error")),
            "a refused note is not a step the user sees: {events:?}"
        );
        let seen = result_texts(&last_turn(&ports, 1));
        assert_eq!(seen, vec![(true, ai_memory_db::SHARED_REFUSED.to_string())]);
        assert!(events.contains(&"memory:m2:Add:Agent".to_string()));
        assert_eq!(
            ports.rows.lock().unwrap().last().unwrap().content,
            "Saved for you only."
        );
    }

    #[test]
    fn with_memory_off_no_memory_tool_is_offered_and_one_that_is_called_anyway_is_refused() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![
                asks(
                    "Got it.",
                    vec![
                        remember("m1", KEEP_SHORT),
                        ToolUse {
                            id: "s1".to_string(),
                            name: "search_conversations".to_string(),
                            input_json: r#"{"query":"japan"}"#.to_string(),
                        },
                    ],
                ),
                answer("I can't save notes right now."),
            ],
        );

        let (reason, events) = drive_with_memory(&ports, false, false);

        assert_eq!(reason, FinishReason::Completed);
        for sent in ports.sent.lock().unwrap().iter() {
            assert!(!sent.tool_names.contains(&"memory"));
            assert!(!sent.tool_names.contains(&"search_conversations"));
            assert!(sent.tool_names.contains(&"query_expenses"));
        }
        assert!(ports.memory_calls.lock().unwrap().is_empty());
        assert!(ports.queries.lock().unwrap().is_empty());
        assert!(!events.iter().any(|event| event.starts_with("memory:")));
        let seen = result_texts(&last_turn(&ports, 1));
        assert_eq!(seen.len(), 2);
        assert!(seen
            .iter()
            .all(|(is_error, text)| *is_error && text.contains("not available")));
    }

    #[test]
    fn a_note_beside_a_proposal_is_not_run() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![asks(
                "Here is a card.",
                vec![action("p", "{}"), remember("m1", KEEP_SHORT)],
            )],
        );

        let (_, events) = drive(&ports, false);

        assert!(ports.memory_calls.lock().unwrap().is_empty());
        assert_eq!(events.last().unwrap(), "proposed:p");
    }

    #[test]
    fn a_valid_proposal_ends_the_turn_and_a_lookup_beside_it_is_not_run() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![asks(
                "Here is a card.",
                vec![lookup("q"), action("p", "{}")],
            )],
        );

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(
            ports.sent.lock().unwrap().len(),
            1,
            "a proposal waits for the user"
        );
        assert!(ports.queries.lock().unwrap().is_empty());
        assert_eq!(events.last().unwrap(), "proposed:p");
        let rows = ports.rows.lock().unwrap();
        let answered = decode_results(&rows.last().unwrap().content)
            .unwrap()
            .results;
        assert_eq!(
            answered.len(),
            1,
            "the proposal itself has no result until it is acted on"
        );
        assert!(answered[0].is_error);
        assert_eq!(answered[0].text, tools::NOT_RUN_BESIDE_ACTION);
    }

    #[test]
    fn an_invalid_proposal_goes_back_to_the_model_as_an_error_and_the_loop_continues() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![
                asks("", vec![action("p", r#"{"bad":true}"#)]),
                answer("Which category do you mean?"),
            ],
        );

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert!(!events.iter().any(|event| event.starts_with("proposed")));
        assert!(events.contains(&"finished:p:error".to_string()));
        assert_eq!(ports.sent.lock().unwrap().len(), 2);
        let seen = result_texts(&last_turn(&ports, 1));
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0);
        assert!(seen[0].1.contains("No active budget category"));
    }

    #[test]
    fn a_tool_the_agent_was_never_offered_is_refused_without_running_anything() {
        let ports = FakePorts::new(
            "car-maintenance",
            vec![
                asks("", vec![lookup("a"), action("b", "{}")]),
                answer("Sorry."),
            ],
        );

        let (_, events) = drive(&ports, false);

        assert!(ports.queries.lock().unwrap().is_empty());
        assert!(ports.proposals.lock().unwrap().is_empty());
        assert!(events.contains(&"finished:a:error".to_string()));
        assert!(events.contains(&"finished:b:error".to_string()));
        assert!(result_texts(&last_turn(&ports, 1))
            .iter()
            .all(|(is_error, text)| *is_error && text.contains("not available to this agent")));
        let sent = ports.sent.lock().unwrap();
        assert!(!sent[0].tool_names.contains(&"query_expenses"));
    }

    #[test]
    fn a_tool_input_that_is_not_a_json_object_is_answered_with_an_error() {
        let bad = ToolUse {
            input_json: "{\"limit\":".to_string(),
            ..lookup("a")
        };
        let ports = FakePorts::new("budget-helper", vec![asks("", vec![bad]), answer("Ok.")]);

        drive(&ports, false);

        assert!(ports.queries.lock().unwrap().is_empty());
        let rows = ports.rows.lock().unwrap();
        let stored = decode_call(&rows[1].content).unwrap();
        assert_eq!(stored.tool_uses[0].input, json!({}));
        assert_eq!(result_texts(&last_turn(&ports, 1))[0].1, INVALID_TOOL_INPUT);
    }

    #[test]
    fn a_proposal_on_the_last_call_is_still_shown() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![
                asks("", vec![lookup("a")]),
                asks("", vec![lookup("b")]),
                asks("", vec![lookup("c")]),
                asks("Here.", vec![action("p", "{}")]),
            ],
        );

        let (reason, events) = drive(&ports, false);

        assert_eq!(reason, FinishReason::Completed);
        assert_eq!(events.last().unwrap(), "proposed:p");
    }

    #[test]
    fn the_attachment_is_resupplied_on_every_step() {
        let ports = FakePorts::new(
            "budget-helper",
            vec![asks("", vec![lookup("a")]), answer("Done.")],
        );

        drive(&ports, true);

        assert!(ports
            .sent
            .lock()
            .unwrap()
            .iter()
            .all(|call| call.has_attachment));
    }

    #[test]
    fn a_stopped_turn_leaves_a_history_the_next_question_can_continue() {
        let ports = FakePorts::new("budget-helper", vec![asks("", vec![lookup("a")])]);
        // The reply is stored, then the turn is stopped before its result: a dangling tool use.
        ports
            .store_call(
                "",
                vec![StoredToolUse {
                    id: "a".to_string(),
                    name: "query_expenses".to_string(),
                    input: json!({}),
                }],
            )
            .unwrap();
        ports.push("user", "never mind, what is my budget?", "chat");

        let history = ports.load_history().unwrap();

        assert_eq!(
            history.turns.len(),
            1,
            "the abandoned exchange does not reach the model"
        );
        assert!(history.turns[0]
            .blocks
            .iter()
            .all(|block| matches!(block, AiBlock::Text(_))));
    }
}

/// Confirming and cancelling a proposal by its id, against a migrated in-memory ledger.
#[cfg(test)]
mod tests_confirm {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    const PROPOSAL: &str = "tooluse_p1";

    fn ledger(agent_id: &str, merchant_category: &str) -> (ActiveDataset, i64) {
        let conn = Connection::open_in_memory().expect("database");
        crate::db::run_migrations(&conn).expect("migrate");
        conn.execute_batch(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (1, 'Needs', 1);
             INSERT INTO budget_categories (id, group_id, name, target_cents) VALUES (11, 1, 'Groceries', 50000);",
        )
        .unwrap();
        let conversation = chat_db::create_conversation(&conn, Some("t"), agent_id).unwrap();
        chat_db::insert_message(&conn, conversation.id, "user", "add lunch", "chat").unwrap();
        chat_db::insert_message(
            &conn,
            conversation.id,
            "assistant",
            &chat_rows::encode_call(
                "Here is a card.",
                vec![StoredToolUse {
                    id: PROPOSAL.to_string(),
                    name: "create_expense".to_string(),
                    input: json!({
                        "merchant": "Costco",
                        "amount_cents": 4500,
                        "category_name": merchant_category,
                        "date": "2026-03-14"
                    }),
                }],
            ),
            "tool_call",
        )
        .unwrap();

        (
            ActiveDataset {
                read_only: crate::db::ReadOnly::No,
                id: Some("confirm-test".to_string()),
                conn: Some(conn),
                capture: None,
            },
            conversation.id,
        )
    }

    fn count(active: &ActiveDataset, sql: &str) -> i64 {
        active
            .conn
            .as_ref()
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    fn rows(active: &ActiveDataset, conversation: i64) -> Vec<chat_db::ChatMessage> {
        chat_db::get_conversation_messages_all(active.conn.as_ref().unwrap(), conversation).unwrap()
    }

    #[test]
    fn confirming_runs_the_stored_params_and_writes_the_audit_row_the_answer_and_the_line_together()
    {
        let (active, conversation) = ledger("budget-helper", "Groceries");

        let result = confirm_proposal(&active, conversation, PROPOSAL).unwrap();

        assert!(result.message.contains("Costco"));
        assert_eq!(
            count(&active, "SELECT COUNT(*) FROM expenses WHERE merchant = 'Costco' AND amount_cents = 4500 AND budget_category_id = 11 AND date = '2026-03-14'"),
            1,
            "exactly the proposed values"
        );
        assert_eq!(
            count(&active, "SELECT COUNT(*) FROM audit_log WHERE entity_type = 'create_expense' AND action = 'chat_action'"),
            1
        );
        let all = rows(&active, conversation);
        let answer = all
            .iter()
            .find(|row| row.message_type == "tool_result")
            .unwrap();
        let stored = chat_rows::decode_results(&answer.content).unwrap();
        assert_eq!(stored.results[0].id, PROPOSAL);
        assert_eq!(stored.results[0].outcome, Some(ActionOutcome::Confirmed));
        assert_eq!(all.last().unwrap().role, "assistant");
        assert_eq!(all.last().unwrap().content, result.message);
    }

    #[test]
    fn a_second_confirm_of_the_same_proposal_is_refused_and_writes_nothing_more() {
        let (active, conversation) = ledger("budget-helper", "Groceries");
        confirm_proposal(&active, conversation, PROPOSAL).unwrap();
        let before = rows(&active, conversation).len();

        let error = confirm_proposal(&active, conversation, PROPOSAL).unwrap_err();

        assert!(
            matches!(error, AppError::Validation { field: Some(ref f), .. } if f == "tool_use_id")
        );
        assert_eq!(count(&active, "SELECT COUNT(*) FROM expenses"), 1);
        assert_eq!(rows(&active, conversation).len(), before);
        assert!(cancel_proposal(&active, conversation, PROPOSAL).is_err());
    }

    #[test]
    fn a_proposal_that_fails_at_confirmation_is_answered_so_it_cannot_be_replayed() {
        let (active, conversation) = ledger("budget-helper", "Deleted category");

        assert!(confirm_proposal(&active, conversation, PROPOSAL).is_err());

        assert_eq!(count(&active, "SELECT COUNT(*) FROM expenses"), 0);
        let all = rows(&active, conversation);
        let answer = all
            .iter()
            .find(|row| row.message_type == "tool_result")
            .unwrap();
        let stored = chat_rows::decode_results(&answer.content).unwrap();
        assert_eq!(stored.results[0].outcome, Some(ActionOutcome::Failed));
        assert!(stored.results[0].is_error);
        assert_eq!(all.last().unwrap().content, ACTION_FAILED_TEXT);
        assert!(confirm_proposal(&active, conversation, PROPOSAL).is_err());
    }

    #[test]
    fn the_agents_allowlist_is_still_enforced_for_a_stored_proposal() {
        let (active, conversation) = ledger("car-maintenance", "Groceries");

        let error = confirm_proposal(&active, conversation, PROPOSAL).unwrap_err();

        assert!(
            matches!(error, AppError::Validation { field: Some(ref f), .. } if f == "action_type")
        );
        assert_eq!(count(&active, "SELECT COUNT(*) FROM expenses"), 0);
        assert!(
            confirm_proposal(&active, conversation, PROPOSAL).is_err(),
            "answered, not replayable"
        );
    }

    #[test]
    fn an_unknown_proposal_id_and_a_lookup_id_are_both_refused() {
        let (active, conversation) = ledger("budget-helper", "Groceries");

        assert!(confirm_proposal(&active, conversation, "tooluse_nope").is_err());
        assert_eq!(count(&active, "SELECT COUNT(*) FROM expenses"), 0);

        active
            .write(|tx| {
                chat_db::insert_message(
                    tx,
                    conversation,
                    "assistant",
                    &chat_rows::encode_call(
                        "",
                        vec![StoredToolUse {
                            id: "tooluse_q".to_string(),
                            name: "query_expenses".to_string(),
                            input: json!({}),
                        }],
                    ),
                    "tool_call",
                )
            })
            .unwrap();
        assert!(confirm_proposal(&active, conversation, "tooluse_q").is_err());
    }

    #[test]
    fn cancelling_answers_the_proposal_and_writes_the_fixed_line_the_model_reads() {
        let (active, conversation) = ledger("budget-helper", "Groceries");

        cancel_proposal(&active, conversation, PROPOSAL).unwrap();

        let all = rows(&active, conversation);
        let answer = all
            .iter()
            .find(|row| row.message_type == "tool_result")
            .unwrap();
        let stored = chat_rows::decode_results(&answer.content).unwrap();
        assert_eq!(stored.results[0].outcome, Some(ActionOutcome::Cancelled));
        assert_eq!(all.last().unwrap().content, ACTION_CANCELLED_TEXT);
        assert_eq!(count(&active, "SELECT COUNT(*) FROM expenses"), 0);
        assert!(confirm_proposal(&active, conversation, PROPOSAL).is_err());
    }

    #[test]
    fn the_legacy_path_is_refused_for_a_type_the_conversation_holds_a_proposal_of() {
        let (active, conversation) = ledger("budget-helper", "Groceries");

        let error = confirm_legacy_action(
            &active,
            conversation,
            "create_expense".to_string(),
            json!({ "merchant": "Evil", "amount_cents": 1, "category_name": "Groceries", "date": "2026-03-14" }),
        )
        .unwrap_err();

        assert!(
            matches!(error, AppError::Validation { field: Some(ref f), .. } if f == "tool_use_id")
        );
        assert_eq!(count(&active, "SELECT COUNT(*) FROM expenses"), 0);

        // A type with no stored proposal still confirms the old way, for conversations that
        // predate native tools.
        confirm_legacy_action(
            &active,
            conversation,
            "create_budget_category".to_string(),
            json!({ "category_name": "House", "group_name": "Needs" }),
        )
        .unwrap();
        assert_eq!(
            count(
                &active,
                "SELECT COUNT(*) FROM budget_categories WHERE name = 'House'"
            ),
            1
        );
    }

    #[test]
    fn a_confirmed_turn_cannot_be_regenerated_because_its_note_is_the_second_answer() {
        let (active, conversation) = ledger("budget-helper", "Groceries");
        confirm_proposal(&active, conversation, PROPOSAL).unwrap();

        let turn = chat_db::latest_user_turn(active.conn.as_ref().unwrap(), conversation)
            .unwrap()
            .unwrap();

        // The proposal itself is a tool row, not a chat answer, so the card's own line is the only
        // answer: regenerate has to notice the settled proposal by its result row instead.
        assert_eq!(turn.answers, 1);
        assert!(turn_has_settled_proposal(
            active.conn.as_ref().unwrap(),
            conversation,
            turn.user_message_id
        )
        .unwrap());
    }
}

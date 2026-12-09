use aws_sdk_bedrockruntime::types::ConversationRole;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::State;
use tracing::{error, info};

use crate::ai::agents::{self, AgentKind};
use crate::ai::attachment as chat_attachment;
use crate::ai::backend::{AiAttachment, AiTurn};
use crate::ai::chat as chat_ai;
use crate::ai::chat_stream::{
    ChatRun, ChatRuns, ChatStreamEvent, EventSink, FinishReason, ToolSummary, VisibleText,
};
use crate::ai::context;
use crate::ai::{clone_provider, AiProvider, AiState};
use crate::commands::car_module_gate;
use crate::commands::home;
use crate::db::account as account_db;
use crate::db::asset as asset_db;
use crate::db::audit as audit_db;
use crate::db::budget as budget_db;
use crate::db::chat as chat_db;
use crate::db::expense as expense_db;
use crate::db::household_ai as household_ai_db;
use crate::db::maintenance as maintenance_db;
use crate::db::{DbState, WriteTx};
use crate::error::AppError;
use crate::models::{CreateAccountInput, CreateBudgetCategory, CreateExpenseInput};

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

// Filtering internal tool messages out of the history can leave two user turns adjacent, and
// Bedrock rejects any history that repeats a role or opens with the assistant. Same-role runs
// are merged instead of dropped so no user turn is lost.
fn alternating_turns(db_messages: &[chat_db::ChatMessage]) -> Vec<(ConversationRole, String)> {
    let mut turns: Vec<(ConversationRole, String)> = Vec::new();

    for msg in db_messages {
        let role = match msg.role.as_str() {
            "user" => ConversationRole::User,
            "assistant" => ConversationRole::Assistant,
            _ => continue,
        };
        match turns.last_mut() {
            Some((last_role, content)) if *last_role == role => {
                content.push_str("\n\n");
                content.push_str(&msg.content);
            }
            _ => turns.push((role, msg.content.clone())),
        }
    }

    if turns
        .first()
        .is_some_and(|(role, _)| *role == ConversationRole::Assistant)
    {
        turns.remove(0);
    }

    // A trailing assistant turn means the previous turn never got its answer back.
    if turns
        .last()
        .is_some_and(|(role, _)| *role == ConversationRole::Assistant)
    {
        turns.pop();
    }

    turns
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

/// The newest turns that fit the turn and byte limits, always starting on a user turn.
///
/// The newest turn is never dropped, so a single message over the byte budget is still sent and
/// left to the server's own ceiling rather than silently vanishing from the question.
fn cap_history(
    mut turns: Vec<(ConversationRole, String)>,
) -> (Vec<(ConversationRole, String)>, bool) {
    let mut dropped = 0;

    if turns.len() > MAX_CHAT_HISTORY_TURNS {
        let excess = turns.len() - MAX_CHAT_HISTORY_TURNS;
        dropped = excess.div_ceil(HISTORY_DROP_STEP) * HISTORY_DROP_STEP;
    }

    let bytes_from = |from: usize| -> usize {
        turns[from..]
            .iter()
            .map(|(_, content)| content.len())
            .sum::<usize>()
    };
    while dropped + 1 < turns.len() && bytes_from(dropped) > MAX_CHAT_HISTORY_BYTES {
        dropped += HISTORY_DROP_STEP;
    }

    // Never past the newest turn, and never onto an assistant turn, which Bedrock refuses as the
    // first message. Alternation makes the second loop a one-step correction at most.
    dropped = dropped.min(turns.len().saturating_sub(1));
    while dropped + 1 < turns.len() && turns[dropped].0 != ConversationRole::User {
        dropped += 1;
    }

    turns.drain(..dropped);
    (turns, dropped > 0)
}

fn build_history_turns(db_state: &State<DbState>, conv_id: i64) -> Result<ChatHistory, AppError> {
    let active = db_state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
    let db_messages = chat_db::get_conversation_messages_for_ai(conn, conv_id)?;

    let (turns, trimmed) = cap_history(alternating_turns(&db_messages));
    Ok(ChatHistory {
        turns: turns
            .into_iter()
            .map(|(role, content)| chat_ai::build_turn(role, &content))
            .collect(),
        trimmed,
    })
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
    // deleting the note would let the model propose it again.
    if turn.answers > 1 {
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
            result?;
            emit(ChatStreamEvent::Finished {
                reason: FinishReason::Completed,
            });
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

async fn run_model_loop(
    db_state: State<'_, DbState>,
    agent_id: &str,
    conv_id: i64,
    inputs: TurnInputs,
    emit: EventSink<'_>,
) -> Result<(), AppError> {
    let TurnInputs { byo, attachment } = inputs;

    // Build context and system prompt
    let spec = agents::spec(agent_id)?;
    let context = build_context(&db_state, agent_id)?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let household = household_prompt_facts(&db_state)?;
    let prompt = chat_ai::build_system_prompt(agent_id, &today, &context, household.as_ref())?;

    // Load conversation history (includes user message just inserted above)
    let history = build_history_turns(&db_state, conv_id)?;

    // First LLM call. Routed through the port on its own, so the second
    // (post-tool-call) invocation below re-evaluates precedence independently and
    // may legitimately resolve to a different provider (AD-9).
    let first_response = chat_ai::stream_chat_response(
        byo.as_ref(),
        emit,
        chat_ai::ChatInvocation {
            turns: history.turns,
            system: prompt.blocks(history.trimmed),
            attachment: attachment.clone(),
        },
    )
    .await
    .map_err(|e| {
        error!("Chat AI error: {}", e);
        e
    })?;

    // Check for tool call. The allowlist decision is made inside `parse_model_block`, so this
    // site never sees a tool the agent is not entitled to run.
    let final_response =
        if let Some(block) = chat_ai::parse_model_block(&first_response, spec.tools) {
            // Save tool-call assistant message. Before executing, deliberately: the history has to
            // show what the model asked for even when running it then fails.
            {
                let active = db_state.0.lock().map_err(|e| AppError::Database {
                    message: e.to_string(),
                })?;
                active.write(|tx| {
                    chat_db::insert_message(tx, conv_id, "assistant", &first_response, "tool_call")
                })?;
            }

            let tool_result = match block {
                chat_ai::ModelBlock::Tool(tool_call) => {
                    info!("Tool call detected: {}", tool_call.tool);
                    let call_id = "call_1".to_string();
                    emit(ChatStreamEvent::ToolStarted {
                        call_id: call_id.clone(),
                        tool: tool_call.tool.clone(),
                    });
                    let (result, summary) = execute_tool_call(&db_state, &tool_call)?;
                    emit(ChatStreamEvent::ToolFinished {
                        call_id,
                        tool: tool_call.tool,
                        summary,
                    });
                    result
                }
                // The tool NAME only. Its params are model-authored text derived from user data and
                // must not reach a log (AD-11).
                chat_ai::ModelBlock::ToolNotAllowed(tool) => {
                    info!("Tool call refused, not in this agent's allowlist: {}", tool);
                    chat_ai::tool_not_allowed_result(&tool)
                }
            };

            // Save tool-result user message
            {
                let active = db_state.0.lock().map_err(|e| AppError::Database {
                    message: e.to_string(),
                })?;
                active.write(|tx| {
                    chat_db::insert_message(tx, conv_id, "user", &tool_result, "tool_result")
                })?;
            }

            // Reload full history (now includes tool-call and tool-result saved above)
            let history2 = build_history_turns(&db_state, conv_id)?;

            emit(ChatStreamEvent::StepStarted);

            // A second, fully independent routing decision: quota may have changed
            // between the two Bedrock invocations of this one visible turn.
            chat_ai::stream_chat_response(
                byo.as_ref(),
                emit,
                chat_ai::ChatInvocation {
                    turns: history2.turns,
                    system: prompt.blocks(history2.trimmed),
                    attachment,
                },
            )
            .await
            .map_err(|e| {
                error!("Chat AI error (tool follow-up): {}", e);
                e
            })?
        } else {
            first_response
        };

    // Strip any residual tool_call blocks from final response (1-round limit)
    let final_response = regex::Regex::new(r"```tool_call\s*\n[\s\S]*?```")
        .map(|re| re.replace_all(&final_response, "").trim().to_string())
        .unwrap_or(final_response);

    // Save final AI response
    {
        let active = db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        active.write(|tx| {
            chat_db::insert_message(tx, conv_id, "assistant", &final_response, "chat")
        })?;
    }

    Ok(())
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

// The model quotes integers about as often as it emits them bare.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum LooseInt {
    Int(i64),
    Text(String),
}

impl LooseInt {
    fn value(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Text(s) => s.trim().parse().ok(),
        }
    }
}

// `category_id` is captured only to reject it: a numeric id echoed back by the model can be
// guessed or carried over from an earlier turn, so names are the only category reference.
#[derive(Debug, Clone, Default, Deserialize)]
struct AiExpenseQuery {
    date_from: Option<String>,
    date_to: Option<String>,
    merchant: Option<String>,
    category_name: Option<serde_json::Value>,
    category_id: Option<serde_json::Value>,
    limit: Option<LooseInt>,
    sort: Option<String>,
}

fn invalid_category_name(message: impl Into<String>) -> AppError {
    AppError::Validation {
        message: message.into(),
        field: Some("category_name".to_string()),
    }
}

fn invalid_group_name(message: impl Into<String>) -> AppError {
    AppError::Validation {
        message: message.into(),
        field: Some("group_name".to_string()),
    }
}

/// The placeholder a category gets when the user never named a target, matching the
/// statement-import flow's own placeholder. `create_budget_category` rejects zero, so the
/// default cannot be 0 and the user edits it in the budget screen afterwards.
const DEFAULT_CATEGORY_TARGET_CENTS: i64 = 100;

fn required_name(params: &serde_json::Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(|value| value.as_str())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// The group a new category is filed under. Never auto-created: a group is a structural
/// choice the user owns, and inventing one silently reshapes their budget.
fn resolve_action_group_id(
    conn: &rusqlite::Connection,
    params: &serde_json::Value,
) -> Result<i64, AppError> {
    let name = required_name(params, "group_name").ok_or_else(|| {
        invalid_group_name("group_name is required — ask which budget group to use")
    })?;

    match budget_db::resolve_group_id_by_name(conn, &name)? {
        budget_db::GroupNameMatch::Unique(id) => Ok(id),
        budget_db::GroupNameMatch::Missing => Err(invalid_group_name(format!(
            "No budget group named \"{}\" — ask the user which existing group to use",
            name
        ))),
        budget_db::GroupNameMatch::Ambiguous => Err(invalid_group_name(format!(
            "More than one budget group is named \"{}\" — ask for a more specific group",
            name
        ))),
    }
}

/// Target in cents, defaulting to the placeholder when the model omitted it.
///
/// An explicitly supplied non-positive or non-integer target is refused rather than
/// silently replaced by the default: the user saw that figure on the confirmation card.
fn action_target_cents(params: &serde_json::Value) -> Result<i64, AppError> {
    let invalid = || AppError::Validation {
        message: "target_cents must be a whole number of cents greater than 0".to_string(),
        field: Some("target_cents".to_string()),
    };

    match params.get("target_cents") {
        None | Some(serde_json::Value::Null) => Ok(DEFAULT_CATEGORY_TARGET_CENTS),
        Some(value) => {
            let cents = match value {
                serde_json::Value::Number(number) => number.as_i64().ok_or_else(invalid)?,
                serde_json::Value::String(text) => text.trim().parse().map_err(|_| invalid())?,
                _ => return Err(invalid()),
            };
            if cents <= 0 {
                return Err(invalid());
            }
            Ok(cents)
        }
    }
}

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
    let name = required_name(params, "category_name")
        .ok_or_else(|| invalid_category_name("category_name is required"))?;

    // Resolved before the group so a repeat confirm is a no-op even when the model dropped or
    // changed the group name on the second card.
    match budget_db::resolve_active_category_id_by_name(conn, &name)? {
        budget_db::CategoryNameMatch::Unique(_) => {
            return Ok(format!("\"{}\" already exists in your budget.", name));
        }
        budget_db::CategoryNameMatch::Ambiguous => {
            return Err(invalid_category_name(format!(
                "More than one budget category is already named \"{}\"",
                name
            )));
        }
        budget_db::CategoryNameMatch::Missing => {}
    }

    let group_id = resolve_action_group_id(conn, params)?;
    let target_cents = action_target_cents(params)?;

    let category = budget_db::create_budget_category(
        conn,
        &CreateBudgetCategory {
            group_id,
            name,
            target_cents,
        },
    )?;

    Ok(format!(
        "Done. Category \"{}\" added with a ${:.2} target.",
        category.name,
        category.target_cents as f64 / 100.0
    ))
}

fn expense_filters_from_params(
    params: &serde_json::Value,
) -> Result<expense_db::ExpenseSearchFilters, AppError> {
    let query: AiExpenseQuery =
        serde_json::from_value(params.clone()).map_err(|e| AppError::Validation {
            message: format!("query_expenses params are not valid: {}", e),
            field: None,
        })?;

    let category_name = match query.category_name {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(name)) => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(invalid_category_name(
                    "category_name must not be blank; omit it to search every category",
                ));
            }
            Some(trimmed.to_string())
        }
        Some(_) => {
            return Err(invalid_category_name(
                "category_name must be the category's name as text",
            ))
        }
    };

    let has_category_id = query.category_id.is_some_and(|value| !value.is_null());
    if has_category_id && category_name.is_none() {
        return Err(invalid_category_name(
            "query_expenses has no category_id parameter; pass the category's name as category_name",
        ));
    }

    Ok(expense_db::ExpenseSearchFilters {
        date_from: query.date_from,
        date_to: query.date_to,
        merchant: query.merchant,
        category_id: None,
        category_name,
        limit: query.limit.and_then(|limit| limit.value()),
        sort: query.sort,
    })
}

fn resolve_action_category_id(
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
    let budget_category_id = resolve_action_category_id(conn, params)?;
    let input = CreateExpenseInput {
        merchant: params["merchant"].as_str().unwrap_or("").to_string(),
        amount_cents: params["amount_cents"].as_i64().unwrap_or(0),
        budget_category_id,
        date: params["date"].as_str().unwrap_or("").to_string(),
        account_id: None,
    };
    let expense = expense_db::insert_expense(conn, &input)?;
    Ok(format!(
        "Done. ${:.2} expense added for {}.",
        expense.amount_cents as f64 / 100.0,
        expense.merchant
    ))
}

fn execute_tool_call(
    db_state: &State<DbState>,
    tool_call: &chat_ai::ToolCallRequest,
) -> Result<(String, ToolSummary), AppError> {
    match tool_call.tool.as_str() {
        "query_expenses" => {
            let filters = expense_filters_from_params(&tool_call.params)?;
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
            Ok((chat_ai::format_tool_result(&filters, &results), summary))
        }
        "query_maintenance_status" => {
            let filters = maintenance_db::MaintenanceStatusFilters {
                vehicle_id: tool_call.params.get("vehicle_id").and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                }),
                status_filter: tool_call
                    .params
                    .get("status_filter")
                    .and_then(|v| v.as_str())
                    .map(String::from),
            };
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
            Ok((chat_ai::format_maintenance_status_result(&results), summary))
        }
        "query_maintenance_history" => {
            let vehicle_id = tool_call
                .params
                .get("vehicle_id")
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .ok_or_else(|| AppError::Validation {
                    message: "vehicle_id is required for query_maintenance_history".to_string(),
                    field: Some("vehicle_id".to_string()),
                })?;
            let filters = maintenance_db::MaintenanceHistoryFilters {
                vehicle_id,
                task_type_key: tool_call
                    .params
                    .get("task_type_key")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                limit: tool_call.params.get("limit").and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                }),
            };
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
            Ok((
                chat_ai::format_maintenance_history_result(&results),
                summary,
            ))
        }
        _ => Ok((
            format!("Tool result: Unknown tool '{}'", tool_call.tool),
            ToolSummary {
                applied: serde_json::json!({}),
                row_count: 0,
                truncated: false,
            },
        )),
    }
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
fn stored_tool_step(call: &chat_ai::ToolCallRequest, result: &str) -> Option<StoredToolStep> {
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
    let mut open_call: Option<chat_ai::ToolCallRequest> = None;
    let mut shown = Vec::new();

    for row in rows {
        match (row.message_type.as_str(), row.role.as_str()) {
            ("tool_call", _) => open_call = chat_ai::parse_tool_call(&row.content),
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

#[derive(Serialize)]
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

fn unknown_action(action_type: &str) -> AppError {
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
            let account_id = params["account_id"]
                .as_i64()
                .ok_or_else(|| AppError::Validation {
                    message: "account_id is required".to_string(),
                    field: Some("account_id".to_string()),
                })?;
            let balance_cents =
                params["balance_cents"]
                    .as_i64()
                    .ok_or_else(|| AppError::Validation {
                        message: "balance_cents is required".to_string(),
                        field: Some("balance_cents".to_string()),
                    })?;
            let (_, account) = account_db::update_account_balance(conn, account_id, balance_cents)?;
            Ok(format!(
                "Done. {} balance updated to ${:.2}.",
                account.name,
                account.balance_cents as f64 / 100.0
            ))
        }
        "create_account" => {
            let input = CreateAccountInput {
                name: params["name"].as_str().unwrap_or("").to_string(),
                institution: params["institution"].as_str().unwrap_or("").to_string(),
                account_type: params["account_type"]
                    .as_str()
                    .unwrap_or("chequing")
                    .to_string(),
                currency: params["currency"].as_str().unwrap_or("CAD").to_string(),
            };
            let account = account_db::insert_account(conn, &input)?;
            Ok(format!("Done. Account \"{}\" created.", account.name))
        }
        "update_asset_value" => {
            let asset_id = params["asset_id"]
                .as_i64()
                .ok_or_else(|| AppError::Validation {
                    message: "asset_id is required".to_string(),
                    field: Some("asset_id".to_string()),
                })?;
            let value_cents =
                params["value_cents"]
                    .as_i64()
                    .ok_or_else(|| AppError::Validation {
                        message: "value_cents is required".to_string(),
                        field: Some("value_cents".to_string()),
                    })?;
            let (_, asset) = asset_db::update_asset_value(conn, asset_id, value_cents)?;
            Ok(format!(
                "Done. {} value updated to ${:.2}.",
                asset.name,
                asset.value_cents as f64 / 100.0
            ))
        }
        other => Err(unknown_action(other)),
    }
}

/// Sanity cap on a single confirmed batch. Not a hard product limit — just a guard against a
/// runaway request stalling the UI on one Tauri call; a user with more items than this splits
/// across two confirms.
const MAX_BATCH_ACTIONS: usize = 200;

/// Runs every item in one confirmed `batch_actions` card through the SAME dispatch every
/// single-item card uses, so a batch of expenses, categories, balances, etc. — in any mix —
/// gets identical validation and idempotency to confirming each one individually.
///
/// Best-effort, not all-or-nothing: unlike a homogeneous batch the user reviewed as one fixed
/// list, this batch can mix independent records (expenses, accounts...) where one bad row (an
/// unknown category, say) must not erase the rest that were fine. Every item's own outcome is
/// reported so the model can see exactly what to fix and re-propose only the failures.
fn batch_actions_action(tx: &WriteTx<'_>, params: &serde_json::Value) -> Result<String, AppError> {
    let items = params
        .get("actions")
        .and_then(|v| v.as_array())
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| AppError::Validation {
            message: "actions must be a non-empty array".to_string(),
            field: Some("actions".to_string()),
        })?;

    if items.len() > MAX_BATCH_ACTIONS {
        return Err(AppError::Validation {
            message: format!("A batch may contain at most {} actions", MAX_BATCH_ACTIONS),
            field: Some("actions".to_string()),
        });
    }

    let mut succeeded: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();

    for (index, item) in items.iter().enumerate() {
        let position = index + 1;
        let item_type = item
            .get("action_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");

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

        let item_params = item
            .get("params")
            .cloned()
            .unwrap_or(serde_json::Value::Null);

        // One SAVEPOINT per item, which is what keeps "best effort" honest now that the whole
        // batch is one captured transaction (AD-3): rolling the savepoint back discards the failed
        // item's rows AND the changes capture buffered for them together, so the batch can never
        // ship a message describing a row that was rolled back.
        match tx.savepoint(|conn| run_single_action(conn, item_type, &item_params)) {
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

#[tauri::command(rename_all = "snake_case")]
pub fn execute_chat_action(
    state: State<DbState>,
    action_type: String,
    params: serde_json::Value,
    conversation_id: i64,
) -> Result<ActionResult, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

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
        return match home::confirm_change(&active, &params, conversation_id) {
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

/// Records that the user declined a confirmed action, so the model stops re-proposing it.
///
/// Deliberately narrow: it takes no message text. The inserted line is a fixed server-owned
/// constant, so the webview cannot write arbitrary assistant turns into the conversation the
/// model then reads as its own prior words.
#[tauri::command(rename_all = "snake_case")]
pub fn record_chat_action_cancelled(
    state: State<DbState>,
    conversation_id: i64,
    action_type: String,
) -> Result<(), AppError> {
    if !ACTION_TYPES.contains(&action_type.as_str()) {
        return Err(unknown_action(&action_type));
    }

    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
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

    fn roles(turns: &[(ConversationRole, String)]) -> Vec<ConversationRole> {
        turns.iter().map(|(role, _)| role.clone()).collect()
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

    fn numbered_turns(count: usize, bytes_each: usize) -> Vec<(ConversationRole, String)> {
        (0..count)
            .map(|index| {
                let role = if index % 2 == 0 {
                    ConversationRole::User
                } else {
                    ConversationRole::Assistant
                };
                (role, format!("{index:04}{}", "x".repeat(bytes_each)))
            })
            .collect()
    }

    fn first_index(turns: &[(ConversationRole, String)]) -> usize {
        turns[0].1[..4].parse().unwrap()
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
            assert_eq!(kept[0].0, ConversationRole::User, "{count} turns");
            assert_eq!(kept.last().unwrap().1[..4], format!("{:04}", count - 1));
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
        assert!(kept.iter().map(|(_, text)| text.len()).sum::<usize>() <= MAX_CHAT_HISTORY_BYTES);
        assert_eq!(kept[0].0, ConversationRole::User);
        assert_eq!(kept.last().unwrap().1[..4], *"0019");
    }

    #[test]
    fn one_message_over_the_byte_budget_is_still_sent() {
        let (kept, _) = cap_history(numbered_turns(1, MAX_CHAT_HISTORY_BYTES * 2));

        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, ConversationRole::User);
    }

    #[test]
    fn alternating_turns_merges_a_user_turn_orphaned_by_a_dropped_tool_exchange() {
        let history = [
            chat_row(1, "user", "cloud costs?", "chat"),
            chat_row(4, "user", "vacation expenses?", "chat"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(roles(&turns), vec![ConversationRole::User]);
        assert!(turns[0].1.contains("cloud costs?"));
        assert!(turns[0].1.contains("vacation expenses?"));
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
            vec![
                ConversationRole::User,
                ConversationRole::Assistant,
                ConversationRole::User,
            ]
        );
        assert!(!turns[0].1.contains("leftover answer"));
    }

    #[test]
    fn alternating_turns_drops_a_trailing_assistant_turn() {
        let history = [
            chat_row(1, "user", "vacation expenses?", "chat"),
            chat_row(2, "assistant", "unanswered", "chat"),
        ];

        let turns = alternating_turns(&history);

        assert_eq!(roles(&turns), vec![ConversationRole::User]);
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
            vec![
                ConversationRole::User,
                ConversationRole::Assistant,
                ConversationRole::User,
            ]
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

        assert_eq!(roles(&turns), vec![ConversationRole::User]);
        assert_eq!(turns[0].1, "vacation expenses?");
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

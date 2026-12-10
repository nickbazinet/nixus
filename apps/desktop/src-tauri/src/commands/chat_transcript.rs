//! A conversation as the chat route shows it: messages made of parts, so a reloaded conversation
//! looks the way the live one did.
//!
//! `get_chat_messages` returned text rows with tool steps hung on the answer. Native tools make a
//! message richer than that: text the model wrote between lookups, lookups that failed, a proposal
//! with its card and what became of it, and a note that the answer stopped after several lookups.
//! All of it is rebuilt here from the stored rows, so nothing about how a turn looked has to be
//! stored beside them.
//!
//! A row from before native tools is still read: its text is a plain part (the webview parses a
//! legacy action card out of it, as before), and its tool exchange becomes a step through the
//! `legacy_step` callback the caller provides.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::Value;

use crate::ai::action_preview::ActionPreview;
use crate::ai::chat_rows::{self, ActionOutcome};
use crate::ai::chat_stream::ToolSummary;
use crate::ai::memory::MemoryAction;
use crate::ai::tools;
use crate::db::ai_memory::ScopeKind;
use crate::db::chat::ChatMessage;

/// Where a proposal stands. `Pending` is the only one that can still be confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Pending,
    Confirmed,
    Cancelled,
    Failed,
}

impl From<ActionOutcome> for ProposalState {
    fn from(outcome: ActionOutcome) -> Self {
        match outcome {
            ActionOutcome::Confirmed => ProposalState::Confirmed,
            ActionOutcome::Cancelled => ProposalState::Cancelled,
            ActionOutcome::Failed => ProposalState::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptPart {
    Text {
        text: String,
    },
    /// A lookup. `is_error` ones carry an empty summary.
    Tool {
        call_id: String,
        tool: String,
        summary: ToolSummary,
        is_error: bool,
    },
    /// `preview` is `None` when what the card names no longer exists, which the card then says.
    Proposal {
        call_id: String,
        action_type: String,
        preview: Option<ActionPreview>,
        state: ProposalState,
    },
    /// A note was saved, rewritten or deleted. Carries no content: the answer already says it.
    /// Always the last part of its message, so it reads as a quiet line under the answer.
    Memory {
        call_id: String,
        action: MemoryAction,
        scope: ScopeKind,
        undone: bool,
    },
    /// The answer stopped because the model still wanted a lookup after its last permitted call.
    LookupLimit,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscriptMessage {
    /// The id of the last stored row this message was built from.
    pub id: i64,
    pub role: &'static str,
    pub parts: Vec<TranscriptPart>,
    /// Set on the line the app wrote after a card was acted on, so the webview can word a
    /// cancellation or a failure in the user's language instead of showing the stored line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<ProposalState>,
}

/// A legacy lookup's tool name and step, rebuilt from its stored text exchange.
pub struct LegacyStep {
    pub tool: String,
    pub summary: ToolSummary,
}

pub struct TranscriptSources<'a> {
    /// Judges a proposal and builds its card, with the database's current names. `None` when the
    /// proposal can no longer be shown.
    pub preview: &'a dyn Fn(&str, &Value) -> Option<ActionPreview>,
    /// Reads a legacy `tool_call` row and the `tool_result` row after it as one step.
    pub legacy_step: &'a dyn Fn(&str, &str) -> Option<LegacyStep>,
}

fn empty_summary() -> ToolSummary {
    ToolSummary {
        applied: serde_json::json!({}),
        row_count: 0,
        truncated: false,
    }
}

/// Where a tool part sits, so the result row that answers it can find it.
struct Slot {
    message: usize,
    part: usize,
}

pub fn build_transcript(
    rows: &[ChatMessage],
    sources: &TranscriptSources<'_>,
) -> Vec<TranscriptMessage> {
    let mut messages: Vec<TranscriptMessage> = Vec::new();
    // Index of the assistant message the current turn is being assembled into.
    let mut open: Option<usize> = None;
    let mut slots: HashMap<String, Slot> = HashMap::new();
    let mut pending_note: Option<ActionOutcome> = None;
    let mut legacy_call: Option<&str> = None;
    let mut answered: HashSet<String> = HashSet::new();
    // Which message each `memory` call belongs to. A call has no part of its own until a result
    // says a note really changed, and an undo finds that part again through here.
    let mut memory_calls: HashMap<String, usize> = HashMap::new();

    fn open_message(
        messages: &mut Vec<TranscriptMessage>,
        open: &mut Option<usize>,
        id: i64,
    ) -> usize {
        match *open {
            Some(index) => {
                messages[index].id = id;
                index
            }
            None => {
                messages.push(TranscriptMessage {
                    id,
                    role: "assistant",
                    parts: Vec::new(),
                    note: None,
                });
                *open = Some(messages.len() - 1);
                messages.len() - 1
            }
        }
    }

    for row in rows {
        match (row.message_type.as_str(), row.role.as_str()) {
            ("chat", "user") => {
                open = None;
                legacy_call = None;
                pending_note = None;
                messages.push(TranscriptMessage {
                    id: row.id,
                    role: "user",
                    parts: vec![TranscriptPart::Text {
                        text: row.content.clone(),
                    }],
                    note: None,
                });
            }

            ("tool_call", _) => match chat_rows::decode_call(&row.content) {
                Some(call) => {
                    let index = open_message(&mut messages, &mut open, row.id);
                    if !call.text.trim().is_empty() {
                        messages[index]
                            .parts
                            .push(TranscriptPart::Text { text: call.text });
                    }
                    for tool_use in call.tool_uses {
                        if tools::kind_of(&tool_use.name) == Some(tools::ToolKind::Memory) {
                            memory_calls.insert(tool_use.id, index);
                            continue;
                        }
                        let part = if tools::is_action(&tool_use.name) {
                            TranscriptPart::Proposal {
                                call_id: tool_use.id.clone(),
                                preview: (sources.preview)(&tool_use.name, &tool_use.input),
                                action_type: tool_use.name,
                                state: ProposalState::Pending,
                            }
                        } else {
                            TranscriptPart::Tool {
                                call_id: tool_use.id.clone(),
                                tool: tool_use.name,
                                summary: empty_summary(),
                                is_error: false,
                            }
                        };
                        messages[index].parts.push(part);
                        slots.insert(
                            tool_use.id,
                            Slot {
                                message: index,
                                part: messages[index].parts.len() - 1,
                            },
                        );
                    }
                }
                None => legacy_call = Some(row.content.as_str()),
            },

            ("tool_result", _) => match chat_rows::decode_results(&row.content) {
                Some(stored) => {
                    for result in stored.results {
                        if let Some(outcome) = result.outcome {
                            pending_note = Some(outcome);
                        }
                        answered.insert(result.id.clone());
                        if let Some(change) = &result.memory {
                            if let Some(&index) = memory_calls.get(&result.id) {
                                settle_memory(&mut messages[index], &result.id, change, row.id);
                            }
                            continue;
                        }
                        let Some(slot) = slots.get(&result.id) else {
                            continue;
                        };
                        let part = &mut messages[slot.message].parts[slot.part];
                        match part {
                            TranscriptPart::Tool {
                                summary, is_error, ..
                            } => {
                                *is_error = result.is_error;
                                if let Some(done) = result.summary {
                                    *summary = done;
                                }
                            }
                            TranscriptPart::Proposal { state, .. } => {
                                *state = result
                                    .outcome
                                    .map(ProposalState::from)
                                    .unwrap_or(ProposalState::Failed);
                            }
                            _ => {}
                        }
                        messages[slot.message].id = row.id;
                    }
                }
                None => {
                    if let Some(call) = legacy_call.take() {
                        if let Some(step) = (sources.legacy_step)(call, &row.content) {
                            let index = open_message(&mut messages, &mut open, row.id);
                            messages[index].parts.push(TranscriptPart::Tool {
                                call_id: format!("legacy-{}", row.id),
                                tool: step.tool,
                                summary: step.summary,
                                is_error: false,
                            });
                        }
                    }
                }
            },

            ("chat", "assistant") => {
                if let Some(outcome) = pending_note.take() {
                    // The line written when a card was acted on: its own message, as it was live.
                    open = None;
                    messages.push(TranscriptMessage {
                        id: row.id,
                        role: "assistant",
                        parts: vec![TranscriptPart::Text {
                            text: row.content.clone(),
                        }],
                        note: Some(outcome.into()),
                    });
                } else {
                    let index = open_message(&mut messages, &mut open, row.id);
                    messages[index].parts.push(TranscriptPart::Text {
                        text: row.content.clone(),
                    });
                    // A note was saved before the answer was written down, and reads under it.
                    messages[index]
                        .parts
                        .sort_by_key(|part| matches!(part, TranscriptPart::Memory { .. }));
                    open = None;
                    legacy_call = None;
                }
            }

            _ => {}
        }
    }

    for message in &mut messages {
        settle_unanswered(message, &answered);
    }

    messages
}

/// A `memory` result: the line it leaves, or its being undone. A refusal leaves nothing.
fn settle_memory(
    message: &mut TranscriptMessage,
    call_id: &str,
    change: &crate::ai::memory::MemoryChange,
    row_id: i64,
) {
    if change.undone {
        for part in &mut message.parts {
            if let TranscriptPart::Memory {
                call_id: id,
                undone,
                ..
            } = part
            {
                if id == call_id {
                    *undone = true;
                }
            }
        }
        return;
    }

    message.parts.push(TranscriptPart::Memory {
        call_id: call_id.to_string(),
        action: change.action,
        scope: change.scope,
        undone: false,
    });
    message.id = row_id;
}

/// A lookup that was asked for and never answered did not run: the turn ran out of permitted calls.
/// It is shown as the note saying so rather than as a step that never finished.
fn settle_unanswered(message: &mut TranscriptMessage, answered: &HashSet<String>) {
    let unanswered = |part: &TranscriptPart| {
        matches!(part, TranscriptPart::Tool { call_id, .. }
            if !call_id.starts_with("legacy-") && !answered.contains(call_id))
    };

    if !message.parts.iter().any(unanswered) {
        return;
    }
    message.parts.retain(|part| !unanswered(part));
    message.parts.push(TranscriptPart::LookupLimit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::chat_rows::{encode_call, encode_results, StoredResult, StoredToolUse};
    use serde_json::json;

    fn row(id: i64, role: &str, content: &str, kind: &str) -> ChatMessage {
        ChatMessage {
            id,
            conversation_id: 1,
            role: role.to_string(),
            content: content.to_string(),
            message_type: kind.to_string(),
            created_at: String::new(),
        }
    }

    fn call(id: i64, text: &str, uses: &[(&str, &str)]) -> ChatMessage {
        row(
            id,
            "assistant",
            &encode_call(
                text,
                uses.iter()
                    .map(|(tool_id, name)| StoredToolUse {
                        id: tool_id.to_string(),
                        name: name.to_string(),
                        input: json!({}),
                    })
                    .collect(),
            ),
            "tool_call",
        )
    }

    fn lookup_result(id: i64, tool_id: &str, rows: i64, is_error: bool) -> ChatMessage {
        row(
            id,
            "user",
            &encode_results(vec![StoredResult {
                id: tool_id.to_string(),
                is_error,
                text: "t".to_string(),
                summary: (!is_error).then(|| ToolSummary {
                    applied: json!({ "limit": 50 }),
                    row_count: rows,
                    truncated: false,
                }),
                outcome: None,
                memory: None,
            }]),
            "tool_result",
        )
    }

    fn action_result(id: i64, tool_id: &str, outcome: ActionOutcome) -> ChatMessage {
        row(
            id,
            "user",
            &encode_results(vec![StoredResult {
                id: tool_id.to_string(),
                is_error: outcome == ActionOutcome::Failed,
                text: "t".to_string(),
                summary: None,
                outcome: Some(outcome),
                memory: None,
            }]),
            "tool_result",
        )
    }

    fn memory_result(id: i64, tool_id: &str, undone: bool, is_error: bool) -> ChatMessage {
        use crate::ai::memory::{MemoryAction, MemoryChange};

        row(
            id,
            "user",
            &encode_results(vec![StoredResult {
                id: tool_id.to_string(),
                is_error,
                text: "t".to_string(),
                summary: None,
                outcome: None,
                memory: (!is_error).then_some(MemoryChange {
                    action: MemoryAction::Add,
                    scope: ScopeKind::Shared,
                    note_id: 9,
                    previous: None,
                    undone,
                }),
            }]),
            "tool_result",
        )
    }

    fn transcript(rows: &[ChatMessage]) -> Vec<TranscriptMessage> {
        build_transcript(
            rows,
            &TranscriptSources {
                preview: &|_, _| Some(ActionPreview::single(Vec::new())),
                legacy_step: &|call, _| {
                    call.contains("query_expenses").then(|| LegacyStep {
                        tool: "query_expenses".to_string(),
                        summary: empty_summary(),
                    })
                },
            },
        )
    }

    fn kinds(message: &TranscriptMessage) -> Vec<&'static str> {
        message
            .parts
            .iter()
            .map(|part| match part {
                TranscriptPart::Text { .. } => "text",
                TranscriptPart::Tool { is_error: true, .. } => "error",
                TranscriptPart::Tool { .. } => "tool",
                TranscriptPart::Proposal { .. } => "proposal",
                TranscriptPart::Memory { undone: true, .. } => "undone",
                TranscriptPart::Memory { .. } => "memory",
                TranscriptPart::LookupLimit => "limit",
            })
            .collect()
    }

    #[test]
    fn two_lookups_and_an_answer_are_one_assistant_message_with_the_text_between_them() {
        let shown = transcript(&[
            row(1, "user", "compare", "chat"),
            call(2, "Checking March.", &[("a", "query_expenses")]),
            lookup_result(3, "a", 12, false),
            call(4, "", &[("b", "query_expenses")]),
            lookup_result(5, "b", 0, true),
            row(6, "assistant", "March was higher.", "chat"),
        ]);

        assert_eq!(shown.len(), 2);
        assert_eq!(kinds(&shown[1]), vec!["text", "tool", "error", "text"]);
        let TranscriptPart::Tool { summary, .. } = &shown[1].parts[1] else {
            panic!("a tool step");
        };
        assert_eq!(summary.row_count, 12);
        assert_eq!(shown[1].id, 6);
    }

    #[test]
    fn a_saved_note_is_a_line_under_the_answer_after_a_reload_and_an_undo_marks_it() {
        let saved = [
            row(1, "user", "keep answers short", "chat"),
            call(2, "", &[("m", "memory")]),
            memory_result(3, "m", false, false),
            row(4, "assistant", "Got it.", "chat"),
        ];

        let shown = transcript(&saved);
        assert_eq!(shown.len(), 2);
        assert_eq!(kinds(&shown[1]), vec!["text", "memory"]);
        assert_eq!(shown[1].id, 4);

        let undone = transcript(&[&saved[..], &[memory_result(5, "m", true, false)]].concat());
        assert_eq!(kinds(&undone[1]), vec!["text", "undone"]);
    }

    #[test]
    fn a_refused_note_leaves_no_line_and_no_step() {
        let shown = transcript(&[
            row(1, "user", "I save $5,000", "chat"),
            call(2, "", &[("m", "memory")]),
            memory_result(3, "m", false, true),
            row(4, "assistant", "Noted.", "chat"),
        ]);

        assert_eq!(kinds(&shown[1]), vec!["text"]);
    }

    #[test]
    fn a_pending_proposal_is_a_card_and_a_confirmed_one_is_followed_by_its_own_note() {
        let shown = transcript(&[
            row(1, "user", "add lunch", "chat"),
            call(2, "Here you go.", &[("p", "create_expense")]),
        ]);
        let TranscriptPart::Proposal { state, .. } = &shown[1].parts[1] else {
            panic!("a proposal");
        };
        assert_eq!(*state, ProposalState::Pending);

        let settled = transcript(&[
            row(1, "user", "add lunch", "chat"),
            call(2, "", &[("p", "create_expense")]),
            action_result(3, "p", ActionOutcome::Cancelled),
            row(4, "assistant", "The user cancelled that action", "chat"),
        ]);
        assert_eq!(settled.len(), 3);
        let TranscriptPart::Proposal { state, .. } = &settled[1].parts[0] else {
            panic!("a proposal");
        };
        assert_eq!(*state, ProposalState::Cancelled);
        assert_eq!(settled[2].note, Some(ProposalState::Cancelled));
    }

    #[test]
    fn a_lookup_that_was_asked_for_and_never_answered_becomes_the_limit_note() {
        let shown = transcript(&[
            row(1, "user", "q", "chat"),
            call(2, "Let me look again.", &[("z", "query_expenses")]),
        ]);

        assert_eq!(kinds(&shown[1]), vec!["text", "limit"]);
    }

    #[test]
    fn legacy_rows_still_read_as_text_with_their_old_step_before_the_answer() {
        let shown = transcript(&[
            row(1, "user", "groceries?", "chat"),
            row(
                2,
                "assistant",
                "```tool_call\n{\"tool\":\"query_expenses\"}\n```",
                "tool_call",
            ),
            row(
                3,
                "user",
                "Tool result for query_expenses: 2 expense(s) found",
                "tool_result",
            ),
            row(4, "assistant", "You spent $40.", "chat"),
        ]);

        assert_eq!(shown.len(), 2);
        assert_eq!(kinds(&shown[1]), vec!["tool", "text"]);
    }

    #[test]
    fn a_new_question_starts_a_fresh_message_and_never_inherits_an_old_exchange() {
        let shown = transcript(&[
            row(1, "user", "q1", "chat"),
            call(2, "", &[("a", "query_expenses")]),
            lookup_result(3, "a", 2, false),
            row(4, "user", "q2", "chat"),
            row(5, "assistant", "plain", "chat"),
        ]);

        assert_eq!(shown.len(), 4);
        assert_eq!(kinds(&shown[3]), vec!["text"]);
    }
}

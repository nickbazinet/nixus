//! The stored shape of a chat turn's tool exchange, and how a conversation's rows become the turns
//! the model is sent.
//!
//! `chat_messages.message_type` already allows `chat`, `tool_call` and `tool_result`, so tool rows
//! need no schema change: a v1 row keeps versioned JSON in `content`. A row from before native tools
//! holds the old text fence and does not start with `{"v":`; it is read as plain text, which is also
//! what the model saw when it was written.
//!
//! Building the turns is where the one invariant of tool use is enforced: a tool use with no answer
//! in the next turn must never reach Bedrock, because it would refuse the history after a quota unit
//! was reserved. A stopped turn, an unanswered proposal and a crash all leave such rows, and none of
//! them is fixed by writing anything: the history is repaired in memory, every time it is built.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::ai::backend::{AiBlock, AiRole, AiTurn};
use crate::ai::chat_stream::ToolSummary;
use crate::ai::memory::MemoryChange;
use crate::ai::tools;
use crate::db::chat::ChatMessage;

pub const ROW_VERSION: u32 = 1;

/// What a v1 row's content starts with. Written by serde in field order, so `v` must stay first.
const V1_PREFIX: &str = "{\"v\":";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredToolUse {
    pub id: String,
    pub name: String,
    /// The parsed input, or `{}` when what the model wrote did not parse (its result says so).
    pub input: serde_json::Value,
}

/// An assistant step that asked for tools: the text it wrote first, then the calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredToolCall {
    pub v: u32,
    #[serde(default)]
    pub text: String,
    pub tool_uses: Vec<StoredToolUse>,
}

/// How a proposal ended. Only action results carry one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOutcome {
    Confirmed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredResult {
    pub id: String,
    pub is_error: bool,
    /// What the model reads. Never logged.
    pub text: String,
    /// A lookup that ran: what it applied and how much it found, for the step the UI shows again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<ToolSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ActionOutcome>,
    /// A `memory` call that changed a note: what an Undo reverts. Only these results carry one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredToolResults {
    pub v: u32,
    pub results: Vec<StoredResult>,
}

pub fn is_v1(content: &str) -> bool {
    content.starts_with(V1_PREFIX)
}

pub fn encode_call(text: &str, tool_uses: Vec<StoredToolUse>) -> String {
    serde_json::to_string(&StoredToolCall {
        v: ROW_VERSION,
        text: text.to_string(),
        tool_uses,
    })
    .unwrap_or_default()
}

pub fn encode_results(results: Vec<StoredResult>) -> String {
    serde_json::to_string(&StoredToolResults {
        v: ROW_VERSION,
        results,
    })
    .unwrap_or_default()
}

pub fn decode_call(content: &str) -> Option<StoredToolCall> {
    if !is_v1(content) {
        return None;
    }
    serde_json::from_str(content).ok()
}

pub fn decode_results(content: &str) -> Option<StoredToolResults> {
    if !is_v1(content) {
        return None;
    }
    serde_json::from_str(content).ok()
}

/// The line a tool use with no answer becomes in the history. Fixed text with the tool's name and
/// nothing the model or the user wrote.
fn unanswered_line(name: &str) -> String {
    if tools::is_action(name) {
        format!("[Proposed {name}; the user did not act on it]")
    } else {
        format!("[Asked for {name}; no result was recorded]")
    }
}

/// One stored row as a turn, or `None` for a row the model never reads (an unknown role).
fn turn_from_row(row: &ChatMessage) -> Option<AiTurn> {
    let role = match row.role.as_str() {
        "user" => AiRole::User,
        "assistant" => AiRole::Assistant,
        _ => return None,
    };

    let blocks = match row.message_type.as_str() {
        "tool_call" => match decode_call(&row.content) {
            Some(call) => {
                let mut blocks = vec![AiBlock::Text(call.text)];
                blocks.extend(call.tool_uses.into_iter().map(|tool_use| AiBlock::ToolUse {
                    id: tool_use.id,
                    name: tool_use.name,
                    input: tool_use.input,
                }));
                blocks
            }
            None => vec![AiBlock::Text(row.content.clone())],
        },
        "tool_result" => match decode_results(&row.content) {
            Some(stored) => stored
                .results
                .into_iter()
                .map(|result| AiBlock::ToolResult {
                    id: result.id,
                    // Bedrock refuses a blank result, so an empty one says so instead.
                    text: if result.text.trim().is_empty() {
                        "No output.".to_string()
                    } else {
                        result.text
                    },
                    is_error: result.is_error,
                })
                .collect(),
            None => vec![AiBlock::Text(row.content.clone())],
        },
        _ => vec![AiBlock::Text(row.content.clone())],
    };

    Some(AiTurn { role, blocks })
}

/// Merges a run of same-role turns into one, which Bedrock requires and which loses no turn: text
/// joins with a blank line, and tool results lead a user turn because nothing may precede them.
fn merge_into(last: &mut AiTurn, next: AiTurn) {
    let mut blocks = std::mem::take(&mut last.blocks);
    for block in next.blocks {
        match (blocks.last_mut(), block) {
            (Some(AiBlock::Text(left)), AiBlock::Text(right)) => {
                left.push_str("\n\n");
                left.push_str(&right);
            }
            (_, block) => blocks.push(block),
        }
    }
    let (results, rest): (Vec<_>, Vec<_>) = blocks
        .into_iter()
        .partition(|block| matches!(block, AiBlock::ToolResult { .. }));
    last.blocks = results.into_iter().chain(rest).collect();
}

fn merge_same_role(turns: Vec<AiTurn>) -> Vec<AiTurn> {
    let mut merged: Vec<AiTurn> = Vec::with_capacity(turns.len());
    for turn in turns {
        match merged.last_mut() {
            Some(last) if last.role == turn.role => merge_into(last, turn),
            _ => merged.push(turn),
        }
    }
    merged
}

/// Every tool use must be answered by the next turn, and every result must answer the turn before
/// it. What does not is turned into text (an unanswered use) or dropped (an orphan result), so the
/// history Bedrock sees pairs up whatever was stored.
fn repair_tool_pairs(turns: Vec<AiTurn>) -> Vec<AiTurn> {
    let mut repaired: Vec<AiTurn> = Vec::with_capacity(turns.len());

    for (index, mut turn) in turns.iter().cloned().enumerate() {
        match turn.role {
            AiRole::Assistant => {
                let answered: HashSet<&str> = match turns.get(index + 1) {
                    Some(next) if next.role == AiRole::User => next
                        .blocks
                        .iter()
                        .filter_map(|block| match block {
                            AiBlock::ToolResult { id, .. } => Some(id.as_str()),
                            _ => None,
                        })
                        .collect(),
                    _ => HashSet::new(),
                };
                for block in &mut turn.blocks {
                    if let AiBlock::ToolUse { id, name, .. } = block {
                        if !answered.contains(id.as_str()) {
                            *block = AiBlock::Text(unanswered_line(name));
                        }
                    }
                }
            }
            AiRole::User => {
                let asked: HashSet<&str> = match index.checked_sub(1).and_then(|i| turns.get(i)) {
                    Some(previous) if previous.role == AiRole::Assistant => previous
                        .blocks
                        .iter()
                        .filter_map(|block| match block {
                            AiBlock::ToolUse { id, .. } => Some(id.as_str()),
                            _ => None,
                        })
                        .collect(),
                    _ => HashSet::new(),
                };
                turn.blocks.retain(|block| match block {
                    AiBlock::ToolResult { id, .. } => asked.contains(id.as_str()),
                    _ => true,
                });
            }
        }

        turn.blocks
            .retain(|block| !matches!(block, AiBlock::Text(text) if text.trim().is_empty()));
        if !turn.blocks.is_empty() {
            repaired.push(turn);
        }
    }

    repaired
}

/// Turns that start on the user and end on the user, so the next call can follow. A trailing
/// assistant turn means the previous turn never got its answer back (or a proposal is still
/// waiting), and an assistant turn first is a leftover of a history that was cut.
fn trim_edges(mut turns: Vec<AiTurn>) -> Vec<AiTurn> {
    while turns
        .first()
        .is_some_and(|turn| turn.role == AiRole::Assistant)
    {
        turns.remove(0);
    }
    while turns
        .last()
        .is_some_and(|turn| turn.role == AiRole::Assistant)
    {
        turns.pop();
    }
    turns
}

/// The stored rows as the turns the model is sent, repaired so tool uses and results pair up and
/// the roles alternate. Run again after the history is cut, since a cut can orphan a result.
pub fn normalize(turns: Vec<AiTurn>) -> Vec<AiTurn> {
    // Twice: trimming an edge can orphan the use or the result beside it.
    let once = |turns| trim_edges(merge_same_role(repair_tool_pairs(merge_same_role(turns))));
    once(once(turns))
}

/// Pairs tool uses with results again after a cut, without trimming the edges: the caller has
/// already chosen where the history starts and ends.
pub fn repair_after_cut(turns: Vec<AiTurn>) -> Vec<AiTurn> {
    merge_same_role(repair_tool_pairs(turns))
}

/// The rows a conversation's history is built from (see `get_conversation_messages_for_ai`), as
/// turns that still need [`normalize`]. A legacy row is plain text.
pub fn turns_from_rows(rows: &[ChatMessage]) -> Vec<AiTurn> {
    rows.iter().filter_map(turn_from_row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn call_row(id: i64, text: &str, uses: &[(&str, &str)]) -> ChatMessage {
        row(
            id,
            "assistant",
            &encode_call(
                text,
                uses.iter()
                    .map(|(tool_id, name)| StoredToolUse {
                        id: tool_id.to_string(),
                        name: name.to_string(),
                        input: json!({ "limit": 5 }),
                    })
                    .collect(),
            ),
            "tool_call",
        )
    }

    fn result_row(id: i64, results: &[(&str, bool, &str)]) -> ChatMessage {
        row(
            id,
            "user",
            &encode_results(
                results
                    .iter()
                    .map(|(tool_id, is_error, text)| StoredResult {
                        id: tool_id.to_string(),
                        is_error: *is_error,
                        text: text.to_string(),
                        summary: None,
                        outcome: None,
                        memory: None,
                    })
                    .collect(),
            ),
            "tool_result",
        )
    }

    fn history(rows: &[ChatMessage]) -> Vec<AiTurn> {
        normalize(turns_from_rows(rows))
    }

    fn shape(turns: &[AiTurn]) -> Vec<String> {
        turns
            .iter()
            .map(|turn| {
                let role = if turn.role == AiRole::User { "U" } else { "A" };
                let blocks: Vec<String> = turn
                    .blocks
                    .iter()
                    .map(|block| match block {
                        AiBlock::Text(text) => format!("text({text})"),
                        AiBlock::ToolUse { id, .. } => format!("use({id})"),
                        AiBlock::ToolResult { id, is_error, .. } => {
                            format!("result({id},{is_error})")
                        }
                    })
                    .collect();
                format!("{role}:{}", blocks.join("+"))
            })
            .collect()
    }

    #[test]
    fn v1_rows_are_recognised_by_their_prefix_and_legacy_rows_are_not() {
        assert!(is_v1(&encode_call("t", vec![])));
        assert!(is_v1(&encode_results(vec![])));
        assert!(!is_v1("```tool_call\n{}\n```"));
        assert!(!is_v1("Tool result for query_expenses: 3 expense(s) found"));
        assert!(decode_call("```tool_call\n{}\n```").is_none());
    }

    #[test]
    fn a_tool_exchange_round_trips_through_its_rows_into_paired_blocks() {
        let turns = history(&[
            row(1, "user", "compare months", "chat"),
            call_row(
                2,
                "Let me check both.",
                &[("t1", "query_expenses"), ("t2", "query_expenses")],
            ),
            result_row(3, &[("t1", false, "march"), ("t2", true, "boom")]),
        ]);

        assert_eq!(
            shape(&turns),
            vec![
                "U:text(compare months)",
                "A:text(Let me check both.)+use(t1)+use(t2)",
                "U:result(t1,false)+result(t2,true)",
            ]
        );
        let AiBlock::ToolUse { input, .. } = &turns[1].blocks[1] else {
            panic!("a tool use");
        };
        assert_eq!(input, &json!({ "limit": 5 }));
    }

    #[test]
    fn legacy_fence_rows_are_read_as_plain_text() {
        let turns = history(&[
            row(1, "user", "vacation?", "chat"),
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
        ]);

        assert_eq!(turns.len(), 3);
        assert!(turns
            .iter()
            .all(|turn| turn.blocks.iter().all(|b| matches!(b, AiBlock::Text(_)))));
        assert!(turns[1].text().contains("tool_call"));
    }

    #[test]
    fn a_tool_use_with_no_result_becomes_a_line_of_text_never_a_dangling_use() {
        let turns = history(&[
            row(1, "user", "add lunch", "chat"),
            call_row(2, "Here is a card.", &[("t1", "create_expense")]),
            row(3, "user", "never mind, what is my budget?", "chat"),
        ]);

        assert_eq!(
            shape(&turns),
            vec![
                "U:text(add lunch)",
                "A:text(Here is a card.)+text([Proposed create_expense; the user did not act on it])",
                "U:text(never mind, what is my budget?)",
            ]
        );
    }

    #[test]
    fn a_lookup_that_was_never_answered_is_named_as_such() {
        let turns = history(&[
            row(1, "user", "q", "chat"),
            call_row(2, "", &[("t1", "query_expenses")]),
            row(3, "user", "q again", "chat"),
        ]);

        assert!(turns[1]
            .text()
            .contains("[Asked for query_expenses; no result was recorded]"));
    }

    #[test]
    fn an_orphan_result_is_dropped_and_the_roles_still_alternate() {
        let turns = history(&[
            row(1, "user", "q", "chat"),
            result_row(2, &[("gone", false, "stale")]),
            row(3, "assistant", "a", "chat"),
            row(4, "user", "q2", "chat"),
        ]);

        assert_eq!(shape(&turns), vec!["U:text(q)", "A:text(a)", "U:text(q2)"]);
    }

    #[test]
    fn a_partly_answered_step_keeps_the_answered_use_and_defuses_the_other() {
        let turns = history(&[
            row(1, "user", "q", "chat"),
            call_row(2, "", &[("t1", "query_expenses"), ("t2", "create_expense")]),
            result_row(3, &[("t1", false, "found")]),
        ]);

        assert_eq!(
            shape(&turns),
            vec![
                "U:text(q)",
                "A:use(t1)+text([Proposed create_expense; the user did not act on it])",
                "U:result(t1,false)",
            ]
        );
    }

    #[test]
    fn same_role_runs_merge_without_losing_a_turn_and_results_stay_first() {
        let turns = history(&[
            row(1, "user", "first", "chat"),
            row(2, "user", "second", "chat"),
        ]);
        assert_eq!(shape(&turns), vec!["U:text(first\n\nsecond)"]);

        let mut merged = AiTurn::user("question");
        merge_into(
            &mut merged,
            AiTurn {
                role: AiRole::User,
                blocks: vec![AiBlock::ToolResult {
                    id: "t".to_string(),
                    text: "r".to_string(),
                    is_error: false,
                }],
            },
        );
        assert!(matches!(merged.blocks[0], AiBlock::ToolResult { .. }));
    }

    #[test]
    fn a_history_that_opens_or_ends_on_the_assistant_is_trimmed_to_user_edges() {
        let turns = history(&[
            row(1, "assistant", "leftover", "chat"),
            row(2, "user", "q", "chat"),
            row(3, "assistant", "unanswered", "chat"),
        ]);

        assert_eq!(shape(&turns), vec!["U:text(q)"]);
    }

    #[test]
    fn rows_with_an_unknown_role_and_empty_text_never_reach_the_model() {
        let turns = history(&[
            row(1, "system", "ignored", "chat"),
            row(2, "user", "q", "chat"),
            row(3, "assistant", "", "chat"),
            row(4, "user", "q2", "chat"),
        ]);

        assert_eq!(shape(&turns), vec!["U:text(q\n\nq2)"]);
    }

    #[test]
    fn an_action_result_row_carries_its_outcome_and_a_lookup_row_its_summary() {
        let encoded = encode_results(vec![
            StoredResult {
                id: "a".to_string(),
                is_error: false,
                text: "Done.".to_string(),
                summary: None,
                outcome: Some(ActionOutcome::Confirmed),
                memory: None,
            },
            StoredResult {
                id: "b".to_string(),
                is_error: false,
                text: "found".to_string(),
                summary: Some(ToolSummary {
                    applied: json!({ "limit": 50 }),
                    row_count: 3,
                    truncated: false,
                }),
                outcome: None,
                memory: None,
            },
        ]);
        assert!(encoded.starts_with(V1_PREFIX));

        let decoded = decode_results(&encoded).unwrap();
        assert_eq!(decoded.results[0].outcome, Some(ActionOutcome::Confirmed));
        assert_eq!(decoded.results[1].summary.as_ref().unwrap().row_count, 3);
        assert!(!encoded.contains("\"outcome\":null"));
    }
}

//! The one-stream-per-request contract between a chat turn and the webview.
//!
//! A turn owns a `tauri::ipc::Channel<ChatStreamEvent>`; the sink type below is all the AI code
//! sees of it. The union is Rust's own and snake_case: the frontend converts it to AI SDK chunks in
//! one pure function, so an SDK change never reaches this file.
//!
//! Nothing here logs. An event carries model output, a tool summary or an `AppError`, none of which
//! may reach a log line (AD-11).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::error::AppError;

pub type EventSink<'a> = &'a (dyn Fn(ChatStreamEvent) + Send + Sync);

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatStreamEvent {
    TurnStarted {
        conversation_id: i64,
    },
    TextDelta {
        text: String,
    },
    /// A fenced ```action block is streaming; the UI shows a placeholder until the card is whole.
    ActionPending,
    ToolStarted {
        call_id: String,
        tool: String,
    },
    ToolFinished {
        call_id: String,
        tool: String,
        summary: ToolSummary,
    },
    /// The model call is starting again after a tool result.
    StepStarted,
    Finished {
        reason: FinishReason,
    },
    /// Carries the same `AppError` the command returns, never model text.
    Failed {
        error: AppError,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolSummary {
    /// The filters that were actually applied, as structured values the UI formats and translates.
    pub applied: serde_json::Value,
    pub row_count: i64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    Completed,
    Stopped,
}

const TOOL_MARKER: &str = "```tool_call";
const ACTION_MARKER: &str = "```action";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOutput {
    Text(String),
    ActionPending,
}

enum GateState {
    /// Nothing but whitespace seen yet: a reply that opens with a fence must show no leading text.
    Leading,
    Passthrough,
    /// A tool call is the model's request to the app, never prose for the user.
    Tool,
    /// Held whole so the card renders complete in one step instead of as streaming JSON.
    Action,
}

/// Keeps the text protocol's fences out of the visible stream.
///
/// The model still asks for a tool or proposes an action by writing a fenced block, so the stream
/// has to be filtered before it reaches the UI: a tool fence is swallowed, an action fence is held
/// until it closes, and everything else flows through. A marker is recognised wherever it appears,
/// not only at the start of the reply, and a possible partial marker at the end of a delta is held
/// back until the next one decides it.
pub struct FenceGate {
    state: GateState,
    pending: String,
}

impl FenceGate {
    pub fn new() -> Self {
        Self {
            state: GateState::Leading,
            pending: String::new(),
        }
    }

    pub fn push(&mut self, delta: &str) -> Vec<GateOutput> {
        self.pending.push_str(delta);
        self.drain(false)
    }

    /// Releases whatever is still held: a stream that ends inside an unterminated action fence, or
    /// on a lone backtick, was never a fence.
    pub fn finish(&mut self) -> Vec<GateOutput> {
        self.drain(true)
    }

    fn drain(&mut self, last: bool) -> Vec<GateOutput> {
        let mut out = Vec::new();

        loop {
            match self.state {
                GateState::Leading => {
                    let kept = self.pending.trim_start().len();
                    if kept == 0 {
                        if last {
                            self.pending.clear();
                        }
                        return out;
                    }
                    let leading = self.pending.len() - kept;
                    self.pending.drain(..leading);
                    self.state = GateState::Passthrough;
                }
                GateState::Passthrough => match find_marker(&self.pending) {
                    Some((at, Marker::Tool)) => {
                        if at > 0 {
                            out.push(GateOutput::Text(self.pending[..at].to_string()));
                        }
                        self.pending.clear();
                        self.state = GateState::Tool;
                        return out;
                    }
                    Some((at, Marker::Action)) => {
                        if at > 0 {
                            out.push(GateOutput::Text(self.pending[..at].to_string()));
                        }
                        self.pending.drain(..at);
                        out.push(GateOutput::ActionPending);
                        self.state = GateState::Action;
                    }
                    None => {
                        let held = if last {
                            0
                        } else {
                            held_prefix_len(&self.pending)
                        };
                        let release = self.pending.len() - held;
                        if release > 0 {
                            out.push(GateOutput::Text(self.pending[..release].to_string()));
                            self.pending.drain(..release);
                        }
                        return out;
                    }
                },
                GateState::Tool => {
                    self.pending.clear();
                    return out;
                }
                GateState::Action => {
                    let body = &self.pending[ACTION_MARKER.len()..];
                    match body.find("```") {
                        Some(close) => {
                            let end = ACTION_MARKER.len() + close + 3;
                            out.push(GateOutput::Text(self.pending[..end].to_string()));
                            self.pending.drain(..end);
                            self.state = GateState::Passthrough;
                        }
                        None => {
                            if last {
                                out.push(GateOutput::Text(std::mem::take(&mut self.pending)));
                                self.state = GateState::Passthrough;
                            }
                            return out;
                        }
                    }
                }
            }
        }
    }
}

impl Default for FenceGate {
    fn default() -> Self {
        Self::new()
    }
}

enum Marker {
    Tool,
    Action,
}

fn find_marker(text: &str) -> Option<(usize, Marker)> {
    match (text.find(TOOL_MARKER), text.find(ACTION_MARKER)) {
        (Some(tool), Some(action)) if tool < action => Some((tool, Marker::Tool)),
        (_, Some(action)) => Some((action, Marker::Action)),
        (Some(tool), None) => Some((tool, Marker::Tool)),
        (None, None) => None,
    }
}

/// Length of the longest tail of `text` that is a proper prefix of a marker, so a fence split
/// across two deltas is never half-shown.
fn held_prefix_len(text: &str) -> usize {
    for len in (1..TOOL_MARKER.len()).rev() {
        let Some(start) = text.len().checked_sub(len) else {
            continue;
        };
        if !text.is_char_boundary(start) {
            continue;
        }
        let tail = &text[start..];
        if TOOL_MARKER.starts_with(tail) || ACTION_MARKER.starts_with(tail) {
            return len;
        }
    }
    0
}

/// The cancellation tokens of the turns in flight, by the client's turn id.
///
/// Stop is a separate command from the turn it stops, and the two reach Rust on different tasks, so
/// a cancel can land before its turn has registered. Those are remembered and honoured by the
/// registration, which is what makes a Stop clicked in the first few milliseconds work.
#[derive(Default)]
pub struct ChatRuns {
    book: Mutex<RunBook>,
}

#[derive(Default)]
struct RunBook {
    live: HashMap<String, CancellationToken>,
    cancelled_early: HashSet<String>,
}

/// Far above what one person can click, so the set only ever holds a handful of ids; the bound
/// exists so a stream of cancels for turns that never start cannot grow it.
const EARLY_CANCEL_LIMIT: usize = 32;
const MAX_TURN_ID_LEN: usize = 64;

impl ChatRuns {
    fn book(&self) -> Result<std::sync::MutexGuard<'_, RunBook>, AppError> {
        self.book.lock().map_err(|_| AppError::Database {
            message: "Chat run registry lock poisoned".to_string(),
        })
    }

    /// Registers a turn. The returned guard removes it again on every exit path.
    pub fn begin(&self, turn_id: &str) -> Result<ChatRun<'_>, AppError> {
        if turn_id.is_empty() || turn_id.len() > MAX_TURN_ID_LEN {
            return Err(AppError::Validation {
                message: "turn_id must be 1-64 characters".to_string(),
                field: Some("turn_id".to_string()),
            });
        }

        let mut book = self.book()?;
        if book.live.contains_key(turn_id) {
            return Err(AppError::Validation {
                message: "That chat turn is already running".to_string(),
                field: Some("turn_id".to_string()),
            });
        }

        let token = CancellationToken::new();
        if book.cancelled_early.remove(turn_id) {
            token.cancel();
        }
        book.live.insert(turn_id.to_string(), token.clone());

        Ok(ChatRun {
            runs: self,
            turn_id: turn_id.to_string(),
            token,
        })
    }

    pub fn cancel(&self, turn_id: &str) -> Result<(), AppError> {
        let mut book = self.book()?;
        match book.live.get(turn_id) {
            Some(token) => token.cancel(),
            None => {
                if book.cancelled_early.len() >= EARLY_CANCEL_LIMIT {
                    book.cancelled_early.clear();
                }
                book.cancelled_early.insert(turn_id.to_string());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn live_count(&self) -> usize {
        self.book().map(|book| book.live.len()).unwrap_or(0)
    }
}

pub struct ChatRun<'a> {
    runs: &'a ChatRuns,
    turn_id: String,
    token: CancellationToken,
}

impl ChatRun<'_> {
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for ChatRun<'_> {
    fn drop(&mut self) {
        if let Ok(mut book) = self.runs.book.lock() {
            book.live.remove(&self.turn_id);
        }
    }
}

/// What the user has seen of the current model step, so a Stop can save it.
///
/// Fed from the events the sink actually sends rather than from the model's raw text: a held action
/// fence or a swallowed tool call was never visible, and must not be persisted as if it were.
#[derive(Default)]
pub struct VisibleText {
    text: Mutex<String>,
}

impl VisibleText {
    pub fn observe(&self, event: &ChatStreamEvent) {
        let Ok(mut text) = self.text.lock() else {
            return;
        };
        match event {
            ChatStreamEvent::TextDelta { text: delta } => text.push_str(delta),
            ChatStreamEvent::ToolStarted { .. } | ChatStreamEvent::StepStarted => text.clear(),
            _ => {}
        }
    }

    pub fn take(&self) -> String {
        self.text
            .lock()
            .map(|mut text| std::mem::take(&mut *text))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ACTION_FENCE: &str = "```action\n{\"action\":true}\n```";
    const TOOL_FENCE: &str = "```tool_call\n{\"tool\":\"query_expenses\",\"params\":{}}\n```";

    fn run(deltas: &[&str]) -> Vec<GateOutput> {
        let mut gate = FenceGate::new();
        let mut out = Vec::new();
        for delta in deltas {
            out.extend(gate.push(delta));
        }
        out.extend(gate.finish());

        let mut merged: Vec<GateOutput> = Vec::new();
        for item in out {
            match (merged.last_mut(), item) {
                (Some(GateOutput::Text(last)), GateOutput::Text(next)) => last.push_str(&next),
                (_, item) => merged.push(item),
            }
        }
        merged
    }

    fn text(value: &str) -> GateOutput {
        GateOutput::Text(value.to_string())
    }

    #[test]
    fn a_tool_fence_is_swallowed_at_every_split_position() {
        for split in 0..=TOOL_FENCE.len() {
            let (head, tail) = TOOL_FENCE.split_at(split);
            assert_eq!(run(&[head, tail]), vec![], "split at {split}");
        }
    }

    #[test]
    fn an_action_fence_is_held_and_released_whole_at_every_split_position() {
        for split in 0..=ACTION_FENCE.len() {
            let (head, tail) = ACTION_FENCE.split_at(split);
            assert_eq!(
                run(&[head, tail]),
                vec![GateOutput::ActionPending, text(ACTION_FENCE)],
                "split at {split}"
            );
        }
    }

    #[test]
    fn whitespace_before_a_fence_is_not_shown() {
        assert_eq!(run(&["\n  ", TOOL_FENCE]), vec![]);
        assert_eq!(
            run(&["  \n", ACTION_FENCE]),
            vec![GateOutput::ActionPending, text(ACTION_FENCE)]
        );
    }

    #[test]
    fn plain_text_flows_through_without_its_leading_whitespace() {
        assert_eq!(
            run(&["\n", "You spent ", "$40."]),
            vec![text("You spent $40.")]
        );
    }

    #[test]
    fn a_fence_after_prose_keeps_the_prose_and_hides_the_fence() {
        assert_eq!(
            run(&["Let me check.\n", TOOL_FENCE]),
            vec![text("Let me check.\n")]
        );
        assert_eq!(
            run(&["Sure.\n", ACTION_FENCE]),
            vec![
                text("Sure.\n"),
                GateOutput::ActionPending,
                text(ACTION_FENCE)
            ]
        );
    }

    #[test]
    fn text_after_a_closed_action_fence_still_flows() {
        assert_eq!(
            run(&[ACTION_FENCE, "\nConfirm below."]),
            vec![
                GateOutput::ActionPending,
                text(&format!("{ACTION_FENCE}\nConfirm below."))
            ]
        );
    }

    #[test]
    fn an_unterminated_action_fence_is_released_when_the_stream_ends() {
        assert_eq!(
            run(&["```action\n{\"action\":"]),
            vec![GateOutput::ActionPending, text("```action\n{\"action\":")]
        );
    }

    #[test]
    fn a_partial_marker_at_the_end_of_the_stream_is_released_as_text() {
        assert_eq!(run(&["Cost: ``"]), vec![text("Cost: ``")]);
        assert_eq!(
            run(&["```sql\nselect 1\n```"]),
            vec![text("```sql\nselect 1\n```")]
        );
    }

    #[test]
    fn multibyte_text_next_to_a_held_tail_is_not_split_mid_character() {
        assert_eq!(run(&["café ``", "`tool_call\n{}```"]), vec![text("café ")]);
    }

    #[test]
    fn events_serialize_with_a_snake_case_type_tag() {
        let value = serde_json::to_value(ChatStreamEvent::ToolFinished {
            call_id: "call_1".to_string(),
            tool: "query_expenses".to_string(),
            summary: ToolSummary {
                applied: json!({ "limit": 50 }),
                row_count: 3,
                truncated: false,
            },
        })
        .unwrap();

        assert_eq!(value["type"], "tool_finished");
        assert_eq!(value["summary"]["row_count"], 3);
        assert_eq!(
            serde_json::to_value(ChatStreamEvent::Finished {
                reason: FinishReason::Stopped
            })
            .unwrap(),
            json!({ "type": "finished", "reason": "stopped" })
        );
    }

    #[test]
    fn a_failed_event_carries_the_serialized_app_error() {
        let value = serde_json::to_value(ChatStreamEvent::Failed {
            error: AppError::NotConfigured,
        })
        .unwrap();

        assert_eq!(value["type"], "failed");
        assert_eq!(value["error"]["type"], "not_configured");
    }

    #[test]
    fn a_run_is_removed_from_the_registry_when_its_guard_drops() {
        let runs = ChatRuns::default();
        {
            let run = runs.begin("turn-1").unwrap();
            assert_eq!(runs.live_count(), 1);
            runs.cancel("turn-1").unwrap();
            assert!(run.token().is_cancelled());
        }
        assert_eq!(runs.live_count(), 0);
        assert!(runs.begin("turn-1").is_ok());
    }

    #[test]
    fn a_cancel_that_arrives_before_the_turn_registers_still_stops_it() {
        let runs = ChatRuns::default();
        runs.cancel("turn-2").unwrap();

        let run = runs.begin("turn-2").unwrap();

        assert!(run.token().is_cancelled());
        assert!(!runs.begin("turn-3").unwrap().token().is_cancelled());
    }

    #[test]
    fn a_running_turn_id_cannot_be_registered_twice() {
        let runs = ChatRuns::default();
        let _first = runs.begin("turn-4").unwrap();

        assert!(matches!(
            runs.begin("turn-4"),
            Err(AppError::Validation { .. })
        ));
        assert!(runs.begin("").is_err());
    }

    #[test]
    fn the_visible_text_forgets_a_step_that_ended_in_a_tool_call() {
        let seen = VisibleText::default();
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "Checking. ".to_string(),
        });
        seen.observe(&ChatStreamEvent::ToolStarted {
            call_id: "call_1".to_string(),
            tool: "query_expenses".to_string(),
        });
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "You spent ".to_string(),
        });
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "$40".to_string(),
        });

        assert_eq!(seen.take(), "You spent $40");
        assert_eq!(seen.take(), "");
    }
}

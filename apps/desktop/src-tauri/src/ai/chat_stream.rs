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

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::ai::action_preview::ActionPreview;
use crate::ai::memory::MemoryAction;
use crate::db::ai_memory::ScopeKind;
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
    /// A lookup began: the model started writing the call (hosted and BYO both stream it), so the
    /// step shows while the input is still arriving.
    ToolStarted {
        call_id: String,
        tool: String,
    },
    /// `is_error` steps carry an empty summary: the model got an error result, and the UI shows
    /// them in their own style rather than as a lookup that found nothing.
    ToolFinished {
        call_id: String,
        tool: String,
        summary: ToolSummary,
        is_error: bool,
    },
    /// A valid, read-only-checked proposal. The turn ends here: nothing is written until the user
    /// confirms it by `call_id`, and the webview never supplies the parameters.
    ActionProposed {
        call_id: String,
        action_type: String,
        preview: ActionPreview,
    },
    /// A note was saved, rewritten or deleted. Carries no content: the answer already says it, and
    /// `call_id` is all the webview sends back to undo it.
    MemoryChanged {
        call_id: String,
        action: MemoryAction,
        scope: ScopeKind,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// The model still asked for a lookup on its last permitted call. What it wrote is kept, and
    /// the UI says the answer stopped after several lookups.
    LookupLimit,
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
            // Not on `ToolStarted`: the text before a call is persisted with the call's row, which
            // happens once the reply is whole. A Stop while the call is still streaming has saved
            // nothing yet, so that text is exactly what the Stop must keep.
            ChatStreamEvent::StepStarted | ChatStreamEvent::ActionProposed { .. } => text.clear(),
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
            is_error: false,
        })
        .unwrap();

        assert_eq!(value["type"], "tool_finished");
        assert_eq!(value["summary"]["row_count"], 3);
        assert_eq!(value["is_error"], false);
        assert_eq!(
            serde_json::to_value(ChatStreamEvent::Finished {
                reason: FinishReason::Stopped
            })
            .unwrap(),
            json!({ "type": "finished", "reason": "stopped" })
        );
    }

    #[test]
    fn a_memory_event_carries_the_call_id_the_action_and_the_scope_and_nothing_else() {
        let value = serde_json::to_value(ChatStreamEvent::MemoryChanged {
            call_id: "toolu_1".to_string(),
            action: MemoryAction::Add,
            scope: ScopeKind::Shared,
        })
        .unwrap();

        assert_eq!(
            value,
            json!({ "type": "memory_changed", "call_id": "toolu_1", "action": "add", "scope": "shared" })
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
    fn the_visible_text_forgets_a_step_once_the_next_one_starts() {
        let seen = VisibleText::default();
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "Checking. ".to_string(),
        });
        seen.observe(&ChatStreamEvent::ToolStarted {
            call_id: "call_1".to_string(),
            tool: "query_expenses".to_string(),
        });
        seen.observe(&ChatStreamEvent::StepStarted);
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "You spent ".to_string(),
        });
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "$40".to_string(),
        });

        assert_eq!(seen.take(), "You spent $40");
        assert_eq!(seen.take(), "");
    }

    #[test]
    fn a_stop_while_a_call_is_still_streaming_keeps_the_text_written_before_it() {
        let seen = VisibleText::default();
        seen.observe(&ChatStreamEvent::TextDelta {
            text: "Let me check both months.".to_string(),
        });
        seen.observe(&ChatStreamEvent::ToolStarted {
            call_id: "call_1".to_string(),
            tool: "query_expenses".to_string(),
        });

        assert_eq!(seen.take(), "Let me check both months.");
    }
}

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::error::AppError;

#[derive(Debug, Clone, Serialize)]
pub struct ChatConversation {
    pub id: i64,
    pub title: Option<String>,
    pub agent_id: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatMessage {
    pub id: i64,
    pub conversation_id: i64,
    pub role: String,
    pub content: String,
    pub message_type: String,
    pub created_at: String,
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
pub fn create_conversation(
    conn: &Connection,
    title: Option<&str>,
    agent_id: &str,
) -> Result<ChatConversation, AppError> {
    conn.execute(
        "INSERT INTO chat_conversations (title, agent_id) VALUES (?1, ?2)",
        params![title, agent_id],
    )?;
    let id = conn.last_insert_rowid();
    conn.query_row(
        "SELECT id, title, agent_id, created_at, updated_at FROM chat_conversations WHERE id = ?1",
        params![id],
        |row| {
            Ok(ChatConversation {
                id: row.get(0)?,
                title: row.get(1)?,
                agent_id: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        },
    )
    .map_err(AppError::from)
}

pub fn list_conversations_by_agent(
    conn: &Connection,
    agent_id: &str,
) -> Result<Vec<ChatConversation>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, title, agent_id, created_at, updated_at FROM chat_conversations WHERE agent_id = ?1 ORDER BY updated_at DESC",
    )?;
    let conversations = stmt
        .query_map(params![agent_id], |row| {
            Ok(ChatConversation {
                id: row.get(0)?,
                title: row.get(1)?,
                agent_id: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(conversations)
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
pub fn insert_message(
    conn: &Connection,
    conversation_id: i64,
    role: &str,
    content: &str,
    message_type: &str,
) -> Result<ChatMessage, AppError> {
    conn.execute(
        "INSERT INTO chat_messages (conversation_id, role, content, message_type) VALUES (?1, ?2, ?3, ?4)",
        params![conversation_id, role, content, message_type],
    )?;
    let id = conn.last_insert_rowid();

    // Update conversation updated_at
    conn.execute(
        "UPDATE chat_conversations SET updated_at = datetime('now') WHERE id = ?1",
        params![conversation_id],
    )?;

    conn.query_row(
        "SELECT id, conversation_id, role, content, message_type, created_at FROM chat_messages WHERE id = ?1",
        params![id],
        |row| {
            Ok(ChatMessage {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                message_type: row.get(4)?,
                created_at: row.get(5)?,
            })
        },
    )
    .map_err(AppError::from)
}

fn map_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatMessage> {
    Ok(ChatMessage {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        role: row.get(2)?,
        content: row.get(3)?,
        message_type: row.get(4)?,
        created_at: row.get(5)?,
    })
}

// Internal tool payloads from earlier turns can contaminate later answers with stale
// ids, so the AI only ever sees conversational turns plus the in-flight tool exchange.
pub fn get_conversation_messages_for_ai(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Vec<ChatMessage>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, role, content, message_type, created_at
         FROM chat_messages
         WHERE conversation_id = ?1
           AND (
             message_type = 'chat'
             OR id > COALESCE(
               (SELECT MAX(id) FROM chat_messages
                WHERE conversation_id = ?1 AND message_type = 'chat'),
               0
             )
           )
         ORDER BY id ASC",
    )?;

    let messages = stmt
        .query_map(params![conversation_id], map_message_row)?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(messages)
}

/// Every stored row of a conversation, tool exchanges included, oldest first. Display only: the
/// model's history goes through `get_conversation_messages_for_ai`.
pub fn get_conversation_messages_all(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Vec<ChatMessage>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, role, content, message_type, created_at FROM chat_messages WHERE conversation_id = ?1 ORDER BY id ASC",
    )?;

    let messages = stmt
        .query_map(params![conversation_id], map_message_row)?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(messages)
}

/// A conversation's tool rows (`tool_call` and `tool_result`), oldest first. How a proposal is found
/// again by its id, and how a second confirm of it is noticed.
pub fn get_tool_rows(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Vec<ChatMessage>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, role, content, message_type, created_at
         FROM chat_messages
         WHERE conversation_id = ?1 AND message_type IN ('tool_call', 'tool_result')
         ORDER BY id ASC",
    )?;

    let rows = stmt
        .query_map(params![conversation_id], map_message_row)?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows)
}

/// The agent a conversation belongs to, or `None` when there is no such conversation.
pub fn conversation_agent(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Option<String>, AppError> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT agent_id FROM chat_conversations WHERE id = ?1",
            params![conversation_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// The newest user question of a conversation and how many model answers follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LatestUserTurn {
    pub user_message_id: i64,
    /// `chat` rows from the assistant after the question. One is the model's answer; more mean the
    /// turn was acted on (a confirmed or cancelled card appends its own note).
    pub answers: i64,
}

pub fn latest_user_turn(
    conn: &Connection,
    conversation_id: i64,
) -> Result<Option<LatestUserTurn>, AppError> {
    use rusqlite::OptionalExtension;

    let user_message_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM chat_messages
             WHERE conversation_id = ?1 AND role = 'user' AND message_type = 'chat'
             ORDER BY id DESC LIMIT 1",
            params![conversation_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(user_message_id) = user_message_id else {
        return Ok(None);
    };

    let answers: i64 = conn.query_row(
        "SELECT COUNT(*) FROM chat_messages
         WHERE conversation_id = ?1 AND id > ?2 AND role = 'assistant' AND message_type = 'chat'",
        params![conversation_id, user_message_id],
        |row| row.get(0),
    )?;

    Ok(Some(LatestUserTurn {
        user_message_id,
        answers,
    }))
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`, so sync
// captures each deleted row as a tombstone.
//
/// Drops everything the conversation holds after `message_id`: the answer and the tool exchange
/// that produced it. Regenerate's only use.
pub fn delete_messages_after(
    conn: &Connection,
    conversation_id: i64,
    message_id: i64,
) -> Result<usize, AppError> {
    let deleted = conn.execute(
        "DELETE FROM chat_messages WHERE conversation_id = ?1 AND id > ?2",
        params![conversation_id, message_id],
    )?;
    if deleted > 0 {
        conn.execute(
            "UPDATE chat_conversations SET updated_at = datetime('now') WHERE id = ?1",
            params![conversation_id],
        )?;
    }
    Ok(deleted)
}

pub fn conversation_exists(conn: &Connection, conversation_id: i64) -> Result<bool, AppError> {
    let result = conn.query_row(
        "SELECT 1 FROM chat_conversations WHERE id = ?1",
        params![conversation_id],
        |_| Ok(()),
    );
    match result {
        Ok(()) => Ok(true),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
        Err(e) => Err(AppError::from(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn setup_test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chat_conversations (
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
            );",
        )
        .unwrap();
        conn
    }

    /// What a reader of the conversation sees: the conversational rows, not the tool exchange.
    fn displayed(conn: &Connection, conversation_id: i64) -> Result<Vec<ChatMessage>, AppError> {
        Ok(get_conversation_messages_all(conn, conversation_id)?
            .into_iter()
            .filter(|m| m.message_type == "chat")
            .collect())
    }

    #[test]
    fn test_conversation_exists_returns_true_for_existing_id() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("test"), "budget-helper").unwrap();
        assert!(conversation_exists(&conn, conv.id).unwrap());
    }

    #[test]
    fn test_conversation_exists_returns_false_for_missing_id() {
        let conn = setup_test_db();
        assert!(!conversation_exists(&conn, 999).unwrap());
    }

    #[test]
    fn test_conversation_exists_returns_false_for_zero() {
        let conn = setup_test_db();
        assert!(!conversation_exists(&conn, 0).unwrap());
    }

    #[test]
    fn test_create_conversation_with_agent_id() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("test"), "budget-helper").unwrap();
        assert_eq!(conv.agent_id, "budget-helper");
        assert_eq!(conv.title, Some("test".to_string()));
    }

    #[test]
    fn test_list_conversations_by_agent_returns_scoped_results() {
        let conn = setup_test_db();
        let conv1 = create_conversation(&conn, Some("conv1"), "budget-helper").unwrap();
        let conv2 = create_conversation(&conn, Some("conv2"), "budget-helper").unwrap();
        create_conversation(&conn, Some("conv3"), "other-agent").unwrap();

        // Make conv1 older so we can assert descending order
        conn.execute(
            "UPDATE chat_conversations SET updated_at = datetime('now', '-1 minute') WHERE id = ?1",
            params![conv1.id],
        )
        .unwrap();

        let results = list_conversations_by_agent(&conn, "budget-helper").unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|c| c.agent_id == "budget-helper"));
        // Verify descending updated_at order: newer conv2 should come first
        assert_eq!(results[0].id, conv2.id);
        assert_eq!(results[1].id, conv1.id);
    }

    #[test]
    fn test_existing_conversation_agent_id_unchanged() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("my chat"), "budget-helper").unwrap();

        // Retrieve the stored agent_id directly from the DB and confirm it was not mutated
        let stored_agent_id: String = conn
            .query_row(
                "SELECT agent_id FROM chat_conversations WHERE id = ?1",
                params![conv.id],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(stored_agent_id, "budget-helper");
    }

    #[test]
    fn test_list_conversations_by_agent_empty() {
        let conn = setup_test_db();
        let results = list_conversations_by_agent(&conn, "budget-helper").unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn test_create_conversation_stores_title() {
        let conn = setup_test_db();
        let long_msg = "This is a very long message that should be truncated at forty chars";
        let title: String = long_msg.chars().take(40).collect();
        let title = title.trim().to_string();
        let conv = create_conversation(&conn, Some(&title), "budget-helper").unwrap();
        // First 40 chars: "This is a very long message that should " -> trimmed removes trailing space
        assert_eq!(
            conv.title,
            Some("This is a very long message that should".to_string())
        );
    }

    #[test]
    fn ai_history_excludes_tool_messages_from_earlier_turns() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        insert_message(&conn, conv.id, "user", "cloud costs?", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "stale tool call", "tool_call").unwrap();
        insert_message(
            &conn,
            conv.id,
            "user",
            "stale tool result id=7",
            "tool_result",
        )
        .unwrap();
        insert_message(&conn, conv.id, "assistant", "Cloud was $12.00", "chat").unwrap();
        insert_message(&conn, conv.id, "user", "vacation expenses?", "chat").unwrap();
        insert_message(
            &conn,
            conv.id,
            "assistant",
            "current tool call",
            "tool_call",
        )
        .unwrap();
        insert_message(&conn, conv.id, "user", "current tool result", "tool_result").unwrap();

        let ai = get_conversation_messages_for_ai(&conn, conv.id).unwrap();

        let contents: Vec<&str> = ai.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(
            contents,
            vec![
                "cloud costs?",
                "Cloud was $12.00",
                "vacation expenses?",
                "current tool call",
                "current tool result",
            ]
        );
    }

    #[test]
    fn ai_history_keeps_role_alternation_for_the_current_tool_exchange() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        insert_message(&conn, conv.id, "user", "vacation expenses?", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "tool call", "tool_call").unwrap();
        insert_message(&conn, conv.id, "user", "tool result", "tool_result").unwrap();

        let roles: Vec<String> = get_conversation_messages_for_ai(&conn, conv.id)
            .unwrap()
            .into_iter()
            .map(|m| m.role)
            .collect();

        assert_eq!(roles, vec!["user", "assistant", "user"]);
    }

    #[test]
    fn ai_history_drops_tool_messages_left_over_from_a_failed_turn() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        insert_message(&conn, conv.id, "user", "cloud costs?", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "orphan tool call", "tool_call").unwrap();
        insert_message(&conn, conv.id, "user", "orphan tool result", "tool_result").unwrap();
        insert_message(&conn, conv.id, "user", "vacation expenses?", "chat").unwrap();

        let contents: Vec<String> = get_conversation_messages_for_ai(&conn, conv.id)
            .unwrap()
            .into_iter()
            .map(|m| m.content)
            .collect();

        assert_eq!(contents, vec!["cloud costs?", "vacation expenses?"]);
    }

    #[test]
    fn ai_history_returns_chat_only_when_no_tool_exchange_is_in_flight() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        insert_message(&conn, conv.id, "user", "hi", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "hello", "chat").unwrap();

        let ai = get_conversation_messages_for_ai(&conn, conv.id).unwrap();

        assert_eq!(ai.len(), 2);
        assert!(ai.iter().all(|m| m.message_type == "chat"));
    }

    #[test]
    fn ai_history_is_empty_for_a_conversation_with_no_messages() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        assert!(get_conversation_messages_for_ai(&conn, conv.id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn display_history_still_hides_the_current_tool_exchange() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        insert_message(&conn, conv.id, "user", "vacation expenses?", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "tool call", "tool_call").unwrap();
        insert_message(&conn, conv.id, "user", "tool result", "tool_result").unwrap();

        let display = displayed(&conn, conv.id).unwrap();

        assert_eq!(display.len(), 1);
        assert_eq!(display[0].content, "vacation expenses?");
    }

    #[test]
    fn stored_history_still_retains_every_tool_message() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();

        insert_message(&conn, conv.id, "user", "cloud costs?", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "stale tool call", "tool_call").unwrap();
        insert_message(&conn, conv.id, "user", "stale tool result", "tool_result").unwrap();
        insert_message(&conn, conv.id, "assistant", "Cloud was $12.00", "chat").unwrap();
        insert_message(&conn, conv.id, "user", "vacation expenses?", "chat").unwrap();

        let stored: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chat_messages WHERE conversation_id = ?1",
                params![conv.id],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(stored, 5);
    }

    #[test]
    fn latest_user_turn_counts_only_the_answers_after_the_newest_question() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();
        assert_eq!(latest_user_turn(&conn, conv.id).unwrap(), None);

        insert_message(&conn, conv.id, "user", "first", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "one", "chat").unwrap();
        let question = insert_message(&conn, conv.id, "user", "second", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "tool call", "tool_call").unwrap();
        insert_message(&conn, conv.id, "user", "tool result", "tool_result").unwrap();

        let turn = latest_user_turn(&conn, conv.id).unwrap().unwrap();
        assert_eq!(turn.user_message_id, question.id);
        assert_eq!(turn.answers, 0);

        insert_message(&conn, conv.id, "assistant", "answer", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "Done.", "chat").unwrap();
        assert_eq!(
            latest_user_turn(&conn, conv.id).unwrap().unwrap().answers,
            2
        );
    }

    #[test]
    fn delete_messages_after_removes_only_the_rows_after_the_question() {
        let conn = setup_test_db();
        let conv = create_conversation(&conn, Some("c"), "budget-helper").unwrap();
        let other = create_conversation(&conn, Some("other"), "budget-helper").unwrap();
        insert_message(&conn, conv.id, "user", "first", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "one", "chat").unwrap();
        let question = insert_message(&conn, conv.id, "user", "second", "chat").unwrap();
        insert_message(&conn, conv.id, "assistant", "tool call", "tool_call").unwrap();
        insert_message(&conn, conv.id, "user", "tool result", "tool_result").unwrap();
        insert_message(&conn, conv.id, "assistant", "answer", "chat").unwrap();
        insert_message(&conn, other.id, "assistant", "elsewhere", "chat").unwrap();

        let deleted = delete_messages_after(&conn, conv.id, question.id).unwrap();

        assert_eq!(deleted, 3);
        let remaining: Vec<String> = displayed(&conn, conv.id)
            .unwrap()
            .into_iter()
            .map(|m| m.content)
            .collect();
        assert_eq!(remaining, vec!["first", "one", "second"]);
        assert_eq!(displayed(&conn, other.id).unwrap().len(), 1);
        assert_eq!(
            delete_messages_after(&conn, conv.id, question.id).unwrap(),
            0
        );
    }
}

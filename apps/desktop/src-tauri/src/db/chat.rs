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

/// One earlier message that matched a search, with where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageHit {
    pub conversation_id: i64,
    pub title: Option<String>,
    /// `YYYY-MM-DD`, from the message's own timestamp.
    pub date: String,
    pub snippet: String,
}

/// Words searched at most, and rows read before they are folded to one hit per conversation.
const MAX_SEARCH_WORDS: usize = 8;
const SEARCH_ROW_WINDOW: i64 = 60;
const MAX_SNIPPET_CHARS: usize = 300;
/// The shortest word worth matching. Anything shorter matches nearly everything.
const MIN_SEARCH_WORD_CHARS: usize = 3;

/// `LIKE` patterns for the words of a query: words of three characters or more (split on
/// whitespace, edge punctuation trimmed), with `%`, `_` and the escape character made literal. Lower-cased only for ASCII, because that is all `LIKE` folds.
fn like_patterns(query: &str) -> Vec<(String, String)> {
    let mut seen: Vec<(String, String)> = Vec::new();

    for word in query.split_whitespace() {
        let word = word.trim_matches(|c: char| ".,;:!?\"'()[]{}".contains(c));
        if word.chars().count() < MIN_SEARCH_WORD_CHARS {
            continue;
        }
        let word = word.to_ascii_lowercase();
        if seen.iter().any(|(known, _)| *known == word) {
            continue;
        }
        let escaped = word
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        seen.push((word, format!("%{escaped}%")));
        if seen.len() == MAX_SEARCH_WORDS {
            break;
        }
    }

    seen
}

/// Up to `limit` of the best-matching earlier messages with one agent, one per conversation.
///
/// Reads `chat` rows only (never a tool exchange) and only conversations of `agent_id`, which also
/// keeps the Home composer's out, since that is a different agent id. `current_conversation_id`
/// is left out: the model already has that conversation. A message matches when it, or its
/// conversation's title, contains any word of the query; more matched words rank first, then the
/// newest. `LIKE` ignores case for ASCII only, so an accented word must match exactly.
///
/// The active dataset's own connection is the only thing it reads.
pub fn search_messages(
    conn: &Connection,
    agent_id: &str,
    current_conversation_id: i64,
    query: &str,
    limit: usize,
) -> Result<Vec<MessageHit>, AppError> {
    let words = like_patterns(query);
    if words.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    // Placeholders only: ?1 agent, ?2 conversation to leave out, ?3 row window, ?4.. the patterns.
    let matches: Vec<String> = (0..words.len())
        .map(|index| {
            let slot = index + 4;
            format!(
                "(CASE WHEN m.content LIKE ?{slot} ESCAPE '\\' \
                 OR COALESCE(c.title, '') LIKE ?{slot} ESCAPE '\\' THEN 1 ELSE 0 END)"
            )
        })
        .collect();
    let sql = format!(
        "SELECT c.id, c.title, m.created_at, m.content, ({score}) AS score
         FROM chat_messages m
         JOIN chat_conversations c ON c.id = m.conversation_id
         WHERE c.agent_id = ?1 AND c.id <> ?2 AND m.message_type = 'chat' AND ({score}) > 0
         ORDER BY score DESC, m.id DESC
         LIMIT ?3",
        score = matches.join(" + ")
    );

    let mut bound: Vec<rusqlite::types::Value> = vec![
        agent_id.to_string().into(),
        current_conversation_id.into(),
        SEARCH_ROW_WINDOW.into(),
    ];
    bound.extend(words.iter().map(|(_, pattern)| pattern.clone().into()));

    let mut statement = conn.prepare(&sql)?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(bound), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let needles: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
    let mut hits: Vec<MessageHit> = Vec::new();
    for (conversation_id, title, created_at, content) in rows {
        if hits
            .iter()
            .any(|hit| hit.conversation_id == conversation_id)
        {
            continue;
        }
        hits.push(MessageHit {
            conversation_id,
            title,
            date: created_at.chars().take(10).collect(),
            snippet: snippet_around(&content, &needles),
        });
        if hits.len() == limit {
            break;
        }
    }

    Ok(hits)
}

/// At most [`MAX_SNIPPET_CHARS`] characters of `content`, centred on the first matched word.
fn snippet_around(content: &str, needles: &[&str]) -> String {
    let characters: Vec<char> = content.chars().collect();
    if characters.len() <= MAX_SNIPPET_CHARS {
        return content.to_string();
    }

    // ASCII lower-casing keeps every character where it was, so an index into the folded copy is
    // an index into the original.
    let folded: Vec<char> = characters.iter().map(|c| c.to_ascii_lowercase()).collect();
    let found = needles
        .iter()
        .filter_map(|needle| {
            let needle: Vec<char> = needle.chars().collect();
            folded
                .windows(needle.len())
                .position(|window| window == needle.as_slice())
        })
        .min()
        .unwrap_or(0);

    let start = found
        .saturating_sub(MAX_SNIPPET_CHARS / 2)
        .min(characters.len() - MAX_SNIPPET_CHARS);
    let mut snippet: String = characters[start..start + MAX_SNIPPET_CHARS]
        .iter()
        .collect();
    if start > 0 {
        snippet.insert(0, '…');
    }
    if start + MAX_SNIPPET_CHARS < characters.len() {
        snippet.push('…');
    }
    snippet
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

    fn conversation_with(conn: &Connection, agent: &str, title: &str, lines: &[&str]) -> i64 {
        let conv = create_conversation(conn, Some(title), agent).unwrap();
        for line in lines {
            insert_message(conn, conv.id, "user", line, "chat").unwrap();
        }
        conv.id
    }

    #[test]
    fn search_ranks_by_matched_words_then_recency_and_folds_to_one_hit_per_conversation() {
        let conn = setup_test_db();
        let one_word = conversation_with(&conn, "budget-helper", "Plans", &["my japan plans"]);
        let both = conversation_with(
            &conn,
            "budget-helper",
            "Savings",
            &["saving for the japan trip", "the japan trip again"],
        );
        let newer = conversation_with(&conn, "budget-helper", "Later", &["trip money"]);
        let current = conversation_with(&conn, "budget-helper", "Now", &["japan trip"]);

        let hits = search_messages(&conn, "budget-helper", current, "Japan trip", 5).unwrap();

        let order: Vec<i64> = hits.iter().map(|hit| hit.conversation_id).collect();
        assert_eq!(order, vec![both, newer, one_word]);
        assert_eq!(hits[0].title.as_deref(), Some("Savings"));
        assert_eq!(hits[0].date.len(), 10);
        assert!(
            !order.contains(&current),
            "the current conversation is left out"
        );
    }

    #[test]
    fn search_reads_only_this_agents_chat_rows_and_matches_titles() {
        let conn = setup_test_db();
        let current = conversation_with(&conn, "budget-helper", "Now", &["hello"]);
        conversation_with(
            &conn,
            "car-maintenance",
            "Civic",
            &["japan trip for the car"],
        );
        conversation_with(&conn, "home-composer", "Japan", &["japan trip widget"]);
        let titled = conversation_with(&conn, "budget-helper", "Japan fund", &["anything at all"]);
        let tooled = conversation_with(&conn, "budget-helper", "Tools", &["question"]);
        insert_message(
            &conn,
            tooled,
            "assistant",
            "{\"v\":1,\"text\":\"japan\"}",
            "tool_call",
        )
        .unwrap();
        insert_message(&conn, tooled, "user", "japan result", "tool_result").unwrap();

        let hits = search_messages(&conn, "budget-helper", current, "japan", 5).unwrap();

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].conversation_id, titled);
        assert!(
            search_messages(&conn, "car-maintenance", current, "japan", 5)
                .unwrap()
                .iter()
                .all(|hit| hit.title.as_deref() == Some("Civic"))
        );
    }

    #[test]
    fn search_escapes_like_wildcards_and_ignores_short_words() {
        let conn = setup_test_db();
        let current = conversation_with(&conn, "budget-helper", "Now", &["x"]);
        let percent = conversation_with(&conn, "budget-helper", "A", &["a 100% sure thing"]);
        let underscore = conversation_with(&conn, "budget-helper", "B", &["snake_case names"]);
        conversation_with(&conn, "budget-helper", "C", &["snakeXcase names"]);

        assert!(search_messages(&conn, "budget-helper", current, "%%%", 5)
            .unwrap()
            .is_empty());
        assert!(search_messages(&conn, "budget-helper", current, "_____", 5)
            .unwrap()
            .is_empty());
        assert!(search_messages(&conn, "budget-helper", current, "of in", 5)
            .unwrap()
            .is_empty());

        let literal = search_messages(&conn, "budget-helper", current, "snake_case", 5).unwrap();
        assert_eq!(
            literal
                .iter()
                .map(|hit| hit.conversation_id)
                .collect::<Vec<_>>(),
            vec![underscore],
            "an underscore is a character, not a wildcard"
        );
        let sure = search_messages(&conn, "budget-helper", current, "100%", 5).unwrap();
        assert_eq!(sure.len(), 1);
        assert_eq!(sure[0].conversation_id, percent);
    }

    #[test]
    fn a_snippet_is_at_most_300_characters_around_the_match() {
        let long = format!("{} needle {}", "a".repeat(500), "b".repeat(500));
        let snippet = snippet_around(&long, &["needle"]);

        assert!(snippet.contains("needle"));
        assert!(snippet.chars().count() <= MAX_SNIPPET_CHARS + 2);
        assert_eq!(snippet_around("short", &["short"]), "short");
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

//! What the chat assistants remember across conversations: short notes, either shared with every
//! chat agent or kept for one.
//!
//! The scope of a note is a Rust enum, so no call site can build a shared note that belongs to an
//! agent or an agent note that belongs to nobody (the table's own `CHECK` says the same thing from
//! the other side). The agent a write acts for always comes from the conversation row, never from
//! the model: [`MemoryScope::agent`] only accepts the id of a `Chat` agent, which is also what
//! keeps the Home composer out.
//!
//! A note is content. It never reaches a log line or an `AppError` (AD-11): the messages below say
//! what went wrong and never quote what the note said.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

use crate::ai::agents::{self, AgentKind};
use crate::db::audit as audit_db;
use crate::db::config;
use crate::db::ActiveDataset;
use crate::error::AppError;

/// The preference that switches memory on and off. A user setting, so it syncs like the others,
/// and it lives in the open dataset's `config`: a household dataset keeps its own value.
pub const ENABLED_KEY: &str = "ai_memory_enabled";

pub const MAX_SHARED_MEMORIES: i64 = 20;
pub const MAX_MEMORIES_PER_AGENT: i64 = 50;
pub const MAX_CONTENT_CHARS: usize = 500;

/// Whose a note is, as the wire and the stored undo data say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Shared,
    Agent,
}

impl ScopeKind {
    fn column(self) -> &'static str {
        match self {
            ScopeKind::Shared => "shared",
            ScopeKind::Agent => "agent",
        }
    }
}

/// Whose a new note is. An agent scope is always the id of a chat agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryScope {
    Shared,
    Agent(String),
}

impl MemoryScope {
    /// The scope of one chat agent's own notes. Refuses an unknown id and any agent that is not a
    /// chat agent (the Home composer is a surface, with no notes of its own).
    pub fn agent(agent_id: &str) -> Result<Self, AppError> {
        Ok(MemoryScope::Agent(chat_agent(agent_id)?.to_string()))
    }

    pub fn kind(&self) -> ScopeKind {
        match self {
            MemoryScope::Shared => ScopeKind::Shared,
            MemoryScope::Agent(_) => ScopeKind::Agent,
        }
    }
}

fn chat_agent(agent_id: &str) -> Result<&'static str, AppError> {
    let spec = agents::spec(agent_id)?;
    if spec.kind != AgentKind::Chat {
        return Err(AppError::Validation {
            message: "unknown agent id".to_string(),
            field: Some("agent_id".to_string()),
        });
    }
    Ok(spec.id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub id: i64,
    pub scope: ScopeKind,
    pub agent_id: Option<String>,
    pub content: String,
}

/// What one agent may see: the notes shared with every agent and the ones kept for it. These are
/// the only rows ever read for a prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisibleMemories {
    pub shared: Vec<Memory>,
    pub own: Vec<Memory>,
}

impl VisibleMemories {
    pub fn is_empty(&self) -> bool {
        self.shared.is_empty() && self.own.is_empty()
    }
}

/// On unless the user turned it off. Turning it off deletes nothing.
pub fn is_enabled(conn: &Connection) -> bool {
    config::get(conn, ENABLED_KEY).as_deref() != Some("false")
}

fn refused(message: impl Into<String>) -> AppError {
    AppError::Validation {
        message: message.into(),
        field: None,
    }
}

pub const UNKNOWN_ID: &str =
    "There is no note with that id. Use an id from the notes listed in the prompt.";
pub const SHARED_REFUSED: &str =
    "Shared notes can't contain amounts or account details. Save it for this assistant instead.";

static CURRENCY_WORD: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\b(cad|usd|dollars?|cents?)\b").unwrap());
static THOUSANDS_SEPARATOR: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(\d)[ ,.'\u{a0}\u{202f}](\d{3})").unwrap());
static DIGIT_RUN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\d{4,}").unwrap());

/// Whether a note may be shared with every assistant: no currency sign or code, no "dollars" or
/// "cents" (English and French spell them alike) and no run of four digits or more, which is how an
/// amount, an account or a card number shows up. A year trips the digit rule too, and that is an
/// accepted false positive: the note then stays with the agent.
///
/// A thousands separator does not hide a run: "5 000" and "5,000" count as one.
pub fn is_fit_to_share(content: &str) -> bool {
    if content.contains(['$', '€', '£', '¢']) || CURRENCY_WORD.is_match(content) {
        return false;
    }

    let mut joined = content.to_string();
    // Applied until stable, so "1 000 000" joins whole instead of in overlapping pairs.
    loop {
        let next = THOUSANDS_SEPARATOR
            .replace_all(&joined, "$1$2")
            .into_owned();
        if next == joined {
            break;
        }
        joined = next;
    }

    !DIGIT_RUN.is_match(&joined)
}

/// One line, trimmed, with every run of whitespace collapsed. A note is rendered into the prompt
/// one per line, so a newline in one would let the model (or text it copied) write its own heading
/// into the volatile block.
pub fn normalise_content(content: &str) -> Result<String, AppError> {
    let content = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if content.is_empty() {
        return Err(refused("A note can't be empty."));
    }
    if content.chars().count() > MAX_CONTENT_CHARS {
        return Err(refused(format!(
            "A note can be at most {MAX_CONTENT_CHARS} characters. Shorten it."
        )));
    }
    Ok(content)
}

fn row_to_memory(row: &rusqlite::Row<'_>) -> rusqlite::Result<Memory> {
    let scope: String = row.get(1)?;
    Ok(Memory {
        id: row.get(0)?,
        scope: if scope == "shared" {
            ScopeKind::Shared
        } else {
            ScopeKind::Agent
        },
        agent_id: row.get(2)?,
        content: row.get(3)?,
    })
}

const COLUMNS: &str = "id, scope, agent_id, content";

/// The notes `agent_id` may see, oldest first within each section.
pub fn for_agent(conn: &Connection, agent_id: &str) -> Result<VisibleMemories, AppError> {
    let agent_id = chat_agent(agent_id)?;

    let mut shared = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM ai_memories WHERE scope = 'shared' ORDER BY id ASC"
    ))?;
    let mut own = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM ai_memories WHERE scope = 'agent' AND agent_id = ?1 ORDER BY id ASC"
    ))?;

    let shared = shared
        .query_map([], row_to_memory)?
        .collect::<Result<_, _>>()?;
    let own = own
        .query_map(params![agent_id], row_to_memory)?
        .collect::<Result<_, _>>()?;

    Ok(VisibleMemories { shared, own })
}

pub fn count(conn: &Connection, scope: &MemoryScope) -> Result<i64, AppError> {
    Ok(match scope {
        MemoryScope::Shared => conn.query_row(
            "SELECT COUNT(*) FROM ai_memories WHERE scope = 'shared'",
            [],
            |row| row.get(0),
        )?,
        MemoryScope::Agent(agent_id) => conn.query_row(
            "SELECT COUNT(*) FROM ai_memories WHERE scope = 'agent' AND agent_id = ?1",
            params![agent_id],
            |row| row.get(0),
        )?,
    })
}

pub fn count_all(conn: &Connection) -> Result<i64, AppError> {
    Ok(conn.query_row("SELECT COUNT(*) FROM ai_memories", [], |row| row.get(0))?)
}

/// One note that `agent_id` may touch: a shared note, or one of its own. A note kept for another
/// agent is not found, which is how an id the model took from somewhere else is refused.
fn visible_note(conn: &Connection, agent_id: &str, id: i64) -> Result<Memory, AppError> {
    let agent_id = chat_agent(agent_id)?;
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM ai_memories
             WHERE id = ?1 AND (scope = 'shared' OR (scope = 'agent' AND agent_id = ?2))"
        ),
        params![id, agent_id],
        row_to_memory,
    )
    .optional()?
    .ok_or_else(|| refused(UNKNOWN_ID))
}

fn check_fit(scope: ScopeKind, content: &str) -> Result<(), AppError> {
    if scope == ScopeKind::Shared && !is_fit_to_share(content) {
        return Err(refused(SHARED_REFUSED));
    }
    Ok(())
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
//
// The caller records the audit row (entity `ai_memory`) once the write has committed, as every
// other audited entity does.
pub fn create(conn: &Connection, scope: &MemoryScope, content: &str) -> Result<Memory, AppError> {
    let content = normalise_content(content)?;
    check_fit(scope.kind(), &content)?;

    let (limit, full) = match scope {
        MemoryScope::Shared => (
            MAX_SHARED_MEMORIES,
            "The shared notes are full. Update or delete one first, or save this for this assistant only.",
        ),
        MemoryScope::Agent(_) => (
            MAX_MEMORIES_PER_AGENT,
            "This assistant's notes are full. Update or delete an existing note instead of adding one.",
        ),
    };
    if let MemoryScope::Agent(agent_id) = scope {
        chat_agent(agent_id)?;
    }
    if count(conn, scope)? >= limit {
        return Err(refused(full));
    }

    let (kind, agent_id) = match scope {
        MemoryScope::Shared => (ScopeKind::Shared, None),
        MemoryScope::Agent(agent_id) => (ScopeKind::Agent, Some(agent_id.as_str())),
    };
    conn.execute(
        "INSERT INTO ai_memories (scope, agent_id, content) VALUES (?1, ?2, ?3)",
        params![kind.column(), agent_id, content],
    )?;

    Ok(Memory {
        id: conn.last_insert_rowid(),
        scope: kind,
        agent_id: agent_id.map(str::to_string),
        content,
    })
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
//
/// Rewrites a note `agent_id` may touch and returns it as it was, which is what an undo restores.
pub fn update_content(
    conn: &Connection,
    agent_id: &str,
    id: i64,
    content: &str,
) -> Result<(Memory, Memory), AppError> {
    let content = normalise_content(content)?;
    let before = visible_note(conn, agent_id, id)?;
    check_fit(before.scope, &content)?;

    conn.execute(
        "UPDATE ai_memories SET content = ?1, updated_at = datetime('now') WHERE id = ?2",
        params![content, id],
    )?;

    let after = Memory {
        content,
        ..before.clone()
    };
    Ok((before, after))
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
//
/// Removes a note `agent_id` may touch and returns what it held.
pub fn delete(conn: &Connection, agent_id: &str, id: i64) -> Result<Memory, AppError> {
    let before = visible_note(conn, agent_id, id)?;
    conn.execute("DELETE FROM ai_memories WHERE id = ?1", params![id])?;
    Ok(before)
}

// CAPTURE-SANCTIONED (AD-3): every caller reaches this through `ActiveDataset::write`.
//
/// "Forget everything": both scopes, every agent. Never gated by a plan or a module.
pub fn delete_all(conn: &Connection) -> Result<usize, AppError> {
    Ok(conn.execute("DELETE FROM ai_memories", [])?)
}

/// The audit value of a change: scope, agent and content, as the user's own audit log keeps them.
pub fn audit_value(memory: &Memory) -> String {
    serde_json::json!({
        "scope": memory.scope,
        "agent_id": memory.agent_id,
        "content": memory.content,
    })
    .to_string()
}

/// Records the audit row of a change that has committed: entity `ai_memory`, with the note's
/// scope, agent and content as the value.
///
/// Left out where the audit log travels and the notes do not. In household view `audit_log` is
/// shared with the other member while the notes stay on this computer, so an audit row holding a
/// note's text would publish it, and a household memory write must leave nothing in `sync_log`.
pub fn record_audit(
    active: &ActiveDataset,
    action: &str,
    id: i64,
    before: Option<&Memory>,
    after: Option<&Memory>,
) {
    if let Some(registry) = active.scoped_registry() {
        if registry.travels("audit_log") && !registry.travels("ai_memories") {
            return;
        }
    }

    audit_db::record(
        active,
        "ai_memory",
        id,
        action,
        before.map(audit_value).as_deref(),
        after.map(audit_value).as_deref(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::run_migrations;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        run_migrations(&conn).unwrap();
        conn
    }

    fn budget() -> MemoryScope {
        MemoryScope::agent("budget-helper").unwrap()
    }

    fn car() -> MemoryScope {
        MemoryScope::agent("car-maintenance").unwrap()
    }

    #[test]
    fn only_a_chat_agent_can_own_notes() {
        assert!(MemoryScope::agent("budget-helper").is_ok());
        assert!(MemoryScope::agent("home-composer").is_err());
        assert!(MemoryScope::agent("nobody").is_err());
        assert!(for_agent(&conn(), "home-composer").is_err());
    }

    #[test]
    fn the_table_refuses_a_scope_and_agent_that_do_not_pair() {
        let conn = conn();
        for (scope, agent) in [
            ("shared", Some("budget-helper")),
            ("agent", None),
            ("other", None),
        ] {
            assert!(
                conn.execute(
                    "INSERT INTO ai_memories (scope, agent_id, content) VALUES (?1, ?2, 'x')",
                    params![scope, agent],
                )
                .is_err(),
                "{scope} {agent:?}"
            );
        }
        for content in ["", &"x".repeat(501)] {
            assert!(conn
                .execute(
                    "INSERT INTO ai_memories (scope, content) VALUES ('shared', ?1)",
                    params![content],
                )
                .is_err());
        }
        assert_eq!(count_all(&conn).unwrap(), 0);
    }

    #[test]
    fn each_scope_has_its_own_limit_and_one_agent_does_not_block_another() {
        let conn = conn();
        for index in 0..MAX_SHARED_MEMORIES {
            create(
                &conn,
                &MemoryScope::Shared,
                &format!("prefers short {index}"),
            )
            .unwrap();
        }
        assert!(create(&conn, &MemoryScope::Shared, "one more").is_err());

        for index in 0..MAX_MEMORIES_PER_AGENT {
            create(&conn, &budget(), &format!("goal {index}")).unwrap();
        }
        assert!(create(&conn, &budget(), "one more").is_err());

        create(&conn, &car(), "drives a lot").expect("another agent is not blocked");
        assert_eq!(count(&conn, &MemoryScope::Shared).unwrap(), 20);
        assert_eq!(count(&conn, &budget()).unwrap(), 50);
    }

    #[test]
    fn a_note_is_one_trimmed_line_of_at_most_500_characters() {
        let conn = conn();
        let note = create(&conn, &budget(), "  likes\n## Heading\r\n  short  ").unwrap();
        assert_eq!(note.content, "likes ## Heading short");

        assert!(create(&conn, &budget(), "   ").is_err());
        assert!(create(&conn, &budget(), &"é".repeat(501)).is_err());
        assert!(create(&conn, &budget(), &"é".repeat(500)).is_ok());
    }

    #[test]
    fn an_agent_sees_the_shared_notes_and_its_own_and_never_another_agents() {
        let conn = conn();
        create(&conn, &MemoryScope::Shared, "prefers short answers").unwrap();
        create(&conn, &budget(), "saving for Japan").unwrap();
        create(&conn, &car(), "drives 20000 km a year").unwrap();

        let budget_sees = for_agent(&conn, "budget-helper").unwrap();
        assert_eq!(budget_sees.shared.len(), 1);
        assert_eq!(budget_sees.own.len(), 1);
        assert_eq!(budget_sees.own[0].content, "saving for Japan");

        let car_sees = for_agent(&conn, "car-maintenance").unwrap();
        assert_eq!(car_sees.shared, budget_sees.shared);
        assert_eq!(car_sees.own.len(), 1);
        assert_eq!(car_sees.own[0].content, "drives 20000 km a year");
    }

    #[test]
    fn another_agents_note_is_an_unknown_id_for_update_and_delete() {
        let conn = conn();
        let note = create(&conn, &budget(), "saving for Japan").unwrap();

        for result in [
            update_content(&conn, "car-maintenance", note.id, "changed").map(|_| ()),
            delete(&conn, "car-maintenance", note.id).map(|_| ()),
        ] {
            match result {
                Err(AppError::Validation { message, .. }) => assert_eq!(message, UNKNOWN_ID),
                other => panic!("expected an unknown id, got {other:?}"),
            }
        }
        assert_eq!(
            for_agent(&conn, "budget-helper").unwrap().own[0].content,
            "saving for Japan"
        );
        assert!(delete(&conn, "budget-helper", 9999).is_err());
    }

    #[test]
    fn any_agent_may_update_or_delete_a_shared_note() {
        let conn = conn();
        let note = create(&conn, &MemoryScope::Shared, "lives in Quebec").unwrap();

        let (before, after) =
            update_content(&conn, "car-maintenance", note.id, "lives in Montreal").unwrap();
        assert_eq!(before.content, "lives in Quebec");
        assert_eq!(after.content, "lives in Montreal");

        let removed = delete(&conn, "budget-helper", note.id).unwrap();
        assert_eq!(removed.content, "lives in Montreal");
        assert_eq!(count_all(&conn).unwrap(), 0);
    }

    #[test]
    fn a_shared_note_refuses_amounts_and_account_details_and_an_agent_note_does_not() {
        for refused in [
            "saving $5,000",
            "saving 40 $",
            "earns 3000€",
            "has £200",
            "50¢ a day",
            "earns 4000 CAD",
            "paid in usd",
            "owes 40 dollars",
            "owes forty Dollar",
            "a few cents",
            "des dollars",
            "salary 5 000",
            "salary 5,000",
            "card 4242424242424242",
            "born 1980",
            "balance 1 000 000",
        ] {
            assert!(!is_fit_to_share(refused), "{refused}");
        }
        for fine in [
            "prefers short answers with a table",
            "lives in Quebec",
            "has 2 kids and 3 cars",
            "an academic decade",
            "retired",
            "préfère les réponses courtes",
        ] {
            assert!(is_fit_to_share(fine), "{fine}");
        }

        let conn = conn();
        for content in ["saving $5,000 for Japan", "earns 4000 CAD", "paid in 2027"] {
            assert!(create(&conn, &MemoryScope::Shared, content).is_err());
            assert!(create(&conn, &budget(), content).is_ok());
        }
        let shared = create(&conn, &MemoryScope::Shared, "prefers short answers").unwrap();
        assert!(update_content(&conn, "budget-helper", shared.id, "keeps $500 aside").is_err());
        let own = create(&conn, &budget(), "goal").unwrap();
        assert!(update_content(&conn, "budget-helper", own.id, "keeps $500 aside").is_ok());
    }

    #[test]
    fn forget_all_clears_both_scopes() {
        let conn = conn();
        create(&conn, &MemoryScope::Shared, "prefers short answers").unwrap();
        create(&conn, &budget(), "goal").unwrap();
        create(&conn, &car(), "mileage").unwrap();

        assert_eq!(delete_all(&conn).unwrap(), 3);
        assert_eq!(count_all(&conn).unwrap(), 0);
    }
}

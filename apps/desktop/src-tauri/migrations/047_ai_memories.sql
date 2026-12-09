-- What the chat assistants remember across conversations (AI chat plan, phase 4).
--
-- A `shared` note is sent to every chat agent; an `agent` note only to the agent named in
-- `agent_id`. The pair is enforced here so no code path can store a shared note that belongs to
-- an agent, or an agent note that belongs to nobody. `agent_id` follows
-- `chat_conversations.agent_id`: plain text with no list of agents, so a new agent needs no
-- migration. The Rust layer accepts only ids of chat agents.
--
-- No foreign key and no household-specific column: the dataset IS the scope, so a household
-- dataset holds its own notes and the table is local-only there.
CREATE TABLE ai_memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL CHECK (scope IN ('shared', 'agent')),
    agent_id TEXT,
    content TEXT NOT NULL CHECK (length(content) BETWEEN 1 AND 500),
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    CHECK (
        (scope = 'shared' AND agent_id IS NULL)
        OR (scope = 'agent' AND agent_id IS NOT NULL)
    )
);

CREATE INDEX idx_ai_memories_scope_agent ON ai_memories(scope, agent_id);

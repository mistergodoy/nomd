-- Subagents (#146): a subagent of Claude Code shares the session (its id,
-- the MCP server process) with the agent that started it, but not the
-- conversation. A delivery and a write record which conversation of the
-- session made them: `agent` is Claude Code's `agent_id` for a subagent,
-- NULL for the session's main conversation. The PreToolUse hook writes
-- which subagent made each nomd tool call (`agent_calls`, by Claude
-- Code's `tool_use_id`), and the MCP server reads it back from the
-- call's `_meta`.
ALTER TABLE injections ADD COLUMN agent TEXT;
ALTER TABLE events ADD COLUMN agent TEXT;
CREATE TABLE agent_calls (
  tool_use_id TEXT PRIMARY KEY,
  session_id  INTEGER REFERENCES sessions(id),
  agent_id    TEXT NOT NULL,
  agent_type  TEXT,
  at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);

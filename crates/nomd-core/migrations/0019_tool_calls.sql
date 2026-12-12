-- The conversation of every nomd tool call (#254), not only a subagent's
-- (#146). The MCP server lives as long as Claude Code's process, which
-- after a /clear goes on in another session: its CLAUDE_CODE_SESSION_ID
-- is the old one, and the newest open session of the worktree may be
-- another conversation's. So nomd's PreToolUse hook, which Claude Code
-- gives the session of each call, records every one: Claude Code's
-- `tool_use_id` gives the session, and the subagent when one made it
-- (`agent_id`, NULL for the main conversation). The server reads it back
-- from the call's `_meta`. A row is read once, right after the hook
-- writes it: the end of the subagent, or of the session, deletes its
-- rows. The rows of `agent_calls` were already read, so they go with it.
CREATE TABLE tool_calls (
  tool_use_id TEXT PRIMARY KEY,
  session_id  INTEGER NOT NULL REFERENCES sessions(id),
  agent_id    TEXT CHECK (agent_id IS NULL OR length(trim(agent_id)) > 0),
  agent_type  TEXT,
  at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
CREATE INDEX tool_calls_session ON tool_calls(session_id, agent_id);

DROP TABLE agent_calls;

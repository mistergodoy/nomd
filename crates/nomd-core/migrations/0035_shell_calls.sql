-- The shell commands that run nomd (#525). The nomd an agent runs in the
-- shell joins its session by the session's id in its environment
-- (CLAUDE_CODE_SESSION_ID), which a subagent's shell inherits, and nothing
-- there says which subagent runs it: what it read and wrote counted as the
-- main conversation's. The hook before each shell command (PreToolUse,
-- installed when a rule has a command trigger, #202) is told the subagent
-- (`agent_id`, NULL for the main conversation), and records here each
-- command of the line whose program is nomd: its text from the program on
-- (`command`), and the shell that reads it (`shell`). The nomd that runs
-- takes the newest row of its session whose words are its own command
-- line, works in that conversation and deletes the row. A row whose nomd
-- never ran (a permission denied, a command before it that failed) goes
-- with the end of its subagent or of its session, or ten minutes after it
-- was made (`shell_calls.rs`).
CREATE TABLE shell_calls (
  id         INTEGER PRIMARY KEY,
  session_id INTEGER NOT NULL REFERENCES sessions(id),
  agent_id   TEXT CHECK (agent_id IS NULL OR length(trim(agent_id)) > 0),
  shell      TEXT NOT NULL CHECK (shell IN ('bash','powershell')),
  command    TEXT NOT NULL,
  at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
CREATE INDEX shell_calls_session ON shell_calls(session_id, id);

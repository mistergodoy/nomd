-- The session's log (#499): every call of a session, so its page shows
-- the whole of it in order, with what it was given (`injections`) and
-- what it wrote (`events`), the calls that neither wrote nor gave
-- context included (search, list_items, a show of what had not changed).
-- One row per nomd tool call over MCP, per CLI command run by a session's
-- agent (CLAUDE_CODE_SESSION_ID), and per hook run but the one before
-- each tool call (its context, the rules a command brings, is in
-- `injections` already).
--
-- `via`: 'mcp', 'cli' or 'hook'. `name`: the tool, the command (`rule
-- add`) or the hook with its source (`SessionStart startup`). `args`:
-- the call's arguments (MCP: as JSON; CLI: its command line; the message
-- hook: the start of the message; SubagentStart: the subagent's type),
-- secrets masked and long values cut. `error`: what it failed with, cut.
-- `tokens`: what its answer weighs (MCP). `commits`: for a hook, the
-- commits HEAD moved by since the session's previous hook, one per line
-- (`<short hash> <subject>`), or `<old>..<new>` when git cannot list
-- them. `agent`: the subagent that made it, NULL for the main
-- conversation. `seen_event`, `seen_injection` and `at`: the last event,
-- the last injection and the time when the call started, which place it
-- among the session's events and injections (what it gave and wrote comes
-- after). Telemetry, not audited data: no events.
CREATE TABLE calls (
  id         INTEGER PRIMARY KEY,
  session_id INTEGER NOT NULL REFERENCES sessions(id),
  agent      TEXT,
  via        TEXT NOT NULL CHECK (via IN ('mcp','cli','hook')),
  name       TEXT NOT NULL CHECK (length(trim(name)) > 0),
  args       TEXT,
  error      TEXT,
  tokens     INTEGER,
  commits    TEXT,
  seen_event INTEGER NOT NULL,
  seen_injection INTEGER NOT NULL,
  at         TEXT NOT NULL
);
CREATE INDEX calls_session ON calls(session_id, id);

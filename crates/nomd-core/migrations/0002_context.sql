-- nomd schema, version 2: context selection (docs/DESIGN.md §9).
-- Never edit this file after release: add a new migration instead.

-- A session's context epoch changes when its conversation loses what was
-- injected (compaction, /clear). Deduplication only looks at the current
-- epoch, so everything relevant is injected again after a reset.
ALTER TABLE sessions ADD COLUMN context_epoch INTEGER NOT NULL DEFAULT 0;
ALTER TABLE injections ADD COLUMN epoch INTEGER NOT NULL DEFAULT 0;

CREATE INDEX injections_dedup ON injections(session_id, epoch, target_type, target_id);

-- Last event id covered by the session's handoff. The Stop hook asks for a
-- new handoff only when the session wrote something after it.
ALTER TABLE sessions ADD COLUMN handoff_event INTEGER;
CREATE INDEX events_session ON events(session_id, id);

-- Hooks look up the open session of a worktree to share it with the MCP
-- server, which is not told Claude Code's session id.
CREATE INDEX sessions_open ON sessions(worktree, ended_at);

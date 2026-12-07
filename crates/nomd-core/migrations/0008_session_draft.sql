-- The session's draft: what the hooks see as the session goes, so a
-- session that ends (or dies) without a handoff still leaves one
-- (docs/DESIGN.md §9.2, "Handoff automático").

-- The user's last message, cut (the hooks never keep the whole history).
ALTER TABLE sessions ADD COLUMN last_prompt TEXT;
-- Last time a hook saw the session.
ALTER TABLE sessions ADD COLUMN activity_at TEXT;
-- HEAD and the changed files when the session opened, and the changed
-- files at the last hook (one per line, cut): what the session changed in
-- the worktree is the difference.
ALTER TABLE sessions ADD COLUMN start_commit TEXT;
ALTER TABLE sessions ADD COLUMN start_files TEXT;
ALTER TABLE sessions ADD COLUMN files TEXT;
-- Claude Code's transcript, read by the model that writes the automatic
-- handoff.
ALTER TABLE sessions ADD COLUMN transcript TEXT;
-- Who wrote the handoff: NULL the agent (record_session); 'draft' nomd,
-- from the draft, when the session ended without one; 'model' a model,
-- from the transcript.
ALTER TABLE sessions ADD COLUMN handoff_source TEXT
  CHECK (handoff_source IN ('draft', 'model'));
-- When a model was asked for the automatic handoff (once per session).
ALTER TABLE sessions ADD COLUMN summarized_at TEXT;

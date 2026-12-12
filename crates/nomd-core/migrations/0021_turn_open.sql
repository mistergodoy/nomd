-- Whether a turn of the session is open (#262, #263): set by the
-- UserPromptSubmit hook; cleared by the Stop hook that lets the turn end,
-- and by the start and the end of the session's process (SessionStart
-- other than after a compaction, SessionEnd). HEAD and the files that
-- moved since the session's last hook with no turn open were moved by
-- someone else (another session in the same folder, the person): the hook
-- that sees them first (the next message, a resume, a /compact, the end)
-- does not count them as the session's. With a turn open they are the
-- session's, also when the turn ended without the Stop hook (interrupted)
-- or a message came in the middle of it.
ALTER TABLE sessions ADD COLUMN turn_open INTEGER NOT NULL DEFAULT 0
  CHECK (turn_open IN (0, 1));

-- The session's own changed files (as `files` keeps them) when its handoff
-- was recorded: with `handoff_event` and `handoff_commit`, what the handoff
-- covers (#362). A session resumed after nomd wrote its automatic handoff
-- gets a new one at its end when it did something since, as the draft
-- counts work: wrote to the database, committed, or changed files. Only
-- the first counted before: one that only edited files and committed kept
-- the last request, the files and the commits of before the resume. Files
-- that leave the status while the session is idle (committed or restored
-- by someone else) leave this list too, as HEAD moved while idle moves
-- `handoff_commit`. A handoff recorded before this column takes the files
-- of the session's last hook: those of its end, when nomd wrote it.
ALTER TABLE sessions ADD COLUMN handoff_files TEXT;
UPDATE sessions SET handoff_files = files WHERE summary IS NOT NULL;

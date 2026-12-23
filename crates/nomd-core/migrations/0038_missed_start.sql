-- The message hook's notice that the session's start did not come (#707),
-- the last one of the session: when it was recorded, in milliseconds since
-- the epoch, and whether its hook then wrote it out. A start that began
-- after the notice is of a later process, and the notice is not about it:
-- it gives its context, which counts as given. One recorded by a hook that
-- ended before writing its output (killed, failed) never reached the
-- conversation: the next message tells it. NULL and 1: recorded before
-- this version, or never.
ALTER TABLE sessions ADD COLUMN missed_start_at INTEGER;
ALTER TABLE sessions ADD COLUMN missed_start_written INTEGER NOT NULL DEFAULT 1;

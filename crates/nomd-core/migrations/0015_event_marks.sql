-- nomd schema, version 15: what came before a delivery, by event id.
-- Never edit this file after release: add a new migration instead.

-- Times have one-second resolution, so a change made in the same second
-- as a delivery could not be told before or after it. Event ids are
-- assigned in commit order and never tie: each delivery records the last
-- event that existed when its text was read (seen_event), and each
-- compaction or /clear the last event before it (context_reset_event).
-- NULL in rows recorded before these columns: those compare by time.
ALTER TABLE injections ADD COLUMN seen_event INTEGER;
ALTER TABLE sessions ADD COLUMN context_reset_event INTEGER;

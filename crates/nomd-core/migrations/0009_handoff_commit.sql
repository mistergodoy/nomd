-- HEAD when the session's handoff was recorded. The Stop hook asks for a
-- new handoff when the session committed after it (HEAD moved), not only
-- when it wrote to the database: a /clear gives the agent no chance to
-- write one, so the handoff must already be current at the end of the turn.
ALTER TABLE sessions ADD COLUMN handoff_commit TEXT;

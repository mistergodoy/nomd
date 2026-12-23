-- `events_append_only` compares every column but `reverted_at` (#294):
-- 0017 added `agent` (which conversation of the session wrote) and left
-- the trigger with the columns of 0007, as did 0034 when it rebuilt the
-- table. The UPDATE that marks an event as reverted could also change its
-- `agent`, giving the write to another conversation. A column added to
-- `events` goes into both tuples, in the migration that adds it.
DROP TRIGGER events_append_only;
CREATE TRIGGER events_append_only BEFORE UPDATE ON events
WHEN old.reverted_at IS NOT NULL
  OR new.reverted_at IS NULL
  OR (new.id, new.target_type, new.target_id, new.action, new.field,
      new.old_value, new.new_value, new.session_id, new.branch, new.at,
      new.agent)
     IS NOT (old.id, old.target_type, old.target_id, old.action, old.field,
             old.old_value, old.new_value, old.session_id, old.branch, old.at,
             old.agent)
BEGIN
  SELECT RAISE(ABORT, 'events are append-only: only reverted_at may be set, once');
END;

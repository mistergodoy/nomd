-- Project brief and handoffs that stay pending until taken over
-- (docs/DESIGN.md §8 and §9.2).

-- A handoff is pending until a session that received it records its own
-- (which carries on what was left), or until someone closes it.
-- taken_over_by is NULL when it was closed outside a session.
ALTER TABLE sessions ADD COLUMN taken_over_at TEXT;
ALTER TABLE sessions ADD COLUMN taken_over_by INTEGER REFERENCES sessions(id);

-- Until now each session received only the latest handoff: every handoff
-- but the latest was carried on by the next session that left one.
UPDATE sessions AS s
   SET taken_over_by = (SELECT min(n.id) FROM sessions n
                         WHERE n.id > s.id AND n.summary IS NOT NULL),
       taken_over_at = (SELECT n.started_at FROM sessions n
                         WHERE n.id = (SELECT min(m.id) FROM sessions m
                                        WHERE m.id > s.id AND m.summary IS NOT NULL))
 WHERE s.summary IS NOT NULL
   AND EXISTS (SELECT 1 FROM sessions n WHERE n.id > s.id AND n.summary IS NOT NULL);

CREATE INDEX sessions_pending_handoff ON sessions(id)
  WHERE summary IS NOT NULL AND taken_over_at IS NULL;

-- The brief lives in meta ('brief'); its changes are events of a new
-- 'project' target. SQLite cannot change a CHECK in place: the table is
-- rebuilt with the same columns, ids and indexes (as in 0006).
CREATE TABLE events_new (
  id          INTEGER PRIMARY KEY,
  target_type TEXT NOT NULL
                CHECK (target_type IN ('item','link','ref','tag','rule','session','branch',
                                       'topic','project')),
  target_id   TEXT NOT NULL,
  action      TEXT NOT NULL CHECK (action IN ('create','update','delete')),
  field       TEXT,
  old_value   TEXT,
  new_value   TEXT,
  session_id  INTEGER REFERENCES sessions(id),
  branch      TEXT,
  at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  reverted_at TEXT
);
INSERT INTO events_new(id, target_type, target_id, action, field, old_value, new_value,
                       session_id, branch, at, reverted_at)
  SELECT id, target_type, target_id, action, field, old_value, new_value,
         session_id, branch, at, reverted_at
    FROM events;
DROP TABLE events;
ALTER TABLE events_new RENAME TO events;
CREATE INDEX events_target ON events(target_type, target_id);
CREATE INDEX events_branch ON events(branch) WHERE branch IS NOT NULL;
CREATE INDEX events_session ON events(session_id, id);

CREATE TRIGGER events_no_delete BEFORE DELETE ON events BEGIN
  SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_append_only BEFORE UPDATE ON events
WHEN old.reverted_at IS NOT NULL
  OR new.reverted_at IS NULL
  OR (new.id, new.target_type, new.target_id, new.action, new.field,
      new.old_value, new.new_value, new.session_id, new.branch, new.at)
     IS NOT (old.id, old.target_type, old.target_id, old.action, old.field,
             old.old_value, old.new_value, old.session_id, old.branch, old.at)
BEGIN
  SELECT RAISE(ABORT, 'events are append-only: only reverted_at may be set, once');
END;

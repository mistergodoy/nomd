-- The writes of a review round are events too (#431, review of ea568ec),
-- as every write is (decision #13): who made it, in which session and
-- conversation, on which branch, and the value before and after. Opening
-- and closing a round (`round`), making a batch and reserving it
-- (`round_batch`), adding a candidate, putting it in a batch, its verdict
-- and the item its promotion made (`round_candidate`), each by its id.
-- They make nothing of a branch pending: a branch discard puts no round
-- back, and a round's write neither registers a branch nor makes a
-- resolved one active again.
--
-- SQLite cannot change a CHECK in place: the table is rebuilt with the same
-- columns, ids, indexes and triggers (as in 0006 and 0007; `agent` came
-- with 0017). No table refers to events by foreign key.
CREATE TABLE events_new (
  id          INTEGER PRIMARY KEY,
  target_type TEXT NOT NULL
                CHECK (target_type IN ('item','link','ref','tag','rule','session','branch',
                                       'topic','project','round','round_batch',
                                       'round_candidate')),
  target_id   TEXT NOT NULL,
  action      TEXT NOT NULL CHECK (action IN ('create','update','delete')),
  field       TEXT,
  old_value   TEXT,
  new_value   TEXT,
  session_id  INTEGER REFERENCES sessions(id),
  branch      TEXT,
  at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  reverted_at TEXT,
  agent       TEXT
);
INSERT INTO events_new(id, target_type, target_id, action, field, old_value, new_value,
                       session_id, branch, at, reverted_at, agent)
  SELECT id, target_type, target_id, action, field, old_value, new_value,
         session_id, branch, at, reverted_at, agent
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

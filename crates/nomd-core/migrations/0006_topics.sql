-- nomd schema, version 6: the project's vocabulary of topics (docs/DESIGN.md §3).
-- Never edit this file after release: add a new migration instead.

-- Tags on items come from this list: each topic has a description that
-- says what belongs under it (and its synonyms), so the agent picks the
-- topic by reading them, and the core refuses a new one too close to an
-- existing one (store::topics). Names are slugs: lowercase, no accents,
-- words joined by '-'.
CREATE TABLE topics (
  name          TEXT PRIMARY KEY CHECK (length(name) BETWEEN 2 AND 32),
  description   TEXT NOT NULL CHECK (length(trim(description)) >= 20),
  -- Why it is not one of the close topics it was compared with, one
  -- "name: reason" per line (written when the core asked for it).
  distinctions  TEXT,
  created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
) WITHOUT ROWID;

-- Other names of a topic: a tag written with an alias is stored as the
-- topic. Merging a topic into another turns its name into an alias.
CREATE TABLE topic_aliases (
  alias TEXT PRIMARY KEY CHECK (length(alias) BETWEEN 2 AND 32),
  topic TEXT NOT NULL REFERENCES topics(name)
) WITHOUT ROWID;
CREATE INDEX topic_aliases_topic ON topic_aliases(topic);

-- nomd import-md tags what it brings in.
INSERT INTO topics(name, description) VALUES
  ('imported', 'Itens trazidos de arquivos .md pelo nomd import-md, ainda por conferir e reclassificar.');

-- Bumped on every topic change. Creating a topic requires the version the
-- agent last listed: proof it read the current list before adding to it.
INSERT INTO meta(key, value) VALUES ('topics_version', '1');

-- events gains the 'topic' target. SQLite cannot change a CHECK in place:
-- the table is rebuilt with the same columns, ids and indexes.
CREATE TABLE events_new (
  id          INTEGER PRIMARY KEY,
  target_type TEXT NOT NULL
                CHECK (target_type IN ('item','link','ref','tag','rule','session','branch','topic')),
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

-- The triggers went with the old table.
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

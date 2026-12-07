-- nomd schema, version 1.
-- Never edit this file after release: add a new migration instead.
-- Timestamps are UTC, ISO 8601 with a trailing Z.

CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) WITHOUT ROWID;

-- Non-base branches whose writes are still pending (see docs/DESIGN.md §5).
CREATE TABLE branches (
  name        TEXT PRIMARY KEY,
  worktree    TEXT,
  state       TEXT NOT NULL DEFAULT 'active'
                CHECK (state IN ('active','merged','discarded')),
  created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  resolved_at TEXT,
  CHECK ((state = 'active') = (resolved_at IS NULL))
) WITHOUT ROWID;

-- One row per agent session (replaces HANDOFF.md).
CREATE TABLE sessions (
  id          INTEGER PRIMARY KEY,
  external_id TEXT UNIQUE,
  started_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  ended_at    TEXT,
  summary     TEXT,
  next_step   TEXT,
  branch      TEXT,
  worktree    TEXT,
  commit_hash TEXT
);

CREATE TABLE items (
  id             INTEGER PRIMARY KEY,
  kind           TEXT NOT NULL CHECK (kind IN ('task','debt','decision','note','bug')),
  title          TEXT NOT NULL CHECK (length(trim(title)) > 0),
  body           TEXT,
  status         TEXT NOT NULL DEFAULT 'open'
                   CHECK (status IN ('open','in_progress','blocked','done','discarded')),
  blocked_reason TEXT,
  priority       INTEGER NOT NULL DEFAULT 2 CHECK (priority BETWEEN 0 AND 4),
  parent_id      INTEGER REFERENCES items(id),
  archived       INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0,1)),
  permanent      INTEGER NOT NULL DEFAULT 0 CHECK (permanent IN (0,1)),
  origin_branch  TEXT,
  claimed_by     TEXT,
  claimed_at     TEXT,
  search_title   TEXT NOT NULL,
  search_body    TEXT,
  created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  updated_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  closed_at      TEXT,
  CHECK ((status = 'blocked') = (blocked_reason IS NOT NULL)),
  CHECK ((status IN ('done','discarded')) = (closed_at IS NOT NULL)),
  CHECK ((claimed_by IS NULL) = (claimed_at IS NULL)),
  CHECK (archived = 0 OR status IN ('done','discarded')),
  CHECK (parent_id IS NULL OR parent_id <> id)
);
CREATE INDEX items_status ON items(status, priority);
CREATE INDEX items_parent ON items(parent_id) WHERE parent_id IS NOT NULL;

CREATE TABLE links (
  src_id     INTEGER NOT NULL REFERENCES items(id),
  dst_id     INTEGER NOT NULL REFERENCES items(id),
  kind       TEXT NOT NULL CHECK (kind IN ('blocks','related','supersedes','duplicates')),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  PRIMARY KEY (src_id, dst_id, kind),
  CHECK (src_id <> dst_id)
) WITHOUT ROWID;
CREATE INDEX links_dst ON links(dst_id, kind);

CREATE TABLE refs (
  item_id INTEGER NOT NULL REFERENCES items(id),
  kind    TEXT NOT NULL CHECK (kind IN ('file','commit','url')),
  value   TEXT NOT NULL CHECK (length(trim(value)) > 0),
  PRIMARY KEY (item_id, kind, value)
) WITHOUT ROWID;
CREATE INDEX refs_value ON refs(kind, value);

CREATE TABLE tags (
  item_id INTEGER NOT NULL REFERENCES items(id),
  name    TEXT NOT NULL CHECK (length(trim(name)) > 0),
  PRIMARY KEY (item_id, name)
) WITHOUT ROWID;
CREATE INDEX tags_name ON tags(name);

-- Replaces CLAUDE.md.
CREATE TABLE rules (
  id            INTEGER PRIMARY KEY,
  scope         TEXT NOT NULL CHECK (length(trim(scope)) > 0), -- 'global', 'project' or a path glob
  text          TEXT NOT NULL CHECK (length(trim(text)) > 0),
  active        INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0,1)),
  always        INTEGER NOT NULL DEFAULT 0 CHECK (always IN (0,1)),
  origin_branch TEXT,
  search_text   TEXT NOT NULL,
  created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);

-- Audit log and the basis for reverting a discarded branch. Append-only.
-- target_id is TEXT because links are identified as 'src:dst:kind'.
CREATE TABLE events (
  id          INTEGER PRIMARY KEY,
  target_type TEXT NOT NULL
                CHECK (target_type IN ('item','link','ref','tag','rule','session','branch')),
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
CREATE INDEX events_target ON events(target_type, target_id);
CREATE INDEX events_branch ON events(branch) WHERE branch IS NOT NULL;

-- Context telemetry: what was injected, from where, and why.
CREATE TABLE injections (
  id          INTEGER PRIMARY KEY,
  session_id  INTEGER REFERENCES sessions(id),
  origin      TEXT NOT NULL CHECK (origin IN ('start','prompt','pulled')),
  target_type TEXT NOT NULL CHECK (target_type IN ('item','rule','session')),
  target_id   INTEGER NOT NULL,
  score       REAL,
  tokens      INTEGER,
  at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
CREATE INDEX injections_session ON injections(session_id, target_type, target_id);

-- Full-text search over the shadow columns filled by the Rust core.
CREATE VIRTUAL TABLE items_fts USING fts5(
  search_title, search_body, content='items', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER items_fts_ai AFTER INSERT ON items BEGIN
  INSERT INTO items_fts(rowid, search_title, search_body)
  VALUES (new.id, new.search_title, new.search_body);
END;
CREATE TRIGGER items_fts_au AFTER UPDATE OF search_title, search_body ON items BEGIN
  INSERT INTO items_fts(items_fts, rowid, search_title, search_body)
  VALUES ('delete', old.id, old.search_title, old.search_body);
  INSERT INTO items_fts(rowid, search_title, search_body)
  VALUES (new.id, new.search_title, new.search_body);
END;

CREATE VIRTUAL TABLE rules_fts USING fts5(
  search_text, content='rules', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER rules_fts_ai AFTER INSERT ON rules BEGIN
  INSERT INTO rules_fts(rowid, search_text) VALUES (new.id, new.search_text);
END;
CREATE TRIGGER rules_fts_au AFTER UPDATE OF search_text ON rules BEGIN
  INSERT INTO rules_fts(rules_fts, rowid, search_text) VALUES ('delete', old.id, old.search_text);
  INSERT INTO rules_fts(rowid, search_text) VALUES (new.id, new.search_text);
END;

-- Business rules the database enforces on its own.
CREATE TRIGGER items_no_delete BEFORE DELETE ON items BEGIN
  SELECT RAISE(ABORT, 'items are never deleted: discard or archive them');
END;

CREATE TRIGGER rules_no_delete BEFORE DELETE ON rules BEGIN
  SELECT RAISE(ABORT, 'rules are never deleted: deactivate them');
END;

CREATE TRIGGER items_close_with_open_children BEFORE UPDATE OF status ON items
WHEN new.status IN ('done','discarded')
  AND EXISTS (SELECT 1 FROM items c
              WHERE c.parent_id = new.id AND c.status NOT IN ('done','discarded'))
BEGIN
  SELECT RAISE(ABORT, 'item has open children');
END;

CREATE TRIGGER items_insert_under_closed_parent BEFORE INSERT ON items
WHEN new.parent_id IS NOT NULL
  AND new.status NOT IN ('done','discarded')
  AND (SELECT status FROM items WHERE id = new.parent_id) IN ('done','discarded')
BEGIN
  SELECT RAISE(ABORT, 'parent item is closed');
END;

CREATE TRIGGER items_open_under_closed_parent BEFORE UPDATE OF status, parent_id ON items
WHEN new.parent_id IS NOT NULL
  AND new.status NOT IN ('done','discarded')
  AND (SELECT status FROM items WHERE id = new.parent_id) IN ('done','discarded')
BEGIN
  SELECT RAISE(ABORT, 'parent item is closed');
END;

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

-- "What can be done now": the to-do list.
CREATE VIEW todo AS
SELECT i.* FROM items i
WHERE i.kind IN ('task','debt','bug')
  AND i.status IN ('open','in_progress')
  AND i.archived = 0
  AND NOT EXISTS (
    SELECT 1 FROM links l JOIN items b ON b.id = l.src_id
    WHERE l.dst_id = i.id AND l.kind = 'blocks'
      AND b.status NOT IN ('done','discarded'))
  AND NOT EXISTS (
    SELECT 1 FROM items c
    WHERE c.parent_id = i.id AND c.status NOT IN ('done','discarded'));

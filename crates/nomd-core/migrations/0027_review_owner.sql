-- Two states of work in the status (#591): `review`, done and waiting for
-- another conversation to approve it (#553), and `awaiting_owner`, waiting
-- on a choice or a go-ahead only the owner gives (#554), with the question
-- in `blocked_reason` and the alternatives in `choices`. `review_note` keeps
-- what a review found missing when it returned the work.
--
-- The CHECK on the status is part of the table: items is rebuilt, the first
-- time (#555). `migrate` runs this step with foreign keys off, outside its
-- transaction, and checks them before the commit (`db::REBUILDS`). The view
-- and the trigger on links that read items are dropped before the rename,
-- which refuses a schema naming a table that is gone; the triggers on items
-- go with the old table. All are made again below, as v26 left them, except
-- where the new states enter. Row ids stay, so the full-text index, of
-- external content, is rebuilt from the same rows.

DROP VIEW todo;
DROP TRIGGER links_replaced_is_closed;

CREATE TABLE items_new (
  id             INTEGER PRIMARY KEY,
  kind           TEXT NOT NULL CHECK (kind IN ('task','debt','decision','note','bug')),
  title          TEXT NOT NULL CHECK (length(trim(title)) > 0),
  body           TEXT,
  status         TEXT NOT NULL DEFAULT 'open'
                   CHECK (status IN ('open','in_progress','review','awaiting_owner','blocked',
                                     'done','discarded')),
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
  due            TEXT,
  every          INTEGER CHECK (every IS NULL OR every > 0),
  resolution     TEXT CHECK (resolution IS NULL OR length(trim(resolution)) > 0),
  review_note    TEXT CHECK (review_note IS NULL OR length(trim(review_note)) > 0),
  -- One alternative per line: its label, a tab, what it means.
  choices        TEXT CHECK (choices IS NULL OR length(trim(choices)) > 0),
  CHECK ((status IN ('blocked','awaiting_owner')) = (blocked_reason IS NOT NULL)),
  CHECK ((status IN ('done','discarded')) = (closed_at IS NOT NULL)),
  CHECK ((claimed_by IS NULL) = (claimed_at IS NULL)),
  CHECK (archived = 0 OR status IN ('done','discarded')),
  CHECK (parent_id IS NULL OR parent_id <> id),
  CHECK (choices IS NULL OR status = 'awaiting_owner')
);
INSERT INTO items_new(id, kind, title, body, status, blocked_reason, priority, parent_id,
                      archived, permanent, origin_branch, claimed_by, claimed_at, search_title,
                      search_body, created_at, updated_at, closed_at, due, every, resolution)
SELECT id, kind, title, body, status, blocked_reason, priority, parent_id,
       archived, permanent, origin_branch, claimed_by, claimed_at, search_title,
       search_body, created_at, updated_at, closed_at, due, every, resolution
  FROM items;
DROP TABLE items;
ALTER TABLE items_new RENAME TO items;

CREATE INDEX items_status ON items(status, priority);
CREATE INDEX items_parent ON items(parent_id) WHERE parent_id IS NOT NULL;

INSERT INTO items_fts(items_fts) VALUES ('rebuild');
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

CREATE TRIGGER items_no_delete BEFORE DELETE ON items BEGIN
  SELECT RAISE(ABORT, 'items are never deleted: discard or archive them');
END;

-- Work under it holds review too: what is submitted is finished.
CREATE TRIGGER items_close_with_open_children BEFORE UPDATE OF status ON items
WHEN new.status IN ('done','discarded','review')
  AND EXISTS (SELECT 1 FROM items c
              WHERE c.parent_id = new.id AND c.kind IN ('task','bug','debt')
                AND c.status NOT IN ('done','discarded'))
BEGIN
  SELECT RAISE(ABORT, 'item has open children');
END;

CREATE TRIGGER items_insert_under_closed_parent BEFORE INSERT ON items
WHEN new.parent_id IS NOT NULL AND new.kind IN ('task','bug','debt')
  AND new.status NOT IN ('done','discarded')
  AND (SELECT status FROM items WHERE id = new.parent_id) IN ('done','discarded')
BEGIN
  SELECT RAISE(ABORT, 'parent item is closed');
END;

CREATE TRIGGER items_open_under_closed_parent BEFORE UPDATE OF status, parent_id, kind ON items
WHEN new.parent_id IS NOT NULL AND new.kind IN ('task','bug','debt')
  AND new.status NOT IN ('done','discarded')
  AND (SELECT status FROM items WHERE id = new.parent_id) IN ('done','discarded')
  AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'parent item is closed');
END;

CREATE TRIGGER items_knowledge_status BEFORE UPDATE OF status, kind ON items
WHEN NEW.kind IN ('decision','note') AND NEW.status NOT IN ('open','discarded')
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a decision or note is open while it holds and discarded when it no longer does');
END;

CREATE TRIGGER items_knowledge_status_insert BEFORE INSERT ON items
WHEN NEW.kind IN ('decision','note') AND NEW.status NOT IN ('open','discarded')
BEGIN
  SELECT RAISE(ABORT, 'a decision or note is open while it holds and discarded when it no longer does');
END;

-- The reviewer holds what it reviews; the one who asked the owner keeps
-- what waits on the answer, as a wait from outside is kept.
CREATE TRIGGER items_claim_on_started_work BEFORE UPDATE OF claimed_by, status, kind ON items
WHEN NEW.claimed_by IS NOT NULL
 AND (NEW.kind NOT IN ('task','bug','debt')
      OR NEW.status NOT IN ('in_progress','blocked','review','awaiting_owner'))
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a claim is held only on a task, bug or debt in progress or blocked, in review or waiting on the owner');
END;

CREATE TRIGGER items_claim_on_started_work_insert BEFORE INSERT ON items
WHEN NEW.claimed_by IS NOT NULL
 AND (NEW.kind NOT IN ('task','bug','debt')
      OR NEW.status NOT IN ('in_progress','blocked','review','awaiting_owner'))
BEGIN
  SELECT RAISE(ABORT, 'a claim is held only on a task, bug or debt in progress or blocked, in review or waiting on the owner');
END;

CREATE TRIGGER items_start_claimed BEFORE UPDATE OF status ON items
WHEN NEW.status = 'in_progress' AND OLD.status <> 'in_progress'
 AND NEW.kind IN ('task','bug','debt') AND NEW.claimed_by IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt goes to in_progress claimed by whoever works on it (start)');
END;

CREATE TRIGGER items_start_unblocked BEFORE UPDATE OF status ON items
WHEN NEW.status = 'in_progress' AND OLD.status <> 'in_progress'
 AND NEW.kind IN ('task','bug','debt')
 AND (EXISTS (SELECT 1 FROM links l JOIN items b ON b.id = l.src_id
               WHERE l.dst_id = NEW.id AND l.kind = 'blocks'
                 AND b.kind IN ('task','bug','debt')
                 AND b.status NOT IN ('done','discarded'))
   OR EXISTS (SELECT 1 FROM items c
               WHERE c.parent_id = NEW.id AND c.kind IN ('task','bug','debt')
                 AND c.status NOT IN ('done','discarded')))
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'work waits on an open blocker or an open child: those come first');
END;

CREATE TRIGGER items_done_resolved BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status <> 'done'
 AND NEW.kind IN ('task','bug','debt')
 AND NEW.resolution IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt is done with a summary of what was done');
END;

-- Done from in progress, or approved from review.
CREATE TRIGGER items_done_from_progress BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status NOT IN ('done','in_progress','review')
 AND NEW.kind IN ('task','bug','debt')
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt is done only from in_progress: start it first');
END;

-- Review required for the kinds in meta `review_kinds` (`nomd review on`,
-- #553): their done comes only from review. An import closing what a
-- markdown file checks as done (`unreviewed`) is not work done now.
CREATE TRIGGER items_done_after_review BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status = 'in_progress'
 AND EXISTS (SELECT 1 FROM meta WHERE key = 'review_kinds'
              AND instr(',' || value || ',', ',' || NEW.kind || ',') > 0)
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('restoring','unreviewed'))
BEGIN
  SELECT RAISE(ABORT, 'review is required for this kind: it goes to review first (set_status review), and another conversation approves it');
END;

CREATE TRIGGER items_review_from_progress BEFORE UPDATE OF status ON items
WHEN NEW.status = 'review' AND OLD.status NOT IN ('review','in_progress')
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt goes to review only from in_progress: start it first');
END;

CREATE TRIGGER items_review_resolved BEFORE UPDATE OF status ON items
WHEN NEW.status = 'review' AND OLD.status <> 'review'
 AND NEW.resolution IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt goes to review with a summary of what was done');
END;

CREATE TRIGGER items_due_valid BEFORE UPDATE OF due, every ON items
WHEN (NEW.due IS NOT NULL AND (date(NEW.due) IS NULL OR date(NEW.due) <> NEW.due))
  OR (NEW.every IS NOT NULL AND NEW.due IS NULL)
BEGIN
  SELECT RAISE(ABORT, 'due is a calendar day (YYYY-MM-DD), and every needs a due date');
END;

CREATE TRIGGER items_due_valid_insert BEFORE INSERT ON items
WHEN (NEW.due IS NOT NULL AND (date(NEW.due) IS NULL OR date(NEW.due) <> NEW.due))
  OR (NEW.every IS NOT NULL AND NEW.due IS NULL)
BEGIN
  SELECT RAISE(ABORT, 'due is a calendar day (YYYY-MM-DD), and every needs a due date');
END;

CREATE TRIGGER links_replaced_is_closed BEFORE INSERT ON links
WHEN ((NEW.kind = 'supersedes'
       AND (SELECT status FROM items WHERE id = NEW.dst_id) NOT IN ('done','discarded'))
   OR (NEW.kind = 'duplicates'
       AND (SELECT status FROM items WHERE id = NEW.src_id) NOT IN ('done','discarded')))
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'the item replaced is closed first: the superseded one, or the duplicate');
END;

-- Neither review nor awaiting_owner is in it: one is done, the other waits.
CREATE VIEW todo AS
SELECT i.* FROM items i
WHERE i.kind IN ('task','debt','bug')
  AND i.status IN ('open','in_progress')
  AND i.archived = 0
  AND NOT EXISTS (
    SELECT 1 FROM links l JOIN items b ON b.id = l.src_id
    WHERE l.dst_id = i.id AND l.kind = 'blocks'
      AND b.kind IN ('task','debt','bug')
      AND b.status NOT IN ('done','discarded'))
  AND NOT EXISTS (
    SELECT 1 FROM items c
    WHERE c.parent_id = i.id AND c.kind IN ('task','debt','bug')
      AND c.status NOT IN ('done','discarded'));

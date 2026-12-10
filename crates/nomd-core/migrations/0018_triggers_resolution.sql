-- Rules that come at the right moment (#202): a rule's `triggers` are
-- one entry per line. A plain line is a word or phrase matched by its
-- stem in the owner's message ("release" also catches "releases"); a
-- line starting with `cmd:` is a pattern for the shell command the agent
-- is about to run (`cmd:git tag*`), checked by the PreToolUse hook on
-- Bash. NULL: the rule has none and comes by search only, as before.
ALTER TABLE rules ADD COLUMN triggers TEXT
  CHECK (triggers IS NULL OR length(trim(triggers)) > 0);

-- How a piece of work ended (#225, from #215): what was done, fixed or
-- implemented, with commits and files. Until v17 the summary went into
-- the body under a `Done:` line; those bodies are left as they are.
ALTER TABLE items ADD COLUMN resolution TEXT
  CHECK (resolution IS NULL OR length(trim(resolution)) > 0);

-- The database refuses what the code already refuses (#50), from now on:
-- triggers on the change of status, not CHECKs, so the items that are
-- already in progress without a claim (a session that ended) or done
-- without a resolution stay valid. A claim may still be released while
-- the item is in progress: the session that held it may have ended. A
-- reopened item keeps its last resolution; closing it again through nomd
-- replaces it. Discarding a branch puts back what it changed, which is
-- not starting or finishing work: it sets the `restoring` mark in meta
-- inside its transaction, and these rules step aside.
CREATE TRIGGER items_start_claimed BEFORE UPDATE OF status ON items
WHEN NEW.status = 'in_progress' AND OLD.status <> 'in_progress'
 AND NEW.kind IN ('task','bug','debt') AND NEW.claimed_by IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt goes to in_progress claimed by whoever works on it (start)');
END;

CREATE TRIGGER items_done_resolved BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status <> 'done'
 AND NEW.kind IN ('task','bug','debt')
 AND NEW.resolution IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt is done with a summary of what was done');
END;

-- Work goes step by step (the owner, 10/12/2026): a task, bug or debt is
-- done only from in_progress, open or blocked ones go through it first
-- (`start`), so every finished piece of work has a start, a holder and a
-- time in progress in its history. Discarding is not finishing: it goes
-- from any status.
CREATE TRIGGER items_done_from_progress BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status NOT IN ('done','in_progress')
 AND NEW.kind IN ('task','bug','debt')
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt is done only from in_progress: start it first');
END;

-- ---- State consistency (the owner's audit, 10/12/2026). The rules
-- below were checked against the real database first: nothing in it
-- breaks them but the decisions and notes closed as done, moved here.
-- Like the ones above, they step aside while a branch discard restores.

-- #230: decisions and notes stay open while they hold, so they are not
-- pending work: only a task, bug or debt child keeps its parent from
-- closing or out of the to-do list, and only one can't be open under a
-- closed parent (a note on finished work is fine).
DROP TRIGGER items_close_with_open_children;
CREATE TRIGGER items_close_with_open_children BEFORE UPDATE OF status ON items
WHEN new.status IN ('done','discarded')
  AND EXISTS (SELECT 1 FROM items c
              WHERE c.parent_id = new.id AND c.kind IN ('task','bug','debt')
                AND c.status NOT IN ('done','discarded'))
BEGIN
  SELECT RAISE(ABORT, 'item has open children');
END;

DROP TRIGGER items_insert_under_closed_parent;
CREATE TRIGGER items_insert_under_closed_parent BEFORE INSERT ON items
WHEN new.parent_id IS NOT NULL AND new.kind IN ('task','bug','debt')
  AND new.status NOT IN ('done','discarded')
  AND (SELECT status FROM items WHERE id = new.parent_id) IN ('done','discarded')
BEGIN
  SELECT RAISE(ABORT, 'parent item is closed');
END;

DROP TRIGGER items_open_under_closed_parent;
CREATE TRIGGER items_open_under_closed_parent BEFORE UPDATE OF status, parent_id, kind ON items
WHEN new.parent_id IS NOT NULL AND new.kind IN ('task','bug','debt')
  AND new.status NOT IN ('done','discarded')
  AND (SELECT status FROM items WHERE id = new.parent_id) IN ('done','discarded')
  AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'parent item is closed');
END;

DROP VIEW todo;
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
    WHERE c.parent_id = i.id AND c.kind IN ('task','debt','bug')
      AND c.status NOT IN ('done','discarded'));

-- A decision or note is open while it holds and discarded when it no
-- longer does: never in progress, blocked or done (rule 1). Of the ones
-- left in another status, what another item supersedes no longer holds:
-- discarded (rule 5 on the past). The rest still holds: back to open.
-- Both in the history.
CREATE TEMP TABLE knowledge_fix AS
SELECT i.id, i.status, i.archived,
       CASE WHEN EXISTS (SELECT 1 FROM links l
                          WHERE l.dst_id = i.id AND l.kind = 'supersedes')
            THEN 'discarded' ELSE 'open' END AS target
  FROM items i
 WHERE i.kind IN ('decision','note') AND i.status NOT IN ('open','discarded');
INSERT INTO events(target_type, target_id, action, field, old_value, new_value)
SELECT 'item', CAST(id AS TEXT), 'update', 'status', status, target FROM knowledge_fix;
INSERT INTO events(target_type, target_id, action, field, old_value, new_value)
SELECT 'item', CAST(id AS TEXT), 'update', 'archived', '1', '0'
  FROM knowledge_fix WHERE target = 'open' AND archived = 1;
UPDATE items SET status = 'discarded', blocked_reason = NULL,
                 closed_at = coalesce(closed_at, strftime('%Y-%m-%dT%H:%M:%SZ','now')),
                 claimed_by = NULL, claimed_at = NULL,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
 WHERE id IN (SELECT id FROM knowledge_fix WHERE target = 'discarded');
UPDATE items SET status = 'open', blocked_reason = NULL, closed_at = NULL, archived = 0,
                 claimed_by = NULL, claimed_at = NULL,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
 WHERE id IN (SELECT id FROM knowledge_fix WHERE target = 'open');
DROP TABLE knowledge_fix;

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

-- A claim is held only on work that started (rules 2 and 3): a task,
-- bug or debt in progress or blocked. Not on knowledge, not on what is
-- open (claiming starts it) or closed (closing releases it).
CREATE TRIGGER items_claim_on_started_work BEFORE UPDATE OF claimed_by, status, kind ON items
WHEN NEW.claimed_by IS NOT NULL
 AND (NEW.kind NOT IN ('task','bug','debt') OR NEW.status NOT IN ('in_progress','blocked'))
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a claim is held only on a task, bug or debt in progress or blocked');
END;
CREATE TRIGGER items_claim_on_started_work_insert BEFORE INSERT ON items
WHEN NEW.claimed_by IS NOT NULL
 AND (NEW.kind NOT IN ('task','bug','debt') OR NEW.status NOT IN ('in_progress','blocked'))
BEGIN
  SELECT RAISE(ABORT, 'a claim is held only on a task, bug or debt in progress or blocked');
END;

-- Work that waits does not start (rule 4): not while an item that
-- blocks it or a task, bug or debt under it is still open, the same
-- test as the to-do list.
CREATE TRIGGER items_start_unblocked BEFORE UPDATE OF status ON items
WHEN NEW.status = 'in_progress' AND OLD.status <> 'in_progress'
 AND NEW.kind IN ('task','bug','debt')
 AND (EXISTS (SELECT 1 FROM links l JOIN items b ON b.id = l.src_id
               WHERE l.dst_id = NEW.id AND l.kind = 'blocks'
                 AND b.status NOT IN ('done','discarded'))
   OR EXISTS (SELECT 1 FROM items c
               WHERE c.parent_id = NEW.id AND c.kind IN ('task','bug','debt')
                 AND c.status NOT IN ('done','discarded')))
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'work waits on an open blocker or an open child: those come first');
END;

-- What is replaced is closed (rule 5): `a supersedes b` needs b closed,
-- `a duplicates b` needs a closed. The code says so first: discard (or
-- close) the replaced one, then link.
CREATE TRIGGER links_replaced_is_closed BEFORE INSERT ON links
WHEN ((NEW.kind = 'supersedes'
       AND (SELECT status FROM items WHERE id = NEW.dst_id) NOT IN ('done','discarded'))
   OR (NEW.kind = 'duplicates'
       AND (SELECT status FROM items WHERE id = NEW.src_id) NOT IN ('done','discarded')))
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'the item replaced is closed first: the superseded one, or the duplicate');
END;

-- Dates (rule 6): a due date is a calendar day, and a period needs one.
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

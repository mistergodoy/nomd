-- #323: only work blocks work, as only work under an item holds it
-- (#230). A decision or note is open while it holds and never finishes,
-- so a `blocks` link from one kept the work after it out of the to-do
-- list and from starting until the knowledge was discarded. `link`
-- refuses it now; one made before, or by a task that became a decision
-- or note, stops counting here: the to-do list and the start of work
-- wait only on an open task, bug or debt.
DROP VIEW todo;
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

DROP TRIGGER items_start_unblocked;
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

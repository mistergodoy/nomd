-- The to-do list (TODO, in Portuguese "a fazer") under the name the
-- tools use, in a database created before 0001 gave it that name.
DROP VIEW IF EXISTS ready;
CREATE VIEW IF NOT EXISTS todo AS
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

-- What is replaced stays closed (#322). `links_replaced_is_closed` holds the
-- rule when the link is made; nothing held it when the status changed, and a
-- superseded decision set open again stood beside the one that replaced it.
-- The link goes first, then the item is reopened. With no exception for the
-- `restoring` mark: a discard that reopens the item takes the link off too,
-- and runs the reopening again after that. An item already open under such a
-- link still moves between open statuses, and may be closed.
CREATE TRIGGER items_replaced_stays_closed BEFORE UPDATE OF status ON items
WHEN OLD.status IN ('done','discarded') AND NEW.status NOT IN ('done','discarded')
 AND EXISTS (SELECT 1 FROM links l
              WHERE (l.kind = 'supersedes' AND l.dst_id = NEW.id)
                 OR (l.kind = 'duplicates' AND l.src_id = NEW.id))
BEGIN
  SELECT RAISE(ABORT, 'the item is replaced by another (superseded, or a duplicate): remove the link before reopening it');
END;

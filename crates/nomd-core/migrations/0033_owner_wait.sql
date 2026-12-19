-- The mark of an item the owner told to wait (#664): `owner_wait` = 1 on
-- work left blocked by an alternative that defers it (#595), the only one
-- the owner's go-ahead releases (`OwnerAnswer::Release`). The answer that
-- picked that alternative writes it, in the same write as the wait; any
-- other change of the status or of its reason takes it off (the release, a
-- wait from outside put in its place, a discard), and a branch discard puts
-- it back with the wait, as the other workflow fields (`owner_wait` events).
--
-- Before this version the reason was the mark, by how it starts (`the owner
-- chose to wait (`): a reason given by hand with those words passed for the
-- owner's wait, and the owner could release what waited on something
-- outside. What waited so is marked here, once: blocked with that reason
-- after an answer to a question (`awaiting_owner -> blocked`, not undone),
-- as only the answer left it. No event records it: a branch discard that
-- puts back an earlier status takes the mark off with the wait.
ALTER TABLE items ADD COLUMN owner_wait INTEGER NOT NULL DEFAULT 0
  CHECK (owner_wait IN (0,1) AND (owner_wait = 0 OR status = 'blocked'));

UPDATE items SET owner_wait = 1
 WHERE status = 'blocked'
   AND substr(blocked_reason, 1, 25) = 'the owner chose to wait ('
   AND EXISTS (SELECT 1 FROM events e
                WHERE e.target_type = 'item' AND e.target_id = CAST(items.id AS TEXT)
                  AND e.field = 'status' AND e.old_value = 'awaiting_owner'
                  AND e.new_value = 'blocked' AND e.reverted_at IS NULL);

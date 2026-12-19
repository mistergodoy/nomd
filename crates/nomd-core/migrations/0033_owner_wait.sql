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
-- outside. What waited so is marked here, once, when the wait it has now is
-- the one the answer left: its last change of status is an answer to a
-- question (`awaiting_owner -> blocked`, not undone; a branch discard only
-- puts back what was), and its reason is the one that answer wrote, the
-- first change of the reason after it (the write of an answer records the
-- status, then the reason). A reason changed since, to a wait from outside
-- that starts with the same words, is not the owner's. No event records the
-- mark: a branch discard that puts back an earlier status takes it off with
-- the wait.
ALTER TABLE items ADD COLUMN owner_wait INTEGER NOT NULL DEFAULT 0
  CHECK (owner_wait IN (0,1) AND (owner_wait = 0 OR status = 'blocked'));

UPDATE items SET owner_wait = 1
 WHERE status = 'blocked'
   AND substr(blocked_reason, 1, 25) = 'the owner chose to wait ('
   AND EXISTS (
     SELECT 1 FROM events s
      WHERE s.target_type = 'item' AND s.target_id = CAST(items.id AS TEXT)
        AND s.field = 'status' AND s.old_value = 'awaiting_owner'
        AND s.new_value = 'blocked' AND s.reverted_at IS NULL
        AND NOT EXISTS (SELECT 1 FROM events l
                         WHERE l.target_type = 'item' AND l.target_id = s.target_id
                           AND l.field = 'status' AND l.id > s.id
                           AND l.reverted_at IS NULL
                           AND coalesce(l.branch, '') NOT GLOB 'discard:*')
        AND EXISTS (SELECT 1 FROM events r
                     WHERE r.id = (SELECT min(f.id) FROM events f
                                    WHERE f.target_type = 'item'
                                      AND f.target_id = s.target_id
                                      AND f.field = 'blocked_reason' AND f.id > s.id)
                       AND r.reverted_at IS NULL
                       AND r.session_id IS s.session_id AND r.branch IS s.branch
                       AND r.new_value = items.blocked_reason));

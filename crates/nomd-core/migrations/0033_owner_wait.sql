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
-- the one an answer left.
--
-- The answer is told by its write, never by the words of the reason (review
-- of ebf6e58): in one write, its events one after the other with nothing
-- else between, it moved the item from awaiting_owner to blocked, put the
-- reason in place of the question, and appended to the body (after a blank
-- line, the body taken without its trailing whitespace) the section
-- `Owner's answer (<the reason's date>, <via>) to: <the question>` with the
-- alternative picked, marked `[keeps it waiting]`. In that write the status
-- comes first and the body last; between them only the other fields a
-- change of status records. A `set_status` by hand from awaiting_owner to
-- blocked writes no body, so it is no answer, whatever its reason says; nor
-- is a body written apart, or one that does not end with that section.
--
-- And that answer is still the wait: no change of the status or of the
-- reason since, other than one undone or a branch discard (which only puts
-- back what was), and the reason the one it wrote. A reason changed since,
-- to a wait from outside that starts with the same words, or even back to
-- the owner's own words, is not the owner's. No event records the mark: a
-- branch discard that puts back an earlier status takes it off with the
-- wait.
ALTER TABLE items ADD COLUMN owner_wait INTEGER NOT NULL DEFAULT 0
  CHECK (owner_wait IN (0,1) AND (owner_wait = 0 OR status = 'blocked'));

UPDATE items SET owner_wait = 1
 WHERE id IN (
   WITH asked AS (
     -- From awaiting_owner to blocked, not undone and not a discard, with
     -- the first change of the reason and the first of the body after it.
     SELECT s.id AS status_event, s.target_id AS item, s.session_id AS session,
            s.branch AS branch,
            (SELECT min(f.id) FROM events f
              WHERE f.target_type = 'item' AND f.target_id = s.target_id
                AND f.field = 'blocked_reason' AND f.id > s.id) AS reason_event,
            (SELECT min(f.id) FROM events f
              WHERE f.target_type = 'item' AND f.target_id = s.target_id
                AND f.field = 'body' AND f.id > s.id) AS body_event
       FROM events s
      WHERE s.target_type = 'item' AND s.field = 'status'
        AND s.old_value = 'awaiting_owner' AND s.new_value = 'blocked'
        AND s.reverted_at IS NULL AND coalesce(s.branch, '') NOT GLOB 'discard:*'
   ),
   written AS (
     -- Status, reason and body in one write: the question it replaced, the
     -- reason it wrote, the body before (without the trailing whitespace
     -- Rust's trim_end takes, as the answer took it) and after.
     SELECT a.status_event, a.item, a.reason_event, r.old_value AS question,
            r.new_value AS reason, b.new_value AS body,
            rtrim(coalesce(b.old_value, ''),
                  char(9, 10, 11, 12, 13, 32, 133, 160, 5760, 8192, 8193, 8194, 8195,
                       8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287,
                       12288)) AS kept
       FROM asked a
       JOIN events r ON r.id = a.reason_event
       JOIN events b ON b.id = a.body_event
      WHERE r.id < b.id
        AND r.reverted_at IS NULL AND b.reverted_at IS NULL
        AND r.session_id IS a.session AND r.branch IS a.branch
        AND b.session_id IS a.session AND b.branch IS a.branch
        AND NOT EXISTS (SELECT 1 FROM events o
                         WHERE o.id > a.status_event AND o.id < b.id
                           AND NOT (o.target_type = 'item' AND o.target_id = a.item
                                    AND o.field IN ('priority', 'blocked_reason', 'choices',
                                                    'claimed_by', 'archived', 'resolution',
                                                    'review_note')
                                    AND o.session_id IS a.session AND o.branch IS a.branch))
   ),
   appended AS (
     -- What the write appended to the body: all of it when there was none.
     SELECT w.*,
            CASE WHEN w.kept = '' THEN w.body
                 ELSE substr(w.body, length(w.kept) + 3) END AS section
       FROM written w
      WHERE w.kept = ''
         OR (substr(w.body, 1, length(w.kept)) = w.kept
             AND substr(w.body, length(w.kept) + 1, 2) = char(10, 10))
   )
   SELECT i.id FROM appended a JOIN items i ON i.id = CAST(a.item AS INTEGER)
    WHERE i.status = 'blocked' AND i.blocked_reason = a.reason
      AND substr(a.reason, 1, 25) = 'the owner chose to wait ('
      AND substr(a.section, 1, 28) = 'Owner''s answer (' || substr(a.reason, 26, 10) || ', '
      AND instr(a.section, ') to: ' || a.question || char(10)) > 0
      AND instr(a.section, ' [keeps it waiting]') > 0
      AND NOT EXISTS (SELECT 1 FROM events l
                       WHERE l.target_type = 'item' AND l.target_id = a.item
                         AND l.field IN ('status', 'blocked_reason')
                         AND l.id > a.reason_event AND l.reverted_at IS NULL
                         AND coalesce(l.branch, '') NOT GLOB 'discard:*'));

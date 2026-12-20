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
-- of ebf6e58). One write: the status first and the body last, their events
-- one after the other with nothing between but the other fields a change of
-- status records, in one conversation and branch, at most a second apart;
-- and no read recorded between them (review of 49c7664): a call or a
-- delivery whose last event seen is the status or one after it, but before
-- the body, saw one without the other, so they were two writes. Only the
-- answer changes status and body in one write (and a branch discard, whose
-- events are left out). A `set_status` by hand
-- writes no body, and an `update_item` after it is another write, however
-- their texts read: a conversation records the call of the second, and a
-- person types it more than a second later.
--
-- That write left the item blocked with the reason an answer gives (`the
-- owner chose to wait (<date>): <alternative>`, then `; <comment>` when the
-- owner's comment is one line), and the body ending with its section, alone
-- or after a blank line that follows text with no trailing whitespace:
-- `Owner's answer (<date>, <via>) to: <question>`, the alternative picked
-- on the next line, marked `[keeps it waiting]`, and the comment, trimmed,
-- on the line after. What the write found in place (the status, the
-- question, the body before) is not compared with that text (review of
-- 49c7664): until this version the answer built it from a read before its
-- write, so a write in between left the log with values the text was not
-- built on.
--
-- The log does not say which write an event came from: two writes with an
-- answer's texts, both started before either wrote (two calls at once) and
-- left with no read between, pass for one.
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
   WITH RECURSIVE
   space(chars) AS (
     -- What Rust's trim and trim_end take (White_Space).
     SELECT char(9, 10, 11, 12, 13, 32, 133, 160, 5760, 8192, 8193, 8194, 8195, 8196, 8197,
                 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288)
   ),
   asked AS (
     -- To blocked, not undone and not a discard, with the first change of
     -- the reason and the first of the body after it.
     SELECT s.id AS status_event, s.target_id AS item, s.session_id AS session,
            s.branch AS branch, s.at AS at,
            (SELECT min(f.id) FROM events f
              WHERE f.target_type = 'item' AND f.target_id = s.target_id
                AND f.field = 'blocked_reason' AND f.id > s.id) AS reason_event,
            (SELECT min(f.id) FROM events f
              WHERE f.target_type = 'item' AND f.target_id = s.target_id
                AND f.field = 'body' AND f.id > s.id) AS body_event
       FROM events s
      WHERE s.target_type = 'item' AND s.field = 'status' AND s.new_value = 'blocked'
        AND s.reverted_at IS NULL AND coalesce(s.branch, '') NOT GLOB 'discard:*'
   ),
   written AS (
     -- Status, reason and body in one write, with the reason an answer
     -- gives: the reason and the body it wrote.
     SELECT a.status_event, a.item, a.reason_event, r.new_value AS reason,
            b.new_value AS body
       FROM asked a
       JOIN events r ON r.id = a.reason_event
       JOIN events b ON b.id = a.body_event
      WHERE r.id < b.id
        AND r.reverted_at IS NULL AND b.reverted_at IS NULL
        AND r.session_id IS a.session AND r.branch IS a.branch
        AND b.session_id IS a.session AND b.branch IS a.branch
        AND CAST(strftime('%s', b.at) AS INTEGER) - CAST(strftime('%s', a.at) AS INTEGER)
            BETWEEN 0 AND 1
        AND NOT EXISTS (SELECT 1 FROM events o
                         WHERE o.id > a.status_event AND o.id < b.id
                           AND NOT (o.target_type = 'item' AND o.target_id = a.item
                                    AND o.field IN ('priority', 'blocked_reason', 'choices',
                                                    'claimed_by', 'archived', 'resolution',
                                                    'review_note')
                                    AND o.session_id IS a.session AND o.branch IS a.branch))
        AND NOT EXISTS (SELECT 1 FROM calls c
                         WHERE c.seen_event >= a.status_event AND c.seen_event < b.id)
        AND NOT EXISTS (SELECT 1 FROM injections j
                         WHERE j.seen_event >= a.status_event AND j.seen_event < b.id)
        AND substr(r.new_value, 1, 25) = 'the owner chose to wait ('
        AND substr(r.new_value, 36, 3) = '): '
   ),
   seek(status_event, pos) AS (
     -- Where each `Owner's answer (` starts in the body.
     SELECT status_event, instr(body, 'Owner''s answer (') FROM written
      WHERE instr(body, 'Owner''s answer (') > 0
     UNION ALL
     SELECT s.status_event, s.pos + instr(substr(w.body, s.pos + 1), 'Owner''s answer (')
       FROM seek s JOIN written w ON w.status_event = s.status_event
      WHERE instr(substr(w.body, s.pos + 1), 'Owner''s answer (') > 0
   ),
   sectioned AS (
     -- The last one is the section the write appended: the whole body, or
     -- after a blank line that follows text with no trailing whitespace.
     SELECT w.*, substr(w.body, p.pos) AS section
       FROM written w
       JOIN (SELECT status_event, max(pos) AS pos FROM seek GROUP BY status_event) p
         ON p.status_event = w.status_event
       JOIN space
      WHERE p.pos = 1
         OR (p.pos > 3 AND substr(w.body, p.pos - 2, 2) = char(10, 10)
             AND rtrim(substr(w.body, p.pos - 3, 1), space.chars) <> '')
   ),
   headed AS (
     -- `Owner's answer (<the reason's date>, <via>) to: `, then the
     -- question (one line) and what the owner said.
     SELECT s.*,
            substr(s.section, CASE WHEN substr(s.section, 29, 10) = 'chat) to: ' THEN 39
                                   ELSE 38 END) AS rest
       FROM sectioned s
      WHERE substr(s.section, 1, 28) = 'Owner''s answer (' || substr(s.reason, 26, 10) || ', '
        AND (substr(s.section, 29, 9) IN ('web) to: ', 'cli) to: ')
             OR substr(s.section, 29, 10) = 'chat) to: ')
   ),
   spoken AS (
     -- What the owner said, after the question's line.
     SELECT h.*, substr(h.rest, instr(h.rest, char(10)) + 1) AS said
       FROM headed h
      WHERE instr(h.rest, char(10)) > 0
   ),
   split AS (
     -- The alternative's line, and the comment after it, if any.
     SELECT p.*,
            CASE WHEN instr(p.said, char(10)) = 0 THEN p.said
                 ELSE substr(p.said, 1, instr(p.said, char(10)) - 1) END AS line,
            CASE WHEN instr(p.said, char(10)) = 0 THEN NULL
                 ELSE substr(p.said, instr(p.said, char(10)) + 1) END AS comment
       FROM spoken p
   ),
   picked AS (
     -- `<letter>) <alternative> [keeps it waiting]`: the alternative.
     SELECT l.*, substr(l.line, 4, length(l.line) - 22) AS alternative
       FROM split l JOIN space
      WHERE substr(l.line, 1, 1) BETWEEN 'a' AND 'h' AND substr(l.line, 2, 2) = ') '
        AND length(l.line) > 22 AND substr(l.line, -19) = ' [keeps it waiting]'
        AND (l.comment IS NULL OR (l.comment <> '' AND trim(l.comment, space.chars) = l.comment))
   )
   SELECT i.id FROM picked a JOIN items i ON i.id = CAST(a.item AS INTEGER)
    WHERE i.status = 'blocked' AND i.blocked_reason = a.reason
      -- The reason names the alternative, and the comment when it is one line.
      AND substr(a.reason, 39) = CASE
            WHEN a.comment IS NULL
              OR instr(a.comment, char(10)) + instr(a.comment, char(13))
                 + instr(a.comment, char(11)) + instr(a.comment, char(12))
                 + instr(a.comment, char(133)) + instr(a.comment, char(8232))
                 + instr(a.comment, char(8233)) > 0
            THEN a.alternative
            ELSE a.alternative || '; ' || a.comment END
      AND NOT EXISTS (SELECT 1 FROM events l
                       WHERE l.target_type = 'item' AND l.target_id = a.item
                         AND l.field IN ('status', 'blocked_reason')
                         AND l.id > a.reason_event AND l.reverted_at IS NULL
                         AND coalesce(l.branch, '') NOT GLOB 'discard:*'));

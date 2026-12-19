-- What each return from review did to the priority (#659, decision #660):
-- the priority the work had and the one the return left it with, that of
-- what is left (the same when it kept it). The return's own write records
-- its row, keyed by the id of the status event that write recorded
-- (`review -> in_progress` or `open`), as `seen_event` refers to an event,
-- without a foreign key. The history keeps no id of the write that
-- recorded an event: a change of the priority the same actor made right
-- after the return, in the same second, could not be told from the
-- return's own. The return says it here. A return undone by a branch
-- discard has its status event reverted, and its row counts no more.
--
-- Returns recorded before this version have no row: they read as having
-- kept the priority they found. No released nomd gave a priority with a
-- return; the builds that did (16418dc to 28f5eb9) never went past the
-- databases they were tested on. Append-only, as the events it goes with.
CREATE TABLE review_returns (
  event           INTEGER PRIMARY KEY,
  priority_before INTEGER NOT NULL CHECK (priority_before BETWEEN 0 AND 4),
  priority_given  INTEGER NOT NULL CHECK (priority_given BETWEEN 0 AND 4)
);

CREATE TRIGGER review_returns_no_delete BEFORE DELETE ON review_returns BEGIN
  SELECT RAISE(ABORT, 'review_returns are append-only');
END;

CREATE TRIGGER review_returns_append_only BEFORE UPDATE ON review_returns BEGIN
  SELECT RAISE(ABORT, 'review_returns are append-only');
END;

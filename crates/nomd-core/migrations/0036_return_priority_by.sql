-- Who decided the priority each return from review left to what is left
-- (#691, decision #660): since the owner's change of 20/12/2026, Jev, the
-- judge, picks it from what the review found missing, unless whoever
-- returns the work gives one. The return's own write records it in its
-- row (`review_returns`, version 31):
-- - `given`: given with the return, by the reviewer (`priority`,
--   `--priority`) or by the owner (`nomd web`, whose "keep" is the
--   owner's choice too);
-- - `jev`: Jev's pick, with the probability Jev gave it (`probability`);
-- - `kept`: no one decided, and the priority stayed; `why` says why when
--   the return knew it (no judge, Jev's failure, the item changed while
--   Jev read it).
--
-- Rows recorded before this version have none of the three: they read as
-- before, a priority found and one left, with no word on who decided.
-- Added columns, not a rebuild: the rows stay append-only under the
-- triggers of version 31, which ADD COLUMN does not touch.
ALTER TABLE review_returns ADD COLUMN decided_by TEXT
  CHECK (decided_by IS NULL OR decided_by IN ('given', 'jev', 'kept'));
ALTER TABLE review_returns ADD COLUMN probability REAL
  CHECK (probability IS NULL OR (decided_by = 'jev' AND probability BETWEEN 0 AND 1));
ALTER TABLE review_returns ADD COLUMN why TEXT
  CHECK (why IS NULL OR (decided_by = 'kept' AND length(trim(why)) > 0));

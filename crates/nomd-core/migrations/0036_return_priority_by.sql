-- Who decided the priority each return from review left to what is left
-- (#691, decision #660): since the owner's change of 20/12/2026, Jev, the
-- judge, picks it from what the review found missing, unless whoever
-- returns the work gives one. The return's own write records it in its
-- row (`review_returns`, version 31):
-- - `given`: given with the return, by the reviewer (`priority`,
--   `--priority`) or by the owner (`nomd web`, whose "keep" is the
--   owner's choice too);
-- - `jev`: Jev's pick, always with the probability Jev gave it
--   (`probability`, 0 to 1), which no other row has;
-- - `kept`: no one decided, and the priority stayed; `why` says why when
--   the return knew it (no judge, Jev's failure, the item changed while
--   Jev read it), and no other row has one.
--
-- Rows recorded before this version have none of the three: they read as
-- before, a priority found and one left, with no word on who decided.
-- Added columns, not a rebuild: the rows stay append-only under the
-- triggers of version 31, which ADD COLUMN does not touch.
--
-- Each CHECK compares `decided_by` through COALESCE: `decided_by = 'jev'`
-- is NULL for a row with no `decided_by`, and a CHECK that is NULL passes,
-- which would take a probability or a reason on a row that says no one
-- decided.
ALTER TABLE review_returns ADD COLUMN decided_by TEXT
  CHECK (decided_by IS NULL OR decided_by IN ('given', 'jev', 'kept'));
ALTER TABLE review_returns ADD COLUMN probability REAL
  CHECK ((COALESCE(decided_by, '') = 'jev') = (probability IS NOT NULL)
         AND (probability IS NULL OR probability BETWEEN 0 AND 1));
ALTER TABLE review_returns ADD COLUMN why TEXT
  CHECK (why IS NULL OR (COALESCE(decided_by, '') = 'kept' AND length(trim(why)) > 0));

-- The order of the markdown conversion (#136): before converting, a skim
-- gives each archived file a category (its main subject: standing rules,
-- decisions and notes, work to do, other) and a one-line summary, and the
-- conversion goes the AGENTS.md and CLAUDE.md files first, then by
-- category. A new version, not an edit of v15: v15 is published, and a
-- database already on it would never get these columns.
ALTER TABLE md_files ADD COLUMN category TEXT
  CHECK (category IS NULL OR category IN ('rules','decisions','todo','other'));
ALTER TABLE md_files ADD COLUMN summary TEXT;

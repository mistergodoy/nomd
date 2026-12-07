-- Exactly what each entry put in the conversation, so the session page
-- shows it instead of the item's current title (#92). NULL in rows
-- recorded before this column.
ALTER TABLE injections ADD COLUMN text TEXT;
-- 1: only the entry's title line went in (the start's in-progress, waiting
-- and to-do lines, a prompt's "also relevant" index). Such a row is shown
-- and its tokens count, but the item was not given: it is neither hit nor
-- noise, it does not keep a later message from bringing the body, and
-- working on it is not a miss.
ALTER TABLE injections ADD COLUMN title_only INTEGER NOT NULL DEFAULT 0;

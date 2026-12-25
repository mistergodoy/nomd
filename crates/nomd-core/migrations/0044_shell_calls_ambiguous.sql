-- Rows of shell_calls that another conversation may have been given (#720).
-- Two conversations of a session waiting to run the same nomd command line
-- have a row each, with the same words, and nothing tells the nomd that
-- runs which is its own: it takes the newest, and the other nomd finds only
-- the row left. `ambiguous` keeps for that one what the first saw: 1 when a
-- nomd took a row while rows of more than one conversation had its words.
-- The nomd that takes a marked row shows items whole, not only what changed
-- since that conversation got them: it may be running in another, that
-- never did (`shell_calls.rs`).
ALTER TABLE shell_calls ADD COLUMN ambiguous INTEGER NOT NULL DEFAULT 0
  CHECK (ambiguous IN (0,1));

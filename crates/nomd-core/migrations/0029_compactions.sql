-- The compactions that opened a new context window (#449, decision #637).
-- The SessionStart hook after a compaction marks it next to every database
-- it may work in, in a file named with a token of its own, before it opens
-- any: if it fails there, the compaction is not lost. Whichever process takes
-- the mark, records its token here and advances the session's context
-- epoch in the same transaction, unless the token is already here: each
-- compaction advances the epoch once, however many hooks see its mark,
-- at the same time or one after another (one that died before removing
-- it, or could not). The mark is removed only after the commit, so a hook
-- that finds no mark finds the epoch already advanced: removing it is
-- cleanup. Telemetry, not audited data: no events.
CREATE TABLE compactions (
  session_id INTEGER NOT NULL REFERENCES sessions(id),
  token      TEXT NOT NULL CHECK (length(token) > 0),
  at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  PRIMARY KEY (session_id, token)
) WITHOUT ROWID;

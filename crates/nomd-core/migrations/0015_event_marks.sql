-- nomd schema, version 15: what came before a delivery, by event id; the
-- PreCompact hook's instructions as a recorded piece; and a due date.
-- Never edit this file after release: add a new migration instead.

-- Times have one-second resolution, so a change made in the same second
-- as a delivery could not be told before or after it. Event ids are
-- assigned in commit order and never tie: each delivery records the last
-- event that existed when its text was read (seen_event), and each
-- compaction or /clear the last event before it (context_reset_event).
-- NULL in rows recorded before these columns: those compare by time.
--
-- What the PreCompact hook tells the compaction summary is recorded too
-- (#103, #129), with its own origin 'compact'. SQLite cannot change a
-- CHECK, so the table is rebuilt; nothing references it.
CREATE TABLE injections_new (
  id          INTEGER PRIMARY KEY,
  session_id  INTEGER REFERENCES sessions(id),
  origin      TEXT NOT NULL CHECK (origin IN ('start','prompt','pulled','stop','compact')),
  target_type TEXT NOT NULL CHECK (target_type IN ('item','rule','session','text')),
  target_id   INTEGER NOT NULL,
  score       REAL,
  tokens      INTEGER,
  at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
  epoch       INTEGER NOT NULL DEFAULT 0,
  signals     TEXT,
  via         TEXT,
  message     TEXT,
  text        TEXT,
  title_only  INTEGER NOT NULL DEFAULT 0,
  piece       TEXT,
  seen_event  INTEGER
);
INSERT INTO injections_new(id, session_id, origin, target_type, target_id, score, tokens, at,
                           epoch, signals, via, message, text, title_only, piece)
SELECT id, session_id, origin, target_type, target_id, score, tokens, at,
       epoch, signals, via, message, text, title_only, piece
  FROM injections;
DROP TABLE injections;
ALTER TABLE injections_new RENAME TO injections;
CREATE INDEX injections_session ON injections(session_id, target_type, target_id);
CREATE INDEX injections_dedup ON injections(session_id, epoch, target_type, target_id);

ALTER TABLE sessions ADD COLUMN context_reset_event INTEGER;

-- An optional due date (YYYY-MM-DD, a calendar day) and, for recurring
-- work such as a weekly review, its period in days (#122). The start of a
-- session lists what is overdue or due within a few days.
ALTER TABLE items ADD COLUMN due TEXT;
ALTER TABLE items ADD COLUMN every INTEGER CHECK (every IS NULL OR every > 0);

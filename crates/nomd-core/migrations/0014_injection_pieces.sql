-- Everything nomd puts into the conversation is recorded, not only the
-- entries about an item, rule or handoff (#103): the guide, the brief,
-- section headings, notes, the Stop hook's request, the MCP server's
-- instructions. Such a piece has target_type 'text', target_id 0 and says
-- what it is in `piece` ('guide', 'heading', 'project', 'stop'...). The
-- Stop hook's request gets its own origin. SQLite cannot change a CHECK,
-- so the table is rebuilt; nothing references it.
CREATE TABLE injections_new (
  id          INTEGER PRIMARY KEY,
  session_id  INTEGER REFERENCES sessions(id),
  origin      TEXT NOT NULL CHECK (origin IN ('start','prompt','pulled','stop')),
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
  piece       TEXT
);
INSERT INTO injections_new(id, session_id, origin, target_type, target_id, score, tokens, at,
                           epoch, signals, via, message, text, title_only)
SELECT id, session_id, origin, target_type, target_id, score, tokens, at,
       epoch, signals, via, message, text, title_only
  FROM injections;
DROP TABLE injections;
ALTER TABLE injections_new RENAME TO injections;
CREATE INDEX injections_session ON injections(session_id, target_type, target_id);
CREATE INDEX injections_dedup ON injections(session_id, epoch, target_type, target_id);

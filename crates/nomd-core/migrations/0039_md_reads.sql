-- Which conversation read each part of an archived markdown file (#709):
-- `md_files.parts_read` says that a part was read, not by whom. A big file
-- is converted in batches of parts by several subagents: a part another
-- conversation already read says so when read again, and a subagent that
-- read only some of the parts does not close the file, since its note
-- would cover its batch alone. `agent` as in `events` (NULL for the
-- session's main conversation). A part read before this version has no
-- row: nothing says who read it.
CREATE TABLE md_reads (
  id         INTEGER PRIMARY KEY,
  md_id      INTEGER NOT NULL REFERENCES md_files(id) ON DELETE CASCADE,
  part       INTEGER NOT NULL,
  session_id INTEGER REFERENCES sessions(id),
  agent      TEXT,
  at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
CREATE INDEX md_reads_part ON md_reads(md_id, part);

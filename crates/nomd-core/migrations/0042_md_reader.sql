-- The session converting each archived markdown file (#422). Two sessions
-- opened after a scan are both told to convert the same files, in the same
-- order: both read one before either recorded anything, and its rules, which
-- are never deleted, went in twice. The first to read a part now holds the
-- file, as a claim holds an item (#46): until it ends, another session is
-- refused its parts and its closing, unless it takes the file over. The
-- session, not the conversation: the subagents of one convert a big file in
-- batches (#709). NULL: read by no session, or before this version.
ALTER TABLE md_files ADD COLUMN reader_session INTEGER REFERENCES sessions(id);

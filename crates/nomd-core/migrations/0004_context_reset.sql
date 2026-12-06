-- nomd schema, version 4: when the context epoch last advanced (docs/DESIGN.md §9).
-- Never edit this file after release: add a new migration instead.

-- An item the session itself created is already in its conversation, so it
-- is not injected back to it, unless the conversation lost it since: a
-- compaction after the creation (this time) puts it back in play.
ALTER TABLE sessions ADD COLUMN context_reset_at TEXT;

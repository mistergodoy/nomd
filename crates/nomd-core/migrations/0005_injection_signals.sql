-- nomd schema, version 5: why each entry was injected (docs/DESIGN.md §9).
-- Never edit this file after release: add a new migration instead.

-- Comma-separated signals that brought the entry (context::Signal: cited,
-- path_changed, text...), so the metrics can split hits and noise by
-- signal. NULL for pulls and for injections recorded before version 5.
ALTER TABLE injections ADD COLUMN signals TEXT;

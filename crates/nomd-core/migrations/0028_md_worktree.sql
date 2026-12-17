-- The root of the worktree each markdown file was archived from (#421).
-- The database, and with it the archive, is one for every worktree (#12),
-- and `path` is relative to the root of the worktree the scan ran in: put
-- back from another worktree, the file went into the checkout of whoever
-- asked, and the one it had left went on missing it. It now goes back
-- into this one. NULL for a file archived before: nothing says where it
-- came from, and it goes back into the worktree that asks, as before.
ALTER TABLE md_files ADD COLUMN worktree TEXT;

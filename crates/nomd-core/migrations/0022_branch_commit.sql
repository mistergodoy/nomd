-- The last HEAD the hooks saw while the session's worktree was on the
-- branch the session started on (`branch`): what verify knows that branch
-- reached once it is deleted (#266). `commit_hash` follows HEAD wherever
-- the session goes, as the handoff and the Stop hook need, so a session
-- that began on a branch and went to the base carried the base's tip:
-- contained in the base and past the branch's start, it made a branch
-- deleted unmerged read as merged. Sessions before this one have none
-- (on which branch HEAD was when the hooks read it was not recorded):
-- verify reads HEAD's reflog for their branches.
ALTER TABLE sessions ADD COLUMN branch_commit TEXT;

-- The worktree whose HEAD `commit_hash` is (#261). The hooks read HEAD in
-- the folder of each event, which follows the session's `cd` and
-- EnterWorktree; the MCP server stays in the folder it started in. A
-- handoff names the HEAD of this worktree, the one the Stop hook compares
-- with, not that of the folder of whoever records it: otherwise, in
-- another worktree, the two never match and the Stop hook asks for the
-- handoff at the end of every turn.
ALTER TABLE sessions ADD COLUMN commit_worktree TEXT;

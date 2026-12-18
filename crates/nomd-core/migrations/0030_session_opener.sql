-- Who opened each session, and so who ends it (#644, decision #647): the
-- harness, as `nomd hook --harness` and `nomd mcp --harness` name it
-- (`claude`, `codex`, `kimi`, `opencode`, `zcode`), and whether its hooks
-- opened it ('hook': they end it, at SessionEnd, or `verify --fix` does) or
-- an MCP server did, under the id a tool call's `_meta` named or with no id,
-- as its own ('mcp': the servers that work in it end it, the last of them
-- to stop). A hook that goes on with a session an MCP server opened takes
-- it over, and whoever reopens one that ended becomes who opened it. NULL:
-- a handoff recorded apart (a person at a terminal, an import), already
-- ended, opened by neither.
--
-- With no session to work in, the MCP server of a harness joins the newest
-- open session that harness's hooks opened in its worktree (#61, #254):
-- not another harness's, nor one an MCP server opened for another
-- conversation.
--
-- Before this version only Claude Code's hooks opened sessions with an id
-- in a released nomd (the other harnesses' and `_meta`'s came with this
-- one), besides the handoffs imported with theirs, ended: every session
-- with an id is taken as theirs.
ALTER TABLE sessions ADD COLUMN harness TEXT;
ALTER TABLE sessions ADD COLUMN opened_by TEXT CHECK (opened_by IN ('hook', 'mcp'));
UPDATE sessions SET harness = 'claude', opened_by = 'hook' WHERE external_id IS NOT NULL;

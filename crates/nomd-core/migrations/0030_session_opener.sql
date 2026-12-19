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
-- And who ended it (`ended_by`, review of 650dd97): its harness's
-- SessionEnd hook ('hook'), whatever opened it, or the last MCP server
-- that worked in it ('mcp'), in one an MCP server opened. NULL while it is
-- open (a reopening clears it), and when anything else ended it:
-- `verify --fix`, a handoff recorded apart, a session ended before this
-- version (who is not known). Only one its last server ended is reopened
-- by a server that found it open an instant before (`nomd mcp`, by the
-- environment or the hook's record): the other ends stand.
--
-- With no session to work in, the MCP server of a harness joins the newest
-- open session that harness's hooks opened in its worktree (#61, #254):
-- not another harness's, nor one an MCP server opened for another
-- conversation.
--
-- Before this version only Claude Code's hooks opened sessions with an id
-- in a released nomd (the other harnesses' and `_meta`'s came with this
-- one), besides the handoffs imported with theirs, ended: every session
-- with an id is taken as theirs. Except OpenCode's, which a nomd built
-- between the releases (the work of #644) opened: its MCP server under the
-- id of the call's `_meta` (`ai.opencode/sessionID`), and a hook given
-- `--harness opencode` by hand. OpenCode names its sessions `ses_…`, as
-- Claude Code never does (a UUID): such a session is OpenCode's, its hooks'
-- if one of the hooks that open a session ran in it (its log, `calls`, has
-- the entry of a SessionStart or a UserPromptSubmit: #499), its server's
-- otherwise. Not any hook's entry: the others (Stop, PreCompact,
-- SubagentStart, SubagentStop, SessionEnd) only go into the session open
-- under their id, and that nomd's Stop went so into one its server had
-- opened, without taking it over. Not told apart, and left as Claude
-- Code's: one such a nomd opened under ChatGPT's `openai/session` (no id
-- format known, and ChatGPT reaches no local server, #654), and one of
-- Codex, Kimi Code or ZCode whose hooks were given `--harness` by hand (a
-- UUID, as Claude Code's). The next hook of such a session takes it over as
-- its harness's.
ALTER TABLE sessions ADD COLUMN harness TEXT;
ALTER TABLE sessions ADD COLUMN opened_by TEXT CHECK (opened_by IN ('hook', 'mcp'));
ALTER TABLE sessions ADD COLUMN ended_by TEXT CHECK (ended_by IN ('hook', 'mcp'));
UPDATE sessions SET harness = 'claude', opened_by = 'hook' WHERE external_id IS NOT NULL;
UPDATE sessions
   SET harness = 'opencode',
       opened_by = CASE
         WHEN EXISTS (SELECT 1 FROM calls c
                       WHERE c.session_id = sessions.id AND c.via = 'hook'
                         AND (c.name = 'UserPromptSubmit' OR c.name LIKE 'SessionStart%'))
         THEN 'hook' ELSE 'mcp' END
 WHERE external_id LIKE 'ses\_%' ESCAPE '\';

-- What exactly brought each injection, so the session page can trace it:
-- the hook and its source ('SessionStart startup', 'UserPromptSubmit'),
-- or the tool or command the agent used ('MCP show', 'nomd show',
-- 'MCP todo', 'nomd handoff'). NULL in rows recorded before this column.
ALTER TABLE injections ADD COLUMN via TEXT;
-- The message that brought a prompt injection (the start of it).
ALTER TABLE injections ADD COLUMN message TEXT;

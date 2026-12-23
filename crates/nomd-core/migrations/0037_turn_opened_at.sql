-- When the session's last turn was opened (#700, #716), in milliseconds
-- since the epoch by the clock of the UserPromptSubmit hook that opened
-- it. The start of a session's process closes the turn an earlier process
-- left open, but its first message may open one while that start still
-- runs: only a turn opened before the start began is the start's to close.
-- It used to close whatever it found and open it again when the message
-- had waited for it no more, which opened a turn the Stop hook had ended
-- meanwhile. NULL: opened before this version, or never.
ALTER TABLE sessions ADD COLUMN turn_opened_at INTEGER;

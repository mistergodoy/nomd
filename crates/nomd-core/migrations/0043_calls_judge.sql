-- What the relevance judge did on each of the user's messages (#503), on
-- the message hook's call (`calls`, #499). Before, only its failures left
-- a trace (`injections.signals`): a message whose judge answered and kept
-- nothing looked like one no judge was asked about.
--
-- `judge`: 'none', no judge runs (turned off, or no key); 'idle', nothing
-- weak to ask it about; 'answered'; 'failed', and the selection went in
-- unfiltered; 'declined', not asked, with too little time left. NULL: not
-- a message given context (an automatic one, another call), or a call from
-- before this version. When it was asked: `judge_asked`, the entries sent
-- to it; `judge_kept` and `judge_dropped`, those it kept and those that
-- stayed out by its answer (past the cap of what it reads included);
-- `judge_ms`, how long the message waited for it. `judge_error`: why it
-- failed or was not asked, masked and cut as `error`.
ALTER TABLE calls ADD COLUMN judge TEXT
  CHECK (judge IS NULL OR judge IN ('none','idle','answered','failed','declined'));
ALTER TABLE calls ADD COLUMN judge_asked INTEGER;
ALTER TABLE calls ADD COLUMN judge_kept INTEGER;
ALTER TABLE calls ADD COLUMN judge_dropped INTEGER;
ALTER TABLE calls ADD COLUMN judge_ms INTEGER;
ALTER TABLE calls ADD COLUMN judge_error TEXT;

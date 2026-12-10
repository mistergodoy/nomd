-- Rules that come at the right moment (#202): a rule's `triggers` are
-- one entry per line. A plain line is a word or phrase matched by its
-- stem in the owner's message ("release" also catches "releases"); a
-- line starting with `cmd:` is a pattern for the shell command the agent
-- is about to run (`cmd:git tag*`), checked by the PreToolUse hook on
-- Bash. NULL: the rule has none and comes by search only, as before.
ALTER TABLE rules ADD COLUMN triggers TEXT
  CHECK (triggers IS NULL OR length(trim(triggers)) > 0);

-- How a piece of work ended (#225, from #215): what was done, fixed or
-- implemented, with commits and files. Until v17 the summary went into
-- the body under a `Done:` line; those bodies are left as they are.
ALTER TABLE items ADD COLUMN resolution TEXT
  CHECK (resolution IS NULL OR length(trim(resolution)) > 0);

-- The database refuses what the code already refuses (#50), from now on:
-- triggers on the change of status, not CHECKs, so the items that are
-- already in progress without a claim (a session that ended) or done
-- without a resolution stay valid. A claim may still be released while
-- the item is in progress: the session that held it may have ended. A
-- reopened item keeps its last resolution; closing it again through nomd
-- replaces it. Discarding a branch puts back what it changed, which is
-- not starting or finishing work: it sets the `restoring` mark in meta
-- inside its transaction, and these rules step aside.
CREATE TRIGGER items_start_claimed BEFORE UPDATE OF status ON items
WHEN NEW.status = 'in_progress' AND OLD.status <> 'in_progress'
 AND NEW.kind IN ('task','bug','debt') AND NEW.claimed_by IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt goes to in_progress claimed by whoever works on it (start)');
END;

CREATE TRIGGER items_done_resolved BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status <> 'done'
 AND NEW.kind IN ('task','bug','debt')
 AND NEW.resolution IS NULL
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt is done with a summary of what was done');
END;

-- Work goes step by step (the owner, 10/12/2026): a task, bug or debt is
-- done only from in_progress, open or blocked ones go through it first
-- (`start`), so every finished piece of work has a start, a holder and a
-- time in progress in its history. Discarding is not finishing: it goes
-- from any status.
CREATE TRIGGER items_done_from_progress BEFORE UPDATE OF status ON items
WHEN NEW.status = 'done' AND OLD.status NOT IN ('done','in_progress')
 AND NEW.kind IN ('task','bug','debt')
 AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'restoring')
BEGIN
  SELECT RAISE(ABORT, 'a task, bug or debt is done only from in_progress: start it first');
END;

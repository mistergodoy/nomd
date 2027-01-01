-- Where the base was at the branch's first write, or at the one that made it
-- active again (#821). Git dates in whole seconds: a merge of the branch by
-- its name in the very second the branch began may be of an older branch of
-- that name, and the base's reflog tells by its order, from this commit,
-- which came first. NULL: a branch from before this column, or a base with no
-- local branch then; verify asks.
ALTER TABLE branches ADD COLUMN base_commit TEXT;

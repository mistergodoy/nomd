-- nomd schema, version 3: branch resolution (docs/DESIGN.md §5).
-- Never edit this file after release: add a new migration instead.

-- HEAD of the worktree when the branch was first written on. A branch
-- counts as merged only if its tip moved past this commit and is contained
-- in the base: a branch just created from the base is contained in it too.
ALTER TABLE branches ADD COLUMN start_commit TEXT;

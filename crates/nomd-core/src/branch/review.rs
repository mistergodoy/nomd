//! What the repository says of each branch: merged, by history or by content,
//! renamed, gone, or still pending.
//!
//! # Detection (run by `nomd verify`, and in the background after a session's start, #706)
//!
//! | Situation | Action |
//! |---|---|
//! | branch contained in the base | `merged`, automatically |
//! | worktree gone, branch exists | still pending (a PR may be open) |
//! | branch renamed (`git branch -m`), new name merged | `merged`, automatically |
//! | branch renamed, new name not merged | still pending, under the old name |
//! | written with a detached HEAD (`detached@<commit>`) | **asks**: keep (`merged`) or revert (`discard`) |
//! | its work in the base by content (squash or rebase merge, #186) | `merged`, automatically |
//! | branch gone and not contained in the base | **asks** (it may have been a squash merge, and reverting would undo work that landed) |
//! | the base renamed (`git branch -M`) | the new name becomes the base, automatically |
//! | the base gone, no rename known | **says so**; no branch is judged until `nomd branch base NAME` |
//! | the base registered as a branch (#330) | taken out of `branches`, automatically; never judged |
//!
//! - `branches.start_commit` keeps the worktree's HEAD at the branch's first
//!   write. "Contained in the base" only counts if the last known commit
//!   **went past** that point, being neither it nor one of its ancestors
//!   (#413): a branch just created from the base is contained in it and was
//!   not merged, and neither was one left on the base's tip before its
//!   first commit. Not "descends from it": a rebase rewrites the branch,
//!   and its commits need not (#187).
//! - Nor does it count for a branch that holds, between its start and its
//!   tip, no commit made on it, by its reflog (`git::has_own_commits`):
//!   merging the base into a branch with none is a fast-forward that
//!   leaves it inside the base, past its start (#185), and so does a
//!   rebase that drops all of its commits (#187). Commits a rebase rewrote
//!   count as its own, and so do those made on it in another clone (#346):
//!   a commit it moved to without making one (`git pull`, a fast-forward
//!   merge of, a rebase on or a reset to `origin/<branch>`) counts when it
//!   came from its own branch on a remote and the base, by its refs'
//!   reflogs, did not hold it at that moment. Came from it: a fetch (not a
//!   push from here) had brought it to `refs/remotes/*/<branch>` or to the
//!   branch's upstream, unless that follows the base; or a `git pull`
//!   naming no repository moved it, for a branch whose upstream is not the
//!   base (a `fetch --prune` takes the reflog of the remote branch a PR
//!   deleted). What the remote branch got from the base (someone merged
//!   the base into it and pushed) is not its own. Pulled only after the
//!   base already held it (the branch merged on the remote before the
//!   pull), it cannot be told from that, and stays pending until the
//!   branch is deleted.
//! - Last known commit: the branch tip if it exists; otherwise the newer
//!   of the last HEAD the hooks saw on it in the newest session that
//!   started on it (`sessions.branch_commit`) and where HEAD was the last
//!   time this worktree left the branch (its reflog's `checkout: moving
//!   from <branch>`, #183: commits no such session saw), so a merged and
//!   deleted branch is still recognized. Only the newer counts (#413): an
//!   older one may be from before the branch's work, or from work dropped
//!   since. Newer by time when the departure came after the session's
//!   last hook, otherwise the one that contains the other; with neither
//!   containing the other (history rewritten in between) both must be in
//!   the base, by history or by content. With nothing known past the
//!   start, it is gone and verify asks: a branch deleted with nothing
//!   known after its start may have been abandoned, and only a person can
//!   tell.
//! - A deleted branch may also have been merged by its name (`git merge
//!   <branch>`), which the base's reflog keeps with the tip merged
//!   (`git::merged_tips`, #821): the work of subagents in worktrees since
//!   removed, whose commits no session that started on the branch and no
//!   departure of this worktree's HEAD saw. It is merged if that tip is
//!   still in the base and contains all else known of the branch; a commit
//!   outside it (work after the merge, or rewritten) leaves the question to
//!   the rules above. The merge is itself the proof, so the tip may be the
//!   branch's start: one first written on after its last commit. A merge
//!   in the same second as the branch's first write may be of an older
//!   branch of that name, and is no proof. A merge
//!   made after conflicts with a message of one's own names no branch in
//!   the reflog, and verify still asks.
//! - All of it goes by the name, and a name can be used again (#413): a
//!   branch merged and deleted, a new one of the same name created later.
//!   What was seen under the name counts only from when this branch began
//!   (its first write, or the one that made it active again, #219):
//!   sessions whose last hook came before, departures and renames
//!   (`git::branch_renames`) the reflog dates before. Older ones are another
//!   branch's: inside the base, and maybe past where this one started
//!   (one created from an older commit), they would make it merged. Git
//!   dates in whole seconds: a departure in the second the branch began
//!   counts only if it began in this worktree, whose HEAD then left it
//!   last (#897); begun in another, it may be an older branch's, and
//!   verify asks. A rename in that second counts: which came first is
//!   unknown too, but the branch it became is there, and asking would
//!   offer to discard live work.
//! - A session's HEAD counts for its branch only while the worktree is on
//!   that branch (#266). `commit_hash`, which the handoff uses, follows
//!   HEAD anywhere: a session that left its branch for the base and
//!   deleted it unmerged had the base's tip there, inside the base and
//!   past the branch's start, and the branch was taken as merged.
//! - Base: the local branch, `origin/<base>` and the remote branch the
//!   base follows (`<base>@{upstream}`, for a remote not named origin,
//!   #193), those that exist. A merge made on the remote (a PR) counts
//!   once fetched, without a pull; before the fetch it is still pending.
//! - The base renamed after `init` (#269: `git branch -M main` after an
//!   init on `master`): verify follows it by the new branch's reflog, as
//!   for any branch, but by changing the base (`Store::set_base_branch`),
//!   since writes on it are told from pending ones at write time. The new
//!   name's pending writes become definitive; the old name is marked
//!   resolved, so a branch of that name later does not take the old
//!   base's writes as its own. With no rename to read (one made before the
//!   first commit, the reflog expired) or more than one, verify says so
//!   and `nomd branch base NAME` sets it. While no base exists in the
//!   repository, no branch is judged: there is nothing to compare with.
//!   Each write reads the base under the lock, so a long-lived process
//!   (the MCP server) sees the change at once. Before that, one opened
//!   while no base was set kept none, and at its next write on the base
//!   set since registered it as a pending branch (#330): a row that merge
//!   and discard refuse, and that verify takes out
//!   (`Store::unregister_base`).
//! - Commits git no longer has (#195): `gc --prune=now` after a branch was
//!   deleted unmerged, or the whole history rewritten (`filter-branch`,
//!   `filter-repo`). What cannot be read proves nothing: a deleted branch
//!   is still asked about, a live one stays active and pending, and
//!   nothing becomes merged or discarded by itself. Neither touches
//!   `.git/nomd`.
//! - A rename (#182) is read from the new branch's reflog, where `git branch
//!   -m old new` writes "Branch: renamed refs/heads/old to refs/heads/new"
//!   (`git::branch_renames`): the old name's record follows the new branch's
//!   tip, and the new name, at its first write, starts tracking where the old
//!   one started (`branches.start_commit`), not at its HEAD then. The two
//!   records stay apart (events keep the branch they were written on): merging
//!   resolves both, and discarding the new one leaves the old one to discard
//!   by its own name. Without a reflog (expired or turned off) the old name is
//!   gone and verify asks.
//! - A squash merge (local, or GitHub's "Squash and merge") or a rebase
//!   merge leaves no commit of the branch in the base's history. Without
//!   the network, `git::landed_in` looks for its work by content, from
//!   the branch's tip (or last known commit): every commit of it with an
//!   equivalent in the base (`git cherry`), or one commit of the base
//!   (among its last 500 since the branch's start) whose patch id is that
//!   of the branch's whole diff since `start_commit` or, when the base was
//!   merged into the branch (GitHub's "Update branch", #347), since the
//!   last base it took in. An exact match is merged; anything less (a
//!   squash whose conflicts changed the diff) stays a question.
//!   Cherry-picking or `git am` of every commit of the branch, or
//!   `git apply` of its whole diff in one commit, is the same (#188); part
//!   of it leaves the branch pending. Commits that came into the branch by
//!   cherry-pick (its reflog) are not its work: a branch holding only a
//!   fix taken from the base is not merged by it.
//! - A branch reset to the base (`git reset --hard <base>`, #189) is inside
//!   it past its start, but its reflog shows no commit of its own in that
//!   range: still pending.
//! - A merge reverted afterwards (`git revert -m 1`), or the base reset to
//!   before it (#189), leaves the branch merged (#188): the revert is new work
//!   on the base, and what the branch recorded (a bug found, a decision, a
//!   task done) is not taken back. Whoever reverts reopens what needs
//!   reopening.
//! - The state of the PR on GitHub is not consulted: this runs after every
//!   session's start and must not depend on the network.

use std::cell::OnceCell;
use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::BranchInfo;
use crate::{Result, Store, git};

/// What the repository says about an active branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Its last known commit moved past where tracking started and is
    /// contained in the base: merged.
    Merged { commit: String },
    /// The branch exists and is not merged: still pending (maybe an open PR).
    Pending,
    /// Not in the base's history, but its work is, by content (#186): a
    /// commit of the base holds the branch's whole diff (a squash merge,
    /// local or on GitHub), or every commit of it has an equivalent there
    /// (a rebase merge). Resolved as merged.
    Landed { commit: String },
    /// The branch was renamed (`git branch -m`, #182): its writes stay
    /// pending under the old name, following the branch it became, which
    /// exists and is not merged.
    Renamed { to: String },
    /// The branch is gone and not contained in the base. Maybe a squash
    /// merge, maybe abandoned: only a person can tell. `last_commit`, the
    /// last it is known to have been at, only the tests read.
    Gone { last_commit: Option<String> },
}

impl Store {
    /// The commits the base is at in the repository in `dir`: the local
    /// branch, origin's, and the one it follows on a remote with another
    /// name (#193), those that exist. Empty without a base, or when none
    /// of them exists (a base renamed or deleted, #269).
    pub(crate) fn base_commits(&self, dir: &Path) -> Vec<String> {
        commits_of(dir, &self.base_refs(dir))
    }

    /// The refs [`Store::base_commits`] reads, whether they exist or not.
    /// Full refs: a tag with the base's name would win over the branch in
    /// a short one (#198).
    fn base_refs(&self, dir: &Path) -> Vec<String> {
        let Some(base) = self.base_branch() else {
            return Vec::new();
        };
        let mut names = vec![
            format!("refs/heads/{base}"),
            format!("refs/remotes/origin/{base}"),
        ];
        if let Some(up) = git::upstream_of(dir, base)
            && !names.contains(&up)
        {
            names.push(up);
        }
        names
    }

    /// Looks at the repository in `dir` for each active branch. Nothing
    /// when the base is not in it (#269): with nothing to compare to, no
    /// branch can be told merged, and asking about each one gone would
    /// lead to discarding work that landed. Verify says why. Never the
    /// base (#330): a row of it is not a branch to resolve, and judged
    /// against itself it would be merged on every run, by a merge that is
    /// refused; verify takes the row out.
    pub fn review_branches(&self, dir: &Path) -> Result<Vec<(BranchInfo, Verdict)>> {
        let refs = self.base_refs(dir);
        let commits = commits_of(dir, &refs);
        let Some(name) = self.base_branch().filter(|_| !commits.is_empty()) else {
            return Ok(Vec::new());
        };
        let base = Base {
            name,
            refs,
            commits,
        };
        // Read once, and only if some branch is gone.
        let renames = OnceCell::new();
        self.list_branches()?
            .into_iter()
            .filter(|b| b.state == "active" && b.name != name)
            .map(|b| {
                let verdict = self.verdict(dir, &b, &base, &renames)?;
                Ok((b, verdict))
            })
            .collect()
    }

    /// What the repository in `dir` says about branch `b`. `renames`: the
    /// branches renamed there, once read.
    fn verdict(
        &self,
        dir: &Path,
        b: &BranchInfo,
        base: &Base<'_>,
        renames: &OnceCell<Vec<git::BranchRename>>,
    ) -> Result<Verdict> {
        let mut tip = git::branch_tip(dir, &b.name);
        // Gone: what was seen under its name counts only from when
        // this branch began (#413); before, the name may have been
        // another branch's.
        let since = match tip {
            None => self.tracked_since(&b.name)?,
            Some(_) => None,
        };
        // Gone under its name, maybe renamed: it is the branch it
        // became, and asking whether to discard it would revert live
        // work.
        let mut renamed = None;
        if tip.is_none() {
            let since_at = since.as_ref().and_then(|(_, at)| *at);
            if let Some(r) = renames
                .get_or_init(|| git::branch_renames(dir))
                .iter()
                .find(|r| r.from == b.name && since_at.is_none_or(|s| r.at >= s))
            {
                tip = git::branch_tip(dir, &r.to);
                renamed = Some(r.to.clone());
            }
        }
        let exists = tip.is_some();
        // What the branch last reached: its tip; once it is gone,
        // what was last seen of it (`last_reached`).
        let last: Vec<String> = match tip {
            Some(t) => vec![t],
            None => {
                let last = self.last_reached(dir, b, since.as_ref())?;
                let since_at = since.as_ref().and_then(|(_, at)| *at);
                if let Some(commit) = base.merged_by_name(dir, b, since_at, &last) {
                    return Ok(Verdict::Merged { commit });
                }
                last
            }
        };
        // A branch holding no commit of its own is inside the base
        // after the base is merged into it (#185) or after a rebase
        // dropped its commits (#187), and not merged. Commits made on
        // it in another clone and pulled are its own (#346).
        let ref_name = renamed.as_deref().unwrap_or(&b.name);
        let start = b.start_commit.as_deref();
        let own = match (exists, last.first(), start) {
            (true, Some(tip), Some(start)) => {
                git::has_own_commits(dir, ref_name, start, tip, base.name, &base.refs)
                    != Some(false)
            }
            _ => true,
        };
        if own {
            // Merged: what it last reached went past its start and is in
            // the base (each, when which came last is unknown).
            let outside: Vec<&String> = last
                .iter()
                .filter(|c| !(base.holds(dir, c) && went_past(dir, c, start)))
                .collect();
            if let (Some(commit), true) = (last.first(), outside.is_empty()) {
                return Ok(Verdict::Merged {
                    commit: commit.clone(),
                });
            }
            // Not merged by history: maybe by content (#186), each one
            // that is not in the base's history.
            let landed: Option<Vec<String>> = outside
                .into_iter()
                .map(|c| base.landed(dir, exists.then_some(ref_name), start, c))
                .collect();
            if let Some(commit) = landed.and_then(|at| at.into_iter().next()) {
                return Ok(Verdict::Landed { commit });
            }
        }
        Ok(match (exists, renamed) {
            (true, Some(to)) => Verdict::Renamed { to },
            (true, None) => Verdict::Pending,
            (false, _) => Verdict::Gone {
                last_commit: last.into_iter().next(),
            },
        })
    }

    /// When branch `name` began (#413): its first write, or the one that
    /// made it active again after it was resolved (#219). As stored, and
    /// in seconds since the epoch.
    fn tracked_since(&self, name: &str) -> Result<Option<(String, Option<i64>)>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT t, CAST(strftime('%s', t) AS INTEGER) FROM (
                   SELECT max(b.created_at,
                              coalesce((SELECT max(e.at) FROM events e
                                         WHERE e.target_type = 'branch'
                                           AND e.target_id = b.name
                                           AND e.field = 'state'
                                           AND e.new_value = 'active'), '')) AS t
                     FROM branches b WHERE b.name = ?1)",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Whether the write branch `name` began with (#413) was made in the
    /// worktree `dir`. HEAD was on the branch there then, and a branch is
    /// deleted only once HEAD left it: the last departure from that name in
    /// this worktree is this branch's, not an older one's (#897).
    fn began_in(&self, dir: &Path, name: &str) -> Result<bool> {
        let began: Option<String> = self
            .connection()
            .query_row(
                "SELECT worktree FROM branches WHERE name = ?1",
                [name],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        // As the disk has them: one may be spelled through a link.
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        Ok(began
            .and_then(|w| real(Path::new(&w)))
            .is_some_and(|w| real(dir) == Some(w)))
    }

    /// What branch `b`, gone from the repository, last reached, by what
    /// was seen of it since it began (`since`, [`Store::tracked_since`]):
    /// the last HEAD the hooks saw on it in the newest session that
    /// started on it (only while HEAD was on it, #266: one that went on
    /// to the base would give the base's tip), and where HEAD was the
    /// last time this worktree left it (#183: commits no such session
    /// saw, made by a person or by a session that started on another
    /// branch). Only the newer of the two (#413): an older one may be from
    /// before the branch's work, or from work dropped since. Newer by time
    /// when the departure came after the session's last hook, otherwise
    /// the one that contains the other; when neither does (history
    /// rewritten in between), both, less one that did not go past the
    /// start. A departure in the very second the branch began (#897) may be
    /// from an older branch of that name: it counts only if this one began
    /// in this worktree ([`Store::began_in`]).
    fn last_reached(
        &self,
        dir: &Path,
        b: &BranchInfo,
        since: Option<&(String, Option<i64>)>,
    ) -> Result<Vec<String>> {
        let session: Option<(String, Option<i64>)> = self
            .connection()
            .query_row(
                "SELECT branch_commit, CAST(strftime('%s', seen) AS INTEGER) FROM (
                   SELECT id, branch_commit,
                          max(started_at, coalesce(activity_at, ''),
                              coalesce(ended_at, '')) AS seen
                     FROM sessions
                    WHERE branch = ?1 AND branch_commit IS NOT NULL)
                  WHERE ?2 IS NULL OR seen >= ?2
                  ORDER BY id DESC LIMIT 1",
                params![b.name, since.map(|(t, _)| t)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let since_at = since.and_then(|(_, at)| *at);
        let began_here = self.began_in(dir, &b.name)?;
        let left = git::left_commits(dir, &b.name)
            .into_iter()
            .find(|(_, at)| since_at.is_none_or(|s| *at > s || (*at == s && began_here)));
        Ok(match (session, left) {
            (Some((s, seen)), Some((l, at))) => {
                if s == l || seen.is_some_and(|seen| at > seen) || git::is_ancestor(dir, &s, &l) {
                    vec![l]
                } else if git::is_ancestor(dir, &l, &s) {
                    vec![s]
                } else {
                    let start = b.start_commit.as_deref();
                    [s, l]
                        .into_iter()
                        .filter(|c| went_past(dir, c, start))
                        .collect()
                }
            }
            (s, l) => s
                .map(|(c, _)| c)
                .or(l.map(|(c, _)| c))
                .into_iter()
                .collect(),
        })
    }
}

/// The base branch in a repository.
struct Base<'a> {
    name: &'a str,
    /// The refs it goes by ([`Store::base_refs`]), and the commits they are
    /// at.
    refs: Vec<String>,
    commits: Vec<String>,
}

impl Base<'_> {
    /// Whether commit `c` is in its history.
    fn holds(&self, dir: &Path, c: &str) -> bool {
        self.commits
            .iter()
            .any(|base| git::is_ancestor(dir, c, base))
    }

    /// The tip of branch `b`, gone from the repository, that was merged
    /// into the base by its name since the branch began (`since`), by the
    /// base's reflog (#821), if it is still in the base and holds every
    /// commit of `known`, the last ones seen of the branch: one outside it
    /// may be work done after the merge. A tip before the branch's start is
    /// an older branch's of that name (#413); one at the start counts. The
    /// merge must be of a later second than the first write: git dates in
    /// whole seconds, and one of the same second may be an older branch's,
    /// deleted and its name used again right after. verify asks then.
    fn merged_by_name(
        &self,
        dir: &Path,
        b: &BranchInfo,
        since: Option<i64>,
        known: &[String],
    ) -> Option<String> {
        let since = since?;
        let start = b.start_commit.as_deref();
        let (tip, at) = git::merged_tips(dir, self.name, &b.name)
            .into_iter()
            .next()?;
        let of_this_branch =
            at > since && (start == Some(tip.as_str()) || went_past(dir, &tip, start));
        (of_this_branch
            && self.holds(dir, &tip)
            && known.iter().all(|c| git::is_ancestor(dir, c, &tip)))
        .then_some(tip)
    }

    /// The commit of its history that holds, by content, the work of a branch
    /// from `start` to `c` ([`git::landed_in`]); `branch`, its name, while it
    /// exists.
    fn landed(
        &self,
        dir: &Path,
        branch: Option<&str>,
        start: Option<&str>,
        c: &str,
    ) -> Option<String> {
        self.commits.iter().find_map(|base| {
            let start = start
                .map(str::to_owned)
                .or_else(|| git::merge_base(dir, c, base))?;
            git::landed_in(dir, branch, &start, c, base)
        })
    }
}

/// Whether commit `c` went past `start`, where tracking a branch began
/// (#413): it is neither `start` nor one of its ancestors. A branch left
/// on the base before its work (a round trip before its first commit) was
/// at an ancestor of its start, inside the base and different from it.
/// Not "descends from it": a rebase rewrites the branch, and its commits
/// need not (#187).
fn went_past(dir: &Path, c: &str, start: Option<&str>) -> bool {
    start.is_none_or(|start| c != start && !git::is_ancestor(dir, c, start))
}

/// The commits `refs` point to, those that exist, each once.
fn commits_of(dir: &Path, refs: &[String]) -> Vec<String> {
    let mut commits: Vec<String> = Vec::new();
    for c in refs.iter().filter_map(|r| git::commit_of(dir, r)) {
        if !commits.contains(&c) {
            commits.push(c);
        }
    }
    commits
}

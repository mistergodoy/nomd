//! What is checked against the repository: the base branch, the worktrees and
//! the files the items refer to.

use std::path::Path;

use rusqlite::OptionalExtension;

use super::finding::{Repair, Severity};
use super::open_sessions::{GONE_TRANSCRIPT_MINUTES, SEEN, minutes_ago};
use crate::{Result, Store, git};

/// Two worktree roots are the same folder: git writes them with forward
/// slashes; Windows paths ignore case.
fn same_root(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_owned();
    let (a, b) = (norm(a), norm(b));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// A worktree root that was removed: absolute, its parent folder still
/// there, itself gone (not a drive that is just not mounted).
fn root_gone(root: &str) -> bool {
    let p = Path::new(root);
    p.is_absolute() && p.parent().is_some_and(Path::is_dir) && !p.exists()
}

impl Store {
    /// File references of open items whose path is not in the worktree of
    /// `repo` (#197). One renamed by `git mv`, staged or committed, is moved
    /// to the new path with `fix`; one with no rename to a file that exists
    /// is only reported.
    pub(super) fn check_file_refs(
        &mut self,
        repo: &Path,
        fix: bool,
        push: &mut impl FnMut(Severity, &'static str, String, Repair),
    ) -> Result<()> {
        let Some(root) = git::info(repo).map(|g| g.toplevel) else {
            return Ok(());
        };
        let refs: Vec<(i64, String)> = self
            .connection()
            .prepare(
                "SELECT r.item_id, r.value FROM refs r JOIN items i ON i.id = r.item_id
                  WHERE r.kind = 'file' AND i.status NOT IN ('done','discarded')
                  ORDER BY r.item_id, r.value",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut moved = Vec::new();
        let mut gone = Vec::new();
        for (id, path) in refs {
            if root.join(&path).exists() {
                continue;
            }
            // A new path that reads as a secret would be refused (#325): the
            // reference is reported, not moved.
            let new = git::renamed_to(&root, &path)
                .filter(|n| root.join(n).exists() && crate::secrets::scan(n).is_empty());
            let shown = crate::secrets::mask(&path);
            match new {
                Some(new) => {
                    if fix {
                        self.move_file_ref(id, &path, &new)?;
                    }
                    moved.push(format!("#{id} {shown} -> {new}"));
                }
                None => gone.push(format!("#{id} {shown}")),
            }
        }
        if !moved.is_empty() {
            push(
                Severity::Warning,
                "files",
                format!(
                    "file reference(s) to a renamed file: {}{}",
                    moved.join(", "),
                    if fix {
                        ": moved"
                    } else {
                        "; nomd verify --fix moves them"
                    }
                ),
                Repair::done(fix),
            );
        }
        if !gone.is_empty() {
            push(
                Severity::Info,
                "files",
                format!(
                    "open item(s) name file(s) no longer in the worktree: {}",
                    gone.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// The base is in the repository (#269). `init` records it once, and a
    /// base renamed afterwards (`git branch -M main` after an init on
    /// `master`, the flow GitHub suggests) left every write on the main
    /// line pending and no merge detected. Renamed, by the new branch's
    /// reflog (as #182 reads it for the other branches), the base follows
    /// it with `fix`: the new name's pending writes become definitive.
    /// Gone with no rename, or renamed to more than one branch, it is
    /// reported with the command that sets it. Deleted only locally, its
    /// remote branch still counts and nothing is said; nor before the
    /// first commit, when no branch exists yet.
    pub(super) fn check_base(
        &mut self,
        repo: &Path,
        fix: bool,
        push: &mut impl FnMut(Severity, &'static str, String, Repair),
    ) -> Result<()> {
        let Some(base) = self.base_branch().map(str::to_owned) else {
            return Ok(());
        };
        if git::commit_of(repo, &format!("refs/heads/{base}")).is_some()
            || git::head_commit(repo).is_none()
        {
            return Ok(());
        }
        let mut to: Vec<String> = git::renames(repo)
            .into_iter()
            .filter(|r| r.from == base)
            .map(|r| r.to)
            .collect();
        to.sort();
        to.dedup();
        if let [new] = to.as_slice() {
            let repair = Repair::run(fix, || self.set_base_branch(new));
            push(
                Severity::Warning,
                "branches",
                format!(
                    "the base branch {base} was renamed to {new}{}",
                    if repair.made() {
                        format!(": {new} is the base now")
                    } else {
                        format!("; nomd verify --fix (or nomd branch base {new}) makes it the base")
                    }
                ),
                repair,
            );
            return Ok(());
        }
        if to.is_empty() && !self.base_commits(repo).is_empty() {
            return Ok(());
        }
        let hint = if to.is_empty() {
            match (git::origin_head(repo), git::local_branches(repo).as_slice()) {
                (Some(h), _) if h != base => format!(" (origin/HEAD is {h})"),
                (_, [only]) => format!(" (the only local branch is {only})"),
                _ => String::new(),
            }
        } else {
            format!(" (it was renamed to {})", to.join(" and to "))
        };
        push(
            Severity::Warning,
            "branches",
            format!(
                "the base branch {base} is not in the repository: every write on the main line \
                 stays pending and no merge is detected. Set the base: nomd branch base \
                 NAME{hint}"
            ),
            Repair::None,
        );
        Ok(())
    }

    /// Worktrees gone (#192), from `git worktree list` read in `repo`. The
    /// focus of one is kept by its root (#167): after `git worktree move`
    /// it follows the branch the worktree's last session was on to the
    /// worktree now on it (unless that one has a focus of its own);
    /// otherwise it is dropped. A session left open in a worktree removed
    /// (`git worktree remove`, the folder deleted) is ended.
    pub(super) fn check_worktrees(
        &mut self,
        repo: &Path,
        fix: bool,
        current: Option<i64>,
        push: &mut impl FnMut(Severity, &'static str, String, Repair),
    ) -> Result<()> {
        let live = git::worktrees(repo);
        if live.is_empty() {
            return Ok(());
        }
        let exists = |root: &str| live.iter().any(|(w, _)| same_root(w, root));
        let focused = self.focused_worktrees()?;
        for (root, topics) in &focused {
            if root.is_empty() || exists(root) || !root_gone(root) {
                continue;
            }
            let branch: Option<String> = self
                .connection()
                .query_row(
                    "SELECT branch FROM sessions WHERE worktree = ?1 AND branch IS NOT NULL
                      ORDER BY id DESC LIMIT 1",
                    [root],
                    |r| r.get(0),
                )
                .optional()?;
            let to = branch.and_then(|b| {
                live.iter()
                    .find(|(w, lb)| {
                        lb.as_deref() == Some(b.as_str())
                            && !focused.iter().any(|(f, _)| same_root(f, w))
                    })
                    .map(|(w, _)| w.clone())
            });
            let repair = Repair::run(fix, || self.move_focus(root, to.as_deref()));
            let message = match &to {
                Some(w) => format!(
                    "the worktree {root} is gone; its focus ({topics}) follows its branch to {w}"
                ),
                None => format!("the worktree {root} is gone; its focus ({topics}) is dropped"),
            };
            push(Severity::Info, "worktrees", message, repair);
        }

        let open: Vec<(i64, String)> = self
            .connection()
            .prepare(&format!(
                "SELECT id, worktree FROM sessions
                  WHERE ended_at IS NULL AND worktree IS NOT NULL
                    AND {SEEN} < {}
                    AND id IS NOT ?1 ORDER BY id",
                minutes_ago(GONE_TRANSCRIPT_MINUTES)
            ))?
            .query_map([current], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let gone: Vec<i64> = open
            .into_iter()
            .filter(|(_, w)| !exists(w) && root_gone(w))
            .map(|(id, _)| id)
            .collect();
        if !gone.is_empty() {
            let repair = self.end_sessions(fix, &gone);
            push(
                Severity::Info,
                "sessions",
                format!(
                    "{} session(s) never ended in a worktree that was removed: {}",
                    gone.len(),
                    gone.iter()
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                repair,
            );
        }
        Ok(())
    }
}

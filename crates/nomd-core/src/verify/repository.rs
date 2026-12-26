//! What is checked against the repository: the base branch, the worktrees and
//! the files the items refer to.

use std::path::Path;

use rusqlite::OptionalExtension;

use super::checks::Run;
use super::finding::{Finding, Repair, Severity};
use super::open_sessions::{GONE_MINUTES, SEEN};
use crate::branch::Verdict;
use crate::store::ago;
use crate::{Result, Store, db, git, render};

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
    /// Full run only: one git call per missing path.
    pub(super) fn check_file_refs(&mut self, repo: &Path, run: &mut Run) -> Result<()> {
        let Some(root) = git::info(repo).map(|g| g.toplevel) else {
            return Ok(());
        };
        let refs: Vec<(i64, String)> = db::rows(
            self.connection(),
            "SELECT r.item_id, r.value FROM refs r JOIN items i ON i.id = r.item_id
                  WHERE r.kind = 'file' AND i.status NOT IN ('done','discarded')
                  ORDER BY r.item_id, r.value",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut moved = Vec::new();
        let mut gone = Vec::new();
        for (id, path) in refs {
            if root.join(&path).exists() {
                continue;
            }
            // A new path that reads as a secret would be refused (#325): the
            // reference is reported, not moved.
            let new = git::file_moved_to(&root, &path)
                .filter(|n| root.join(n).exists() && crate::secrets::scan(n).is_empty());
            let shown = crate::secrets::mask(&path);
            match new {
                Some(new) => {
                    if run.fix {
                        self.move_file_ref(id, &path, &new)?;
                    }
                    moved.push(format!("#{id} {shown} -> {new}"));
                }
                None => gone.push(format!("#{id} {shown}")),
            }
        }
        if !moved.is_empty() {
            run.push(
                Severity::Warning,
                "files",
                format!(
                    "file reference(s) to a renamed file: {}{}",
                    moved.join(", "),
                    if run.fix {
                        ": moved"
                    } else {
                        "; nomd verify --fix moves them"
                    }
                ),
                Repair::done(run.fix),
            );
        }
        if !gone.is_empty() {
            run.push(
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

    /// The base registered as a branch (#330), by a binary from before #269:
    /// no git needed to tell, nor to take it out. Before a rename of the base
    /// is followed ([`Store::check_base`]), which would leave the row as a
    /// branch of the old name.
    pub(super) fn check_registered_base(&mut self, run: &mut Run) -> Result<()> {
        let Some(base) = self.registered_base()? else {
            return Ok(());
        };
        let repair = Repair::run(run.fix, || self.unregister_base());
        run.push(
            Severity::Info,
            "branches",
            format!(
                "the base branch {base} was registered as a branch with pending writes \
                 (by a process opened before the base was set){}",
                if repair.made() {
                    ": taken out, its writes are definitive"
                } else {
                    "; nomd verify --fix takes it out"
                }
            ),
            repair,
        );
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
    /// first commit, when no branch exists yet. Before
    /// [`Store::check_branches`], which compares with the branch it became.
    pub(super) fn check_base(&mut self, repo: &Path, run: &mut Run) -> Result<()> {
        let Some(base) = self.base_branch().map(str::to_owned) else {
            return Ok(());
        };
        if git::branch_tip(repo, &base).is_some() || git::head_commit(repo).is_none() {
            return Ok(());
        }
        let mut to: Vec<String> = git::branch_renames(repo)
            .into_iter()
            .filter(|r| r.from == base)
            .map(|r| r.to)
            .collect();
        to.sort();
        to.dedup();
        if let [new] = to.as_slice() {
            let repair = Repair::run(run.fix, || self.set_base_branch(new));
            run.push(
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
        run.push(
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

    /// The branches to resolve, as the repository shows them
    /// ([`Store::review_branches`]).
    pub(super) fn check_branches(&mut self, repo: &Path, run: &mut Run) -> Result<()> {
        for (b, verdict) in self.review_branches(repo)? {
            let merged = match verdict {
                Verdict::Merged { commit } => {
                    format!(
                        "{} is merged into the base (at {})",
                        b.name,
                        render::commit(&commit)
                    )
                }
                Verdict::Landed { commit } => format!(
                    "{}'s work is in the base by content (squash or rebase merge, at {})",
                    b.name,
                    render::commit(&commit)
                ),
                Verdict::Pending => continue,
                Verdict::Renamed { to } => {
                    run.push(
                        Severity::Info,
                        "branches",
                        format!(
                            "{} was renamed to {to}: its writes stay pending until {to} \
                             is merged (to discard them, discard both names: nomd branch \
                             discard {0}, then {to})",
                            b.name
                        ),
                        Repair::None,
                    );
                    continue;
                }
                Verdict::Gone { .. } => {
                    let message = if b.name.starts_with(git::DETACHED) {
                        format!(
                            "{} pending event(s) were written with a detached HEAD ({}): \
                             ask whether to keep them (nomd branch merged {2}) or revert \
                             them (nomd branch discard {2})",
                            b.events, b.name, b.name
                        )
                    } else {
                        format!(
                            "{} is gone and not contained in the base: squash-merged, \
                             renamed without a reflog, or abandoned? Ask, then run nomd \
                             branch merged {0} or nomd branch discard {0}",
                            b.name
                        )
                    };
                    run.found.push(Finding {
                        branch: Some(b.name),
                        ..Finding::new(Severity::Warning, "branches", message, Repair::None)
                    });
                    continue;
                }
            };
            let repair = Repair::run(run.fix, || self.merge_branch(&b.name));
            run.push(Severity::Info, "branches", merged, repair);
        }
        Ok(())
    }

    /// Branches written to after they were resolved. A review round's writes
    /// are no branch's work (`nomd_core::rounds`): they leave a resolved
    /// branch resolved, and are not late.
    pub(super) fn check_late_writes(&self, run: &mut Run) -> Result<()> {
        let late: Vec<String> = db::rows(
            self.connection(),
            "SELECT DISTINCT b.name FROM branches b JOIN events e ON e.branch = b.name
              WHERE b.state <> 'active' AND e.at > b.resolved_at
                AND e.reverted_at IS NULL
                AND e.target_type NOT IN ('branch', 'session', 'round', 'round_batch',
                                          'round_candidate')
              ORDER BY b.name",
            [],
            |r| r.get(0),
        )?;
        for name in late {
            run.push(
                Severity::Warning,
                "branches",
                format!("{name} got writes after it was resolved"),
                Repair::None,
            );
        }
        Ok(())
    }

    /// Worktrees gone (#192), from `git worktree list` read in `repo`. The
    /// focus of one is kept by its root (#167): after `git worktree move`
    /// it follows the branch the worktree's last session was on to the
    /// worktree now on it (unless that one has a focus of its own);
    /// otherwise it is dropped. A session left open in a worktree removed
    /// (`git worktree remove`, the folder deleted) is ended.
    pub(super) fn check_worktrees(&mut self, repo: &Path, run: &mut Run) -> Result<()> {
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
            let repair = Repair::run(run.fix, || self.move_focus(root, to.as_deref()));
            let message = match &to {
                Some(w) => format!(
                    "the worktree {root} is gone; its focus ({topics}) follows its branch to {w}"
                ),
                None => format!("the worktree {root} is gone; its focus ({topics}) is dropped"),
            };
            run.push(Severity::Info, "worktrees", message, repair);
        }

        let open: Vec<(i64, String)> = db::rows(
            self.connection(),
            &format!(
                "SELECT id, worktree FROM sessions
                  WHERE ended_at IS NULL AND worktree IS NOT NULL
                    AND {SEEN} < {}
                    AND id IS NOT ?1 ORDER BY id",
                ago(GONE_MINUTES, "minutes")
            ),
            [run.current],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let gone: Vec<i64> = open
            .into_iter()
            .filter(|(_, w)| !exists(w) && root_gone(w))
            .map(|(id, _)| id)
            .collect();
        self.end_sessions(run, &gone, |n| {
            format!("{n} session(s) never ended in a worktree that was removed")
        });
        Ok(())
    }
}

//! The branches of a repository: which there are, the names they had, what
//! their reflogs say, and the worktrees they are on.

use std::path::{Path, PathBuf};

use super::{commit_of, info, path_from_bytes, run, run_bytes};

/// The remote-tracking branch `branch` is set to follow (`<branch>@{u}`),
/// as a full ref such as `refs/remotes/upstream/main`, if any (#193).
pub(crate) fn upstream_of(dir: &Path, branch: &str) -> Option<String> {
    run(
        dir,
        &[
            "rev-parse",
            "--symbolic-full-name",
            // Read as a branch name, never a tag.
            &format!("{branch}@{{upstream}}"),
        ],
    )
    .filter(|u| u.starts_with("refs/"))
}

/// The reflog of `reference`, newest first: each entry's commit (where it
/// moved to), when (seconds since the epoch, by the clock of whoever
/// moved it; 0 if unreadable) and subject. Every entry is kept, so the
/// one after an entry is where the reference was before it. `None`
/// without one.
pub(super) fn reflog(dir: &Path, reference: &str) -> Option<Vec<(String, i64, String)>> {
    // With --date=unix, %gd is `<ref>@{<seconds>}`.
    let log = run(
        dir,
        &[
            "reflog",
            "show",
            "--no-show-signature",
            "--date=unix",
            "--format=%H%x09%gd%x09%gs",
            reference,
            "--",
        ],
    )?;
    Some(
        log.lines()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let mut f = l.splitn(3, '\t');
                let commit = f.next().unwrap_or_default();
                let at = f
                    .next()
                    .and_then(|s| s.rsplit_once("@{"))
                    .and_then(|(_, t)| t.strip_suffix('}'))
                    .and_then(|t| t.parse().ok())
                    .unwrap_or(0);
                let subject = f.next().unwrap_or_default();
                (commit.to_owned(), at, subject.to_owned())
            })
            .collect(),
    )
}

/// [`former_names`], with when the branch lost each name (seconds since
/// the epoch).
fn former_names_at(dir: &Path, branch: &str) -> Vec<(String, i64)> {
    let mut names: Vec<(String, i64)> = reflog(dir, &format!("refs/heads/{branch}"))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, at, subject)| {
            let (old, _) = subject
                .strip_prefix("Branch: renamed refs/heads/")?
                .split_once(" to refs/heads/")?;
            (old != branch).then(|| (old.to_owned(), at))
        })
        .collect();
    names.reverse();
    names
}

/// The names local branch `branch` had before, oldest first, from its
/// reflog (#182): `git branch -m old new` moves the reflog to the new
/// name and writes "Branch: renamed refs/heads/old to refs/heads/new" in
/// it. Empty without a reflog (expired, or `core.logAllRefUpdates` off).
pub(crate) fn former_names(dir: &Path, branch: &str) -> Vec<String> {
    let mut names: Vec<String> = former_names_at(dir, branch)
        .into_iter()
        .map(|(old, _)| old)
        .collect();
    names.dedup();
    names
}

/// A local branch that had another name before (#182).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRename {
    pub from: String,
    pub to: String,
    /// When, in seconds since the epoch: a branch with the old name
    /// written on only after this is another branch (#413).
    pub at: i64,
}

/// Local branches by the names they had before (#182), from each
/// branch's reflog.
pub fn branch_renames(dir: &Path) -> Vec<BranchRename> {
    local_branches(dir)
        .into_iter()
        .flat_map(|b| {
            former_names_at(dir, &b)
                .into_iter()
                .map(move |(from, at)| BranchRename {
                    from,
                    to: b.clone(),
                    at,
                })
        })
        .collect()
}

/// The local branches, by name. Empty outside git.
pub fn local_branches(dir: &Path) -> Vec<String> {
    // lstrip, not short: a branch named like a tag stays unambiguous.
    run(
        dir,
        &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"],
    )
    .unwrap_or_default()
    .lines()
    .filter(|b| !b.is_empty())
    .map(str::to_owned)
    .collect()
}

/// The commit local branch `branch` is at, if there is one: by its full name,
/// since a tag of the same name would win over it (#198).
pub(crate) fn branch_tip(dir: &Path, branch: &str) -> Option<String> {
    commit_of(dir, &format!("refs/heads/{branch}"))
}

/// The remote-tracking branches named `branch`, of any remote
/// (`refs/remotes/<remote>/<branch>`).
pub(super) fn remotes_of(dir: &Path, branch: &str) -> Vec<String> {
    run(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(refname:lstrip=3)",
            "refs/remotes",
        ],
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| l.split_once('\t'))
    .filter(|(_, name)| *name == branch)
    .map(|(r, _)| r.to_owned())
    .collect()
}

/// Whether `branch` is a local branch or a remote-tracking one of any
/// remote.
pub fn branch_exists(dir: &Path, branch: &str) -> bool {
    branch_tip(dir, branch).is_some() || !remotes_of(dir, branch).is_empty()
}

/// The repository's worktrees that exist (`git worktree list`): each one's
/// root and the branch it is on (`None`: detached or bare). Empty outside
/// git. One git would prune is left out: its folder is gone.
pub fn worktrees(dir: &Path) -> Vec<(String, Option<String>)> {
    worktree_list(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.prunable)
        .map(|w| (w.path.to_string_lossy().into_owned(), w.branch))
        .collect()
}

/// A worktree as `git worktree list` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Its root, as git wrote it, byte for byte.
    pub path: PathBuf,
    /// The branch it is on; `None`: detached, or bare.
    pub branch: Option<String>,
    /// `prunable`: git's record of it points to a `.git` that is not there
    /// (its folder removed by hand), and `git worktree prune` drops it.
    pub prunable: bool,
    /// `locked` (`git worktree lock`): kept even with its folder missing,
    /// as on a drive not mounted.
    pub locked: bool,
}

/// Every worktree git has a record of, the ones it would prune too, or
/// `None` when git does not answer: outside git, or git missing, failing
/// or older than 2.36 (no `-z`). For a caller that must not read a failure
/// as "no worktree" (#421); in a repository the list has the main worktree
/// at least. Read with `-z`: a root with a line break in its name is one
/// root, not two lines. Read as bytes: on Unix a root whose name is not
/// UTF-8 is that root, not another.
pub fn worktree_list(dir: &Path) -> Option<Vec<Worktree>> {
    let out = run_bytes(dir, &["worktree", "list", "--porcelain", "-z"])?;
    Some(parse_worktree_list(&out))
}

/// `git worktree list --porcelain -z` as [`Worktree`]s: fields end with a
/// NUL, and a worktree with one more.
fn parse_worktree_list(out: &[u8]) -> Vec<Worktree> {
    let mut list: Vec<Worktree> = Vec::new();
    for field in out.split(|b| *b == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            list.push(Worktree {
                path: path_from_bytes(path.to_vec()),
                branch: None,
                prunable: false,
                locked: false,
            });
            continue;
        }
        let Some(last) = list.last_mut() else {
            continue;
        };
        if let Some(b) = field.strip_prefix(b"branch refs/heads/") {
            last.branch = Some(String::from_utf8_lossy(b).into_owned());
        } else if field == b"prunable" || field.starts_with(b"prunable ") {
            last.prunable = true;
        } else if field == b"locked" || field.starts_with(b"locked ") {
            last.locked = true;
        }
    }
    list
}

/// Where HEAD was each time this worktree left `branch`, and when it left
/// (seconds since the epoch), newest first (#183): in HEAD's reflog, the
/// entry before each `checkout: moving from <branch> to …` (`git switch`
/// writes the same). What a deleted branch had reached, when no session
/// recorded it; the name only, so a departure may be from an older branch
/// of that name (#413).
pub fn left_commits(dir: &Path, branch: &str) -> Vec<(String, i64)> {
    let entries = reflog(dir, "HEAD").unwrap_or_default();
    let leaving = format!("checkout: moving from {branch} to ");
    let mut out = Vec::new();
    for (i, (_, at, subject)) in entries.iter().enumerate() {
        if subject.starts_with(&leaving)
            && let Some((before, ..)) = entries.get(i + 1)
        {
            out.push((before.clone(), *at));
        }
    }
    out
}

/// What branch `branch` was at the last time it was merged by its name into
/// local branch `base`, if that was after `since` (seconds since the epoch),
/// when `base` was at `from` (#821). Read in the base's reflog: the entry `git
/// merge <branch>` writes (`merge <branch>: Fast-forward`, or `merge <branch>:
/// Merge made by …`, whatever the message of the merge commit), and the one of
/// a merge committed after its conflicts, if it kept git's message (`commit
/// (merge): Merge branch '<branch>'`). By the name only, as [`left_commits`].
///
/// Git dates in whole seconds: a merge in the very second of `since` came
/// after if its entry is newer than the last one that took the base to `from`.
/// With no `from`, or none in the reflog, which came first is unknown: `None`.
pub(crate) fn merged_since(
    dir: &Path,
    base: &str,
    branch: &str,
    since: i64,
    from: Option<&str>,
) -> Option<String> {
    let merge = format!("merge {branch}: ");
    let concluded = format!("commit (merge): Merge branch '{branch}'");
    let log = reflog(dir, &format!("refs/heads/{base}"))?;
    let (entry, at, tip) = log
        .iter()
        .enumerate()
        .find_map(|(entry, (commit, at, subject))| {
            let fast_forward = match subject.strip_prefix(&merge) {
                Some(how) => how == "Fast-forward",
                // "Merge branch 'x' of <url>" is a remote's branch.
                None => {
                    let rest = subject.strip_prefix(&concluded)?;
                    if !(rest.is_empty() || rest.starts_with(" into ")) {
                        return None;
                    }
                    false
                }
            };
            let tip = if fast_forward {
                commit.clone()
            } else {
                commit_of(dir, &format!("{commit}^2"))?
            };
            Some((entry, *at, tip))
        })?;
    // Newest first: what came after has the lower place.
    let after_from = || {
        log.iter()
            .position(|(commit, at, _)| *at <= since && Some(commit.as_str()) == from)
            .is_some_and(|began| entry < began)
    };
    (at > since || (at == since && after_from())).then_some(tip)
}

/// The commits HEAD was rewritten from by `git commit --amend`, newest
/// first (#190): the run of `commit (amend)` entries at the top of HEAD's
/// reflog, each one's previous commit. Empty if the last move of HEAD was
/// not an amend, or without a reflog.
pub fn amended_from(dir: &Path) -> Vec<String> {
    let Some(log) = run(
        dir,
        &[
            "reflog",
            "show",
            "--no-show-signature",
            "--format=%H%x09%gs",
            "-n",
            "50",
            "HEAD",
            "--",
        ],
    ) else {
        return Vec::new();
    };
    let entries: Vec<(&str, &str)> = log.lines().filter_map(|l| l.split_once('\t')).collect();
    let mut out = Vec::new();
    for (i, (_, subject)) in entries.iter().enumerate() {
        if !subject.starts_with("commit (amend)") {
            break;
        }
        if let Some((before, _)) = entries.get(i + 1) {
            out.push((*before).to_owned());
        }
    }
    out
}

/// The branch the repository treats as base: `origin/HEAD` when known,
/// otherwise the current branch.
pub fn default_branch(dir: &Path) -> Option<String> {
    origin_head(dir).or_else(|| info(dir)?.branch)
}

/// The branch `origin/HEAD` points to (the remote's default branch, as of
/// the clone or the last `git remote set-head`), if known.
pub(crate) fn origin_head(dir: &Path) -> Option<String> {
    run(
        dir,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .and_then(|r| r.strip_prefix("origin/").map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #421: `-z` keeps a root with a line break in its name whole, and a
    /// worktree git would prune, or locked, says so (here the folder of
    /// `w1` was removed by hand and made again; `w2` was locked with a
    /// reason of two lines).
    #[test]
    fn the_worktree_list_is_read_field_by_field() {
        let out = "worktree /r/m\0HEAD 1808\0branch refs/heads/main\0\0\
                   worktree /r/w\nworktree /r/x\0HEAD 1808\0detached\0\0\
                   worktree /r/w1\0HEAD 1808\0branch refs/heads/w1\0\
                   prunable gitdir file points to non-existent location\0\0\
                   worktree /r/w2\0HEAD 1808\0branch refs/heads/w2\0locked a\nb\0\0";
        let list = parse_worktree_list(out.as_bytes());
        let w = |path: &str, branch: Option<&str>, prunable: bool, locked: bool| Worktree {
            path: path.into(),
            branch: branch.map(str::to_owned),
            prunable,
            locked,
        };
        assert_eq!(
            list,
            vec![
                w("/r/m", Some("main"), false, false),
                w("/r/w\nworktree /r/x", None, false, false),
                w("/r/w1", Some("w1"), true, false),
                w("/r/w2", Some("w2"), false, true),
            ]
        );
        assert!(parse_worktree_list(b"").is_empty());
    }
}

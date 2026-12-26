//! Whether the work of a branch reached the base: which commits are its own,
//! and whether a commit of the base holds their content.

use std::path::Path;
use std::process::Stdio;

use super::branches::reflog;
use super::{END_BY, collect, commit_of, git, is_ancestor, merge_base, run, run_raw};

/// Whether local branch `branch`, between `start` and `tip`, holds a
/// commit made on it, by its reflog (#185, #187): a commit (amended or
/// not), a merge commit, a cherry-pick, a revert, an applied patch, or
/// one a rebase of it rewrote (the reflog's
/// `rebase (finish): refs/heads/<branch> onto <base>`: the commits from
/// that base to the new tip). Also one made on it in another clone (#346):
/// a commit it moved to without making one (a `git pull`, a fast-forward
/// merge of, a rebase on or a reset to its branch on a remote) that came
/// from its own branch on a remote, and that the base, `base_refs` (full
/// refs of the base, `base` its name), did not hold when it moved, by
/// their reflogs. Came from it: a fetch, not a push from here, had brought
/// it to `refs/remotes/*/<branch>` or to its upstream, by their reflogs;
/// or a `git pull` with no repository named (only options) moved it, and
/// its upstream is not the base: a `fetch --prune` takes the reflog of a
/// remote branch deleted after the merge. `Some(false)` when it only moved
/// to commits made elsewhere (the base merged into it as a fast-forward,
/// here or in the remote branch it pulled) or its own were all dropped (a
/// rebase that drops them, a reset): it is then inside the base without
/// anything of it having been merged. `None` without a reflog.
pub(crate) fn has_own_commits(
    dir: &Path,
    branch: &str,
    start: &str,
    tip: &str,
    base: &str,
    base_refs: &[String],
) -> Option<bool> {
    let entries = reflog(dir, &format!("refs/heads/{branch}"))?;
    if entries.is_empty() {
        return None;
    }
    let mut own: Vec<String> = Vec::new();
    // Where it moved to without making a commit: when, and how.
    let mut moved: Vec<(&str, i64, &str)> = Vec::new();
    for (commit, at, subject) in &entries {
        if subject.starts_with("commit")
            || subject.starts_with("cherry-pick")
            || subject.starts_with("revert")
            || subject.starts_with("am")
            || subject.contains("Merge made by")
        {
            own.push(commit.clone());
            continue;
        }
        if subject.contains("(finish): refs/heads/")
            && let Some((_, onto)) = subject.rsplit_once(" onto ")
            && let Some(list) = run(dir, &["rev-list", &format!("{onto}..{commit}")])
        {
            own.extend(list.lines().map(str::to_owned));
        }
        moved.push((commit, *at, subject));
    }
    let Some(range) = run(dir, &["rev-list", &format!("{start}..{tip}")]) else {
        return if own.is_empty() { Some(false) } else { None };
    };
    let range: Vec<&str> = range.lines().collect();
    if range.iter().any(|c| own.iter().any(|o| o == c)) {
        return Some(true);
    }
    moved.retain(|(c, ..)| range.contains(c));
    if moved.is_empty() {
        return Some(false);
    }
    let upstream = own_upstream(dir, branch, base);
    let fetched = fetched_into(dir, branch, upstream.as_deref());
    Some(moved.iter().any(|(c, at, subject)| {
        let came = fetched.iter().any(|(f, when)| f == c && when <= at)
            || (upstream.is_some() && pulled_from_upstream(subject));
        came && !in_base_at(dir, c, *at, base_refs)
    }))
}

/// The remote-tracking branch local branch `branch` follows
/// (`<branch>@{upstream}`, named by the configuration even after its
/// remote branch is gone; it keeps the old name after a `git branch -m`),
/// unless that one follows the base, `base`.
fn own_upstream(dir: &Path, branch: &str, base: &str) -> Option<String> {
    let out = run(
        dir,
        &[
            "for-each-ref",
            "--format=%(upstream)%09%(upstream:remoteref)",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    let (up, followed) = out.lines().next()?.split_once('\t')?;
    (up.starts_with("refs/remotes/") && followed != format!("refs/heads/{base}"))
        .then(|| up.to_owned())
}

/// Whether a reflog entry is a `git pull` from the upstream: no
/// repository or branch named, only options (`pull -q --no-rebase:
/// Fast-forward`). An option with its value apart (`--depth 1`) reads as
/// one named, and does not count.
fn pulled_from_upstream(subject: &str) -> bool {
    subject
        .strip_prefix("pull")
        .and_then(|rest| rest.split_once(": "))
        .is_some_and(|(args, _)| args.split_whitespace().all(|a| a.starts_with('-')))
}

/// What fetches brought to local branch `branch`'s own branch on a remote
/// (#346), each commit with when (seconds since the epoch): by the reflog
/// of each `refs/remotes/<remote>/<branch>` and of `upstream`, the one it
/// follows ([`own_upstream`]). Not what a push from here wrote there
/// (`update by push`): that went from the branch to the remote, not the
/// other way.
fn fetched_into(dir: &Path, branch: &str, upstream: Option<&str>) -> Vec<(String, i64)> {
    let mut refs: Vec<String> = run(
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
    .collect();
    if let Some(up) = upstream
        && !refs.iter().any(|r| r == up)
    {
        refs.push(up.to_owned());
    }
    refs.iter()
        .flat_map(|r| reflog(dir, r).unwrap_or_default())
        .filter(|(_, _, subject)| !subject.starts_with("update by push"))
        .map(|(commit, at, _)| (commit, at))
        .collect()
}

/// Whether `commit` was in the base at `at` (seconds since the epoch):
/// contained in what one of `base_refs` pointed to then, by its reflog
/// (`<ref>@{@<at>}`; before its oldest entry, the oldest value it
/// records). A ref without a reflog counts with what it points to now: in
/// doubt, the commit was the base's.
fn in_base_at(dir: &Path, commit: &str, at: i64, base_refs: &[String]) -> bool {
    base_refs.iter().any(|r| {
        commit_of(dir, &format!("{r}@{{@{at}}}"))
            .or_else(|| commit_of(dir, r))
            .is_some_and(|then| is_ancestor(dir, commit, &then))
    })
}

/// How many of the base's commits [`landed_in`] compares a squash with.
const SQUASH_SEARCH: usize = 500;

/// Where the work from `start` to `tip` landed in `base` without being
/// merged (#186), by content, without the network: a commit of the base
/// whose patch is the branch's whole diff (a squash merge, local or on
/// GitHub), or, when every commit of the branch has an equivalent in the
/// base (`git cherry`: a rebase merge or cherry-picks), the base itself.
/// The whole diff is the one since `start` or, when the base came into
/// the branch after it (`git merge` of the base, GitHub's "Update
/// branch"), the one since the last base it took in, their merge base
/// (#347): a squash then holds only the branch's own changes, and the diff
/// since `start` also has the base's.
/// `None` when the branch has no commit past `start` or nothing matches
/// exactly; a squash with conflicts resolved differently is not found.
/// Also `None` when every commit past `start` came into local branch
/// `branch` by cherry-pick, by its reflog (#188): a fix taken from the
/// base is in the base, but none of the branch's work is.
pub fn landed_in(
    dir: &Path,
    branch: Option<&str>,
    start: &str,
    tip: &str,
    base: &str,
) -> Option<String> {
    let cherry = run(dir, &["cherry", base, tip, start])?;
    let own: Vec<&str> = cherry.lines().filter(|l| !l.is_empty()).collect();
    if own.is_empty() {
        return None;
    }
    let picked = branch.map(|b| picked_into(dir, b)).unwrap_or_default();
    if own
        .iter()
        .all(|l| l.get(2..).is_some_and(|c| picked.iter().any(|p| p == c)))
    {
        return None;
    }
    if own.iter().all(|l| l.starts_with("- ")) {
        return commit_of(dir, base);
    }
    // From the start and from the last base merged into the branch (#347):
    // either squash is a commit of the base past `start`, so one log of
    // the base finds it.
    let mut from = vec![start.to_owned()];
    from.extend(merge_base(dir, tip, base).filter(|mb| mb != start));
    let wanted: Vec<String> = from
        .iter()
        .filter_map(|f| run_raw(dir, &["diff", "--no-color", "--no-ext-diff", f, tip]))
        .filter_map(|diff| patch_ids(dir, &diff)?.into_iter().next())
        .map(|(id, _)| id)
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let log = run_raw(
        dir,
        &[
            "log",
            "-p",
            // patch-id reads the commit from a `commit <full hash>` line:
            // log.abbrevCommit or format.pretty would leave it out (#342).
            "--format=commit %H",
            "--no-show-signature",
            "--no-color",
            "--no-ext-diff",
            "--no-merges",
            &format!("--max-count={SQUASH_SEARCH}"),
            &format!("{start}..{base}"),
        ],
    )?;
    patch_ids(dir, &log)?
        .into_iter()
        .find(|(id, _)| wanted.contains(id))
        .map(|(_, commit)| commit)
}

/// The commits a cherry-pick made on local branch `branch`, by its reflog
/// (`cherry-pick: …`); empty without one.
fn picked_into(dir: &Path, branch: &str) -> Vec<String> {
    run(
        dir,
        &[
            "reflog",
            "show",
            "--no-show-signature",
            "--format=%H%x09%gs",
            &format!("refs/heads/{branch}"),
            "--",
        ],
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| l.split_once('\t'))
    .filter(|(_, subject)| subject.starts_with("cherry-pick"))
    .map(|(commit, _)| commit.to_owned())
    .collect()
}

/// `git patch-id --stable` of `patches`: (patch id, commit) pairs, the
/// commit all zeros for a bare diff.
fn patch_ids(dir: &Path, patches: &str) -> Option<Vec<(String, String)>> {
    use std::io::Write as _;
    if patches.trim().is_empty() {
        return None;
    }
    let mut child = git()
        .args(["patch-id", "--stable"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Written from another thread: a large input would fill the pipe
    // while git waits for us to read its output.
    let mut stdin = child.stdin.take()?;
    let input = patches.to_owned();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = collect(child, END_BY.get().copied()).ok()?;
    writer.join().ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(id, commit)| (id.to_owned(), commit.to_owned()))
            .collect(),
    )
}

//! Minimal git queries through the `git` binary.
//!
//! `git log` and `git reflog show` obey the user's configuration, so each
//! call whose output is read sets what it prints (#342): `--format`
//! (`log.abbrevCommit` and `format.pretty` change the default one),
//! `--no-show-signature` (`log.showSignature` writes a line about each
//! signed commit before it, whatever the format) and, in a log of one
//! path, `--no-follow` (`log.follow` follows it, and fails with
//! `--full-diff`).
//!
//! Every call only reads, and none takes `.git/index.lock` (#420): the
//! hooks run them while the user or another session may be running `git
//! add` or `git commit` in the same worktree, which fail with "Unable to
//! create '.git/index.lock': File exists" while a reader holds it. Each
//! one starts from `git()`, which turns those locks off.
//!
//! A folder outside git and a git that did not answer are told apart where it
//! matters (#341): [`read`], [`write_branch`], [`list_files`] and
//! `list_paths` give [`Failed`] when git did not run, or refused a
//! repository that is there ("detected dubious ownership"), with what it
//! said. Taken for "no git", a write would lose its branch and be definitive in silence, and `nomd init`
//! would make a second database. The others give what they give outside git
//! (`None`, an empty list, `false`).
//!
//! A git that never ends (a stuck `core.fsmonitor` hook, a network drive gone)
//! would hold a hook to the limit of its harness, which kills it and takes
//! nothing from it (#629). So a hook sets the moment by which all its git
//! calls must have ended ([`end_by`]): one that has not by then is killed, and
//! the others do not start. Such a call failed: those four give [`Failed`],
//! the others what they give outside git, and [`cut_short`] says that it
//! happened, so that nothing read then is taken for what the worktree holds. A
//! command and the MCP server set none: there a large repository may take its
//! time.
//!
//! Running git, and what is asked about one folder (its repository, what is
//! checked out, a commit), is here; the rest is in three parts:
//!
//! - `files`: the files of a worktree, and where one went;
//! - `branches`: the branches of a repository, and the worktrees they are on;
//! - `landed`: whether the work of a branch is in the base.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

mod branches;
mod files;
#[cfg(test)]
#[path = "../tests/common/git_env.rs"]
mod git_env;
mod landed;

pub use branches::{
    BranchRename, Worktree, amended_from, branch_exists, branch_renames, default_branch,
    left_commits, local_branches, worktree_list, worktrees,
};
pub(crate) use branches::{branch_tip, former_names, merged_since, origin_head, upstream_of};
pub(crate) use files::{Paths, grep, list_paths};
pub use files::{changed_files, file_moved_to, ignored, list_files, unpushed_files};
pub(crate) use landed::has_own_commits;
pub use landed::landed_in;

/// A `git` command that takes no optional lock (#420). `git status`
/// refreshes the index and, by default, writes it back under
/// `.git/index.lock`; `GIT_OPTIONAL_LOCKS=0`, what `--no-optional-locks`
/// sets and git's documentation asks of whoever runs it in the
/// background, leaves that write out. The variable, not the option: a git
/// older than 2.15 ignores it instead of refusing the call. `git diff`
/// against the worktree writes the refreshed index even so (git 2.55), so
/// none runs here: [`file_moved_to`] reads with `git diff-index`, which
/// never writes it. In the unit tests, whose fixtures take it too, it is
/// out of the machine's git configuration and the caller's git
/// environment (#340).
pub(crate) fn git() -> Command {
    let mut cmd = crate::process::command("git");
    #[cfg(test)]
    git_env::without_callers_git_env(&mut cmd);
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd
}

/// When every git call of this process must have ended ([`end_by`]).
static END_BY: OnceLock<Instant> = OnceLock::new();
/// Whether one did not ([`cut_short`]).
static CUT_SHORT: AtomicBool = AtomicBool::new(false);

/// Every git call of this process ends by `until` (#629), for its whole
/// life: for a hook, whose harness kills it at a limit. The first call
/// sets it.
pub fn end_by(until: Instant) {
    let _ = END_BY.set(until);
}

/// Whether a git call of this process was killed, or not made, for the
/// moment [`end_by`] set.
pub fn cut_short() -> bool {
    CUT_SHORT.load(Ordering::SeqCst)
}

/// What `cmd` wrote and how it ended, as std's `output`, by the moment
/// [`end_by`] set.
fn output(cmd: &mut Command) -> io::Result<Output> {
    output_by(cmd, END_BY.get().copied())
}

fn output_by(cmd: &mut Command, until: Option<Instant>) -> io::Result<Output> {
    let Some(at) = until else {
        return cmd.output();
    };
    if Instant::now() >= at {
        return Err(out_of_time());
    }
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    collect(child, until)
}

/// What `child` writes in its pipes and how it ends; killed at `until`.
fn collect(mut child: Child, until: Option<Instant>) -> io::Result<Output> {
    let Some(until) = until else {
        return child.wait_with_output();
    };
    let left = || until.saturating_duration_since(Instant::now());
    // Not joined: what git started (an fsmonitor hook) may outlive it with
    // the pipes open.
    let stdout = read_aside(child.stdout.take());
    let stderr = read_aside(child.stderr.take());
    if let Ok(stdout) = stdout.recv_timeout(left())
        && let Ok(stderr) = stderr.recv_timeout(left())
    {
        let (stdout, stderr) = (stdout?, stderr?);
        // Its pipes closed, it is ending.
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            if left().is_zero() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    // Not waited for: one stuck in the system may not die at once.
    let _ = child.kill();
    let _ = child.try_wait();
    Err(out_of_time())
}

/// Reads `pipe` to its end in a thread of its own.
fn read_aside(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (to, from) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let read = pipe.map_or(Ok(0), |mut p| p.read_to_end(&mut all));
        let _ = to.send(read.map(|_| all));
    });
    from
}

fn out_of_time() -> io::Error {
    CUT_SHORT.store(true, Ordering::SeqCst);
    io::Error::new(
        io::ErrorKind::TimedOut,
        "it did not end in the time a hook has for git",
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitInfo {
    /// Shared `.git` directory: the same for every worktree of the repository.
    pub common_dir: PathBuf,
    /// Root of the current worktree.
    pub toplevel: PathBuf,
    /// Current branch, also before its first commit, when no ref has it yet;
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
}

/// Git did not answer about a folder that is in a repository (#341): it
/// could not be run, or it failed for another reason than there being no
/// worktree there.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "git did not answer about {}, which is in a git repository, and nomd does not take it for a \
     folder outside git. Make `git status` work there, for the user and with the PATH nomd runs \
     with, and try again. What happened: {why}",
    dir.display()
)]
pub struct Failed {
    /// The folder git was run in.
    pub dir: PathBuf,
    /// Git's message, or why it could not be run.
    pub why: String,
}

/// [`answer_bytes`], as text.
fn answer(dir: &Path, args: &[&str]) -> Result<Option<String>, Failed> {
    Ok(answer_bytes(dir, args)?.map(|out| String::from_utf8_lossy(&out).into_owned()))
}

/// The stdout of [`answer_output`], byte for byte.
fn answer_bytes(dir: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Failed> {
    Ok(answer_output(dir, args)?.map(|out| out.stdout))
}

/// What a git command in `dir` wrote, telling its failures apart: `None`
/// when there is no worktree there. Git's messages are read in English
/// (`LC_ALL`), so that the two that say so are known. When git says
/// anything else, or does not run, the `.git` entries say whether there is
/// a repository ([`crate::location::in_repository`]): with none, a machine
/// without git, or with a configuration git cannot read, is outside git.
fn answer_output(dir: &Path, args: &[&str]) -> Result<Option<Output>, Failed> {
    let why = match output(git().args(args).current_dir(dir).env("LC_ALL", "C")) {
        Ok(out) if out.status.success() => {
            return Ok(Some(out));
        }
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            // The second: a bare repository, or inside a `.git` folder.
            if said.contains("not a git repository (or any")
                || said.contains("must be run in a work tree")
            {
                return Ok(None);
            }
            if said.is_empty() {
                format!("it failed ({})", out.status)
            } else {
                said
            }
        }
        // A worktree removed under a session: the error is of the folder.
        Err(_) if !dir.is_dir() => "the folder is not there".to_owned(),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => e.to_string(),
        Err(e) => format!("it could not be run ({e})"),
    };
    if !crate::location::in_repository(dir) {
        return Ok(None);
    }
    Err(Failed {
        dir: dir.to_owned(),
        why,
    })
}

/// Trimmed stdout of a successful git command.
fn run(dir: &Path, args: &[&str]) -> Option<String> {
    run_raw(dir, args).map(|s| s.trim().to_owned())
}

/// Untrimmed stdout: porcelain formats start lines with a space.
fn run_raw(dir: &Path, args: &[&str]) -> Option<String> {
    run_bytes(dir, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Stdout as git wrote it, byte for byte: on Unix a path is any bytes,
/// and read as text one that is not UTF-8 would come back another (#421).
fn run_bytes(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = output(git().args(args).current_dir(dir)).ok()?;
    if !out.status.success() {
        return None;
    }
    Some(out.stdout)
}

/// A path git wrote, as bytes: on Unix those bytes, whatever they are; on
/// Windows git writes UTF-8.
pub(crate) fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// The repository's git common dir, absolute, as git gives it read in
/// `dir`, byte for byte (#421); `None` when git does not answer.
pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    let mut out = run_bytes(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    // Only the line break git ends it with: a name may end in a space.
    if out.last() == Some(&b'\n') {
        out.pop();
    }
    (!out.is_empty()).then(|| path_from_bytes(out))
}

/// [`read`], with `None` also when git did not answer: for what does no
/// harm taking the folder for one outside git, or reads the `.git` entries
/// then ([`crate::location::find`]).
pub fn info(dir: &Path) -> Option<GitInfo> {
    read(dir).ok().flatten()
}

/// An option `git rev-parse` does not know, which it writes as it came, on
/// a line of its own: between two paths, it says where the first ends.
const BETWEEN: &str = "--nomd-between";

/// The two paths of a `git rev-parse` with [`BETWEEN`] between them, byte
/// for byte: each ends with the line break git writes after it, and may
/// have others, or end in a space (#634).
fn two_paths(out: &[u8]) -> Option<(PathBuf, PathBuf)> {
    let between = format!("\n{BETWEEN}\n");
    let at = out
        .windows(between.len())
        .position(|w| w == between.as_bytes())?;
    let (first, second) = (&out[..at], &out[at + between.len()..]);
    let second = second.strip_suffix(b"\n").unwrap_or(second);
    (!first.is_empty() && !second.is_empty()).then(|| {
        (
            path_from_bytes(first.to_vec()),
            path_from_bytes(second.to_vec()),
        )
    })
}

/// What git says about `dir`: `None` when it is not inside a git worktree,
/// and [`Failed`] when it is in a repository and git did not answer.
pub fn read(dir: &Path) -> Result<Option<GitInfo>, Failed> {
    // Both in one call: every hook makes it.
    let Some(paths) = answer_bytes(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            BETWEEN,
            "--show-toplevel",
        ],
    )?
    else {
        return Ok(None);
    };
    let Some((common_dir, toplevel)) = two_paths(&paths) else {
        return Ok(None);
    };
    let branch = answer(dir, &["branch", "--show-current"])?
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty());
    Ok(Some(GitInfo {
        common_dir,
        toplevel,
        branch,
    }))
}

/// Prefix of the branch name writes made with a detached HEAD take
/// ([`write_branch`]).
pub(crate) const DETACHED: &str = "detached@";

/// The branch a write in `dir` belongs to (#184). The current branch, also
/// before its first commit (#343): one other than the base is then registered
/// with no `start_commit`, and its writes are pending. With a detached HEAD,
/// the branch a rebase in progress is rewriting (`rebase-merge/head-name`,
/// `rebase-apply/head-name`) or the one a bisect started from
/// (`BISECT_START`), since both come back to it; a plain checkout of a commit
/// gives `detached@<commit>`, a branch no ref will ever have: its writes stay
/// pending until someone keeps them (`nomd branch merged`) or reverts them,
/// never definitive in silence. [`Failed`] when git does not say which (#341).
pub fn write_branch(dir: &Path, info: &GitInfo) -> Result<String, Failed> {
    if let Some(b) = &info.branch {
        return Ok(b.clone());
    }
    let ask = |args: &[&str]| {
        answer(dir, args)?
            .map(|out| out.trim().to_owned())
            .filter(|out| !out.is_empty())
            .ok_or_else(|| Failed {
                dir: dir.to_owned(),
                why: format!("`git {}` gave nothing", args.join(" ")),
            })
    };
    let git_dir = PathBuf::from(ask(&["rev-parse", "--absolute-git-dir"])?);
    let read = |p: &[&str]| {
        let path = p.iter().fold(git_dir.clone(), |acc, s| acc.join(s));
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    for head_name in [
        read(&["rebase-merge", "head-name"]),
        read(&["rebase-apply", "head-name"]),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(b) = head_name.strip_prefix("refs/heads/") {
            return Ok(b.to_owned());
        }
    }
    if let Some(start) = read(&["BISECT_START"])
        && branch_tip(dir, &start).is_some()
    {
        return Ok(start);
    }
    let head = ask(&["rev-parse", "HEAD"])?;
    Ok(format!("{DETACHED}{}", &head[..head.len().min(10)]))
}

/// Whether git matches paths without case in the repository of `dir`, as
/// it matches the patterns of its exclude sources: `core.ignoreCase`, read
/// as git reads its configuration (the repository's, the worktree's, the
/// user's, the system's). Unset, it is false, git's default; `git init` and
/// `git clone` set it true where the file system has no case (Windows,
/// macOS). False when git does not answer, or the value is not a boolean.
pub fn ignore_case(dir: &Path) -> bool {
    run(dir, &["config", "--type=bool", "core.ignoreCase"]).as_deref() == Some("true")
}

/// Current commit, if any.
pub fn head_commit(dir: &Path) -> Option<String> {
    run(dir, &["rev-parse", "HEAD"]).filter(|h| !h.is_empty())
}

/// Current commit and the branch HEAD is on (`None` when it is detached,
/// also in a rebase or a bisect), in one git call. `None` outside git or
/// before the first commit.
pub fn head_and_branch(dir: &Path) -> Option<(String, Option<String>)> {
    let out = run(dir, &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"])?;
    let mut lines = out.lines();
    let commit = lines.next().filter(|c| !c.is_empty())?.to_owned();
    let branch = lines
        .next()
        .and_then(|r| r.strip_prefix("refs/heads/"))
        .map(str::to_owned);
    Some((commit, branch))
}

/// Commit a revision points to, if it exists.
pub(crate) fn commit_of(dir: &Path, rev: &str) -> Option<String> {
    run(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .filter(|c| !c.is_empty())
}

/// The best common ancestor of `a` and `b`.
pub fn merge_base(dir: &Path, a: &str, b: &str) -> Option<String> {
    run(dir, &["merge-base", a, b]).filter(|c| !c.is_empty())
}

/// `commit` as short as git's logs show it.
pub(crate) fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// How HEAD went from `old` to `new`, for the session's log (#499): the
/// commits after `old` up to `new`, newest first, as `<short hash>
/// <subject>`, at most `max` and a last `…` line if there are more; or,
/// when `new` does not come from `old` (an amend, a reset, another
/// branch) or git cannot tell, the line `<old>..<new>` in short hashes.
pub fn head_moves(dir: &Path, old: &str, new: &str, max: usize) -> Vec<String> {
    let range = format!("{old}..{new}");
    let listed = is_ancestor(dir, old, new)
        .then(|| {
            run(
                dir,
                &[
                    "log",
                    "--no-show-signature",
                    "--format=%h %s",
                    "-n",
                    &(max + 1).to_string(),
                    &range,
                ],
            )
        })
        .flatten();
    let mut lines: Vec<String> = listed
        .iter()
        .flat_map(|l| l.lines())
        .map(str::to_owned)
        .collect();
    if lines.is_empty() {
        return vec![format!("{}..{}", short(old), short(new))];
    }
    if lines.len() > max {
        lines.truncate(max);
        lines.push("…".to_owned());
    }
    lines
}

/// Whether commit `a` is contained in `b`.
pub fn is_ancestor(dir: &Path, a: &str, b: &str) -> bool {
    output(
        git()
            .args(["merge-base", "--is-ancestor", a, b])
            .current_dir(dir),
    )
    .is_ok_and(|o| o.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #629: a git that does not end is killed at the moment given, and
    /// none starts after it; one that ends in time gives what it wrote,
    /// however much, and its failure.
    #[test]
    fn a_git_that_does_not_end_is_cut_short() {
        // Waits for the input that never comes.
        let mut stuck = git()
            .args(["hash-object", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = stuck.stdin.take();
        let from = Instant::now();
        let e = collect(stuck, Some(from + Duration::from_millis(300))).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(from.elapsed() < Duration::from_secs(20), "{from:?}");
        assert!(cut_short());
        drop(input);

        let e = output_by(git().arg("--version"), Some(Instant::now())).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);

        let soon = || Some(Instant::now() + Duration::from_secs(60));
        let help = output_by(git().args(["help", "-a"]), soon()).unwrap();
        assert!(help.status.success());
        assert_eq!(
            help.stdout,
            output_by(git().args(["help", "-a"]), None).unwrap().stdout
        );
        let bad = output_by(git().arg("no-such-command"), soon()).unwrap();
        assert!(!bad.status.success() && !bad.stderr.is_empty(), "{bad:?}");
    }

    /// #634: a root with a line break in its name, or a space at its end,
    /// is that root.
    #[test]
    fn two_paths_of_one_call_are_read_whole() {
        let two = |out: &str| two_paths(out.as_bytes());
        let paths = |a: &str, b: &str| Some((PathBuf::from(a), PathBuf::from(b)));
        assert_eq!(
            two("/r/m/.git\n--nomd-between\n/r/w\n"),
            paths("/r/m/.git", "/r/w")
        );
        assert_eq!(
            two("/r/m\nx/.git\n--nomd-between\n/r/w\ny \n"),
            paths("/r/m\nx/.git", "/r/w\ny ")
        );
        assert_eq!(two("/r/m/.git\n--nomd-between\n"), None);
        assert_eq!(two(""), None);
    }

    /// #634: what git answers in such a worktree (no such name on
    /// Windows).
    #[cfg(unix)]
    #[test]
    fn a_worktree_with_a_line_break_in_its_name_is_read_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (main, other) = (root.join("main\nrepo"), root.join("work\ntree "));
        std::fs::create_dir(&main).unwrap();
        let run = |args: &[&str]| {
            let out = git().args(args).current_dir(&main).output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "a",
        ]);
        let to = other.to_str().unwrap();
        run(&["worktree", "add", "-q", "-b", "w", to]);
        for (dir, branch) in [(&main, "main"), (&other, "w")] {
            let info = info(dir).unwrap();
            assert_eq!(info.common_dir, main.join(".git"));
            assert_eq!(&info.toplevel, dir);
            assert_eq!(info.branch.as_deref(), Some(branch));
        }
    }
}

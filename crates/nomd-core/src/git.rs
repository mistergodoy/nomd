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
//! A folder outside git and a git that did not answer are told apart where
//! it matters (#341): [`read`] and [`list_files`] give [`Failed`] when git
//! did not run, or refused a repository that is there ("detected dubious
//! ownership"), with what it said. Taken for "no git", a write would lose
//! its branch and be definitive in silence, and `nomd init` would make a
//! second database. The others give `None` either way.
//!
//! A git that never ends (a stuck `core.fsmonitor` hook, a network drive
//! gone) would hold a hook to the limit of its harness, which kills it and
//! takes nothing from it (#629). So a hook sets the moment by which all its
//! git calls must have ended ([`end_by`]): one that has not by then is
//! killed, and the others do not start. Such a call failed: [`read`] and
//! [`list_files`] give [`Failed`], the others what they give outside git,
//! and [`cut_short`] says that it happened, so that nothing read then is
//! taken for what the worktree holds. A command and the MCP server set
//! none: there a large repository may take its time.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "../tests/common/git_env.rs"]
mod git_env;

/// A `git` command that takes no optional lock (#420). `git status`
/// refreshes the index and, by default, writes it back under
/// `.git/index.lock`; `GIT_OPTIONAL_LOCKS=0`, what `--no-optional-locks`
/// sets and git's documentation asks of whoever runs it in the
/// background, leaves that write out. The variable, not the option: a git
/// older than 2.15 ignores it instead of refusing the call. `git diff`
/// against the worktree writes the refreshed index even so (git 2.55), so
/// none runs here: [`renamed_to`] reads with `git diff-index`, which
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

/// Stdout of a git command in `dir`, telling its failures apart: `None`
/// when there is no worktree there. Git's messages are read in English
/// (`LC_ALL`), so that the two that say so are known. When git says
/// anything else, or does not run, the `.git` entries say whether there is
/// a repository ([`crate::location::in_repository`]): with none, a machine
/// without git, or with a configuration git cannot read, is outside git.
fn answer_bytes(dir: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Failed> {
    let why = match output(git().args(args).current_dir(dir).env("LC_ALL", "C")) {
        Ok(out) if out.status.success() => {
            return Ok(Some(out.stdout));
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

/// The branch a write in `dir` belongs to (#184). The current branch,
/// also before its first commit (#343): one other than the base is then
/// registered with no `start_commit`, and its writes are pending. With a detached HEAD, the branch a rebase in progress is rewriting
/// (`rebase-merge/head-name`, `rebase-apply/head-name`) or the one a
/// bisect started from (`BISECT_START`), since both come back to it; a
/// plain checkout of a commit gives `detached@<commit>`, a branch no ref
/// will ever have: its writes stay pending until someone keeps them
/// (`nomd branch merged`) or reverts them, never definitive in silence.
/// [`Failed`] when git does not say which (#341).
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
        && commit_of(dir, &format!("refs/heads/{start}")).is_some()
    {
        return Ok(start);
    }
    let head = ask(&["rev-parse", "HEAD"])?;
    Ok(format!("{DETACHED}{}", &head[..head.len().min(10)]))
}

/// Every file of the worktree git knows or would add (tracked, and
/// untracked but not ignored), relative to its root, with forward slashes.
/// `None` outside git, or when git did not answer ([`list_files`]).
pub fn ls_files(dir: &Path) -> Option<Vec<String>> {
    list_files(dir).ok().flatten()
}

/// [`ls_files`], with `None` only outside git and [`Failed`] when git did
/// not answer (#341).
pub fn list_files(dir: &Path) -> Result<Option<Vec<String>>, Failed> {
    let Some(out) = answer(dir, &["ls-files", "-co", "--exclude-standard", "-z"])? else {
        return Ok(None);
    };
    let mut files: Vec<String> = out
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    files.sort();
    files.dedup();
    Ok(Some(files))
}

/// The lines of the files git tracks, as they are in the worktree at `dir`
/// (its root), with any of `texts` in them, whatever the case: path, line
/// number and text. Binary files are left out, and submodules. `None` when
/// git does not answer.
pub(crate) fn grep(dir: &Path, texts: &[&str]) -> Option<Vec<(String, usize, String)>> {
    let mut cmd = git();
    // Each option against the user's `grep.*` configuration.
    cmd.args(["grep", "-nIizF", "--no-color", "--no-column", "--full-name"])
        .arg("--no-recurse-submodules");
    for t in texts {
        cmd.args(["-e", t]);
    }
    let out = output(cmd.current_dir(dir)).ok()?;
    // 1: no line has them.
    if !out.status.success() && out.status.code() != Some(1) {
        return None;
    }
    Some(
        out.stdout
            .split(|b| *b == b'\n')
            .filter_map(|l| {
                let (path, rest) = l.split_at(l.iter().position(|b| *b == 0)?);
                let rest = &rest[1..];
                // After the number, a NUL or a colon, by git's version.
                let end = rest.iter().position(|b| !b.is_ascii_digit())?;
                let line = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
                Some((
                    String::from_utf8_lossy(path).into_owned(),
                    line,
                    String::from_utf8_lossy(&rest[end + 1..]).into_owned(),
                ))
            })
            .collect(),
    )
}

/// Whether git leaves `path` (relative to `dir`; a folder ends in `/`) out
/// of what it would add, as `git status` reads its exclude sources: the
/// `.gitignore` files, `info/exclude` and `core.excludesFile`, each in
/// git's order of precedence, its negations (`!`) and its last matching
/// line deciding; a path in a folder left out is left out. Whether git
/// already tracks it does not count (`--no-index`), and the path need not
/// exist. `None` when git does not answer (outside a repository, or no
/// git).
pub fn ignored(dir: &Path, path: &str) -> Option<bool> {
    let out = output(
        git()
            .args(["check-ignore", "-q", "--no-index", "--", path])
            .current_dir(dir),
    )
    .ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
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

/// Where the file `path` (relative to the root) went by `git mv` (#197):
/// a rename against HEAD (staged or not), else the latest committed rename
/// of it, followed while the new name is gone too. `None` when git knows
/// no rename of it (deleted, or never there).
pub fn renamed_to(dir: &Path, path: &str) -> Option<String> {
    // diff-index, not diff: `git diff HEAD` writes the index it refreshes
    // even without optional locks (#420). Unrefreshed, a file whose stat
    // changed comes as modified: never a rename.
    let pending = run_raw(dir, &["diff-index", "-M", "--name-status", "-z", "HEAD"]);
    let mut path = path.to_owned();
    let mut found = None;
    for _ in 0..10 {
        let committed = || {
            run_raw(
                dir,
                &[
                    "log",
                    // log.follow fails with --full-diff.
                    "--no-follow",
                    "--no-show-signature",
                    "-M",
                    "--diff-filter=R",
                    "--name-status",
                    "--format=",
                    "--full-diff",
                    "-z",
                    "--",
                    &path,
                ],
            )
        };
        let new_name = |out: &str| {
            renames_in(out)
                .find(|(old, _)| *old == path)
                .map(|(_, new)| new.to_owned())
        };
        let next = pending
            .as_deref()
            .and_then(new_name)
            .or_else(|| committed().as_deref().and_then(new_name))?;
        found = Some(next.clone());
        if dir.join(&next).exists() {
            break;
        }
        path = next;
    }
    found
}

/// The renames (old path, new path) in the output of
/// `--name-status -z`: a status field, then one path, or two for a rename
/// or a copy. With `-z` git gives each path as it is: without it, a path
/// out of ASCII (`core.quotepath`, on by default), or with a quote, a
/// backslash or a control character, comes quoted and escaped (#267).
fn renames_in(out: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut fields = out.split('\0').filter(|f| !f.is_empty());
    std::iter::from_fn(move || {
        loop {
            let status = fields.next()?;
            let first = fields.next()?;
            if !status.starts_with(['R', 'C']) {
                continue;
            }
            let second = fields.next()?;
            if status.starts_with('R') {
                return Some((first, second));
            }
        }
    })
}

/// Files changed in the worktree (modified, staged or untracked), relative to
/// its root, with forward slashes. Empty outside git.
pub fn changed_files(dir: &Path) -> Vec<String> {
    // -z: paths as they are, never quoted nor escaped (#267).
    let Some(out) = run_raw(
        dir,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    ) else {
        return Vec::new();
    };
    let mut entries = out.split('\0');
    let mut files = Vec::new();
    while let Some(entry) = entries.next() {
        // "XY path"; a rename or a copy is "XY new\0old": the new path is
        // the one that exists.
        let (Some(xy), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if xy.contains(['R', 'C']) {
            entries.next();
        }
        if !path.is_empty() {
            files.push(path.to_owned());
        }
    }
    files
}

/// Files changed by the commits not yet in the upstream branch (`@{u}`):
/// committed, but not pushed. Empty without an upstream or outside git.
pub fn unpushed_files(dir: &Path) -> Vec<String> {
    // -z: paths as they are, never quoted nor escaped (#267).
    let Some(out) = run_raw(
        dir,
        &[
            "log",
            "--no-show-signature",
            "--name-only",
            "--format=",
            "-z",
            "@{upstream}..HEAD",
        ],
    ) else {
        return Vec::new();
    };
    let mut files: Vec<String> = out
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    files.sort();
    files.dedup();
    files
}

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

/// The reflog of `reference`, newest first: each entry's commit (where it
/// moved to), when (seconds since the epoch, by the clock of whoever
/// moved it; 0 if unreadable) and subject. Every entry is kept, so the
/// one after an entry is where the reference was before it. `None`
/// without one.
fn reflog(dir: &Path, reference: &str) -> Option<Vec<(String, i64, String)>> {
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

/// [`renamed_from`], with when the branch lost each name (seconds since
/// the epoch).
fn renamed_from_at(dir: &Path, branch: &str) -> Vec<(String, i64)> {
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
pub(crate) fn renamed_from(dir: &Path, branch: &str) -> Vec<String> {
    let mut names: Vec<String> = renamed_from_at(dir, branch)
        .into_iter()
        .map(|(old, _)| old)
        .collect();
    names.dedup();
    names
}

/// A local branch that had another name before (#182).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub from: String,
    pub to: String,
    /// When, in seconds since the epoch: a branch with the old name
    /// written on only after this is another branch (#413).
    pub at: i64,
}

/// Local branches by the names they had before (#182), from each
/// branch's reflog.
pub fn renames(dir: &Path) -> Vec<Rename> {
    local_branches(dir)
        .into_iter()
        .flat_map(|b| {
            renamed_from_at(dir, &b)
                .into_iter()
                .map(move |(from, at)| Rename {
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

/// Whether `branch` is a local branch or a remote-tracking one of any
/// remote (`refs/remotes/<remote>/<branch>`).
pub fn branch_exists(dir: &Path, branch: &str) -> bool {
    commit_of(dir, &format!("refs/heads/{branch}")).is_some()
        || run(
            dir,
            &[
                "for-each-ref",
                "--format=%(refname:lstrip=3)",
                "refs/remotes",
            ],
        )
        .is_some_and(|list| list.lines().any(|b| b == branch))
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

/// The best common ancestor of `a` and `b`.
pub fn merge_base(dir: &Path, a: &str, b: &str) -> Option<String> {
    run(dir, &["merge-base", a, b]).filter(|c| !c.is_empty())
}

/// How HEAD went from `old` to `new`, for the session's log (#499): the
/// commits after `old` up to `new`, newest first, as `<short hash>
/// <subject>`, at most `max` and a last `…` line if there are more; or,
/// when `new` does not come from `old` (an amend, a reset, another
/// branch) or git cannot tell, the line `<old>..<new>` in short hashes.
pub fn head_moves(dir: &Path, old: &str, new: &str, max: usize) -> Vec<String> {
    let short = |c: &str| c.get(..7).unwrap_or(c).to_owned();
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

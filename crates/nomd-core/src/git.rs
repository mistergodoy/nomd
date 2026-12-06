//! Minimal git queries through the `git` binary.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitInfo {
    /// Shared `.git` directory: the same for every worktree of the repository.
    pub common_dir: PathBuf,
    /// Root of the current worktree.
    pub toplevel: PathBuf,
    /// Current branch; `None` when HEAD is detached.
    pub branch: Option<String>,
}

fn run(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// `None` when `dir` is not inside a git worktree or git is not installed.
pub fn info(dir: &Path) -> Option<GitInfo> {
    let paths = run(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-toplevel",
        ],
    )?;
    let mut lines = paths.lines();
    let common_dir = PathBuf::from(lines.next()?);
    let toplevel = PathBuf::from(lines.next()?);
    let branch = run(dir, &["branch", "--show-current"]).filter(|b| !b.is_empty());
    Some(GitInfo {
        common_dir,
        toplevel,
        branch,
    })
}

/// The branch the repository treats as base: `origin/HEAD` when known,
/// otherwise the current branch.
pub fn default_branch(dir: &Path) -> Option<String> {
    run(
        dir,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .and_then(|r| r.strip_prefix("origin/").map(str::to_owned))
    .or_else(|| info(dir)?.branch)
}

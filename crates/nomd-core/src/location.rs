//! Where the database lives.
//!
//! Inside a git repository: `<git-common-dir>/nomd/state.db`, outside version
//! control and shared by every worktree. Elsewhere: `.nomd/state.db` in the
//! directory (or an ancestor).
//!
//! A submodule is a repository of its own, with its own history and
//! branches (#196): inside it, the git common dir is
//! `.git/modules/<name>`, so it has its own database (after a `nomd init`
//! there), never the superproject's; without one, commands ask for
//! `nomd init` and the hooks do nothing.

use std::path::{Path, PathBuf};

use crate::git;

pub const FILE_NAME: &str = "state.db";
pub const GIT_SUBDIR: &str = "nomd";
pub const LOCAL_DIR: &str = ".nomd";

/// Path `nomd init` creates the database at, for a command run in `cwd`.
pub fn default_path(cwd: &Path) -> PathBuf {
    match git::info(cwd) {
        Some(g) => g.common_dir.join(GIT_SUBDIR).join(FILE_NAME),
        None => cwd.join(LOCAL_DIR).join(FILE_NAME),
    }
}

/// The database [`find`] would find, read from the `.git` entries on the
/// way up instead of asking git (#202): a hook that runs before every
/// shell command cannot pay for a git process (about 40 ms on Windows).
/// A `.git` folder is the common dir; a `.git` file (a worktree, a
/// submodule) points at the git dir, whose `commondir` file, if any,
/// points at the common one. `None` when that does not lead to a
/// database: the caller falls back to [`find`].
pub fn find_without_git(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let local = dir.join(LOCAL_DIR).join(FILE_NAME);
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let p = dot_git.join(GIT_SUBDIR).join(FILE_NAME);
            return p.is_file().then_some(p);
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let git_dir = text.trim().strip_prefix("gitdir:")?.trim();
            let git_dir = dir.join(git_dir);
            let common = match std::fs::read_to_string(git_dir.join("commondir")) {
                Ok(c) => git_dir.join(c.trim()),
                Err(_) => git_dir,
            };
            let p = common.join(GIT_SUBDIR).join(FILE_NAME);
            return p.is_file().then_some(p);
        }
        if local.is_file() {
            return Some(local);
        }
    }
    None
}

/// Existing database for a command run in `cwd`, if any.
pub fn find(cwd: &Path) -> Option<PathBuf> {
    if let Some(g) = git::info(cwd) {
        let p = g.common_dir.join(GIT_SUBDIR).join(FILE_NAME);
        if p.is_file() {
            return Some(p);
        }
    }
    cwd.ancestors()
        .map(|d| d.join(LOCAL_DIR).join(FILE_NAME))
        .find(|p| p.is_file())
}

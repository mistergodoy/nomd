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

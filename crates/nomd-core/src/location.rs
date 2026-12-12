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
//! `nomd init` and the hooks do nothing. That is for a session that
//! starts inside it: one that started in the superproject and went into
//! the nested repository (`cd`) stays in the database that knows it, and
//! its hooks look for it above ([`all_without_git`], #261).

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
    cwd.ancestors().find_map(database_in).flatten()
}

/// Every database on the way up from `cwd`, nearest first, each with the
/// folder it was found from: the root of a worktree (its `.git` entry,
/// read as [`find_without_git`] reads it) or the folder of a `.nomd`.
/// Past the repository `cwd` is in, unlike [`find_without_git`]: a hook
/// whose session went into a repository nested in its project (a
/// submodule, a clone in vendor/) looks for the database that knows it
/// above that one (#261). The same database may come more than once,
/// from a worktree and from the main one.
pub fn all_without_git(cwd: &Path) -> Vec<(PathBuf, PathBuf)> {
    cwd.ancestors()
        .filter_map(|dir| database_in(dir).flatten().map(|p| (p, dir.to_owned())))
        .collect()
}

/// What folder `dir` says about the database: `None` when it has no
/// `.git` entry and no `.nomd` database; `Some(None)` when it is the root
/// of a repository without a database (or with a `.git` file that cannot
/// be read).
fn database_in(dir: &Path) -> Option<Option<PathBuf>> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        let p = dot_git.join(GIT_SUBDIR).join(FILE_NAME);
        return Some(p.is_file().then_some(p));
    }
    if dot_git.is_file() {
        let common = std::fs::read_to_string(&dot_git).ok().and_then(|text| {
            let git_dir = dir.join(text.trim().strip_prefix("gitdir:")?.trim());
            Some(match std::fs::read_to_string(git_dir.join("commondir")) {
                Ok(c) => git_dir.join(c.trim()),
                Err(_) => git_dir,
            })
        });
        let p = common.map(|c| c.join(GIT_SUBDIR).join(FILE_NAME));
        return Some(p.filter(|p| p.is_file()));
    }
    let local = dir.join(LOCAL_DIR).join(FILE_NAME);
    local.is_file().then_some(Some(local))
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

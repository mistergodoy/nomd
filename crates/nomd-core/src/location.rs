//! Where the database lives.
//!
//! Inside a git repository: `<git-common-dir>/nomd/state.db`, outside version
//! control and shared by every worktree. Elsewhere: `.nomd/state.db` in the
//! directory (or an ancestor). A repository keeps using a `.nomd` made
//! before `git init` inside it (#194), but never the `.nomd` of a folder
//! above it (#290): one never initialized asks for `nomd init` and its
//! hooks warn, instead of writing in another project's memory ([`find`]).
//!
//! A submodule is a repository of its own, with its own history and
//! branches (#196): inside it, the git common dir is
//! `.git/modules/<name>`, so it has its own database (after a `nomd init`
//! there), never the superproject's; without one, commands ask for
//! `nomd init` and the hooks do nothing. That is for a session that
//! starts inside it: one that started in the superproject and went into
//! the nested repository (`cd`) stays in the database that knows it, and
//! its hooks look for it above ([`all_without_git`], #261), as does the
//! nomd its agent runs, which has the session in `CLAUDE_CODE_SESSION_ID`
//! (#455). A database on the way that cannot be read, which may be the
//! session's, stops the search with an error instead of passing it on to
//! another (`db::knows_session`).

use std::path::{Component, Path, PathBuf};

use crate::git;

pub const FILE_NAME: &str = "state.db";
pub const GIT_SUBDIR: &str = "nomd";
pub const LOCAL_DIR: &str = ".nomd";

/// Path `nomd init` creates the database at, for a command run in `cwd`.
/// Outside git, that is `cwd`, even below a folder whose `.nomd` [`find`]
/// gives: `nomd init` refuses to make that second database (#374), as it
/// does in a repository with a `.nomd` made before `git init` (#194).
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
/// points at the common one. A `.nomd` below the root of the repository
/// (a project copied into it, a folder initialized before it went in) is
/// the database only when the repository has none in git, as in [`find`]
/// (#299). `None` when that does not lead to a database: the caller falls
/// back to [`find`].
pub fn find_without_git(cwd: &Path) -> Option<PathBuf> {
    let mut nearest = None;
    for dir in cwd.ancestors() {
        if let Some(common) = common_dir_in(dir) {
            return repository_database(dir, common.as_deref(), nearest);
        }
        nearest = nearest.or_else(|| local_in(dir));
    }
    nearest
}

/// Every database on the way up from `cwd`, nearest first, each with the
/// folder it was found from: the root of a worktree (its `.git` entry,
/// read as [`find_without_git`] reads it) or the folder of a `.nomd`.
/// Past the repository `cwd` is in, unlike [`find_without_git`]: a hook
/// whose session went into a repository nested in its project (a
/// submodule, a clone in vendor/) looks for the database that knows it
/// above that one (#261), and so does the nomd its agent runs (#455).
/// The same database may come more than once, from a worktree and from
/// the main one: whoever asks each one about the session asks it once.
pub fn all_without_git(cwd: &Path) -> Vec<(PathBuf, PathBuf)> {
    cwd.ancestors()
        .filter_map(|dir| database_in(dir).flatten().map(|p| (p, dir.to_owned())))
        .collect()
}

/// What folder `dir` says about the database: `None` when it has no
/// `.git` entry and no `.nomd` database; `Some(None)` when it is the root
/// of a repository without a database (or with a `.git` file that cannot
/// be read). At the root of a worktree whose repository has none in git,
/// the `.nomd` made before `git init` (at that root or at the main
/// worktree's) is its database, as in [`find`] (#194).
fn database_in(dir: &Path) -> Option<Option<PathBuf>> {
    match common_dir_in(dir) {
        Some(common) => Some(repository_database(dir, common.as_deref(), None)),
        None => local_in(dir).map(Some),
    }
}

/// The git common dir of the repository whose worktree root is `dir`,
/// read from its `.git` entry: `None` when `dir` has none; `Some(None)`
/// when its `.git` file cannot be read.
fn common_dir_in(dir: &Path) -> Option<Option<PathBuf>> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some(Some(dot_git));
    }
    if !dot_git.is_file() {
        return None;
    }
    Some(std::fs::read_to_string(&dot_git).ok().and_then(|text| {
        let git_dir = dir.join(text.trim().strip_prefix("gitdir:")?.trim());
        Some(match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(c) => lexical(&git_dir.join(c.trim())),
            Err(_) => git_dir,
        })
    }))
}

/// The database of the repository whose worktree root is `root` and whose
/// common dir is `common`, chosen as [`find`] chooses it: the one in git;
/// without it, `below` (the nearest `.nomd` on the way up from the
/// command's folder to `root`, #299), the one at `root`, then the one at
/// the root of the main worktree, which every worktree shares (#194).
fn repository_database(
    root: &Path,
    common: Option<&Path>,
    below: Option<PathBuf>,
) -> Option<PathBuf> {
    common
        .map(|c| c.join(GIT_SUBDIR).join(FILE_NAME))
        .filter(|p| p.is_file())
        .or(below)
        .or_else(|| local_in(root))
        .or_else(|| common.and_then(main_worktree_root).and_then(local_in))
}

/// The root of the main worktree, from the git common dir: the folder
/// that holds it as `.git`. A submodule's is in the superproject's
/// `.git/modules`, and its root is no worktree.
fn main_worktree_root(common: &Path) -> Option<&Path> {
    common
        .parent()
        .filter(|_| common.file_name() == Some(".git".as_ref()))
}

/// `path` with its `.` and `..` resolved as text, without the file system:
/// a worktree's `commondir` says `../..`, and only the name of the common
/// dir it leads to says whether that is a main worktree's `.git`.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// `dir`'s `.nomd/state.db`, if it is there.
fn local_in(dir: &Path) -> Option<PathBuf> {
    let p = dir.join(LOCAL_DIR).join(FILE_NAME);
    p.is_file().then_some(p)
}

/// Existing database for a command run in `cwd`, if any. Outside git:
/// `.nomd/state.db` in `cwd` or its nearest ancestor that has one. In a
/// repository: the one in its git common dir or, without it, a `.nomd`
/// made before the folder became a repository (#194), looked for from
/// `cwd` up to the root of its worktree, then at the root of the main
/// worktree, which every worktree shares (#12). Never one above the
/// repository (#290): a repository with no database of its own, below a
/// folder that has one (the home, a folder of projects), would write in
/// that folder's memory and get its context; it asks for `nomd init`.
pub fn find(cwd: &Path) -> Option<PathBuf> {
    let Some(g) = git::info(cwd) else {
        return cwd.ancestors().find_map(local_in);
    };
    let p = g.common_dir.join(GIT_SUBDIR).join(FILE_NAME);
    if p.is_file() {
        return Some(p);
    }
    // Canonical: on Windows `cwd` may come with a short 8.3 name (RUNNER~1
    // on GitHub's runners) and git's toplevel with the long one (#210).
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let top = canonical(&g.toplevel);
    cwd.ancestors()
        .take_while(|d| canonical(d).starts_with(&top))
        .find_map(local_in)
        .or_else(|| main_worktree_root(&g.common_dir).and_then(local_in))
}

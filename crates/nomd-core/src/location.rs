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
//! another (`db::knows_session`); so does a folder on the way that cannot
//! be read, where nomd cannot tell whether there is one (`unreadable`).

use std::io;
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
/// back to [`find`]. A folder on the way that cannot be read is an error
/// (`unreadable`).
pub fn find_without_git(cwd: &Path) -> io::Result<Option<PathBuf>> {
    let mut nearest = None;
    for dir in cwd.ancestors() {
        if let Some(common) = common_dir_in(dir)? {
            return repository_database(dir, common.as_deref(), nearest);
        }
        if nearest.is_none() {
            nearest = local_in(dir)?;
        }
    }
    Ok(nearest)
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
/// A folder that cannot be read comes in its place as an error
/// (`unreadable`), and the search goes on above it: it matters only to
/// whoever gets that far without finding the session's database.
pub fn all_without_git(cwd: &Path) -> Vec<io::Result<(PathBuf, PathBuf)>> {
    cwd.ancestors()
        .filter_map(|dir| match database_in(dir) {
            Ok(found) => found.flatten().map(|p| Ok((p, dir.to_owned()))),
            Err(e) => Some(Err(e)),
        })
        .collect()
}

/// What folder `dir` says about the database: `None` when it has no
/// `.git` entry and no `.nomd` database; `Some(None)` when it is the root
/// of a repository without a database (or with a `.git` file that names
/// no git dir). At the root of a worktree whose repository has none in
/// git, the `.nomd` made before `git init` (at that root or at the main
/// worktree's) is its database, as in [`find`] (#194).
fn database_in(dir: &Path) -> io::Result<Option<Option<PathBuf>>> {
    Ok(match common_dir_in(dir)? {
        Some(common) => Some(repository_database(dir, common.as_deref(), None)?),
        None => local_in(dir)?.map(Some),
    })
}

/// The git common dir of the repository whose worktree root is `dir`,
/// read from its `.git` entry: `None` when `dir` has none; `Some(None)`
/// when its `.git` file names no git dir (it is no `gitdir:` line).
fn common_dir_in(dir: &Path) -> io::Result<Option<Option<PathBuf>>> {
    let dot_git = dir.join(".git");
    let meta = match std::fs::metadata(&dot_git) {
        Ok(meta) => meta,
        Err(e) if absent(&e) => return Ok(None),
        Err(e) => return Err(unreadable(&dot_git, e)),
    };
    if meta.is_dir() {
        return Ok(Some(Some(dot_git)));
    }
    if !meta.is_file() {
        return Ok(None);
    }
    let text = match std::fs::read_to_string(&dot_git) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(Some(None)),
        Err(e) if absent(&e) => return Ok(None),
        Err(e) => return Err(unreadable(&dot_git, e)),
    };
    let Some(git_dir) = text
        .trim()
        .strip_prefix("gitdir:")
        .map(|g| dir.join(g.trim()))
    else {
        return Ok(Some(None));
    };
    // A worktree's git dir says where the common one is; a submodule's,
    // or a main worktree's, is it.
    let commondir = git_dir.join("commondir");
    Ok(Some(Some(match std::fs::read_to_string(&commondir) {
        Ok(c) => lexical(&git_dir.join(c.trim())),
        Err(e) if absent(&e) || e.kind() == io::ErrorKind::InvalidData => git_dir,
        Err(e) => return Err(unreadable(&commondir, e)),
    })))
}

/// The database of the repository whose worktree root is `root` and whose
/// common dir is `common`, chosen as [`find`] chooses it: the one in git;
/// without it, `below` (the nearest `.nomd` on the way up from the
/// command's folder to `root`, #299), the one at `root`, then the one at
/// the root of the main worktree, which every worktree shares (#194).
/// Where one of them cannot be told, an error ([`unreadable`]): the ones
/// after it are not looked at.
fn repository_database(
    root: &Path,
    common: Option<&Path>,
    below: Option<PathBuf>,
) -> io::Result<Option<PathBuf>> {
    if let Some(c) = common {
        let p = c.join(GIT_SUBDIR).join(FILE_NAME);
        if is_file(&p)? {
            return Ok(Some(p));
        }
    }
    if below.is_some() {
        return Ok(below);
    }
    if let Some(p) = local_in(root)? {
        return Ok(Some(p));
    }
    common
        .and_then(main_worktree_root)
        .map_or(Ok(None), local_in)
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

/// `dir`'s `.nomd/state.db`, if it is there ([`is_file`]).
fn local_in(dir: &Path) -> io::Result<Option<PathBuf>> {
    let p = dir.join(LOCAL_DIR).join(FILE_NAME);
    Ok(is_file(&p)?.then_some(p))
}

/// Whether `path` is a file: `false` when it is not there, or a folder on
/// the way to it is not ([`absent`]). Not [`Path::is_file`], which says
/// `false` also when the system cannot tell (a folder on the way that
/// cannot be read): a database there would be passed over for another,
/// or for none (#455). That is an error ([`unreadable`]).
fn is_file(path: &Path) -> io::Result<bool> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(e) if absent(&e) => Ok(false),
        Err(e) => Err(unreadable(path, e)),
    }
}

/// Whether `e`, from reading a path, says it is not there: neither it, nor
/// a folder on the way to it (or what is on the way is no folder).
fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The error of `path`, which could not be read while looking for the
/// database (#455): the database may be there or behind it, the one to
/// work in (the session's, or the one every command in the folder finds),
/// so whoever looks for one must not take another for it, or say there is
/// none. It names the path and says what to do.
fn unreadable(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(
        e.kind(),
        format!(
            "could not read {} ({e}) to find the nomd database: it may be there, so \
             nomd does not take another one for it; make it, and the folders on the \
             way to it, readable",
            path.display()
        ),
    )
}

/// Existing database for a command run in `cwd`, if any. Outside git:
/// `.nomd/state.db` in `cwd` or its nearest ancestor that has one. In a
/// repository: the one in its git common dir or, without it, a `.nomd`
/// made before the folder became a repository (#194), looked for from
/// `cwd` up to the root of its worktree, then at the root of the main
/// worktree, which every worktree shares (#12). Never one above the
/// repository (#290): a repository with no database of its own, below a
/// folder that has one (the home, a folder of projects), would write in
/// that folder's memory and get its context; it asks for `nomd init`. A
/// folder on the way that cannot be read is an error (`unreadable`).
pub fn find(cwd: &Path) -> io::Result<Option<PathBuf>> {
    let Some(g) = git::info(cwd) else {
        return nearest_local(cwd.ancestors());
    };
    let p = g.common_dir.join(GIT_SUBDIR).join(FILE_NAME);
    if is_file(&p)? {
        return Ok(Some(p));
    }
    // Canonical: on Windows `cwd` may come with a short 8.3 name (RUNNER~1
    // on GitHub's runners) and git's toplevel with the long one (#210).
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let top = canonical(&g.toplevel);
    let in_worktree = cwd
        .ancestors()
        .take_while(|d| canonical(d).starts_with(&top));
    if let Some(p) = nearest_local(in_worktree)? {
        return Ok(Some(p));
    }
    main_worktree_root(&g.common_dir).map_or(Ok(None), local_in)
}

/// The `.nomd` database of the first of `dirs` that has one ([`local_in`]),
/// or the error of the first that cannot be read before it.
fn nearest_local<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> io::Result<Option<PathBuf>> {
    dirs.into_iter()
        .find_map(|d| local_in(d).transpose())
        .transpose()
}

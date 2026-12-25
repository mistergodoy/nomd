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
//! its hooks look for it above (#261), as does the nomd its agent runs,
//! which has the session in `CLAUDE_CODE_SESSION_ID` (#455).
//!
//! Every place a database may be, on the way up from a folder, comes in
//! one list, in the order they take precedence ([`places`]): what
//! [`find`] gives (with git), what [`find_without_git`] gives (from the
//! `.git` entries) and the session's database the hooks and the agent's
//! nomd look for above are all read from it, so they cannot take them in
//! different orders (#455). A database on the way that cannot be read,
//! which may be the session's, stops the search with an error instead of
//! passing it on to another (`db::knows_session`); so does a place that
//! cannot be read, where nomd cannot tell whether there is one
//! (`unreadable`), when it comes before the database chosen: one after it
//! does not matter. A `.git` entry is a repository's when git takes it for
//! one, read the same with git and without it: a `.git` git does not take
//! (empty, a copy without its `HEAD`) is a plain folder, as it is for git,
//! and one whose parts cannot be read is an error, since it may be a
//! repository's (`common_dir_in`). Git's environment counts as it does for
//! git (`GitEnv`): `GIT_OBJECT_DIRECTORY` and `GIT_COMMON_DIR` in what a
//! `.git` folder needs to be a repository's; and where the environment
//! says the repository is with no `.git` entry to read it from
//! (`GIT_DIR`, `GIT_WORK_TREE`, a relative `GIT_COMMON_DIR`), what reads
//! the entries to spare a git process asks git ([`git_set_by_env`]).

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::git::{self, GitInfo};

pub const FILE_NAME: &str = "state.db";
pub const GIT_SUBDIR: &str = "nomd";
pub const LOCAL_DIR: &str = ".nomd";

/// Path `nomd init` creates the database at, for a command run in `cwd`.
/// Outside git, that is `cwd`, even below a folder whose `.nomd` [`find`]
/// gives: `nomd init` refuses to make that second database (#374), as it
/// does in a repository with a `.nomd` made before `git init` (#194).
/// An error when git does not answer in a repository (#341): a `.nomd`
/// there would be a second database beside the one in git.
pub fn default_path(cwd: &Path) -> Result<PathBuf, git::Failed> {
    Ok(match git::read(cwd)? {
        Some(g) => g.common_dir.join(GIT_SUBDIR).join(FILE_NAME),
        None => cwd.join(LOCAL_DIR).join(FILE_NAME),
    })
}

/// Whether `dir` is in a git repository as the `.git` entries on the way
/// up say, for when git does not answer (#341): one that cannot be read
/// may be a repository's, and counts.
pub(crate) fn in_repository(dir: &Path) -> bool {
    let env = GitEnv::read(dir);
    dir.ancestors()
        .any(|d| !matches!(common_dir_in(d, &env), Ok(None)))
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
/// The repository is the one git says `cwd` is in; when git does not
/// answer (not installed, a `.git` it cannot read), the one the `.git`
/// entries say, as [`find_without_git`] reads them. A place before the
/// database that cannot be read is an error (`unreadable`): the first of
/// `cwd`'s own [`places`].
pub fn find(cwd: &Path) -> io::Result<Option<PathBuf>> {
    places(cwd, git::info(cwd).as_ref(), Reach::Own).nearest()
}

/// The root of the project a command run in `dir` works in (#575), which
/// the paths it records are from and whose settings hold the hooks: in
/// git, the root of the worktree; outside it, the folder that holds the
/// `.nomd` of the database `found` from `dir` ([`find`]), which may be one
/// above. `dir` itself when there is none to tell: a database given with
/// `--db` (`None`), which may be anywhere.
pub fn root(dir: &Path, found: Option<&Path>) -> PathBuf {
    match git::info(dir) {
        Some(g) => g.toplevel,
        None => root_outside_git(dir, found),
    }
}

/// [`root`] for a `dir` already known to be outside git.
pub fn root_outside_git(dir: &Path, found: Option<&Path>) -> PathBuf {
    found
        .and_then(Path::parent)
        .filter(|folder| folder.file_name() == Some(LOCAL_DIR.as_ref()))
        .and_then(Path::parent)
        .unwrap_or(dir)
        .to_owned()
}

/// The database [`find`] would find, read from the `.git` entries on the
/// way up instead of asking git (#202): a hook that runs before every
/// shell command cannot pay for a git process (about 40 ms on Windows).
/// A `.git` folder is the common dir when git takes it for a
/// repository's, and otherwise a plain folder, as for git; a `.git` file
/// (a worktree, a submodule) points at the git dir, whose `commondir`
/// file, if any, points at the common one. A `.nomd` below the root of the
/// repository (a project copied into it, a folder initialized before it
/// went in) is the database only when the repository has none in git, as
/// in [`find`] (#299): one that cannot be read below the root does not
/// matter when there is one in git (#455). `None` when that does not lead
/// to a database: the caller falls back to [`find`]. A place before the
/// database that cannot be read is an error (`unreadable`). Git's
/// environment counts as it does in [`find`]: where it says the repository
/// is with no `.git` entry to read it from, git is asked
/// ([`git_set_by_env`]).
pub fn find_without_git(cwd: &Path) -> io::Result<Option<PathBuf>> {
    places(cwd, git_set_by_env(cwd).as_ref(), Reach::Own).nearest()
}

/// The variables of git's environment that set the repository git finds
/// from a folder, or the common dir it gives, where its `.git` entries do
/// not say: `GIT_DIR` (git looks for none, the repository is that one),
/// `GIT_WORK_TREE` (the root of the worktree is that folder) and
/// `GIT_COMMON_DIR` (the common dir of every repository; git looks for its
/// parts from the folder it was run in, and gives a relative one from the
/// root of the worktree). Set, even empty, they count.
pub const SET_BY_ENV: [&str; 3] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"];

/// What git says about `cwd` ([`git::info`]) when its environment sets the
/// repository there ([`SET_BY_ENV`]), so that what reads the `.git`
/// entries instead of starting git (the hooks before every tool call,
/// #202) takes the repository [`find`] takes (#455); `None`, without
/// starting git, when it does not, or when git does not answer.
pub fn git_set_by_env(cwd: &Path) -> Option<GitInfo> {
    SET_BY_ENV
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        .then(|| git::info(cwd))
        .flatten()
}

/// What of git's environment changes the `.git` folders git takes for a
/// repository's when it looks for the one a folder is in
/// (`is_git_directory` and `get_common_dir` in git's `setup.c`), read
/// once for a walk up from `cwd` ([`places`]). A relative path is `cwd`'s,
/// where git run for it starts, and looks, from; an empty one leads
/// nowhere (`Some` of an empty path).
#[derive(Debug, Default)]
struct GitEnv {
    /// `GIT_OBJECT_DIRECTORY`: what git looks at in the place of the
    /// `objects` of every `.git` folder (#455): a repository made with it
    /// has none of its own.
    objects: Option<PathBuf>,
    /// `GIT_COMMON_DIR`: the common dir of every one, where git looks for
    /// `objects` and `refs` and keeps what every worktree shares, the
    /// nomd database included.
    common: Option<PathBuf>,
}

impl GitEnv {
    fn read(cwd: &Path) -> Self {
        let given = |name: &str| {
            std::env::var_os(name).map(|v| {
                if v.is_empty() {
                    PathBuf::new()
                } else {
                    lexical(&cwd.join(v))
                }
            })
        };
        Self {
            objects: given("GIT_OBJECT_DIRECTORY"),
            common: given("GIT_COMMON_DIR"),
        }
    }
}

/// A database found on the way up from a folder ([`places`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The database file.
    pub db: PathBuf,
    /// The folder it was found from, where git is read for it: the root of
    /// the worktree whose database it is, or the folder of its `.nomd`.
    pub dir: PathBuf,
}

/// How far [`places`] looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// The folder's own places only: the repository it is in, or, outside
    /// git, every `.nomd` above it ([`find`]).
    Own,
    /// Past the repository the folder is in, every place on the way up: a
    /// session that went into a repository nested in its project (a
    /// submodule, a clone in vendor/) looks for the database that knows it
    /// above that one (#261, #455).
    All,
}

/// Every place on the way up from a folder where a database may be
/// ([`places`]).
#[derive(Debug)]
pub struct Places {
    /// In the order they take precedence: a database found, or the error of
    /// a place that cannot be read, where nomd cannot tell whether there is
    /// one (`unreadable`). Whoever takes a database from it goes in this
    /// order, and an error fails it only when it comes before the database
    /// taken: one after it does not matter. The same database comes once,
    /// where it first comes, however its path is spelled: git gives the
    /// real path, and the way up goes by the folder's own, which may have
    /// a link or a short 8.3 name in it (#820).
    pub list: Vec<io::Result<Found>>,
    /// How many of the first ones are the folder's own: those of the
    /// repository it is in or, outside git, all. The first of them is the
    /// folder's database ([`find`]).
    pub own: usize,
}

impl Places {
    /// The folder's database: the first of its own places, or the error of
    /// the place that comes before it.
    pub fn nearest(self) -> io::Result<Option<PathBuf>> {
        match self.list.into_iter().take(self.own).next() {
            Some(found) => found.map(|f| Some(f.db)),
            None => Ok(None),
        }
    }
}

/// Every place on the way up from `cwd` where a database may be, nearest
/// first, in the order [`find`] takes them (#455). A repository's come in
/// one run: its database in git, then the `.nomd`s from `cwd` (or from the
/// repository nested in it that the walk left) up to its root (#299), then
/// the one at its root and the one at the root of its main worktree
/// (#194); outside git, the `.nomd`s on the way up. A repository nested in
/// another comes before it, past its own (`Reach::All`).
///
/// `git`: what git says about `cwd` ([`git::info`]), the word on the
/// repository it is in: its root and its common dir. Every other `.git`
/// entry on the way is read as git reads it when it looks for the
/// repository a folder is in (`common_dir_in`), with git and without it,
/// so that the list is the same either way: one git does not take for a
/// repository's (an empty `.git`, a copy without its `HEAD` or its
/// `objects`) is a plain folder, which git goes past (#455). A `.git`
/// entry that cannot be read may be a repository's, whose database would
/// come first: its error comes in the place of that database. Git's
/// environment counts as it does for git run in `cwd` (`GitEnv`): with
/// `GIT_OBJECT_DIRECTORY`, a `.git` folder with no `objects` of its own
/// is a repository's when that one is there, and none is when it is not.
pub fn places(cwd: &Path, git: Option<&GitInfo>, reach: Reach) -> Places {
    let env = GitEnv::read(cwd);
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    // The repository git found, and how far up `cwd` its root is.
    // Canonical: on Windows `cwd` may come with a short 8.3 name (RUNNER~1
    // on GitHub's runners) and git's toplevel with the long one (#210).
    let git = git.map(|g| {
        let top = canonical(&g.toplevel);
        (g, cwd.ancestors().position(|d| canonical(d) == top))
    });
    let mut walk = Walk::default();
    if let Some((g, None)) = git {
        // A worktree `cwd` is not in, as its folders go: git's word first.
        let head = walk.probe(in_git(&g.common_dir), &g.toplevel);
        walk.repository(&g.toplevel, Some(&g.common_dir), head);
    }
    let root = git.and_then(|(g, at)| Some((g, at?)));
    for (i, dir) in cwd.ancestors().enumerate() {
        if reach == Reach::Own && walk.own.is_some() {
            break;
        }
        if let Some((g, at)) = root
            && i == at
        {
            let head = walk.probe(in_git(&g.common_dir), dir);
            walk.repository(dir, Some(&g.common_dir), head);
            continue;
        }
        // Read as git reads it, with git or without it: below the root
        // git found, an entry git went past is a plain folder here too.
        match common_dir_in(dir, &env) {
            Ok(None) => walk.folder(dir),
            Ok(Some(common)) => {
                let head = common.as_deref().and_then(|c| walk.probe(in_git(c), dir));
                walk.repository(dir, common.as_deref(), head);
            }
            Err(e) => walk.repository(dir, None, Some(Err(e))),
        }
    }
    walk.close(None, None);
    Places {
        own: walk.own.unwrap_or(walk.list.len()),
        list: walk.list,
    }
}

/// The database in the git common dir `common`.
fn in_git(common: &Path) -> PathBuf {
    common.join(GIT_SUBDIR).join(FILE_NAME)
}

/// [`places`] on its way up.
#[derive(Default)]
struct Walk {
    list: Vec<io::Result<Found>>,
    /// The length of `list` when the folder's own places ended.
    own: Option<usize>,
    /// The `.nomd` places since the last repository: they come after the
    /// database in git of the one they are in (#299).
    below: Vec<io::Result<Found>>,
    /// Every path looked at, and the real path of every database found:
    /// each comes once.
    seen: Vec<PathBuf>,
}

impl Walk {
    /// The database at `path`, found from `dir`; or the error that says
    /// nomd cannot tell ([`is_file`]). `None` when it is not there, or was
    /// looked at already, by this path or by another to the same file.
    fn probe(&mut self, path: PathBuf, dir: &Path) -> Option<io::Result<Found>> {
        if self.seen.contains(&path) {
            return None;
        }
        let found = match is_file(&path) {
            Ok(true) => {
                let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                let new = !self.seen.contains(&real);
                if new {
                    self.seen.push(real);
                }
                new.then(|| {
                    Ok(Found {
                        db: path.clone(),
                        dir: dir.to_owned(),
                    })
                })
            }
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        };
        self.seen.push(path);
        found
    }

    /// A folder with no repository's `.git` entry: its `.nomd`, after the
    /// database in git of the repository it is in.
    fn folder(&mut self, dir: &Path) {
        let found = self.probe(dir.join(LOCAL_DIR).join(FILE_NAME), dir);
        self.below.extend(found);
    }

    /// The root of a repository, whose git common dir is `common` (`None`
    /// when its `.git` file names none, or cannot be read), with `head`,
    /// its database in git or the error of its `.git` entry: that first,
    /// then the `.nomd`s below and at the root, then the one at the root
    /// of its main worktree (#194).
    fn repository(&mut self, root: &Path, common: Option<&Path>, head: Option<io::Result<Found>>) {
        self.folder(root);
        let main = common
            .and_then(main_worktree_root)
            .and_then(|m| self.probe(m.join(LOCAL_DIR).join(FILE_NAME), root));
        self.close(head, main);
    }

    /// Ends a repository's places, or the `.nomd`s above the last one:
    /// `head`, those below, `tail`. The first run ends the folder's own.
    fn close(&mut self, head: Option<io::Result<Found>>, tail: Option<io::Result<Found>>) {
        self.list.extend(head);
        self.list.append(&mut self.below);
        self.list.extend(tail);
        self.own.get_or_insert(self.list.len());
    }
}

/// The git common dir of the repository whose worktree root is `dir`,
/// read from its `.git` entry as git reads it when it looks for the
/// repository a folder is in: `None` when `dir` has none, or a `.git`
/// folder git does not take for a repository's ([`git_dir`]), which git
/// goes past as it goes past a plain folder; `Some(None)` when its `.git`
/// file names no git dir (it is no `gitdir:` line). A `.git` file git
/// cannot use (no `gitdir:` line, one that leads nowhere) makes git fail
/// there instead of going past it: it is a repository's for nomd, with no
/// database in git, with git or without it, since git gives no word there.
/// With `GIT_COMMON_DIR` (`env`), that is the common dir of a `.git` file
/// too, as for git; empty, it names none.
fn common_dir_in(dir: &Path, env: &GitEnv) -> io::Result<Option<Option<PathBuf>>> {
    let dot_git = dir.join(".git");
    let meta = match std::fs::metadata(&dot_git) {
        Ok(meta) => meta,
        Err(e) if absent(&e) => return Ok(None),
        Err(e) => return Err(unreadable(&dot_git, e)),
    };
    if meta.is_dir() {
        return Ok(git_dir(&dot_git, env)?.map(Some));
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
    if let Some(common) = &env.common {
        return Ok(Some(
            (!common.as_os_str().is_empty()).then(|| common.clone()),
        ));
    }
    match common_of(&git_dir) {
        Ok(common) => Ok(Some(Some(common))),
        Err((path, e)) => Err(unreadable(&path, e)),
    }
}

/// The common dir of the git dir `git_dir`: a worktree's says where it is
/// (its `commondir` file); a submodule's, or a main worktree's, is it. The
/// error says which file could not be read.
fn common_of(git_dir: &Path) -> Result<PathBuf, (PathBuf, io::Error)> {
    let commondir = git_dir.join("commondir");
    match std::fs::read_to_string(&commondir) {
        Ok(c) => Ok(lexical(&git_dir.join(c.trim()))),
        Err(e) if absent(&e) || e.kind() == io::ErrorKind::InvalidData => Ok(git_dir.to_owned()),
        Err(e) => Err((commondir, e)),
    }
}

/// The common dir of the folder `dot_git` (a `.git`) when git takes it for
/// a repository's, as it does when it looks for the repository a folder
/// is in (`is_git_directory` in git's `setup.c`): a `HEAD` git takes for
/// one ([`head`]), and `objects` and `refs` folders in its common dir.
/// `None` when it does not (an empty `.git`, a copy without its `HEAD` or
/// its `objects`): git goes past it, to the repository above or to none,
/// and so does nomd, with git and without it (#455). What it holds is not
/// looked at, a database in its `nomd` folder included: no repository's.
/// A part of it that cannot be read is an error: git goes past that one
/// too, but it may be a repository's, whose database would come first.
///
/// Git's environment (`env`) counts as it does there: the common dir is
/// `GIT_COMMON_DIR`, when set, instead of the one the folder names, and
/// `GIT_OBJECT_DIRECTORY`, when set, is looked at in the place of
/// `objects`: a repository made with it (`git init` with it set) has no
/// `objects` of its own, and is one for git, and for nomd, while it is
/// set and there (#455); with it set to what is not there, or empty, no
/// `.git` folder is, nor for git. An empty `GIT_COMMON_DIR` leads nowhere
/// too.
fn git_dir(dot_git: &Path, env: &GitEnv) -> io::Result<Option<PathBuf>> {
    let fail = |path: &Path, e: io::Error| {
        io::Error::new(
            e.kind(),
            format!(
                "could not read {} ({e}) to tell whether {} is a git repository's, whose \
                 nomd database would come before the others: nomd does not take another one \
                 for it; make it, and the folders on the way to it, readable",
                path.display(),
                dot_git.display()
            ),
        )
    };
    let at_head = dot_git.join("HEAD");
    if !head(&at_head).map_err(|e| fail(&at_head, e))? {
        return Ok(None);
    }
    let common = match &env.common {
        Some(common) => common.clone(),
        None => common_of(dot_git).map_err(|(path, e)| fail(&path, e))?,
    };
    if common.as_os_str().is_empty() {
        return Ok(None);
    }
    let objects = env
        .objects
        .clone()
        .unwrap_or_else(|| common.join("objects"));
    for path in [objects, common.join("refs")] {
        if path.as_os_str().is_empty() {
            return Ok(None);
        }
        // Git asks that it can search it (`access` with `X_OK`), which a
        // look at its `.` needs; on Windows only that it is there. One
        // that is a file git may run, which git takes, is not taken here:
        // no repository has one.
        match std::fs::metadata(path.join(".")) {
            Ok(_) => {}
            Err(e) if absent(&e) => return Ok(None),
            Err(e) => return Err(fail(&path, e)),
        }
    }
    Ok(Some(common))
}

/// Whether git takes the file at `path` for a repository's `HEAD`
/// (`validate_headref` in git): a link into `refs/`, or a file that
/// starts with a symbolic ref into `refs/` (`ref: refs/heads/main`) or
/// with an object id. `false` when it is not there.
fn head(path: &Path) -> io::Result<bool> {
    use std::io::Read;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if absent(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() {
        return Ok(std::fs::read_link(path)?
            .to_string_lossy()
            .starts_with("refs/"));
    }
    if !meta.is_file() {
        return Ok(false);
    }
    // Git reads no more than its first 255 bytes.
    let mut text = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => file.take(255).read_to_end(&mut text)?,
        Err(e) if absent(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    if let Some(name) = text.strip_prefix(b"ref:") {
        let space = |b: &u8| b" \t\n\x0b\x0c\r".contains(b);
        let start = name.iter().position(|b| !space(b)).unwrap_or(name.len());
        return Ok(name[start..].starts_with(b"refs/"));
    }
    Ok(text.len() >= 40 && text[..40].iter().all(u8::is_ascii_hexdigit))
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

/// Whether `path` is a file: `false` when it is not there, or a folder on
/// the way to it is not (`absent`). Not [`Path::is_file`], which says
/// `false` also when the system cannot tell (a folder on the way that
/// cannot be read): a database there would be passed over for another,
/// or for none, or said not to exist (#455). That is an error
/// (`unreadable`).
pub fn is_file(path: &Path) -> io::Result<bool> {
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

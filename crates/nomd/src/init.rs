//! `nomd init`: the database, and what each harness needs to use it. A
//! database it creates starts with review before done on for tasks, bugs
//! and debts (#903, decision #907); one already there keeps its setting.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use nomd_core::{Actor, Kind, Store, git, location};

use crate::harness::Harness;
use crate::output::outln;
use crate::{actor_in, claude, codex, guard_migration, hook, kimi, opencode, zcode};

/// `nomd init`, run in `cwd`: the database, at `db` or where the project's
/// goes ([`location::default_path`]), and nomd's setup for each of
/// `harnesses`, with `hooks` for Claude Code too. What stops it stops it
/// before anything is made.
pub(super) fn run(
    cwd: &Path,
    db: Option<PathBuf>,
    hooks: bool,
    harnesses: Vec<Harness>,
    keep_auto_memory: bool,
) -> Result<()> {
    // `--hooks` is Claude Code's; each harness once, in the order given.
    let mut asked: Vec<Harness> = Vec::new();
    for h in hooks
        .then_some(Harness::ClaudeCode)
        .into_iter()
        .chain(harnesses)
    {
        if !asked.contains(&h) {
            asked.push(h);
        }
    }
    if keep_auto_memory && !asked.contains(&Harness::ClaudeCode) {
        bail!(
            "--keep-auto-memory is about Claude Code's auto memory: it goes with --hooks or \
             --harness claude"
        );
    }
    let explicit = db.is_some();
    let path = match db {
        Some(db) => db,
        None => the_one_database(cwd, location::default_path(cwd)?, !asked.is_empty())?,
    };
    guard_migration(&path, explicit, None)?;
    let actor = actor_in(cwd)?;
    let setups = Setups::read(&asked, cwd)?;
    create_database(&path, cwd, actor)?;
    setups.install(&path, keep_auto_memory)?;
    // The harnesses whose hooks this nomd does not install yet: what is left
    // to the user (#648).
    for left in asked.into_iter().filter_map(Harness::left_to_do) {
        outln!("{left}");
    }
    Ok(())
}

/// The setup of each harness asked for: its files, read before anything is
/// made. One the hooks cannot go into stops `init` with no database made
/// (#375, #649).
struct Setups {
    claude: Option<claude::Setup>,
    codex: Option<codex::Setup>,
    opencode: Option<opencode::Setup>,
    kimi: Option<kimi::Setup>,
    zcode: Option<zcode::Setup>,
}

impl Setups {
    fn read(asked: &[Harness], cwd: &Path) -> Result<Setups> {
        let if_asked = |h| asked.contains(&h).then_some(cwd);
        Ok(Setups {
            claude: if_asked(Harness::ClaudeCode)
                .map(claude::Setup::read)
                .transpose()?,
            codex: if_asked(Harness::Codex)
                .map(codex::Setup::read)
                .transpose()?,
            opencode: if_asked(Harness::OpenCode)
                .map(opencode::Setup::read)
                .transpose()?,
            kimi: if_asked(Harness::Kimi).map(kimi::Setup::read).transpose()?,
            zcode: if_asked(Harness::ZCode)
                .map(zcode::Setup::read)
                .transpose()?,
        })
    }

    /// Writes them, for the database at `db`; each says what it did.
    fn install(self, db: &Path, keep_auto_memory: bool) -> Result<()> {
        // The hook before every shell command only when a rule needs it
        // (#202), but for Claude Code's, always installed (#688).
        let shell = || -> Result<bool> { Ok(Store::open_read_only(db)?.has_command_triggers()?) };
        if let Some(claude) = self.claude {
            claude.install(keep_auto_memory, db)?;
        }
        if let Some(codex) = self.codex {
            codex.install(shell()?)?;
        }
        if let Some(opencode) = self.opencode {
            opencode.install(shell()?)?;
        }
        if let Some(kimi) = self.kimi {
            kimi.install()?;
        }
        if let Some(zcode) = self.zcode {
            zcode.install(shell()?)?;
        }
        Ok(())
    }
}

/// `nomd init` never makes a second database beside the one every command
/// run in `cwd` finds ([`location::find`]): it would split the memory in
/// two. `path` is where it would make one; what comes back is the database
/// to open or make. Given with `--db`, the database is the caller's choice,
/// and this is not asked.
///
/// In a repository whose database was made before `git init`
/// (`.nomd/state.db`), it is that one when a harness's setup is asked for
/// (`for_harness`): the hooks go over the database already in use (#824).
/// With nothing to set up, `init` could only make a second one, and says so.
///
/// Nor does it take for this folder's a database the commands here do not
/// use (#455): it comes to what they come to first. `path` is in the
/// repository git says `cwd` is in, and a place before it that cannot be
/// read (a `.git` that git goes past, which may be a repository's with a
/// database of its own) fails them, naming it, and fails `init` the same,
/// even with a database at `path`, which `init` would open and call
/// initialized.
fn the_one_database(cwd: &Path, path: PathBuf, for_harness: bool) -> Result<PathBuf> {
    // A place on the way that cannot be read is its own error: nothing
    // tells whether the database is there (#455).
    let found = location::find(cwd)?;
    if found.as_ref().is_some_and(|f| hook::same_file(f, &path)) {
        return Ok(path);
    }
    if location::is_file(&path)? {
        // Git's word on the repository against the `.git` entries below
        // its root, read as git reads them (git sent elsewhere, by
        // `GIT_DIR` and `GIT_WORK_TREE`, say).
        bail!(
            "{} is not the database the nomd commands run here use: they find {}. Give \
             the one meant with --db",
            path.display(),
            found.map_or_else(|| "none".to_owned(), |f| f.display().to_string())
        );
    }
    let Some(found) = found else {
        return Ok(path);
    };
    let folder = |p: &Path| {
        p.parent()
            .map_or_else(|| p.to_path_buf(), Path::to_path_buf)
    };
    if git::info(cwd).is_some() {
        // A database made before this folder became a git repository
        // (`.nomd/state.db`) is still the one every command finds, instead
        // of one in the git directory (#194). In a repository, `find` gives
        // only one of its own, never the `.nomd` of a folder above it
        // (#290).
        if for_harness {
            return Ok(found);
        }
        bail!(
            "this project already has a database at {}, made before it was a git \
             repository, and every nomd command still uses it. To move it where git \
             projects keep it, stop the MCP server, move the folder {} to {}, and run \
             `nomd init` again. To keep it where it is, there is nothing to initialize: \
             `nomd init --hooks` (or --harness) installs the hooks over it",
            found.display(),
            folder(&found).display(),
            folder(&path).display()
        );
    }
    // Outside git, `find` gives the `.nomd` of the nearest folder above
    // that has one (#12): the project this folder is in. One made here
    // would hide it from this folder down, and `--hooks` would write the
    // hooks here instead of in the project's folder (#374). Which of the two
    // was meant, init in the wrong folder or a project of its own nested in
    // that one (a folder of projects, the home), only the caller knows.
    let root = folder(&folder(&found));
    bail!(
        "this folder is in the project at {}, whose database {} every nomd command here \
         uses; a second one here would hide it. To install the hooks for that project, \
         run `nomd init --hooks` in {}. To make this folder a project of its own, with \
         its own database, run `nomd --db .nomd/state.db init` here",
        root.display(),
        found.display(),
        root.display()
    );
}

/// Makes the database at `path`, or opens the one there, and gives it the base
/// branch of the repository `cwd` is in, if it has none. Only one made here
/// gets review before done turned on (#903): one already there may have it off
/// by choice, or be from a version where off was the default, and turning it on
/// would refuse the done its project is used to.
fn create_database(path: &Path, cwd: &Path, actor: Actor) -> Result<()> {
    let existed = path.is_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut store =
        Store::open(path, actor).with_context(|| format!("opening {}", path.display()))?;
    crate::record_version(&mut store);
    if store.base_branch().is_none()
        && let Some(base) = git::default_branch(cwd)
    {
        store.set_base_branch(&base)?;
    }
    if !existed {
        store.set_review_kinds(&Kind::WORK)?;
    }
    let verb = if existed {
        "already initialized"
    } else {
        "initialized"
    };
    outln!("{verb}: {}", path.display());
    if let Some(base) = store.base_branch() {
        outln!("base branch: {base}");
    }
    if !existed {
        outln!(
            "review before done: on for task, bug and debt (another conversation or you approve \
             the work; `nomd review off` turns it off)"
        );
    }
    Ok(())
}

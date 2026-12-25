//! `nomd init`: the database, and what each harness needs to use it.

use std::path::Path;

use anyhow::{Context, Result, bail};
use nomd_core::{Actor, Store, git, location};

use super::hook;
use super::output::outln;

/// `nomd init` never makes a second database beside the one every command
/// run in `cwd` finds ([`location::find`]): it would split the memory in
/// two. `path` is where it would make one. Given with `--db`, the database
/// is the caller's choice, and this is not asked.
///
/// Nor does it take for this folder's a database the commands here do not
/// use (#455): it comes to what they come to first. `path` is in the
/// repository git says `cwd` is in, and a place before it that cannot be
/// read (a `.git` that git goes past, which may be a repository's with a
/// database of its own) fails them, naming it, and fails `init` the same,
/// even with a database at `path`, which `init` would open and call
/// initialized.
pub(super) fn refuse_second_database(cwd: &Path, path: &Path) -> Result<()> {
    // A place on the way that cannot be read is its own error: nothing
    // tells whether the database is there (#455).
    let found = location::find(cwd)?;
    if found.as_ref().is_some_and(|f| hook::same_file(f, path)) {
        return Ok(());
    }
    if location::is_file(path)? {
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
        return Ok(());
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
        bail!(
            "this project already has a database at {}, made before it was a git \
             repository, and every nomd command still uses it. To move it where git \
             projects keep it, stop the MCP server, move the folder {} to {}, and run \
             `nomd init` again; or keep it with --db {}",
            found.display(),
            folder(&found).display(),
            folder(path).display(),
            found.display()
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

pub(super) fn init(path: &Path, cwd: &Path, actor: Actor) -> Result<()> {
    let existed = path.is_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut store =
        Store::open(path, actor).with_context(|| format!("opening {}", path.display()))?;
    if store.base_branch().is_none()
        && let Some(base) = git::default_branch(cwd)
    {
        store.set_base_branch(&base)?;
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
    Ok(())
}

//! `nomd init`: the database, and what each harness needs to use it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use nomd_core::{Actor, Store, git, location};

use super::output::outln;
use super::{hook, skill};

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

/// The worktree's `.claude/settings.local.json` (personal, not committed),
/// where `init --hooks` installs the hooks, read before anything is made
/// (#375).
pub(super) struct LocalSettings {
    /// The worktree's root, where an earlier nomd wrote the handoff skill too.
    pub(super) root: PathBuf,
    path: PathBuf,
    /// What is in it; an empty object when there is no file, or nothing
    /// in it ([`hook::parse_settings`]).
    pub(super) value: serde_json::Value,
    /// The file began with a byte order mark: written back with it, as
    /// Claude Code writes it back (#576).
    bom: bool,
}

impl LocalSettings {
    /// Refused, with nothing made or changed, when the hooks cannot go
    /// into it: a file that cannot be read, is not JSON, or is JSON of
    /// another shape (what [`hook::install`] refuses, tried on a copy).
    pub(super) fn read(cwd: &Path) -> Result<Self> {
        let root = git::info(cwd).map_or_else(|| cwd.to_path_buf(), |g| g.toplevel);
        let path = root.join(".claude").join("settings.local.json");
        let (value, bom) =
            Self::parse(&path).context("the hooks were not installed, and nothing was changed")?;
        Ok(Self {
            root,
            path,
            value,
            bom,
        })
    }

    fn parse(path: &Path) -> Result<(serde_json::Value, bool)> {
        if !path.is_file() {
            return Ok((serde_json::json!({}), false));
        }
        let raw =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let value = hook::parse_settings(&raw)
            .with_context(|| format!("{} is not valid JSON", path.display()))?;
        hook::install(&mut value.clone()).with_context(|| path.display().to_string())?;
        Ok((value, raw.starts_with('\u{feff}')))
    }
}

/// Adds the nomd hooks to the worktree's `.claude/settings.local.json`
/// ([`LocalSettings`]), keeping whatever else is there, and takes out the
/// handoff skill's file of an earlier nomd.
pub(super) fn install_hooks(settings: LocalSettings, no_auto_memory: bool) -> Result<()> {
    let LocalSettings {
        root,
        path,
        value: mut settings,
        bom,
    } = settings;
    retire_handoff_skill(&root)?;
    let hook::Installed { added, converted } =
        hook::install(&mut settings).with_context(|| format!("updating {}", path.display()))?;
    // Claude Code's auto memory would be a second memory beside the
    // database. An explicit value already in the file is respected.
    let memory_off = no_auto_memory
        && settings.get("autoMemoryEnabled").is_none()
        && settings
            .as_object_mut()
            .map(|o| o.insert("autoMemoryEnabled".into(), false.into()))
            .is_some();
    if added == 0 && converted == 0 && !memory_off {
        outln!("hooks already installed: {}", path.display());
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut text = if bom { "\u{feff}" } else { "" }.to_owned();
    text.push_str(&serde_json::to_string_pretty(&settings)?);
    text.push('\n');
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    if added > 0 {
        outln!("hooks installed: {}", path.display());
    }
    if converted > 0 {
        outln!(
            "{converted} nomd hook(s) moved to exec form (\"command\": \"nomd\" with \"args\"), \
             which Claude Code starts without a shell: {}",
            path.display()
        );
    }
    if memory_off {
        outln!("Claude Code auto memory turned off for this project (autoMemoryEnabled: false)");
    }
    outln!("MCP server, if not registered yet: claude mcp add --scope local nomd -- nomd mcp");
    outln!(
        "Claude Code reads MCP servers when a session starts: open a new session to get the \
         nomd tools (the hooks apply right away)"
    );
    Ok(())
}

/// Takes out the handoff skill's file an earlier `init --hooks` wrote: the
/// MCP server serves the skill now ([`skill`], #521). One that is not as
/// nomd wrote it stays, and is named.
fn retire_handoff_skill(root: &Path) -> Result<()> {
    match skill::retire_file(root)? {
        Some(skill::Retired::Removed(path)) => outln!(
            "skill file removed: {} (the MCP server serves it now, as /nomd:handoff: Claude Code \
             2.1.331 or newer)",
            path.display()
        ),
        Some(skill::Retired::Kept(path)) => outln!(
            "skill file kept, not as nomd wrote it: {} (the MCP server serves nomd's as \
             /nomd:handoff, Claude Code 2.1.331 or newer; delete the file if you do not want both)",
            path.display()
        ),
        None => {}
    }
    Ok(())
}

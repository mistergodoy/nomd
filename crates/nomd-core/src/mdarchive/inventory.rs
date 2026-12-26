//! The inventory: the markdown files of a worktree, and what to do with each.
//!
//! It has every `.md` or `.markdown` git knows in the worktree (tracked, or
//! untracked and not ignored), with its size, lines and SHA-256 ([`scan`]).
//! Every one is archived but the agent harnesses' own configuration
//! (`.claude/skills`, `commands`, `agents`, `output-styles`, `plugins`; the
//! skills and agents of `.agents` and `.kimi-code`; the agents, modes,
//! commands, skills and plugins of `.opencode`, in its singular folders too
//! (`skill/`, `mode/`); in such a folder at any depth, a package's in a
//! monorepo included: `HARNESS_CONFIG`), what `--exclude` names, a file put
//! back before with the same content, at the path it was put back to, and a
//! file that does not read as text whole ([`decode`]: CP1252, say), which
//! stays with the reason until saved as UTF-8 (#351). A README goes too, and
//! stays archived. A file with nothing but blank space in it, or nothing at
//! all (a `TODO.md` created and never filled), is empty: there is nothing in
//! it to read or convert (#354). Any other file whose content is still
//! archived on a row of its own (pending, or converted, not as a duplicate) is
//! a duplicate of that row. A copy of a content whose rows were all put back,
//! or are duplicates, is archived to convert (#639): whether a row was
//! converted before it went back is not recorded, and reading it again costs a
//! reading, where pointing it at a row never converted would lose it.
//!
//! Code, tests, scripts and skills may cite or read a file that leaves: the
//! scan and the inventory list them (#701, module [`crate::mdrefs`]).

use std::path::{Path, PathBuf};

use super::parts::{PART_CHARS, is_empty_text, split_parts};
use super::rows::{first_copy, put_back_row};
use crate::encoding::{Text, decode};
use crate::file_refs::slashed;
use crate::text::sha256_hex;
use crate::{Error, Result, Store, git};

/// What `scan` decided for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// To archive and convert.
    Archive,
    /// Stays where it is, and why.
    Keep(String),
    /// Same content as another file, still archived on its own or archived
    /// before it by this scan: archived as converted, pointing at it. Which
    /// row it points at, or whether it is archived to convert after all
    /// (none is left), is decided again as its row is written (#474).
    Duplicate(String),
    /// Nothing but blank space, or nothing: archived as converted, with
    /// [`EMPTY_NOTE`](super::EMPTY_NOTE) (#354).
    Empty,
}

/// One markdown file of the worktree.
#[derive(Debug, Clone)]
pub struct Found {
    /// Relative to the worktree root, with forward slashes.
    pub path: String,
    pub bytes: u64,
    pub lines: usize,
    pub sha256: String,
    pub parts: usize,
    pub action: Action,
    /// For a symbolic link, what it points to, as written in it: the size,
    /// lines and checksum are of that content (#273).
    pub link: Option<String>,
    /// For a file of Claude Code's auto memory, where it is: out of the
    /// worktree, and it stays there, only copied (#702). `path` is then its
    /// `memory_label`.
    pub memory: Option<PathBuf>,
}

impl Found {
    /// The file `path` of content `raw`, and what to do with it, the files
    /// found `before` it known. `keep`, given its path and its checksum, says
    /// why it stays whatever is in it.
    pub(super) fn of(
        store: &Store,
        path: String,
        raw: &[u8],
        before: &[Found],
        keep: impl FnOnce(&str, &str) -> Result<Option<String>>,
    ) -> Result<Found> {
        let Text { text, lost } = decode(raw);
        let sha256 = sha256_hex(raw);
        let action = if let Some(why) = keep(&path, &sha256)? {
            Action::Keep(why)
        } else if is_empty_text(&text) {
            // Before the duplicates: every file of zero bytes has the same
            // checksum, and "empty" says more than "same content as md #N".
            Action::Empty
        } else if let Some(id) = first_copy(store.connection(), &sha256)? {
            // What the archive will most likely point it at: chosen again when
            // the row is written, under the database's lock (`insert_md`).
            Action::Duplicate(format!("md #{id}"))
        } else if let Some(first) = before
            .iter()
            .find(|f| f.action == Action::Archive && f.sha256 == sha256)
        {
            Action::Duplicate(first.path.clone())
        } else if let Some(why) = lost {
            // Archived, it would be read with what is not text lost (#351):
            // the agent would convert the rest without knowing.
            Action::Keep(format!("{why}; save it as UTF-8 and scan again"))
        } else {
            Action::Archive
        };
        Ok(Found {
            bytes: raw.len() as u64,
            lines: text.lines().count(),
            parts: split_parts(&text, PART_CHARS).len(),
            path,
            sha256,
            action,
            link: None,
            memory: None,
        })
    }

    /// Where the file is, for the worktree at `root`.
    pub(super) fn at(&self, root: &Path) -> PathBuf {
        self.memory.clone().unwrap_or_else(|| root.join(&self.path))
    }

    /// Whether it goes to the archive.
    pub fn to_archive(&self) -> bool {
        !matches!(self.action, Action::Keep(_))
    }
}

pub(crate) fn is_markdown(path: &str) -> bool {
    let p = path.to_lowercase();
    p.ends_with(".md") || p.ends_with(".markdown")
}

/// The folders of each agent harness's own configuration, which it reads
/// as such (a skill, a command, an agent, a plugin), not as memory, with
/// the reason [`kept_by_rule`] gives. Archived, the harness would lose
/// them (#644; where each harness looks for them: #646):
/// - Claude Code: `.claude/` (#350);
/// - `.agents/`, which Codex, Kimi Code and OpenCode share: skills
///   (`<name>/SKILL.md`) in all three, agents in Kimi Code;
/// - Kimi Code: `.kimi-code/`, its skills and agents;
/// - OpenCode: `.opencode/`, its agents, modes, commands, skills and
///   plugins, in every folder version 2 discovers, singular and plural:
///   `agent/` and `agents/`, `mode/` and `modes/` (primary agents),
///   `command/` and `commands/`, `skill/` and `skills/`, `plugin/` and
///   `plugins/` (its guide for moving from version 1, "migrate-v1").
///
/// Codex, Kimi Code and OpenCode document only the plural `skills/` and
/// `agents/` in `.agents/` and `.kimi-code/`. What an instruction file
/// holds (`.kimi-code/AGENTS.md`, `.claude/rules/`) is memory, and is
/// converted. Outside git only what `.claude` holds comes here: it is the
/// one hidden folder [`markdown_files`] goes into.
const HARNESS_CONFIG: [(&str, &[&str]); 4] = [
    (
        "Claude Code configuration",
        &[
            ".claude/skills/",
            ".claude/commands/",
            ".claude/agents/",
            ".claude/output-styles/",
            ".claude/plugins/",
        ],
    ),
    (
        "agent configuration in .agents (Codex, Kimi Code, OpenCode)",
        &[".agents/skills/", ".agents/agents/"],
    ),
    (
        "Kimi Code configuration",
        &[".kimi-code/skills/", ".kimi-code/agents/"],
    ),
    (
        "OpenCode configuration",
        &[
            ".opencode/agents/",
            ".opencode/agent/",
            ".opencode/modes/",
            ".opencode/mode/",
            ".opencode/commands/",
            ".opencode/command/",
            ".opencode/skills/",
            ".opencode/skill/",
            ".opencode/plugins/",
            ".opencode/plugin/",
        ],
    ),
];

/// Why a file stays where it is whatever `--exclude` says: only an agent
/// harness's own configuration ([`HARNESS_CONFIG`]). Everything else is
/// judged by its content, by the agent, never by its name (#133).
///
/// In such a folder at any depth, not only the worktree's (#350): Claude
/// Code finds the skills of a nested `.claude` (`packages/web/.claude`, in
/// a monorepo), Codex and OpenCode look for `.agents/skills` in every
/// folder from where they run up to the root, and a package opened on its
/// own has its folders as the project's. The folder has to be named so
/// itself (`my.claude/skills` is not one).
fn kept_by_rule(path: &str) -> Option<&'static str> {
    let lower = path.to_lowercase();
    HARNESS_CONFIG.iter().find_map(|(why, folders)| {
        folders
            .iter()
            .any(|c| lower.starts_with(c) || lower.contains(&format!("/{c}")))
            .then_some(*why)
    })
}

/// Markdown files of the worktree at `root`: those git lists, or outside git
/// every one under `root` but in hidden folders (`.claude` apart), `target`
/// and `node_modules`. Only what reads as a file: a symbolic link that points
/// nowhere is left out. Outside git a link to a folder is not followed, as git
/// does not follow one: it may lead out of the project, or back into it. When
/// git does not answer in a repository, an error: the walk would take the
/// files git ignores too (#341).
pub(crate) fn markdown_files(root: &Path) -> Result<Vec<String>> {
    if let Some(files) = git::list_files(root)? {
        return Ok(files
            .into_iter()
            .filter(|f| is_markdown(f) && root.join(f).is_file())
            .collect());
    }
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            // `file_type` does not follow a link: a link to a folder is
            // not a folder here.
            if entry.file_type()?.is_dir() {
                if !(name.starts_with('.') && name != ".claude")
                    && name != "target"
                    && name != "node_modules"
                {
                    dirs.push(path);
                }
            } else if is_markdown(&name)
                && path.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(slashed(rel));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The inventory of the worktree at `root` and what to do with each file
/// (see the module docs). `exclude`: globs of paths to keep, relative to
/// `root` (`docs/**`). Writes nothing.
pub fn scan(store: &Store, root: &Path, exclude: &[String]) -> Result<Vec<Found>> {
    let excluded = exclusions(exclude)?;
    // The archive itself, when the database lives inside the worktree
    // (`NOMD_DB`, or `.nomd/` outside git): never scanned again.
    let inside: Option<String> = store
        .md_archive_dir()
        .ok()
        .and_then(|a| {
            let a = a.canonicalize().unwrap_or(a);
            let r = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            a.strip_prefix(&r).ok().map(Path::to_path_buf)
        })
        .map(|p| format!("{}/", slashed(&p)));
    let mut out: Vec<Found> = Vec::new();
    for path in markdown_files(root)? {
        if inside.as_deref().is_some_and(|a| path.starts_with(a)) {
            continue;
        }
        let full = root.join(&path);
        // Through a link: what it points to is what Claude Code reads.
        let raw = std::fs::read(&full)?;
        let link = full
            .is_symlink()
            .then(|| std::fs::read_link(&full).map_or_else(|_| "?".to_owned(), |t| slashed(&t)));
        let mut found = Found::of(store, path, &raw, &out, |path, sha256| {
            if let Some(why) = kept_by_rule(path) {
                return Ok(Some(why.to_owned()));
            }
            if excluded.is_match(path) {
                return Ok(Some("--exclude".to_owned()));
            }
            let back = put_back_row(store.connection(), sha256, path)?;
            Ok(back.map(|id| format!("put back before (md #{id})")))
        })?;
        found.link = link;
        out.push(found);
    }
    Ok(out)
}

/// The globs of `--exclude`.
pub(super) fn exclusions(exclude: &[String]) -> Result<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    for e in exclude {
        let glob = globset::Glob::new(e.trim())
            .map_err(|err| Error::invalid(format!("--exclude {e:?}: {err}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| Error::invalid(format!("--exclude: {err}")))
}

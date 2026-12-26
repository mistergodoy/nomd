//! The inventory: the markdown files of a worktree, and what to do with each.
//!
//! **Inventory** ([`scan`]): every `.md` git knows in the worktree
//! (tracked, or untracked and not ignored), with its size, lines and
//! SHA-256. Every one is archived but the agent harnesses' own
//! configuration (`.claude/skills`, `commands`, `agents`,
//! `output-styles`, `plugins`; the skills and agents of `.agents`
//! and `.kimi-code`; the agents, modes, commands, skills and plugins
//! of `.opencode`, in its singular folders too (`skill/`, `mode/`);
//! in such a folder at any depth, a package's in a
//! monorepo included: `HARNESS_CONFIG`), what `--exclude` names, a
//! file put back before with the same content, at the path it was put
//! back to, and a file that does not read as text whole ([`decode`]:
//! CP1252, say), which stays with the reason until saved as UTF-8
//! (#351). A README
//! goes too, and stays archived. A file with nothing but blank space in
//! it, or nothing at all (a `TODO.md` created and never filled), is
//! empty: there is nothing in it to read or convert (#354). Any other
//! file whose content is still archived on a row of its own (pending,
//! or converted, not as a duplicate) is a duplicate of that row. A copy
//! of a content whose rows were all put back, or are duplicates, is
//! archived to convert (#639): whether a row was converted before it
//! went back is not recorded, and reading it again costs a reading,
//! where pointing it at a row never converted would lose it.
//!
//! **Who names them** (#701): code, tests, scripts and skills may cite or
//! read a file that leaves; the scan and the inventory list them (module
//! [`crate::mdrefs`]).

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::archiving::first_copy;
use super::parts::{PART_CHARS, is_empty_text, split_parts};
use crate::encoding::{Text, decode};
use crate::text::sha256_hex;
use crate::{Error, Result, Store, git};

// ------------------------------------------------------------- inventory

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
    /// lines and checksum are of that content (see the module docs).
    pub link: Option<String>,
    /// For a file of Claude Code's auto memory, where it is: out of the
    /// worktree, and it stays there, only copied (#702). `path` is then its
    /// `memory_label`.
    pub memory: Option<PathBuf>,
}

impl Found {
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
/// converted.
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

/// Markdown files of the worktree at `root`: those git lists, or outside
/// git every one under `root` but in hidden directories, `target` and
/// `node_modules`. Only what reads as a file: a symbolic link that points
/// nowhere is left out. Outside git a link to a folder is not followed,
/// as git does not follow one: it may lead out of the project, or back
/// into it. When git does not answer in a repository, an error: the walk
/// would take the files git ignores too (#341).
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
                out.push(rel.to_string_lossy().replace('\\', "/"));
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
        .map(|p| format!("{}/", p.to_string_lossy().replace('\\', "/")));
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for path in markdown_files(root)? {
        if inside.as_deref().is_some_and(|a| path.starts_with(a)) {
            continue;
        }
        let full = root.join(&path);
        // Through a link: what it points to is what Claude Code reads.
        let raw = std::fs::read(&full)?;
        let link = is_symlink(&full).then(|| {
            std::fs::read_link(&full).map_or_else(
                |_| "?".to_owned(),
                |t| t.to_string_lossy().replace('\\', "/"),
            )
        });
        let Text { text, lost } = decode(&raw);
        let sha = sha256_hex(&raw);
        let back = put_back_row(store.connection(), &sha, &path)?;
        // What the archive will most likely point it at: chosen again when
        // the row is written, under the database's lock (`insert_md`).
        let known = first_copy(store.connection(), &sha)?;
        let action = if let Some(why) = kept_by_rule(&path) {
            Action::Keep(why.to_owned())
        } else if excluded.is_match(&path) {
            Action::Keep("--exclude".to_owned())
        } else if let Some(id) = back {
            Action::Keep(format!("put back before (md #{id})"))
        } else if is_empty_text(&text) {
            // Before the duplicates: every file of zero bytes has the same
            // checksum, and "empty" says more than "same content as md #N".
            Action::Empty
        } else if let Some(id) = known {
            Action::Duplicate(format!("md #{id}"))
        } else if let Some((first, _)) = seen.iter().find(|(_, s)| *s == sha) {
            Action::Duplicate(first.clone())
        } else if let Some(why) = lost {
            // Archived, it would be read with what is not text lost
            // (#351): the agent would convert the rest without knowing.
            Action::Keep(format!("{why}; save it as UTF-8 and scan again"))
        } else {
            Action::Archive
        };
        if action == Action::Archive {
            seen.push((path.clone(), sha.clone()));
        }
        out.push(Found {
            bytes: raw.len() as u64,
            lines: text.lines().count(),
            parts: split_parts(&text, PART_CHARS).len(),
            path,
            sha256: sha,
            action,
            link,
            memory: None,
        });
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

/// The row that put a file of the content `sha256` back at `path`, if any:
/// a file there with that content is the user's again, and the scan leaves
/// it where it is. Decided by the rows of that path, not by the first row
/// with the content, which may be another copy's, the one it was a
/// duplicate of (#274). Whichever worktree the row was archived from: one
/// gone went back into the one asking (#421), and the row does not say
/// which that was.
pub(super) fn put_back_row(
    conn: &rusqlite::Connection,
    sha256: &str,
    path: &str,
) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM md_files
              WHERE sha256 = ?1 AND path = ?2 AND status = 'restored'
              ORDER BY id LIMIT 1",
            params![sha256, path],
            |r| r.get(0),
        )
        .optional()?)
}

/// Whether `path` is a symbolic link itself (not followed).
pub(super) fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

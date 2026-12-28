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
//! stays with the reason until saved as UTF-8 (#351). One that cannot be read
//! at all (open in another program, no permission) stays with the reason too,
//! and so stands a folder that cannot be listed: neither stops the inventory
//! of the others (#851). A README goes too, and stays archived. A file with nothing but blank space in it, or nothing at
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

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::archiving::is_copy;
use super::parts::{PART_CHARS, is_empty_text, split_parts};
use super::rows::{first_copy, put_back_row};
use crate::encoding::{Text, decode};
use crate::file_refs::slashed_from_disk;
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

/// One markdown file of the worktree, or a folder of it that could not be
/// listed (#851).
#[derive(Debug, Clone)]
pub struct Found {
    /// Relative to the worktree root, with forward slashes; a folder ends
    /// in `/`.
    pub path: String,
    pub bytes: u64,
    pub lines: usize,
    /// Empty for what could not be read, always kept.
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

    /// The file `path`, whose content could not be read, or the folder that
    /// could not be listed: it stays, and `why` (#851).
    pub(super) fn unread(path: String, why: String) -> Found {
        Found {
            path,
            bytes: 0,
            lines: 0,
            sha256: String::new(),
            parts: 0,
            action: Action::Keep(why),
            link: None,
            memory: None,
        }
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
/// converted: outside git too, the walk goes into these hidden folders
/// ([`is_walked`]).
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

/// Hidden folders with instruction files an agent reads and nothing of
/// [`HARNESS_CONFIG`]: `.github/` (`copilot-instructions.md`,
/// `instructions/`).
const INSTRUCTION_FOLDERS: [&str; 1] = [".github"];

/// Whether the walk outside git goes into the folder `name` of `dir`, at any
/// depth: not `target`, `node_modules` or a hidden one, but the agents'
/// hidden folders, whose instruction files they load in every session (#852).
/// One written in another case (`.GITHUB`) is the agent's only where the disk
/// opens it by the name the agent looks for: `inside`, what is in `dir`, tells
/// it from another folder that has that name.
fn is_walked(dir: &Path, name: &str, inside: &[(PathBuf, std::fs::FileType)]) -> bool {
    if !name.starts_with('.') {
        return name != "target" && name != "node_modules";
    }
    HARNESS_CONFIG
        .iter()
        .flat_map(|(_, folders)| folders.iter())
        .filter_map(|f| f.split('/').next())
        .chain(INSTRUCTION_FOLDERS)
        .any(|f| {
            f == name
                || f.eq_ignore_ascii_case(name)
                    && dir.join(f).symlink_metadata().is_ok()
                    && !inside
                        .iter()
                        .any(|(p, _)| p.file_name() == Some(f.as_ref()))
        })
}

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

/// A markdown file listed, before it is read, or a folder that could not be.
struct Listed {
    /// Relative to the root, with forward slashes; a folder ends in `/`.
    path: String,
    /// Why it cannot be read, when the listing already knows (#851).
    unread: Option<String>,
}

impl Listed {
    /// The file at `rel`, relative to the root.
    fn file(rel: &Path) -> Self {
        Self {
            path: slashed_from_disk(rel),
            unread: rel
                .to_str()
                .is_none()
                .then(|| "its path is not valid Unicode; rename it and scan again".to_owned()),
        }
    }

    /// The folder at `rel`, relative to the root, whose listing failed with
    /// `e`.
    fn folder(rel: &Path, e: &std::io::Error) -> Self {
        Self {
            path: format!("{}/", slashed_from_disk(rel).trim_end_matches('/')),
            unread: Some(unlisted(e)),
        }
    }
}

/// Why the folder that failed with `e` stands in the inventory (#851).
pub(super) fn unlisted(e: &std::io::Error) -> String {
    format!("cannot list this folder ({e}): the files in it are not in this list")
}

/// Why what is at `path` and could not be read or listed (`why`) stays, when
/// it would stay whatever is in it, for `kept`. A file says only that: reading
/// it changes nothing. A folder says both, for the files in it are missing
/// from the inventory (#851).
pub(super) fn why_unread(path: &str, kept: Option<String>, why: String) -> String {
    match kept {
        Some(kept) if path.ends_with('/') => format!("{kept}; {why}"),
        Some(kept) => kept,
        None => why,
    }
}

/// Why the file whose reading failed with `e` stays (#851).
pub(super) fn unreadable(e: &std::io::Error) -> String {
    format!("cannot read it ({e}); scan again once it can be read")
}

/// What is in the folder `dir`: the path of each entry and its type, a link
/// not followed.
pub(super) fn entries(dir: &Path) -> std::io::Result<Vec<(PathBuf, std::fs::FileType)>> {
    std::fs::read_dir(dir)?
        .map(|entry| {
            let entry = entry?;
            Ok((entry.path(), entry.file_type()?))
        })
        .collect()
}

/// Whether `path` is a file, through a link, or may be one this user has no
/// permission to look at: it is listed, and reading it says why not (#851).
fn may_be_file(path: &Path) -> bool {
    match path.metadata() {
        Ok(m) => m.is_file(),
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

/// Markdown files of the worktree at `root`, by their paths ([`listing`]).
pub(crate) fn markdown_files(root: &Path) -> Result<Vec<String>> {
    let listed = listing(root)?.into_iter().map(|l| l.path);
    Ok(listed.filter(|p| is_markdown(p)).collect())
}

/// Markdown files of the worktree at `root`: those git lists, or outside git
/// every one under `root` but in hidden folders (the agents' own apart),
/// `target` and `node_modules` ([`is_walked`]). Only what reads as a file: a
/// symbolic link that points nowhere is left out. Outside git a link to a
/// folder is not followed, as git does not follow one: it may lead out of the
/// project, or back into it. A folder that cannot be listed is given too,
/// with why, and so is a file whose name is not Unicode, which no path of the
/// inventory can name (#851; in git, #881).
/// When git does not answer in a repository, an error: the walk would take the
/// files git ignores too (#341).
fn listing(root: &Path) -> Result<Vec<Listed>> {
    let mut out = Vec::new();
    if let Some(git::Paths { files, unopened }) = git::list_paths(root)? {
        for rel in files {
            if is_markdown(&rel.to_string_lossy()) && may_be_file(&root.join(&rel)) {
                out.push(Listed::file(&rel));
            }
        }
        for rel in unopened {
            // Asked again, for the reason: one gone, or that opens by now,
            // has nothing to say.
            if let Err(e) = entries(&root.join(&rel))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                out.push(Listed::folder(&rel, &e));
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        return Ok(out);
    }
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let inside = match entries(&dir) {
            Ok(inside) => inside,
            Err(e) if dir == root => {
                return Err(Error::invalid(format!(
                    "cannot list the folder {}: {e}",
                    root.display()
                )));
            }
            Err(e) => {
                if let Ok(rel) = dir.strip_prefix(root) {
                    out.push(Listed::folder(rel, &e));
                }
                continue;
            }
        };
        for (path, kind) in &inside {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            // The type does not follow a link: a link to a folder is not a
            // folder here.
            if kind.is_dir() {
                if is_walked(&dir, &name, &inside) {
                    dirs.push(path.clone());
                }
            } else if is_markdown(&name)
                && may_be_file(path)
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(Listed::file(rel));
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// The inventory of the worktree at `root` and what to do with each file
/// (see the module docs). `exclude`: globs of paths to keep, relative to
/// `root` (`docs/**`). A file that cannot be read stays, with why, and the
/// others go on (#851). Writes nothing.
pub fn scan(store: &Store, root: &Path, exclude: &[String]) -> Result<Vec<Found>> {
    let excluded = exclusions(exclude)?;
    // The archive itself, when the database lives inside the worktree
    // (`NOMD_DB`, or `.nomd/` outside git): its copies are never scanned
    // again. Only them: with the database at the root, `archive/` may be a
    // folder of the project too, whatever the names in it (#853).
    let archive: Option<(PathBuf, String)> = store.md_archive_dir().ok().and_then(|a| {
        let a = a.canonicalize().unwrap_or(a);
        let r = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let prefix = match slashed_from_disk(a.strip_prefix(&r).ok()?) {
            // The worktree is the archive's folder.
            p if p.is_empty() => p,
            p => format!("{p}/"),
        };
        Some((a, prefix))
    });
    let recorded: HashSet<String> = match archive {
        Some(_) => store
            .md_files(None)?
            .into_iter()
            .map(|f| f.archive_path)
            .collect(),
        None => HashSet::new(),
    };
    let in_archive = |path: &str| {
        archive.as_ref().is_some_and(|(dir, prefix)| {
            path.strip_prefix(prefix.as_str())
                .is_some_and(|rel| recorded.contains(rel) || is_copy(dir, rel))
        })
    };
    let mut out: Vec<Found> = Vec::new();
    let kept_by_path = |path: &str| match kept_by_rule(path) {
        Some(why) => Some(why.to_owned()),
        None => excluded.is_match(path).then(|| "--exclude".to_owned()),
    };
    for Listed { path, unread } in listing(root)? {
        if in_archive(&path) {
            continue;
        }
        let full = root.join(&path);
        // Through a link: what it points to is what Claude Code reads.
        let raw = match unread {
            Some(why) => Err(why),
            None => std::fs::read(&full).map_err(|e| unreadable(&e)),
        };
        let link = full.is_symlink().then(|| {
            std::fs::read_link(&full).map_or_else(|_| "?".to_owned(), |t| slashed_from_disk(&t))
        });
        let mut found = match raw {
            Ok(raw) => Found::of(store, path, &raw, &out, |path, sha256| {
                if let Some(why) = kept_by_path(path) {
                    return Ok(Some(why));
                }
                let back = put_back_row(store.connection(), sha256, path)?;
                Ok(back.map(|id| format!("put back before (md #{id})")))
            })?,
            Err(why) => {
                let why = why_unread(&path, kept_by_path(&path), why);
                Found::unread(path, why)
            }
        };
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

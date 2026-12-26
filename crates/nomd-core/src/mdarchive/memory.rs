//! The files of Claude Code's auto memory, which the inventory takes too.
//!
//! **Claude Code's auto memory** (#702): what it wrote for the project
//! (`~/.claude/projects/<project>/memory/`, out of the worktree) holds the
//! user's working rules and decisions, and `init --hooks` stops it from
//! being loaded (decision #54). So the scan takes it too ([`scan_memory`]):
//! each file is copied into the archive and converted like the others, but
//! the original stays where it is, since neither git nor a put back would
//! bring it back. Its row has `memory_label` for a path and no worktree
//! ([`MdFile::is_memory`](super::MdFile::is_memory)); it cannot be put back, never having left, and a
//! content already archived from that path is not archived again. The
//! folder is the one Claude Code names after the main worktree, which every
//! worktree of the repository shares, or after the worktree itself. Not
//! found: one moved by the `autoMemoryDirectory` setting, or whose path is
//! too long for its name to be the path alone ([`MEMORY_KEY_MAX`]).

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::archiving::first_copy;
use super::inventory::{Action, Found, exclusions, is_markdown};
use super::parts::{PART_CHARS, is_empty_text, split_parts};
use crate::encoding::{Text, decode};
use crate::text::sha256_hex;
use crate::{Result, Store, git};

/// Where Claude Code keeps what it knows of each project, as the inventory
/// writes it.
pub(super) const MEMORY_ROOT: &str = "~/.claude/projects/";

/// The longest folder name Claude Code makes of a project's path alone:
/// past it, the name is cut and ends in a hash nomd does not compute.
const MEMORY_KEY_MAX: usize = 200;

/// The folder name Claude Code gives the project at `path`: every UTF-16
/// unit that is not an ASCII letter or digit becomes `-`
/// (`C:\Users\me\my_app` is `C--Users-me-my-app`, `/home/me/app` is
/// `-home-me-app`). `None` past [`MEMORY_KEY_MAX`].
fn project_key(path: &Path) -> Option<String> {
    let key: String = path
        .to_string_lossy()
        .encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => char::from(b),
            _ => '-',
        })
        .collect();
    (key.len() <= MEMORY_KEY_MAX).then_some(key)
}

/// The path the inventory gives a file of the auto memory:
/// `~/.claude/projects/<project>/memory/<name>`, also when
/// `CLAUDE_CONFIG_DIR` puts it elsewhere. Never an absolute path: the copy
/// goes under the archive by it.
fn memory_label(key: &str, name: &str) -> String {
    format!("{MEMORY_ROOT}{key}/memory/{name}")
}

/// The files of Claude Code's auto memory of the project at `root`
/// (#702): the label of each and where it is, sorted. `config` is Claude
/// Code's folder (`~/.claude`). Links are not followed.
fn memory_files(config: &Path, root: &Path) -> Result<Vec<(String, PathBuf)>> {
    // The repository's, shared by its worktrees; and this one's own.
    let main = git::common_dir(root)
        .filter(|c| c.file_name().is_some_and(|n| n == ".git"))
        .and_then(|c| c.parent().map(Path::to_path_buf));
    let mut keys: Vec<String> = Vec::new();
    for key in [main.as_deref(), Some(root)]
        .into_iter()
        .flatten()
        .filter_map(project_key)
    {
        if !keys.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
            keys.push(key);
        }
    }
    let mut out = Vec::new();
    for key in keys {
        let top = config.join("projects").join(&key).join("memory");
        if !top.is_dir() {
            continue;
        }
        let mut dirs = vec![top.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file()
                    && is_markdown(&entry.file_name().to_string_lossy())
                    && let Ok(rel) = path.strip_prefix(&top)
                {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    out.push((memory_label(&key, &rel), path));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Adds to `found`, what [`scan`](super::inventory::scan) gave for the worktree at `root`, the
/// files of Claude Code's auto memory of the project (#702; see the module
/// docs), with what to do with each. `config` is Claude Code's folder
/// (`~/.claude`); `exclude` matches the path the inventory gives them
/// (`~/**`). Writes nothing.
pub fn scan_memory(
    store: &Store,
    config: &Path,
    root: &Path,
    exclude: &[String],
    found: &mut Vec<Found>,
) -> Result<()> {
    let excluded = exclusions(exclude)?;
    for (path, at) in memory_files(config, root)? {
        let raw = std::fs::read(&at)?;
        let Text { text, lost } = decode(&raw);
        let sha = sha256_hex(&raw);
        // It never leaves, so every scan finds it again.
        let before: Option<i64> = store
            .connection()
            .query_row(
                "SELECT id FROM md_files WHERE sha256 = ?1 AND path = ?2 ORDER BY id LIMIT 1",
                params![sha, path],
                |r| r.get(0),
            )
            .optional()?;
        let action = if excluded.is_match(&path) {
            Action::Keep("--exclude".to_owned())
        } else if let Some(id) = before {
            Action::Keep(format!("already archived as md #{id}"))
        } else if is_empty_text(&text) {
            Action::Empty
        } else if let Some(id) = first_copy(store.connection(), &sha)? {
            Action::Duplicate(format!("md #{id}"))
        } else if let Some(first) = found
            .iter()
            .find(|f| f.sha256 == sha && f.action == Action::Archive)
        {
            Action::Duplicate(first.path.clone())
        } else if let Some(why) = lost {
            Action::Keep(format!("{why}; save it as UTF-8 and scan again"))
        } else {
            Action::Archive
        };
        found.push(Found {
            bytes: raw.len() as u64,
            lines: text.lines().count(),
            parts: split_parts(&text, PART_CHARS).len(),
            path,
            sha256: sha,
            action,
            link: None,
            memory: Some(at),
        });
    }
    Ok(())
}

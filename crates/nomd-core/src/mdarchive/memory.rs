//! The files of Claude Code's auto memory, which the inventory takes too.
//!
//! What Claude Code wrote for the project
//! (`~/.claude/projects/<project>/memory/`, out of the worktree) holds the
//! user's working rules and decisions, and `init --hooks` stops it from being
//! loaded (decision #54). So the scan takes it too ([`scan_memory`], #702):
//! each file is copied into the archive and converted like the others, but the
//! original stays where it is, since neither git nor a put back would bring it
//! back. Its row has `memory_label` for a path and no worktree
//! ([`MdFile::is_memory`](super::MdFile::is_memory)); it cannot be put back,
//! never having left, and a content already archived from that path is not
//! archived again. The folder is the one Claude Code names after the main
//! worktree, which every worktree of the repository shares, or after the
//! worktree itself. Not found: one moved by the `autoMemoryDirectory` setting,
//! or whose path is too long for its name to be the path alone
//! ([`MEMORY_KEY_MAX`]).

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use super::inventory::{Found, entries, exclusions, is_markdown, unlisted, unreadable, why_unread};
use crate::file_refs::slashed_from_disk;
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
/// Code's folder (`~/.claude`). Links are not followed. A folder that cannot
/// be listed is given too, its label ending in `/`, with why (#851).
fn memory_files(config: &Path, root: &Path) -> Vec<(String, PathBuf, Option<String>)> {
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
            let inside = match entries(&dir) {
                Ok(inside) => inside,
                Err(e) => {
                    let rel = dir
                        .strip_prefix(&top)
                        .map(slashed_from_disk)
                        .unwrap_or_default();
                    let label = memory_label(&key, &rel);
                    let label = format!("{}/", label.trim_end_matches('/'));
                    out.push((label, dir, Some(unlisted(&e))));
                    continue;
                }
            };
            for (path, kind) in inside {
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file()
                    && is_markdown(&path.to_string_lossy())
                    && let Ok(rel) = path.strip_prefix(&top)
                {
                    out.push((memory_label(&key, &slashed_from_disk(rel)), path, None));
                }
            }
        }
    }
    out.sort();
    out
}

/// Adds to `found`, what [`scan`](super::inventory::scan) gave for the
/// worktree at `root`, the files of Claude Code's auto memory of the project
/// (#702; see the module docs), with what to do with each. `config` is Claude
/// Code's folder (`~/.claude`); `exclude` matches the path the inventory gives
/// them (`~/**`). A file that cannot be read stays out of the archive, with
/// why, and the others go on (#851). Writes nothing.
pub fn scan_memory(
    store: &Store,
    config: &Path,
    root: &Path,
    exclude: &[String],
    found: &mut Vec<Found>,
) -> Result<()> {
    let excluded = exclusions(exclude)?;
    for (path, at, unread) in memory_files(config, root) {
        let raw = match unread {
            Some(why) => Err(why),
            None => std::fs::read(&at).map_err(|e| unreadable(&e)),
        };
        let raw = match raw {
            Ok(raw) => raw,
            Err(why) => {
                let kept = excluded.is_match(&path).then(|| "--exclude".to_owned());
                let why = why_unread(&path, kept, why);
                let mut file = Found::unread(path, why);
                file.memory = Some(at);
                found.push(file);
                continue;
            }
        };
        let mut file = Found::of(store, path, &raw, found, |path, sha256| {
            if excluded.is_match(path) {
                return Ok(Some("--exclude".to_owned()));
            }
            // It never leaves, so every scan finds it again.
            let before: Option<i64> = store
                .connection()
                .query_row(
                    "SELECT id FROM md_files WHERE sha256 = ?1 AND path = ?2 ORDER BY id LIMIT 1",
                    params![sha256, path],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(before.map(|id| format!("already archived as md #{id}")))
        })?;
        file.memory = Some(at);
        found.push(file);
    }
    Ok(())
}

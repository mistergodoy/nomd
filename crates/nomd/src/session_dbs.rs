//! The databases each Claude Code session has worked in (#449), kept
//! outside them, in nomd's folder of the user ([`state_dir`]):
//! `sessions/<the session's id in hex>/`, one file per database, holding
//! its path.
//!
//! A session's context epoch lives in each database it works in, and the
//! SessionStart hook after a compaction marks the compaction next to every
//! database it may work in before it opens any (`hook::candidates`). Found
//! from the session's current folder, those are the one there and the
//! ones above it. A session that started in a repository nested in its
//! project, with a database of its own (a clone in vendor/lib), and went
//! up out of it (`cd ../..`) is compacted where neither is found: the
//! nested one's database, where the MCP server Claude Code started for it
//! goes on working (it stays in the folder it started in), and where its
//! hooks and the nomd its agent runs go back if it goes back. So every
//! process of a session notes here the database it opens, before it reads
//! or gives anything from it (`hook::take_compactions`: the hooks, the MCP
//! server at each call, the nomd the agent runs), and the start after a
//! compaction marks it in every database noted for the session too. A
//! database that gave the conversation something before the compaction
//! was noted before it gave it, so before the compaction: it gets the
//! mark, wherever the session is when it is compacted.
//!
//! A note is made once per session and database, under a name hashed from
//! the database's own path, links followed (`hook::real_path`, #644;
//! [`name_of`]), and written whole: a temporary file
//! renamed, so that the start never reads half a path. A note that cannot
//! be made, or a folder that cannot be read, is said on stderr and leaves
//! that database out, without failing anything: what the process gives
//! now goes by the right window, and only a later compaction from where
//! that database is not found would miss it. In the shell of Codex's
//! agent a note the system refuses is left out without a word: Codex's
//! sandbox keeps the folder read-only there (#663). Nothing is removed:
//! one small file per session and database.
//!
//! The same folder holds, while a SessionStart hook of the session runs,
//! its mark (#700, [`start_begins`]): `start`, with the hook's process id.
//! Claude Code's desktop app waits about 5 s for the SessionStart hooks of
//! a session that opens with a message, then sends the message on, its
//! UserPromptSubmit hooks running beside the start; a start that ends
//! before them reaches the first request, one that ends after it is held
//! back to the next turn. The message hook waits for a start still running
//! ([`start_running`]) before it says the start did not come.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Set to an absolute path, the folder where nomd keeps its own state of
/// the user, outside any database ([`state_dir`]): the tests give each
/// test its own.
pub(crate) const STATE_DIR_ENV: &str = "NOMD_STATE_DIR";

/// nomd's folder of the user: [`STATE_DIR_ENV`]; otherwise, on Windows,
/// `%LOCALAPPDATA%\nomd`, elsewhere `$XDG_STATE_HOME/nomd` or
/// `~/.local/state/nomd`. `None` when no variable says where (only
/// absolute paths count): nothing is noted, and the start marks only what
/// it finds from the session's folder.
fn state_dir() -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if let Some(dir) = var(STATE_DIR_ENV) {
        return Some(dir);
    }
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").or_else(|| var("USERPROFILE").map(|h| h.join("AppData").join("Local")))
    } else {
        var("XDG_STATE_HOME").or_else(|| var("HOME").map(|h| h.join(".local").join("state")))
    };
    base.map(|b| b.join("nomd"))
}

/// The folder of the notes of Claude Code session `session`: its id in
/// hex, as the compaction marks name it.
fn session_dir(session: &str) -> Option<PathBuf> {
    Some(
        state_dir()?
            .join("sessions")
            .join(crate::hook::session_hex(session)),
    )
}

/// The name of the note of the database at `path`: 32 hex digits, its
/// FNV-1a hash of 128 bits, the same in every process and nomd version.
fn name_of(path: &str) -> String {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let hash = path
        .bytes()
        .fold(OFFSET, |h, b| (h ^ u128::from(b)).wrapping_mul(PRIME));
    format!("{hash:032x}")
}

/// Notes that Claude Code session `session` works in the database at `db`
/// (see the module): once, the later calls finding the note made. Called
/// before the process reads or gives anything from it. A note that cannot
/// be made is said on stderr.
pub(crate) fn note(session: &str, db: &Path) {
    if let Err(e) = try_note(session, db) {
        if sandboxed(&e) {
            return;
        }
        eprintln!(
            "nomd: could not note {} as a database of this session, for the starts after its \
             compactions: {e}",
            db.display()
        );
    }
}

/// Whether the note could not be made in the shell of Codex's agent,
/// refused by the system (#663): Codex's sandbox leaves nomd's state folder,
/// outside the workspace, read-only. Expected there, and nothing the agent
/// can change: said, it would come with each command of the session. Its
/// hooks, outside the sandbox, note the database they work in.
fn sandboxed(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
    matches!(e.kind(), PermissionDenied | ReadOnlyFilesystem) && crate::codex::in_shell()
}

fn try_note(session: &str, db: &Path) -> std::io::Result<()> {
    let Some(dir) = session_dir(session) else {
        return Ok(());
    };
    // By its own path (`hook::real_path`): one note for a database whatever
    // path a process gave it by (a link to it, a relative --db/NOMD_DB,
    // which is the process's folder's).
    let db = crate::hook::real_path(db);
    let Some(path) = db.to_str() else {
        return Err(std::io::Error::other("its path is not UTF-8"));
    };
    let name = name_of(path);
    let note = dir.join(&name);
    if std::fs::metadata(&note).is_ok() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    let part = dir.join(format!("{name}.{}.part", std::process::id()));
    std::fs::write(&part, path)?;
    match std::fs::rename(&part, &note) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            // Another process made it meanwhile.
            if std::fs::metadata(&note).is_ok() {
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

/// The databases noted for Claude Code session `session` ([`note`]) that
/// are still there. What cannot be read is said on stderr and left out.
pub(crate) fn of(session: &str) -> Vec<PathBuf> {
    let Some(dir) = session_dir(session) else {
        return Vec::new();
    };
    let unreadable = |what: &dyn std::fmt::Display, e: std::io::Error| {
        eprintln!(
            "nomd: could not read {what}, a database this session worked in, to mark its \
             compaction there: {e}"
        );
    };
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            unreadable(&dir.display(), e);
            return Vec::new();
        }
    };
    let mut dbs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                unreadable(&dir.display(), e);
                continue;
            }
        };
        let name = entry.file_name();
        let named = name
            .to_str()
            .is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()));
        if !named {
            continue;
        }
        match std::fs::read_to_string(entry.path()) {
            Ok(path) => {
                let db = PathBuf::from(path);
                if db.is_file() {
                    dbs.push(db);
                }
            }
            Err(e) => unreadable(&entry.path().display(), e),
        }
    }
    dbs
}

/// The name of a start's mark in the session's folder: not a note, whose
/// names are 32 hex digits ([`of`] skips it).
const START_MARK: &str = "start";

/// The mark of a SessionStart hook of the session running (see the
/// module), removed when it is dropped: at the hook's end, whatever the
/// way out.
pub(crate) struct StartMark {
    path: PathBuf,
    /// The hook's process id, what the mark holds: another start of the
    /// session that made the mark again after this one keeps it.
    pid: String,
}

impl Drop for StartMark {
    fn drop(&mut self) {
        if std::fs::read_to_string(&self.path).is_ok_and(|p| p == self.pid) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Marks a SessionStart hook of Claude Code session `session` as running
/// (#700), until the mark is dropped. `None` when there is no folder for
/// it, or the mark cannot be made (said on stderr): the message hook then
/// does not wait for this start.
pub(crate) fn start_begins(session: &str) -> Option<StartMark> {
    let dir = session_dir(session)?;
    let path = dir.join(START_MARK);
    let pid = std::process::id().to_string();
    let made = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &pid));
    match made {
        Ok(()) => Some(StartMark { path, pid }),
        Err(e) => {
            eprintln!(
                "nomd: could not mark this session's start as running, so its first message \
                 does not wait for it: {e}"
            );
            None
        }
    }
}

/// Whether a SessionStart hook of Claude Code session `session` is running
/// ([`start_begins`]): its mark is there, made less than `fresh` ago. An
/// older one was left by a hook that Claude Code killed at its time limit,
/// which `fresh` is, and no hook runs past it.
pub(crate) fn start_running(session: &str, fresh: Duration) -> bool {
    let Some(dir) = session_dir(session) else {
        return false;
    };
    std::fs::metadata(dir.join(START_MARK))
        .and_then(|m| m.modified())
        .is_ok_and(|made| {
            SystemTime::now()
                .duration_since(made)
                .map_or(true, |age| age < fresh)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_the_same_for_the_same_path_and_another_for_another() {
        let a = name_of("/repo/.git/nomd/state.db");
        assert_eq!(a, name_of("/repo/.git/nomd/state.db"));
        assert_ne!(a, name_of("/repo/vendor/lib/.git/nomd/state.db"));
        assert_eq!(a.len(), 32);
        // FNV-1a of nothing is its offset.
        assert_eq!(name_of(""), "6c62272e07bb014262b821756295c58d");
    }
}

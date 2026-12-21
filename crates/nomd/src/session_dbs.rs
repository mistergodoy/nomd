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
//! The same folder holds the marks of the session's starts running (#700,
//! [`StartMark`]), one per SessionStart hook, named by its process id:
//! starts that overlap do not take each other's. Claude Code's desktop app
//! waits about 5 s for the SessionStart hooks of a session that opens with
//! a message, then sends the message on, its UserPromptSubmit hooks
//! running beside the start; a start that ends before them reaches the
//! first request, one that ends after it is held back to the next turn.
//! The message hook waits for the starts still running ([`starts`]). Its
//! mark says where a start is:
//! - `start.<id>`, made when its hook begins: it has not decided yet;
//! - `giving.<id>`: it decided to give its context, and builds it
//!   ([`StartMark::decide`]);
//! - `late.<id>`: the message hook stopped waiting for it before it
//!   decided ([`mark_late`]); it gives nothing, which would come a turn late.
//!
//! Each step is a rename of `start.<id>`, so between the start and the
//! message hook only one decides, whichever renames it first, without a
//! clock: what the start records as given is what reaches the
//! conversation, and the message hook says the start did not come only of
//! one that gives nothing. The mark goes when the start's hook ends, after
//! its output is written: a message that saw it go finds the start's
//! output out, and its records made. A mark older than the hooks' time
//! limit was left by a hook Claude Code killed at it: not waited for, and
//! removed.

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

/// How the name of a start's mark begins, by where the start is (see the
/// module), the process id after it: not a note, whose names are 32 hex
/// digits ([`of`] skips them). Not decided yet.
const RUNNING: &str = "start.";
/// Decided to give its context ([`StartMark::decide`]).
const GIVING: &str = "giving.";
/// Waited for no longer ([`mark_late`]): it gives nothing.
const LATE: &str = "late.";

/// How many times a mark that is there and cannot be renamed (a scanner
/// holding it, on Windows) is tried again ([`rename_mark`]), and how long
/// apart.
const RENAME_TRIES: u32 = 20;
const RENAME_PAUSE: Duration = Duration::from_millis(10);

/// The mark of a SessionStart hook of the session running (see the
/// module), removed when it is dropped, whatever it says then: the caller
/// drops it at the hook's end, after its output is written.
pub(crate) struct StartMark {
    dir: PathBuf,
    /// The hook's process id, which its mark's names end with.
    pid: String,
}

/// What a start decided when it got to build its context
/// ([`StartMark::decide`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decided {
    /// It gives its context, and records it as given.
    Give,
    /// The message hook stopped waiting for it first ([`mark_late`]): it
    /// gives nothing, and records nothing as given.
    Late,
}

impl StartMark {
    fn path(&self, at: &str) -> PathBuf {
        self.dir.join(format!("{at}{}", self.pid))
    }

    /// Decides whether the start gives its context (#700): it renames its
    /// mark from running to giving, unless the message hook renamed it to
    /// late first ([`mark_late`]). Whichever renames it first decides,
    /// once. A mark that cannot be renamed (said on stderr) is late too:
    /// the message hook still waits for it and may yet mark it late, and
    /// say the start did not come of one that recorded its context as
    /// given; late, it says so of one that gave nothing. A mark that is
    /// gone gives, as a start without a mark does: nothing waits for it.
    pub(crate) fn decide(&self) -> Decided {
        let running = self.path(RUNNING);
        if rename_mark(&running, &self.path(GIVING))
            || !(self.path(LATE).exists() || running.exists())
        {
            Decided::Give
        } else {
            Decided::Late
        }
    }
}

impl Drop for StartMark {
    fn drop(&mut self) {
        for at in [RUNNING, GIVING, LATE] {
            let _ = std::fs::remove_file(self.path(at));
        }
    }
}

/// Renames a start's mark `from` to `to`: `true` once done; `false` when
/// `from` is not there (the other side renamed it first, or it is gone).
/// One there that cannot be renamed is tried again a moment
/// ([`RENAME_TRIES`]), then left, said on stderr, `false`.
fn rename_mark(from: &Path, to: &Path) -> bool {
    let mut tries = 0;
    loop {
        let Err(e) = std::fs::rename(from, to) else {
            return true;
        };
        tries += 1;
        if std::fs::symlink_metadata(from).is_err() {
            return false;
        }
        if tries >= RENAME_TRIES {
            eprintln!(
                "nomd: could not rename {} to {}, the mark of a start of this session: {e}",
                from.display(),
                to.display()
            );
            return false;
        }
        std::thread::sleep(RENAME_PAUSE);
    }
}

/// Marks a SessionStart hook of Claude Code session `session` as running
/// (#700), until the mark is dropped. `None` when there is no folder for
/// it, or the mark cannot be made (said on stderr): the message hook then
/// does not wait for this start, which gives its context.
pub(crate) fn start_begins(session: &str) -> Option<StartMark> {
    let dir = session_dir(session)?;
    match begins_in(dir, std::process::id().to_string()) {
        Ok(mark) => Some(mark),
        Err(e) => {
            eprintln!(
                "nomd: could not mark this session's start as running, so its first message \
                 does not wait for it: {e}"
            );
            None
        }
    }
}

/// [`start_begins`] in the session's folder `dir`, for process `pid`.
fn begins_in(dir: PathBuf, pid: String) -> std::io::Result<StartMark> {
    let mark = StartMark { dir, pid };
    // What a process of the same id left, killed at its time limit: not
    // this start's decision.
    for at in [GIVING, LATE] {
        let _ = std::fs::remove_file(mark.path(at));
    }
    std::fs::create_dir_all(&mark.dir)?;
    std::fs::write(mark.path(RUNNING), "")?;
    Ok(mark)
}

/// The starts of a session running ([`starts`]), by their process ids.
#[derive(Debug, Default)]
pub(crate) struct Starts {
    /// Not decided yet.
    pub(crate) running: Vec<String>,
    /// Giving their context.
    pub(crate) giving: Vec<String>,
}

impl Starts {
    pub(crate) fn is_empty(&self) -> bool {
        self.running.is_empty() && self.giving.is_empty()
    }
}

/// The SessionStart hooks of Claude Code session `session` running
/// ([`start_begins`]): their marks made less than `fresh` ago, not late. An
/// older one was left by a hook that Claude Code killed at its time limit,
/// which `fresh` is, and no hook runs past it: it is removed. One whose time
/// cannot be read (gone meanwhile) is not running.
pub(crate) fn starts(session: &str, fresh: Duration) -> Starts {
    session_dir(session).map_or_else(Starts::default, |dir| starts_in(&dir, fresh))
}

/// [`starts`] in the session's folder `dir`.
fn starts_in(dir: &Path, fresh: Duration) -> Starts {
    let mut found = Starts::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let (list, pid) = if let Some(pid) = name.strip_prefix(RUNNING) {
            (Some(&mut found.running), pid)
        } else if let Some(pid) = name.strip_prefix(GIVING) {
            (Some(&mut found.giving), pid)
        } else if let Some(pid) = name.strip_prefix(LATE) {
            (None, pid)
        } else {
            continue;
        };
        let Ok(made) = std::fs::metadata(entry.path()).and_then(|m| m.modified()) else {
            continue;
        };
        // A time ahead of the clock is a mark just made.
        let stale = SystemTime::now()
            .duration_since(made)
            .is_ok_and(|age| age >= fresh);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        } else if let Some(list) = list {
            list.push(pid.to_owned());
        }
    }
    found
}

/// Marks late the start of process `pid` of Claude Code session `session`
/// (#700): the message hook waits for it no longer, and it gives nothing
/// ([`StartMark::decide`]). `false` when it decided first, or is gone.
pub(crate) fn mark_late(session: &str, pid: &str) -> bool {
    session_dir(session).is_some_and(|dir| late_in(&dir, pid))
}

/// [`mark_late`] in the session's folder `dir`.
fn late_in(dir: &Path, pid: &str) -> bool {
    rename_mark(
        &dir.join(format!("{RUNNING}{pid}")),
        &dir.join(format!("{LATE}{pid}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #700: of the start and the message hook, the one that renames the
    /// start's mark first decides, once: a start that decided to give is
    /// not marked late, and one marked late gives nothing. Starts that
    /// overlap have marks of their own: one that ends leaves the other's.
    #[test]
    fn the_first_rename_of_a_starts_mark_decides() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let giving = begins_in(session.clone(), "1".to_owned()).unwrap();
        let late = begins_in(session.clone(), "2".to_owned()).unwrap();
        let found = starts_in(&session, Duration::from_secs(30));
        let mut running = found.running.clone();
        running.sort();
        assert_eq!(running, ["1", "2"]);
        assert!(found.giving.is_empty());

        assert_eq!(giving.decide(), Decided::Give);
        assert!(!late_in(&session, "1"), "it decided first");
        assert!(late_in(&session, "2"));
        assert_eq!(late.decide(), Decided::Late);
        let found = starts_in(&session, Duration::from_secs(30));
        assert!(found.running.is_empty(), "{found:?}");
        assert_eq!(found.giving, ["1"], "one marked late is waited for no more");

        drop(giving);
        assert_eq!(
            std::fs::read_dir(&session).unwrap().count(),
            1,
            "the other's mark stays"
        );
        drop(late);
        assert_eq!(std::fs::read_dir(&session).unwrap().count(), 0);

        // A start without its mark (gone, or never made) gives.
        let gone = begins_in(session.clone(), "3".to_owned()).unwrap();
        std::fs::remove_file(session.join("start.3")).unwrap();
        assert_eq!(gone.decide(), Decided::Give);
    }

    /// #700: a start whose mark cannot be renamed (held open without
    /// sharing its deletion, as a scanner may on Windows) gives nothing:
    /// the message hook still waits for it, and could yet mark it late.
    #[cfg(windows)]
    #[test]
    fn a_start_whose_mark_cannot_be_renamed_gives_nothing() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let mark = begins_in(session.clone(), "1".to_owned()).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(session.join("start.1"))
            .unwrap();
        assert_eq!(mark.decide(), Decided::Late);
        assert!(!late_in(&session, "1"));
        drop(held);
        drop(mark);
        assert_eq!(std::fs::read_dir(&session).unwrap().count(), 0);
    }

    /// #700: a mark older than the hooks' time limit was left by a start
    /// Claude Code killed at it: it is not running, and goes.
    #[test]
    fn a_stale_starts_mark_is_not_running_and_goes() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let mark = begins_in(session.clone(), "1".to_owned()).unwrap();
        std::mem::forget(mark);
        let file = std::fs::File::options()
            .write(true)
            .open(session.join("start.1"))
            .unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        drop(file);
        assert!(starts_in(&session, Duration::from_secs(30)).is_empty());
        assert!(!session.join("start.1").exists());
    }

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

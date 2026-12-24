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
//! [`StartMark`]), one per SessionStart hook, named by an id of its own
//! (its process id and the time it began, never another's, even when the
//! system gives a later process the same id): starts that overlap do not
//! take each other's. Claude Code's desktop app waits about 5 s for the
//! SessionStart hooks of a session that opens with a message, then sends
//! the message on, its UserPromptSubmit hooks running beside the start; a
//! start that ends before them reaches the first request, one that ends
//! after it is held back to the next turn. The message hook waits for the
//! starts still running ([`starts`]). Two files say where a start is:
//! - `start.<id>`, made when its hook begins and removed when it ends,
//!   never renamed: while it is there the start runs;
//! - `decided.<id>`, its decision, made once, whole or not at all
//!   (`create_new`): `give` when the start made it, deciding to give its
//!   context ([`StartMark::decide`]); `late` when the message hook made it
//!   first, having stopped waiting for it ([`mark_late`]): the start then
//!   gives nothing, which would come a turn late. Not there yet, the start
//!   has not decided.
//!
//! So between the start and the message hook only one decides, whichever
//! makes the decision first, without a clock: what the start records as
//! given is what reaches the conversation, and the message hook says the
//! start did not come only of one that gives nothing. No file the other
//! side may be reading is renamed (review of 0ec07c7): a message that
//! listed `start.<id>` and finds it gone saw the start end, not move, and
//! a file held open a moment by another process (a scanner, on Windows)
//! keeps no one from deciding. The marks go when the start's hook ends,
//! after its output is written: a message that saw `start.<id>` go finds
//! the start's output out, and its records made. A mark older than the
//! hooks' time limit was left by a hook Claude Code killed at it: not
//! waited for, and removed.

use std::io::Write as _;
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
pub(crate) fn state_dir() -> Option<PathBuf> {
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

/// How the name of a start's mark begins (see the module), its id after
/// it: not a note, whose names are 32 hex digits ([`of`] skips them).
const RUNNING: &str = "start.";
/// How the name of a start's decision begins ([`decide_in`]).
const DECIDED: &str = "decided.";
/// What a decision holds: the start gives its context
/// ([`StartMark::decide`]).
const GIVE: &[u8] = b"give";
/// What a decision holds: the message hook waited for the start no more
/// ([`mark_late`]), and it gives nothing.
const LATE: &[u8] = b"late";

/// The marks of a SessionStart hook of the session running (see the
/// module), removed when it is dropped, whatever they say then: the caller
/// drops it at the hook's end, after its output is written.
pub(crate) struct StartMark {
    dir: PathBuf,
    /// The start's id ([`start_id`]), which its marks' names end with.
    id: String,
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
    /// Its decision could not be made (said on stderr): it gives nothing,
    /// as a late one, but no message stopped waiting for it.
    Failed,
}

impl StartMark {
    /// Decides whether the start gives its context (#700): it makes its
    /// decision, `give`, unless the message hook made it first, `late`
    /// ([`mark_late`]). Whichever makes it first decides, once. One that
    /// cannot be made (said on stderr) gives nothing either
    /// ([`Decided::Failed`]): the message hook still waits for the start,
    /// may yet make its decision and say the start did not come, which is
    /// then so of one that gave nothing.
    pub(crate) fn decide(&self) -> Decided {
        match decide_in(&self.dir, &self.id, GIVE) {
            Ok(true) => Decided::Give,
            Ok(false) => Decided::Late,
            Err(e) => {
                eprintln!(
                    "nomd: this start could not record its decision to give its context, so it \
                     gives none (the next message may say it did not come): {e}"
                );
                Decided::Failed
            }
        }
    }
}

impl Drop for StartMark {
    fn drop(&mut self) {
        // The mark first: a message that still finds it looks again for
        // the decision, and finds it or the mark gone.
        let _ = std::fs::remove_file(self.dir.join(format!("{RUNNING}{}", self.id)));
        let _ = std::fs::remove_file(self.dir.join(format!("{DECIDED}{}", self.id)));
    }
}

/// Makes the decision of start `id` in the session's folder `dir`,
/// holding `what` (see the module), unless one is there: `Ok(true)` when
/// this call made it, `Ok(false)` when another did first. Made new or not
/// at all (`create_new`), so of the start and the message hooks only one
/// makes it. What it holds is for the other message hooks, which take one
/// read before it is written for giving, and look again.
fn decide_in(dir: &Path, id: &str, what: &[u8]) -> std::io::Result<bool> {
    let path = dir.join(format!("{DECIDED}{id}"));
    match std::fs::File::create_new(&path) {
        Ok(mut file) => {
            if let Err(e) = file.write_all(what) {
                eprintln!(
                    "nomd: could not write what a start of this session decided in {}: {e}",
                    path.display()
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// The id of this process's start (see the module): its process id and
/// the time it began, in nanoseconds since the epoch. The time tells
/// apart a later process the system gives the same id, whose decision
/// would otherwise be found made, or be taken for this one's.
fn start_id() -> String {
    let began = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{began}", std::process::id())
}

/// Marks a SessionStart hook of Claude Code session `session` as running
/// (#700), until the mark is dropped. `None` when there is no folder for
/// it, or the mark cannot be made (said on stderr): the message hook then
/// does not wait for this start, which gives its context.
pub(crate) fn start_begins(session: &str) -> Option<StartMark> {
    let dir = session_dir(session)?;
    match begins_in(dir, start_id()) {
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

/// [`start_begins`] in the session's folder `dir`, for start `id`.
fn begins_in(dir: PathBuf, id: String) -> std::io::Result<StartMark> {
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(format!("{RUNNING}{id}")), "")?;
    Ok(StartMark { dir, id })
}

/// The starts of a session running ([`starts`]), by their ids.
#[derive(Debug, Default)]
pub(crate) struct Starts {
    /// Not decided yet.
    pub(crate) running: Vec<String>,
    /// Giving their context: decided so, or their decision being made.
    pub(crate) giving: Vec<String>,
}

impl Starts {
    pub(crate) fn is_empty(&self) -> bool {
        self.running.is_empty() && self.giving.is_empty()
    }
}

/// The SessionStart hooks of Claude Code session `session` running
/// ([`start_begins`]): their marks made less than `fresh` ago, not late. An
/// older mark or decision was left by a hook that Claude Code killed at its
/// time limit, which `fresh` is, and no hook runs past it: it is removed.
/// A mark gone before its time is read is a start that ended: marks are
/// never renamed, only removed at the hook's end.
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
        let (mark, id) = if let Some(id) = name.strip_prefix(RUNNING) {
            (true, id)
        } else if let Some(id) = name.strip_prefix(DECIDED) {
            (false, id)
        } else {
            continue;
        };
        // From the folder's listing where the system keeps it (Windows),
        // without opening the file.
        let Ok(made) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        // A time ahead of the clock is a mark just made.
        let stale = SystemTime::now()
            .duration_since(made)
            .is_ok_and(|age| age >= fresh);
        if stale {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        // A decision is read with its start's mark.
        if !mark {
            continue;
        }
        match std::fs::read(dir.join(format!("{DECIDED}{id}"))) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                found.running.push(id.to_owned());
            }
            Ok(what) if what == LATE => {}
            // `give`, or not written yet, or held a moment by another
            // process: looked at again at the next look.
            _ => found.giving.push(id.to_owned()),
        }
    }
    found
}

/// Marks late start `id` of Claude Code session `session` (#700): the
/// message hook waits for it no longer, and it gives nothing
/// ([`StartMark::decide`]). `Ok(true)` when this call decided it,
/// `Ok(false)` when it was decided before (the start decided to give its
/// context, or another message hook marked it late); `Err` when its
/// decision could not be made: the start may still decide.
pub(crate) fn mark_late(session: &str, id: &str) -> std::io::Result<bool> {
    session_dir(session).map_or(Ok(false), |dir| decide_in(&dir, id, LATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRESH: Duration = Duration::from_secs(30);

    /// #700: of the start and the message hooks, the one that makes the
    /// start's decision first decides, once: a start that decided to give
    /// is not marked late, and one marked late gives nothing. A start's
    /// mark stays where it is while it runs, whatever was decided (review
    /// of 0ec07c7: a message that listed it never finds it moved). Starts
    /// that overlap have marks of their own: one that ends leaves the
    /// other's.
    #[test]
    fn the_first_decision_of_a_start_stands() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let giving = begins_in(session.clone(), "1".to_owned()).unwrap();
        let late = begins_in(session.clone(), "2".to_owned()).unwrap();
        let found = starts_in(&session, FRESH);
        let mut running = found.running.clone();
        running.sort();
        assert_eq!(running, ["1", "2"]);
        assert!(found.giving.is_empty());

        assert_eq!(giving.decide(), Decided::Give);
        assert!(!decide_in(&session, "1", LATE).unwrap(), "it decided first");
        assert!(decide_in(&session, "2", LATE).unwrap());
        assert!(
            !decide_in(&session, "2", LATE).unwrap(),
            "another message finds it decided"
        );
        assert_eq!(late.decide(), Decided::Late);
        let found = starts_in(&session, FRESH);
        assert!(found.running.is_empty(), "{found:?}");
        assert_eq!(found.giving, ["1"], "one marked late is waited for no more");
        for name in ["start.1", "start.2"] {
            assert!(session.join(name).exists(), "{name} stays");
        }

        drop(giving);
        let left = |dir: &Path| {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        assert_eq!(left(&session), ["decided.2", "start.2"], "the other's stay");
        drop(late);
        assert!(left(&session).is_empty());
    }

    /// #700: a decision not written yet (its file just made) is taken for
    /// giving, and looked at again; one whose start's mark is gone is no
    /// start (the start ended, or a message decided as it ended).
    #[test]
    fn a_decision_being_made_is_giving_and_one_without_its_start_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let mark = begins_in(session.clone(), "1".to_owned()).unwrap();
        std::fs::write(session.join("decided.1"), "").unwrap();
        let found = starts_in(&session, FRESH);
        assert!(found.running.is_empty(), "{found:?}");
        assert_eq!(found.giving, ["1"]);
        std::fs::write(session.join("decided.9"), LATE).unwrap();
        drop(mark);
        assert!(starts_in(&session, FRESH).is_empty());
    }

    /// #700: each start has an id of its own, and a later process with the
    /// same process id does not find a decision made.
    #[test]
    fn a_starts_id_is_its_own() {
        let a = start_id();
        std::thread::sleep(Duration::from_millis(2));
        let b = start_id();
        assert_ne!(a, b);
        assert!(a.starts_with(&format!("{}-", std::process::id())), "{a}");
    }

    /// #700: a start's mark held open by another process (without sharing
    /// its deletion, as a scanner may on Windows) keeps no one from
    /// deciding: nothing renames it. A decision held so that it cannot be
    /// read is taken for giving, until it can.
    #[cfg(windows)]
    #[test]
    fn a_start_whose_files_are_held_open_still_decides() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let late = begins_in(session.clone(), "1".to_owned()).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(session.join("start.1"))
            .unwrap();
        assert!(decide_in(&session, "1", LATE).unwrap());
        assert_eq!(late.decide(), Decided::Late);
        assert!(starts_in(&session, FRESH).is_empty());
        drop(held);
        drop(late);
        assert_eq!(std::fs::read_dir(&session).unwrap().count(), 0);

        let giving = begins_in(session.clone(), "2".to_owned()).unwrap();
        assert_eq!(giving.decide(), Decided::Give);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(session.join("decided.2"))
            .unwrap();
        assert_eq!(starts_in(&session, FRESH).giving, ["2"]);
        drop(held);
        assert_eq!(starts_in(&session, FRESH).giving, ["2"]);
    }

    /// #700: a mark and a decision older than the hooks' time limit were
    /// left by a start Claude Code killed at it: it is not running, and
    /// they go.
    #[test]
    fn a_stale_starts_marks_are_not_running_and_go() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("73");
        let mark = begins_in(session.clone(), "1".to_owned()).unwrap();
        assert_eq!(mark.decide(), Decided::Give);
        std::mem::forget(mark);
        for name in ["start.1", "decided.1"] {
            let file = std::fs::File::options()
                .write(true)
                .open(session.join(name))
                .unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(60))
                .unwrap();
        }
        assert!(starts_in(&session, FRESH).is_empty());
        assert_eq!(std::fs::read_dir(&session).unwrap().count(), 0);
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

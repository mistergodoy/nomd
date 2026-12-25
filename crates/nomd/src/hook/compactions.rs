//! The compactions of a session, marked next to its databases (#449) until a
//! process of it takes them and opens the new context epoch.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use nomd_core::Store;

use super::place::{candidates, real_path};

/// Where compactions wait to open their context window (#449): next to
/// the database, as `files/` and `backups/`, in a folder of each database
/// file ([`marks_dir`]).
pub(super) const COMPACTIONS_DIR: &str = "compactions";

/// The folder of the compaction marks of the database at `db`:
/// `compactions/<its file name>` beside it, so that two databases in one
/// folder never take each other's (the name is one the folder already
/// holds). By its own path ([`real_path`]): a hook given a link to the
/// database marks where the server given the database takes.
pub(super) fn marks_dir(db: &Path) -> Option<PathBuf> {
    let db = real_path(db);
    Some(db.parent()?.join(COMPACTIONS_DIR).join(db.file_name()?))
}

/// A compaction waiting in [`marks_dir`] to open its context window: an
/// empty file named `<session>.<token>`, the Claude Code session's id in
/// hex ([`session_hex`]) and the compaction's own token
/// ([`compaction_token`]).
struct Mark {
    path: PathBuf,
    /// The Claude Code session's id.
    session: String,
    token: String,
}

/// The id of Claude Code session `session` in a mark's name (and in the
/// folder of the databases it worked in, `session_dbs`): trimmed, as the
/// database keeps it, in hex, so that any id makes a file name and no two
/// ids the same.
pub(crate) fn session_hex(session: &str) -> String {
    session.trim().bytes().map(|b| format!("{b:02x}")).collect()
}

/// The session id [`session_hex`] made `hex` from, if it made it: lower
/// case digits, two a byte, of UTF-8.
fn session_of_hex(hex: &str) -> Option<String> {
    let digit = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.bytes().all(digit) {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// A token no other compaction has: 32 hex digits, the process and the
/// time hashed with keys drawn at random.
fn compaction_token() -> String {
    use std::hash::{BuildHasher, RandomState};
    let seed = (std::process::id(), std::time::SystemTime::now());
    let a = RandomState::new().hash_one(seed);
    let b = RandomState::new().hash_one(seed);
    format!("{a:016x}{b:016x}")
}

/// Marks the compaction `token` of Claude Code session `session` (#449)
/// next to the database at `db`, which holds the context epoch: the
/// SessionStart hook after a compaction makes the mark before it opens
/// any database ([`candidates`]), so that if it fails there (a database
/// busy past its timeout, an error opening it, the hook stopped at its
/// time limit), the next hook of the session that opens the database takes
/// the compaction ([`take_compactions`]). A file made new, under a name no
/// other compaction has: one already there is this one's. A mark that
/// cannot be made is said on stderr; the hook still takes its compaction
/// itself if it gets that far.
pub(super) fn mark_compaction(db: &Path, session: &str, token: &str) {
    let Some(dir) = marks_dir(db) else {
        return;
    };
    let mark = dir.join(format!("{}.{token}", session_hex(session)));
    let made = std::fs::create_dir_all(&dir).and_then(|()| {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&mark)
        {
            // This compaction's, made before.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            made => made.map(drop),
        }
    });
    if let Err(e) = made {
        eprintln!(
            "nomd: could not mark the compaction in {}: {e}",
            mark.display()
        );
    }
}

/// Marks a compaction of session `session`, whose hook runs in `cwd`, before
/// anything can fail or wait on a database, finding the session's one included
/// ([`locate`](super::place::locate) opens each database it asks about the
/// session): next to every one the hook may work in, found without SQLite or
/// git ([`candidates`], `db` the one given), and every one the session worked
/// in, wherever it is now (`session_dbs`: that of a nested repository it left,
/// where its MCP server stays). If the hook goes no further, the next process of
/// the session that opens the database opens the context window this one did not
/// (#449). The compaction's token, and the databases it is marked at.
pub(super) fn mark_compactions(
    cwd: &Path,
    db: Option<&Path>,
    session: &str,
) -> (String, Vec<PathBuf>) {
    let token = compaction_token();
    let mut marked = candidates(cwd, db);
    for worked in crate::session_dbs::of(session) {
        if !marked.contains(&worked) {
            marked.push(worked);
        }
    }
    for db in &marked {
        mark_compaction(db, session, &token);
    }
    (token, marked)
}

/// The compactions waiting next to the database at `db` ([`Mark`]): those
/// of Claude Code session `session`, or with `None` of every session. No
/// folder, none: the common case, one call to the system; the folder holds
/// only the marks not taken yet, normally none. A folder, or an entry of
/// it, that cannot be read fails (#449): a mark of the session may be
/// there, and whoever went on would go by the context window its
/// conversation may have lost. An entry whose type cannot be told is taken
/// as a mark; what is not one (another name, not a file) is left alone.
fn waiting_marks(db: &Path, session: Option<&str>) -> Result<Vec<Mark>> {
    let Some(dir) = marks_dir(db) else {
        return Ok(Vec::new());
    };
    let unreadable = |e: std::io::Error| {
        anyhow!(
            "could not read the compactions waiting in {} ({e}): a compaction may be waiting \
             there, so nomd cannot tell whether the conversation lost what it was given, and \
             does not go on as if it had not; make the folder readable",
            dir.display()
        )
    };
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        // No folder, or something that is no folder on the way to it:
        // nothing below it.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(e) => return Err(unreadable(e)),
    };
    let only = session.map(session_hex);
    let mut marks = Vec::new();
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
        let name = entry.file_name();
        let Some((hex, token)) = name.to_str().and_then(|n| n.split_once('.')) else {
            continue;
        };
        if token.is_empty() || only.as_deref().is_some_and(|o| o != hex) {
            continue;
        }
        match entry.file_type() {
            Ok(t) if !t.is_file() => continue,
            // Taken, and removed, since the folder was read.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            _ => {}
        }
        let Some(session) = session_of_hex(hex) else {
            continue;
        };
        marks.push(Mark {
            path: entry.path(),
            session,
            token: token.to_owned(),
        });
    }
    Ok(marks)
}

/// Takes the compactions waiting next to the database at `db` (#449,
/// [`waiting_marks`]): those of Claude Code session `session` before
/// anything works in its conversation (every hook that opens the
/// database, the MCP server at each call, the nomd its agent runs), of
/// every session at the start of one ([`maintenance`](super::notes::maintenance)). Each opens its
/// session's new context window once, recorded in the database with the
/// window ([`Store::take_compaction`]), however many processes take it;
/// only then does its mark go, which is cleanup: a process that finds no
/// mark finds the window open, and a mark left behind (the process died
/// before removing it, or could not) opens nothing again. A compaction of
/// a session the database does not know goes with nothing to open: the
/// session was unknown when it was marked, so nothing had been given to
/// its conversation here. Marks that cannot be read, or taken, fail: the
/// caller does not go on by a window the conversation may have lost.
///
/// With a session, the database is first noted as one it works in
/// (`session_dbs::note`), before anything is read or given from it: the
/// start after a later compaction marks it there too, wherever the session
/// is then.
pub(crate) fn take_compactions(db: &Path, store: &mut Store, session: Option<&str>) -> Result<()> {
    if let Some(session) = session {
        crate::session_dbs::note(session, db);
    }
    for mark in waiting_marks(db, session)? {
        store.take_compaction(&mark.session, &mark.token)?;
        match std::fs::remove_file(&mark.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!(
                "nomd: could not remove the mark of a compaction already taken, {}: {e}",
                mark.path.display()
            ),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #449: a mark's name gives back the session it was made for, the id
    /// trimmed as the database keeps it; what [`session_hex`] did not make
    /// is no session.
    #[test]
    fn a_compaction_mark_names_its_session() {
        for id in ["s", "3f2c9a1e-0b7d-4c55-9e0a-2d5f6c7b8a90", "sessão/1 . x"] {
            assert_eq!(session_of_hex(&session_hex(id)).as_deref(), Some(id));
        }
        assert_eq!(session_hex(" s\n"), session_hex("s"));
        assert_eq!(session_hex("s"), "73");
        for hex in ["", "7", "7g", "+7", "7A", "ff"] {
            assert_eq!(session_of_hex(hex), None, "{hex}");
        }
        let (a, b) = (compaction_token(), compaction_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
        assert!(!a.contains('.'));
    }
}

//! The MCP servers that work in each session one of them opened under the
//! id a tool call's `_meta` named (#644): the session's owners, which end
//! it, the last of them to stop. Kept outside the database, next to it, as
//! the compactions are (#449): `owners/<the database's file name>/<the
//! session's id>/<the server's process id>`, an empty file per server,
//! which the server holds locked (`File::try_lock`) for as long as it
//! works in the session. The system lets go of a process's locks when it
//! ends, however it ends: a file no process holds is a server that stopped
//! without giving up (killed, crashed).
//!
//! A server becomes an owner of a session when it opens it or reopens it,
//! and when it joins it open, opened by another server: the conversation
//! resumed in a new process while the one that opened it runs, or after it
//! died. When it stops it gives up, and ends the session only if no other
//! owner is left, a file still held; the files of the dead it removes. So
//! the server that opened a session does not end it, nor release its
//! claims, while another works in it, and the last one ends it, also after
//! the one that opened it died.
//!
//! Becoming an owner and giving up, with the end that follows, are done
//! under the lock of the database's folder of owners (`lock` in it), and a
//! server reads the session it comes to under that lock before it notes
//! itself (review of 0b253b4): one that gives up and finds no other owner
//! ends the session before that read, which finds it ended and reopens it,
//! or after the note, and then finds an owner and does not end it; never
//! in between. A process id is the name: a live server's is its
//! own, and the file of a dead one with the same id, which no one holds,
//! is taken over.
//!
//! The folder goes by the database's own path, links followed
//! (`hook::real_path`): servers given two paths to one database keep one list.
//! A server that cannot note itself does not work in the session: its call is
//! refused (`mcp/session.rs`, `State::enter`).

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// The folder next to the database where the owners are kept, as
/// `compactions/` (`hook/compactions.rs`).
const OWNERS_DIR: &str = "owners";

/// The file of the lock of a database's folder of owners.
const LOCK: &str = "lock";

/// The owners of the sessions of one database.
pub(crate) struct Owners {
    /// `owners/<the database's file name>` beside it: two databases in one
    /// folder keep theirs apart.
    dir: PathBuf,
}

/// The lock of the folder of owners, held while a server becomes an owner,
/// or gives up and ends the session; let go when dropped.
pub(crate) struct Held {
    _file: File,
}

/// A server's ownership of a session: its file, held locked until given up
/// or the process ends.
pub(crate) struct Owner {
    path: PathBuf,
    file: File,
}

impl Owners {
    /// The owners of the sessions of the database at `db` (a relative
    /// path is the process's folder's), by the database's own path
    /// (`hook::beside`): two servers given two paths to one database
    /// (`--db` a link to it) keep one list, not one each, where the one
    /// would end the session under the other.
    pub(crate) fn of(db: &Path) -> Option<Self> {
        let dir = crate::hook::beside(db, OWNERS_DIR)?;
        Some(Self { dir })
    }

    /// The folder where they are kept.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Takes the lock of the folder, waiting for whoever holds it: another
    /// server becoming an owner or giving up, a matter of milliseconds.
    pub(crate) fn lock(&self) -> io::Result<Held> {
        std::fs::create_dir_all(&self.dir)?;
        let file = open(&self.dir.join(LOCK), true)?;
        file.lock()?;
        Ok(Held { _file: file })
    }

    /// Makes this process an owner of session `session`, with the folder's
    /// lock `_held`.
    pub(crate) fn take(&self, _held: &Held, session: i64) -> io::Result<Owner> {
        let dir = self.dir.join(session.to_string());
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(std::process::id().to_string());
        let file = open(&path, true)?;
        match file.try_lock() {
            Ok(()) => Ok(Owner { path, file }),
            // Only this process could hold it, and it holds one per session.
            Err(TryLockError::WouldBlock) => Err(io::Error::other(format!(
                "{} is already held",
                path.display()
            ))),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Gives up `owner` and says whether session `session` has another one
    /// left, with the folder's lock `held`, which the caller keeps while it
    /// ends the session.
    pub(crate) fn give_up(&self, held: &Held, session: i64, owner: Owner) -> io::Result<bool> {
        let Owner { path, file } = owner;
        // Its lock goes with the file.
        drop(file);
        remove(&path)?;
        self.owned(held, session)
    }

    /// Whether session `session` has an owner, with the folder's lock `_held`:
    /// the files no process holds are removed, and the session's folder with
    /// the last.
    pub(crate) fn owned(&self, _held: &Held, session: i64) -> io::Result<bool> {
        let dir = self.dir.join(session.to_string());
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let mut others = false;
        for entry in entries {
            let path = entry?.path();
            let file = match open(&path, false) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            match file.try_lock() {
                // No process holds it: its server stopped without giving up.
                Ok(()) => {
                    drop(file);
                    remove(&path)?;
                }
                Err(TryLockError::WouldBlock) => others = true,
                Err(TryLockError::Error(e)) => return Err(e),
            }
        }
        if !others {
            // Emptied; one that another process fills meanwhile stays.
            let _ = std::fs::remove_dir(&dir);
        }
        Ok(others)
    }
}

/// The file at `path`, for reading and writing (a lock asks for either on
/// Windows), made when `create`.
fn open(path: &Path, create: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
}

/// Removes the file at `path`; one already gone is no error.
fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #644: an owner whose file is held is another owner; one whose file
    /// no one holds (its process ended without giving up) is not, and its
    /// file goes. The last to give up finds no one, and the session's folder
    /// goes with it.
    #[test]
    fn only_a_held_file_is_another_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let owners = Owners::of(&tmp.path().join("state.db")).unwrap();
        let held = owners.lock().unwrap();
        let mine = owners.take(&held, 7).unwrap();
        let dir = owners.dir.join("7");
        // Another live server: a file held through another handle.
        let live = open(&dir.join("live"), true).unwrap();
        live.try_lock().unwrap();
        // A dead one: a file no one holds.
        drop(open(&dir.join("dead"), true).unwrap());
        assert!(owners.give_up(&held, 7, mine).unwrap());
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["live"]);
        drop(live);
        assert!(!owners.owned(&held, 7).unwrap());
        assert!(!dir.exists());
        // A session no server noted has none.
        assert!(!owners.owned(&held, 8).unwrap());
    }
}

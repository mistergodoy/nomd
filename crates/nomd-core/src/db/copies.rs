//! The backups of a database, in `backups/` beside it: the daily one, the ones
//! asked for, and the one before a migration.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;

use super::file;
use crate::{Error, Result};

/// Backups live next to the database, in `backups/`.
pub const BACKUP_DIR: &str = "backups";
/// What the names of the daily copies start with, and of the ones asked for.
const DAILY: &str = "daily";
const MANUAL: &str = "manual";
const DAILY_KEEP: usize = 7;
pub(super) const PRE_MIGRATION_KEEP: usize = 3;

/// Directory of the backups of `conn`'s database (`None` in memory).
pub fn backup_dir(conn: &Connection) -> Option<PathBuf> {
    Some(file(conn)?.with_file_name(BACKUP_DIR))
}

/// What the name of a copy being written ends with, after the name it will
/// have: [`backups`] and `nomd backup --list` pass over it.
const UNFINISHED: &str = "tmp";
/// How long since its last write an unfinished copy is left by a process
/// that died, not being written by another. The same for its journal.
const UNFINISHED_AGE: Duration = Duration::from_secs(60 * 60);

/// Consistent copy with `VACUUM INTO` (never a file copy: the WAL may hold
/// committed pages), named `<prefix>-<UTC time>.db`. Keeps the `keep`
/// newest backups with that prefix. Returns the new file.
///
/// It has that name only once whole (#298): it is written as
/// `<name>.db.tmp`, so a copy a dead process left halfway is not taken for
/// the day's backup, nor for one of the `keep`.
pub(super) fn backup(conn: &Connection, prefix: &str, keep: usize) -> Result<PathBuf> {
    let dir =
        backup_dir(conn).ok_or_else(|| Error::invalid("an in-memory database has no backups"))?;
    std::fs::create_dir_all(&dir)?;
    remove_unfinished(&dir);
    let stamp: String =
        conn.query_row("SELECT strftime('%Y%m%d-%H%M%S','now')", [], |r| r.get(0))?;
    let (file, unfinished) = reserve(&dir, &format!("{prefix}-{stamp}"))?;
    if let Err(e) = write_copy(conn, &unfinished, &file) {
        let _ = std::fs::remove_file(&unfinished);
        return Err(e);
    }
    rotate(&dir, prefix, keep)?;
    Ok(file)
}

/// A free name for a copy, `<stem>.db` or `<stem>-<n>.db`, and the empty
/// file it is written in. Creating that file is what takes the name: of
/// two processes, one does; and as the copy leaves it only by becoming
/// `<name>.db`, whoever creates it next sees that one.
///
/// The counter goes on from the highest there is: a lower name the
/// rotation freed would make the new copy the oldest of its second, the
/// first the rotation takes (#765).
fn reserve(dir: &Path, stem: &str) -> Result<(PathBuf, PathBuf)> {
    let mut n = last_counter(dir, stem)? + 1;
    loop {
        let name = match n {
            1 => format!("{stem}.db"),
            n => format!("{stem}-{n}.db"),
        };
        let file = dir.join(&name);
        let unfinished = dir.join(format!("{name}.{UNFINISHED}"));
        match std::fs::File::create_new(&unfinished) {
            Ok(_) if !file.exists() => return Ok((file, unfinished)),
            Ok(_) => std::fs::remove_file(&unfinished)?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        n += 1;
    }
}

/// The highest counter among the copies named `stem`, whole or being
/// written (1 for the name without one, 0 with no copy).
fn last_counter(dir: &Path, stem: &str) -> Result<u64> {
    let mut last = 0;
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        let counter = name
            .to_str()
            .and_then(|n| n.strip_prefix(stem))
            .and_then(|rest| rest.split_once(".db"))
            .and_then(|(counter, _)| match counter {
                "" => Some(1),
                n => n.strip_prefix('-')?.parse().ok(),
            });
        last = last.max(counter.unwrap_or(0));
    }
    Ok(last)
}

/// Copies the database into `unfinished` (empty, which `VACUUM INTO`
/// takes), and names it `file` once it is on the disk.
fn write_copy(conn: &Connection, unfinished: &Path, file: &Path) -> Result<()> {
    let target = unfinished
        .to_str()
        .ok_or_else(|| Error::invalid("backup path is not valid UTF-8"))?;
    conn.execute("VACUUM INTO ?1", [target])?;
    // To write: Windows flushes no file open only to read.
    std::fs::OpenOptions::new()
        .write(true)
        .open(unfinished)?
        .sync_all()?;
    std::fs::rename(unfinished, file)?;
    Ok(())
}

/// Removes the copies processes that died left halfway
/// ([`UNFINISHED_AGE`]), and the rollback journal SQLite keeps beside one
/// while `VACUUM INTO` writes it (#754). One that cannot be removed does
/// not keep a new copy from being made: the next backup tries again.
fn remove_unfinished(dir: &Path) {
    let copy = format!(".db.{UNFINISHED}");
    let journal = format!("{copy}-journal");
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.ends_with(&copy) || n.ends_with(&journal));
        let left = || {
            let written = entry.metadata().and_then(|m| m.modified()).ok()?;
            Some(written.elapsed().ok()? > UNFINISHED_AGE)
        };
        if ours && left() == Some(true) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Backups with `prefix`, newest first.
pub fn backups(dir: &Path, prefix: &str) -> Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let start = format!("{prefix}-");
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().is_some_and(|e| e == "db")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&start))
        })
        .collect();
    // By time stamp, then by the counter of backups in the same second.
    // Not as text: `x-2.db` sorts before `x.db` ('-' < '.'), and `x-10`
    // before `x-2`.
    files.sort_by_cached_key(|p| backup_order(p, &start));
    files.reverse();
    Ok(files)
}

/// Sort key of a backup file: its time stamp and its counter (1 without).
fn backup_order(path: &Path, start: &str) -> (String, u64) {
    let rest = path
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(start))
        .unwrap_or_default();
    // `<date>-<time>` or `<date>-<time>-<n>`.
    match rest.rsplit_once('-') {
        Some((stamp, n)) if stamp.contains('-') => (stamp.to_owned(), n.parse().unwrap_or(0)),
        _ => (rest.to_owned(), 1),
    }
}

fn rotate(dir: &Path, prefix: &str, keep: usize) -> Result<()> {
    for old in backups(dir, prefix)?.into_iter().skip(keep.max(1)) {
        match std::fs::remove_file(old) {
            // Another process's rotation took it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            done => done?,
        }
    }
    Ok(())
}

/// Takes a backup asked for (`nomd backup`), keeping the `keep` newest of
/// them. Returns the new file.
pub fn manual_backup(conn: &Connection, keep: usize) -> Result<PathBuf> {
    backup(conn, MANUAL, keep)
}

/// Takes the daily backup if the newest one is older than a day (or there
/// is none). Returns the new file, if one was made.
pub fn daily_backup(conn: &Connection) -> Result<Option<PathBuf>> {
    if !daily_backup_due(conn)? {
        return Ok(None);
    }
    backup(conn, DAILY, DAILY_KEEP).map(Some)
}

/// Whether [`daily_backup`] would take one. Never in memory.
pub(crate) fn daily_backup_due(conn: &Connection) -> Result<bool> {
    Ok(backup_dir(conn).is_some() && !within_a_day(conn, DAILY)?)
}

/// Whether a backup, the daily one or one asked for (`nomd backup`), was
/// made in the last day.
pub(crate) fn backed_up_today(conn: &Connection) -> Result<bool> {
    Ok(within_a_day(conn, DAILY)? || within_a_day(conn, MANUAL)?)
}

/// Whether the newest backup with `prefix` is less than a day old.
fn within_a_day(conn: &Connection, prefix: &str) -> Result<bool> {
    let Some(dir) = backup_dir(conn) else {
        return Ok(false);
    };
    let cutoff: String = conn.query_row(
        "SELECT ?1 || '-' || strftime('%Y%m%d-%H%M%S','now','-1 day')",
        [prefix],
        |r| r.get(0),
    )?;
    Ok(backups(&dir, prefix)?
        .first()
        .and_then(|p| p.file_stem()?.to_str())
        .is_some_and(|stem| stem > cutoff.as_str()))
}

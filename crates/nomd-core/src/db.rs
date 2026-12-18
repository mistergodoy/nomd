//! Opening the database and applying migrations.
//!
//! The schema version is SQLite's `user_version`; [`open`] brings it up to
//! [`schema_version`], one transaction per migration, after a backup. A
//! migrated database is closed to older binaries ([`Error::SchemaTooNew`]):
//! the installed nomd that the hooks and the MCP server run stops opening
//! it. So the binary guards what this module leaves open (#165):
//!
//! - a development build (debug, or run from a cargo `target/` directory)
//!   does not migrate the database it found by itself, only one given with
//!   `--db`/`NOMD_DB` or with `NOMD_ALLOW_MIGRATE=1` ([`pending_migration`]
//!   tells it, without opening the database for writing);
//! - the hooks, on a database newer than them, warn and let the message
//!   through instead of blocking the conversation;
//! - a long-running MCP server checks the version before every call
//!   ([`check_version`]): a newer binary may have migrated the database
//!   under it, and it must not write into a schema it does not know.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::{Error, Result};

/// Migrations in order. Index `i` brings the schema to `user_version = i + 1`.
/// Never edit a released migration: append a new one.
pub const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_context.sql"),
    include_str!("../migrations/0003_branches.sql"),
    include_str!("../migrations/0004_context_reset.sql"),
    include_str!("../migrations/0005_injection_signals.sql"),
    include_str!("../migrations/0006_topics.sql"),
    include_str!("../migrations/0007_brief_handoffs.sql"),
    include_str!("../migrations/0008_session_draft.sql"),
    include_str!("../migrations/0009_handoff_commit.sql"),
    include_str!("../migrations/0010_image_refs.sql"),
    include_str!("../migrations/0011_todo_view.sql"),
    include_str!("../migrations/0012_injection_via.sql"),
    include_str!("../migrations/0013_injection_text.sql"),
    include_str!("../migrations/0014_injection_pieces.sql"),
    include_str!("../migrations/0015_event_marks.sql"),
    include_str!("../migrations/0016_md_categories.sql"),
    include_str!("../migrations/0017_agents.sql"),
    include_str!("../migrations/0018_triggers_resolution.sql"),
    include_str!("../migrations/0019_tool_calls.sql"),
    include_str!("../migrations/0020_commit_worktree.sql"),
    include_str!("../migrations/0021_turn_open.sql"),
    include_str!("../migrations/0022_branch_commit.sql"),
    include_str!("../migrations/0023_call_dir.sql"),
    include_str!("../migrations/0024_calls.sql"),
    include_str!("../migrations/0025_work_blocks.sql"),
    include_str!("../migrations/0026_handoff_files.sql"),
    include_str!("../migrations/0027_review_owner.sql"),
    include_str!("../migrations/0028_md_worktree.sql"),
    include_str!("../migrations/0029_compactions.sql"),
];

/// The versions whose migration rebuilds a table other tables refer to by
/// foreign key (#555): 26, whose step rebuilds items to put two statuses in
/// its CHECK (#591). SQLite drops such a table only with foreign keys off
/// (the drop deletes its rows first, and every row that refers to one
/// breaks), and the pragma does nothing inside a transaction: the step
/// runs with them off and checks them before its commit, as SQLite's
/// procedure for changing a table asks.
const REBUILDS: &[i64] = &[26];

/// Schema version this binary writes.
pub fn schema_version() -> i64 {
    MIGRATIONS.len() as i64
}

/// Opens (creating if needed) the database file, brings its schema up to
/// date and reindexes the search columns if the normalization changed.
/// A database that already has data is backed up before a migration
/// changes it (`backups/pre-v<N>-<time>.db`, see [`migrate`]).
pub fn open(path: &Path) -> Result<Connection> {
    prepare(Connection::open(path)?)
}

/// Opens an existing database read-only (`SQLITE_OPEN_READ_ONLY`): no
/// migration, no reindex, and any write fails in SQLite itself. Refuses a
/// schema or search normalization this binary does not write: migrating
/// or reindexing is a write, left to a regular command.
pub fn open_read_only(path: &Path) -> Result<Connection> {
    use rusqlite::OpenFlags;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    let found = user_version(&conn)?;
    let supported = schema_version();
    if found > supported {
        return Err(Error::SchemaTooNew { found, supported });
    }
    if found < supported {
        return Err(Error::invalid(format!(
            "database schema version {found} is older than this nomd ({supported}); \
             run any other nomd command (`nomd verify`) once to migrate it"
        )));
    }
    if !crate::search::index_current(&conn)? {
        return Err(Error::invalid(
            "the search index was built by another nomd version; run `nomd reindex` once",
        ));
    }
    Ok(conn)
}

/// In-memory database with the full schema, for tests.
pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

fn prepare(mut conn: Connection) -> Result<Connection> {
    configure(&conn)?;
    migrate(&mut conn)?;
    crate::search::ensure_index(&mut conn)?;
    Ok(conn)
}

/// How long a connection waits for a lock another one holds before SQLite
/// answers "database is locked" (`SQLITE_BUSY`).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

fn configure(conn: &Connection) -> Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    wal(conn)?;
    // Per connection: SQLite ships with foreign keys off.
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(())
}

/// Puts the database in WAL mode, trying again while another connection
/// holds its write lock, up to [`BUSY_TIMEOUT`] (#476).
///
/// On a database not yet in WAL (a new file) the pragma is a write that
/// starts as a read: it reads the header, then takes the write lock to
/// change it. A lock asked for while already reading does not go through
/// the busy handler: SQLite answers `SQLITE_BUSY` at once, since waiting
/// could deadlock with a writer that waits for the readers to leave. Two
/// connections creating the same database together met there nearly
/// every time, and one of them failed at once with "database is locked",
/// whatever the busy timeout. The other one's change takes a moment;
/// after it the header says WAL, and the pragma only reads.
fn wal(conn: &Connection) -> Result<()> {
    let started = std::time::Instant::now();
    let mut pause = Duration::from_millis(1);
    loop {
        // Returns the resulting mode ("memory" for in-memory databases).
        match conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0)) {
            Ok(_) => return Ok(()),
            Err(e) if busy(&e) && started.elapsed() < BUSY_TIMEOUT => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Whether `e` is SQLite's `SQLITE_BUSY` ("database is locked"), any of
/// its extended codes.
fn busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
}

pub fn user_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

/// The schema version of the database at `path` if opening it would
/// migrate it (it has data and is older than this binary), read without
/// opening it for writing. `None`: nothing would be migrated (current, new
/// or newer: [`open`] refuses a newer one itself).
pub fn pending_migration(path: &Path) -> Result<Option<i64>> {
    use rusqlite::OpenFlags;
    if !path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    let found = user_version(&conn)?;
    Ok((found > 0 && found < schema_version()).then_some(found))
}

/// Whether the database at `path` has the session Claude Code knows as
/// `external_id`, read without opening it for writing (no migration):
/// which of the databases on the way up a hook's session belongs to
/// (#261). `false` only as the database's answer: it has no such session,
/// or no schema yet (a file nomd never opened: version 0 and no `sessions`
/// table). One that cannot be opened or read, busy past the timeout
/// included, is an error (#455): it may have the session, and whoever asks
/// must not take another database for the session's. One whose version is
/// 0 with the table there (zeroed by hand, or by a tool) is asked like any
/// other: the version alone does not say the session is not there.
pub fn knows_session(path: &Path, external_id: &str) -> Result<bool> {
    use rusqlite::OpenFlags;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    if user_version(&conn)? == 0 && !has_table(&conn, "sessions")? {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE external_id = ?1)",
        [external_id.trim()],
        |r| r.get(0),
    )?)
}

/// Whether the database of `conn` has a table named `name`.
fn has_table(conn: &Connection, name: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )?)
}

/// Refuses a connection whose database a newer binary migrated after it
/// was opened ([`Error::SchemaTooNew`]).
pub fn check_version(conn: &Connection) -> Result<()> {
    let found = user_version(conn)?;
    let supported = schema_version();
    if found > supported {
        return Err(Error::SchemaTooNew { found, supported });
    }
    Ok(())
}

/// Applies pending migrations, each in its own transaction.
/// Refuses a database written by a newer binary.
///
/// Each step takes the write lock (`BEGIN IMMEDIATE`), reads the version
/// again under it and applies only the migration of that version (#243).
/// Another process may be migrating the same database: the MCP server and
/// the SessionStart hook open it together at the start of a session. With
/// the version read once, before the steps, both applied every migration:
/// the second failed on one that does not run twice (`duplicate column
/// name`), or wrote an older version over the newer schema, and no nomd
/// opened the database again. The first read takes no lock: an
/// up-to-date database, the common case, opens without the write lock.
///
/// Waiting for the lock while another connection migrates lasts as long
/// as the version moves (#476). SQLite's busy handler polls, it does not
/// queue: the other connection takes the lock again right after each of
/// its steps, before the waiting one wakes up to try, so the busy timeout
/// (`BUSY_TIMEOUT`) ran over its whole migration, and a slow one (a
/// debug build on a loaded machine) failed the wait with "database is
/// locked". It gives up only after a timeout in which the version did not
/// move.
///
/// The first step a connection applies backs the database up first
/// (`pre_migration_backup`), under the same lock; not one that was new
/// (version 0) when the connection first read it, which has nothing to
/// keep even if another connection migrated it part of the way since. In each step, what the
/// released SQL of that migration does not handle comes before it, in the
/// same transaction (`before_migration`).
///
/// A step that rebuilds a table (`REBUILDS`) runs with foreign keys off,
/// set before its transaction, and `foreign_key_check` must find nothing
/// before it commits. The version read before the lock decides it; if the
/// one under the lock needs the other setting (another process migrated
/// meanwhile), the step lets go of the lock and starts over. Foreign keys
/// are on again when `migrate` returns, whatever happened.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let out = migrate_steps(conn);
    let on = conn.pragma_update(None, "foreign_keys", true);
    out.and(on.map_err(Error::from))
}

fn migrate_steps(conn: &mut Connection) -> Result<()> {
    let supported = schema_version();
    let mut found = user_version(conn)?;
    // A database still at 0 when this connection looked holds nothing to
    // back up, also when another connection has migrated it part of the
    // way by the time this one gets the lock (#476).
    let mut backed_up = found == 0;
    while found < supported {
        let rebuild = REBUILDS.contains(&found);
        conn.pragma_update(None, "foreign_keys", !rebuild)?;
        // By a shared reference, so that the wait below can read the
        // version on this connection: the `&mut` one of
        // `transaction_with_behavior` would stay borrowed by the attempt.
        // Nothing is open on it, held here by `&mut`.
        let tx = match Transaction::new_unchecked(conn, TransactionBehavior::Immediate) {
            Ok(tx) => tx,
            Err(e) if busy(&e) => {
                // The busy timeout passed waiting for the lock. Another
                // connection migrating takes it again right after each of
                // its steps, before this one wakes up to try: the timeout
                // runs over its whole migration, not one step (#476).
                // While the version moves it is getting on: wait again.
                let now = user_version(conn)?;
                if now == found {
                    return Err(e.into());
                }
                found = now;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        found = user_version(&tx)?;
        if found >= supported {
            // Another connection finished it meanwhile.
            break;
        }
        if REBUILDS.contains(&found) != rebuild {
            // Another connection moved it to a step that needs the other
            // setting of the foreign keys: start the step over.
            drop(tx);
            continue;
        }
        let Some(sql) = usize::try_from(found).ok().map(|i| MIGRATIONS[i]) else {
            return Err(Error::invalid(format!(
                "database schema version {found} is not one nomd writes"
            )));
        };
        if !backed_up {
            pre_migration_backup(&tx, found)?;
            backed_up = true;
        }
        let broken = if rebuild {
            broken_foreign_keys(&tx)?
        } else {
            Vec::new()
        };
        // The message says it is the migration, and which one: a failure
        // here leaves the database at `found`, and every open repeats it.
        before_migration(&tx, found)
            .and_then(|()| Ok(tx.execute_batch(sql)?))
            .and_then(|()| {
                if rebuild {
                    foreign_keys_hold(&tx, &broken)
                } else {
                    Ok(())
                }
            })
            .map_err(|e| {
                Error::invalid(format!(
                    "migrating the database from schema version {found} to {}: {e}",
                    found + 1
                ))
            })?;
        found += 1;
        tx.pragma_update(None, "user_version", found)?;
        tx.commit()?;
    }
    if found > supported {
        return Err(Error::SchemaTooNew { found, supported });
    }
    Ok(())
}

/// The rows that break a foreign key: `table row N -> parent`.
fn broken_foreign_keys(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let broken = stmt
        .query_map([], |r| {
            Ok(format!(
                "{} row {} -> {}",
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?
                    .map_or_else(|| "?".to_owned(), |n| n.to_string()),
                r.get::<_, String>(2)?
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(broken)
}

/// Refuses a rebuild that left rows breaking a foreign key (the first
/// few, by table and row). What broke one before it (`before`) is not its
/// doing, and not a reason to stop every open: verify names it.
fn foreign_keys_hold(conn: &Connection, before: &[String]) -> Result<()> {
    let new: Vec<String> = broken_foreign_keys(conn)?
        .into_iter()
        .filter(|b| !before.contains(b))
        .take(5)
        .collect();
    if new.is_empty() {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "foreign keys broken after rebuilding a table: {}",
            new.join(", ")
        )))
    }
}

/// What the SQL of the migration from version `found` does not handle,
/// done before it in its transaction (#246). A released migration is never
/// edited: a database that already ran it would never run the edit, and its
/// schema would drift from the one the code expects. What it misses is
/// handled here, for the databases that have not run it yet.
fn before_migration(conn: &Connection, found: i64) -> Result<()> {
    if found == 17 {
        conn.execute_batch(BEFORE_0018)?;
    }
    Ok(())
}

/// Before 0018 (#246). 0018 recreates the trigger that refuses to close an
/// item with a task, bug or debt open under it, then discards the decisions
/// and notes outside open and discarded that another item supersedes. Until
/// v17 one could be in progress or blocked, with work open under it, and
/// superseded: discarding it aborted the migration, and every open by a
/// binary with 0018 failed. It cannot close while that work is open, so it
/// still holds: back to open, in the history, as 0018 does with the ones no
/// item supersedes. 0018 then leaves it alone, and the work under it is left
/// as it was.
const BEFORE_0018: &str = "
CREATE TEMP TABLE knowledge_held AS
SELECT i.id, i.status, i.archived
  FROM items i
 WHERE i.kind IN ('decision','note') AND i.status NOT IN ('open','discarded')
   AND EXISTS (SELECT 1 FROM links l WHERE l.dst_id = i.id AND l.kind = 'supersedes')
   AND EXISTS (SELECT 1 FROM items c
                WHERE c.parent_id = i.id AND c.kind IN ('task','bug','debt')
                  AND c.status NOT IN ('done','discarded'));
INSERT INTO events(target_type, target_id, action, field, old_value, new_value)
SELECT 'item', CAST(id AS TEXT), 'update', 'status', status, 'open' FROM knowledge_held;
INSERT INTO events(target_type, target_id, action, field, old_value, new_value)
SELECT 'item', CAST(id AS TEXT), 'update', 'archived', '1', '0'
  FROM knowledge_held WHERE archived = 1;
UPDATE items SET status = 'open', blocked_reason = NULL, closed_at = NULL, archived = 0,
                 claimed_by = NULL, claimed_at = NULL,
                 updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
 WHERE id IN (SELECT id FROM knowledge_held);
DROP TABLE knowledge_held;
";

/// Backs the database up before `conn` migrates it from version `found`
/// (`backups/pre-v<N>-<time>.db`, `N` this binary's version). Runs under
/// the migration's write lock, from a second connection: `VACUUM INTO`
/// does not run inside a transaction, and the lock lets readers through,
/// so the copy is the state the migration starts from, taken once even
/// when two processes migrate together.
///
/// Nothing to copy in memory or in a new database (version 0). Skipped
/// too when the newest `pre-v<N>` copy holds an older schema than the
/// database: a migration from that version stopped midway (a step failed,
/// and every open tries again), and that copy is the one the older binary
/// opens. A copy per failed attempt would push it out of the rotation.
fn pre_migration_backup(conn: &Connection, found: i64) -> Result<()> {
    use rusqlite::OpenFlags;
    let (Some(dir), Some(path)) = (backup_dir(conn), conn.path()) else {
        return Ok(());
    };
    if found == 0 {
        return Ok(());
    }
    let prefix = format!("pre-v{}", schema_version());
    let midway = backups(&dir, &prefix)?
        .first()
        .and_then(|copy| {
            let copy = Connection::open_with_flags(
                copy,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .ok()?;
            user_version(&copy).ok()
        })
        .is_some_and(|copied| copied < found);
    if midway {
        return Ok(());
    }
    let reader = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    reader.busy_timeout(BUSY_TIMEOUT)?;
    backup(&reader, &prefix, PRE_MIGRATION_KEEP)?;
    Ok(())
}

/// Images attached to items live next to the database, in `files/`.
pub const FILES_DIR: &str = "files";

/// Directory of the attached files of `conn`'s database (`None` in memory).
pub fn files_dir(conn: &Connection) -> Option<PathBuf> {
    let path = conn.path().filter(|p| !p.is_empty())?;
    Some(Path::new(path).parent()?.join(FILES_DIR))
}

/// Backups live next to the database, in `backups/`.
pub const BACKUP_DIR: &str = "backups";
pub const DAILY_KEEP: usize = 7;
const PRE_MIGRATION_KEEP: usize = 3;

/// Directory of the backups of `conn`'s database (`None` in memory).
pub fn backup_dir(conn: &Connection) -> Option<PathBuf> {
    let path = conn.path().filter(|p| !p.is_empty())?;
    Some(Path::new(path).parent()?.join(BACKUP_DIR))
}

/// Consistent copy with `VACUUM INTO` (never a file copy: the WAL may hold
/// committed pages), named `<prefix>-<UTC time>.db`. Keeps the `keep`
/// newest backups with that prefix. Returns the new file.
pub fn backup(conn: &Connection, prefix: &str, keep: usize) -> Result<PathBuf> {
    let dir =
        backup_dir(conn).ok_or_else(|| Error::invalid("an in-memory database has no backups"))?;
    std::fs::create_dir_all(&dir)?;
    let stamp: String =
        conn.query_row("SELECT strftime('%Y%m%d-%H%M%S','now')", [], |r| r.get(0))?;
    let mut file = dir.join(format!("{prefix}-{stamp}.db"));
    let mut n = 1;
    while file.exists() {
        n += 1;
        file = dir.join(format!("{prefix}-{stamp}-{n}.db"));
    }
    let target = file
        .to_str()
        .ok_or_else(|| Error::invalid("backup path is not valid UTF-8"))?;
    conn.execute("VACUUM INTO ?1", [target])?;
    rotate(&dir, prefix, keep)?;
    Ok(file)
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
        std::fs::remove_file(old)?;
    }
    Ok(())
}

/// Takes the daily backup if the newest one is older than a day (or there
/// is none). Returns the new file, if one was made.
pub fn daily_backup(conn: &Connection) -> Result<Option<PathBuf>> {
    let Some(dir) = backup_dir(conn) else {
        return Ok(None);
    };
    let cutoff: String = conn.query_row(
        "SELECT 'daily-' || strftime('%Y%m%d-%H%M%S','now','-1 day')",
        [],
        |r| r.get(0),
    )?;
    let newest = backups(&dir, "daily")?.into_iter().next();
    let recent = newest
        .as_ref()
        .and_then(|p| p.file_stem()?.to_str().map(str::to_owned))
        .is_some_and(|stem| stem.as_str() > cutoff.as_str());
    if recent {
        return Ok(None);
    }
    backup(conn, "daily", DAILY_KEEP).map(Some)
}

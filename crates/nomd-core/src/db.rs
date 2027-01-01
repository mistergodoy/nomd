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
//!   under it, and it must not write into a schema it does not know. With the
//!   schema the same, it only tells the conversation that a newer nomd opened
//!   the database ([`crate::Store::newer_nomd`], #909).
//!
//! How an open waits for other connections is in `wait`, the steps of a
//! migration in `migration`, the backups in `copies`. For the other modules,
//! `rows` reads a whole query as a list, and `meta` a value kept by name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Params, Row};

use crate::{Error, Result};

mod copies;
mod migration;
#[cfg(test)]
mod tests;
mod wait;

pub use copies::{BACKUP_DIR, backup_dir, backups, daily_backup, manual_backup};
pub(crate) use copies::{backed_up_today, daily_backup_due};
pub use migration::migrate;
pub(crate) use migration::quoted;
pub(crate) use wait::wait_in_all;

use migration::migrate_with;
use wait::{Patience, each_statement_waits, wait_until, wal};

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
    include_str!("../migrations/0030_session_opener.sql"),
    include_str!("../migrations/0031_review_returns.sql"),
    include_str!("../migrations/0032_rounds.sql"),
    include_str!("../migrations/0033_owner_wait.sql"),
    include_str!("../migrations/0034_round_events.sql"),
    include_str!("../migrations/0035_shell_calls.sql"),
    include_str!("../migrations/0036_return_priority_by.sql"),
    include_str!("../migrations/0037_turn_opened_at.sql"),
    include_str!("../migrations/0038_missed_start.sql"),
    include_str!("../migrations/0039_md_reads.sql"),
    include_str!("../migrations/0040_events_agent_fixed.sql"),
    include_str!("../migrations/0041_replaced_stays_closed.sql"),
    include_str!("../migrations/0042_md_reader.sql"),
    include_str!("../migrations/0043_calls_judge.sql"),
    include_str!("../migrations/0044_shell_calls_ambiguous.sql"),
    include_str!("../migrations/0045_round_kind.sql"),
    include_str!("../migrations/0046_branch_base_commit.sql"),
];

/// Schema version this binary writes.
pub fn schema_version() -> i64 {
    MIGRATIONS.len() as i64
}

/// Opens (creating if needed) the database file, brings its schema up to
/// date and reindexes the search columns if the normalization changed.
/// A database that already has data is backed up before a migration
/// changes it (`backups/pre-v<N>-<time>.db`, see `migrate_with`).
pub fn open(path: &Path) -> Result<Connection> {
    prepare(Connection::open(path)?, Patience::until(None))
}

/// [`open`] that waits for the locks of other connections never past
/// `until` (#476), whatever it waits for: another connection putting a
/// new file in WAL, migrating it (even while its version moves, which
/// [`open`] waits for as long as it does) or reindexing it. Past it, the
/// wait fails with "database is locked". For a hook: Claude Code stops one
/// at its time limit and takes nothing from it, and the message's hook
/// still has the relevance judge to wait for after it opens.
///
/// Only the waits: what this connection does itself, its own migration
/// steps, goes on past it. Once open, the connection waits for each
/// statement as one from [`open`] does (`BUSY_TIMEOUT`): a hook's store
/// opens with [`open_within`] instead, and its statements wait what is
/// left in all ([`crate::Store::open_until`]).
pub fn open_until(path: &Path, until: Instant) -> Result<Connection> {
    prepare(Connection::open(path)?, Patience::until(Some(until)))
}

/// [`open_until`] whose connection keeps the deadline once open: every
/// later wait for another connection's lock, each statement's, ends by
/// `until` too, instead of lasting up to `BUSY_TIMEOUT` each. For a hook the
/// harness kills at a time limit that covers all its work (Codex's
/// SessionEnd, 3 s at most, #649): past `until` a statement that meets a
/// lock fails at once with "database is locked"; one that meets none runs.
pub fn open_within(path: &Path, until: Instant) -> Result<Connection> {
    let mut conn = open_until(path, until)?;
    wait_until(&mut conn, until)?;
    Ok(conn)
}

/// Opens an existing database read-only (`SQLITE_OPEN_READ_ONLY`): no
/// migration, no reindex, and any write fails in SQLite itself. Refuses a
/// schema or search normalization this binary does not write: migrating
/// or reindexing is a write, left to a regular command.
pub fn open_read_only(path: &Path) -> Result<Connection> {
    let conn = reader(path, Patience::until(None))?;
    each_statement_waits(&conn)?;
    let found = user_version(&conn)?;
    not_newer(found)?;
    let supported = schema_version();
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

/// The database at `path`, opened only to read; its waits for the locks of
/// other connections end as `patience` says.
fn reader(path: &Path, patience: Patience) -> Result<Connection> {
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    wait_until(&mut conn, patience.deadline())?;
    Ok(conn)
}

/// In-memory database with the full schema: for tests, and for `nomd eval`,
/// which builds the project it measures in one.
pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?, Patience::until(None))
}

fn prepare(mut conn: Connection, patience: Patience) -> Result<Connection> {
    wal(&mut conn, patience.deadline())?;
    // Per connection: SQLite ships with foreign keys off.
    conn.pragma_update(None, "foreign_keys", true)?;
    migrate_with(&mut conn, patience)?;
    wait_until(&mut conn, patience.deadline())?;
    crate::search::ensure_index(&mut conn)?;
    // Open: from here on each statement waits up to the full timeout.
    each_statement_waits(&conn)?;
    Ok(conn)
}

/// What a unit test does at a step of an open (`step`): when it met another
/// connection's lock, before it decides whether to wait again (the other
/// connection lets go, moves the version, or holds on); or, `"migrated"`, once
/// a step of a migration committed, before the next one takes the lock
/// (another connection moves the database on); or, `"opened"`, once a store
/// opened with a deadline ([`crate::Store::open_within`], and so `open_until`)
/// has the connection, before it reads the base branch (another connection
/// takes the lock); or, `"newest read"`, before
/// [`crate::Store::record_nomd`] writes over the version it read (another
/// connection records its own).
#[cfg(test)]
pub(crate) fn meanwhile(step: &str) {
    let hook = tests::MEANWHILE.with(|m| m.borrow_mut().take());
    if let Some(mut hook) = hook {
        hook(step);
        tests::MEANWHILE.with(|m| *m.borrow_mut() = Some(hook));
    }
}

#[cfg(not(test))]
pub(crate) fn meanwhile(_: &str) {}

pub fn user_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

/// The schema version of the database at `path` if opening it would
/// migrate it (it has data and is older than this binary), read without
/// opening it for writing. `None`: nothing would be migrated (current, new
/// or newer: [`open`] refuses a newer one itself). The wait for the locks of
/// other connections never goes past `until` ([`open_until`]): the guard of
/// a development build in a hook, before it opens the database (#476).
pub fn pending_migration(path: &Path, until: Option<Instant>) -> Result<Option<i64>> {
    if !path.is_file() {
        return Ok(None);
    }
    let found = user_version(&reader(path, Patience::until(until))?)?;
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
/// other: the version alone does not say the session is not there. The wait
/// for the locks of other connections never goes past `until`
/// ([`open_until`]): a hook's search for its database.
pub fn knows_session(path: &Path, external_id: &str, until: Option<Instant>) -> Result<bool> {
    let conn = reader(path, Patience::until(until))?;
    // One read: the lock its first statement waits for keeps the others
    // from waiting again.
    let read = conn.unchecked_transaction()?;
    if user_version(&read)? == 0 && !has_table(&read, "sessions")? {
        return Ok(false);
    }
    Ok(read.query_row(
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
    not_newer(user_version(conn)?)
}

/// Refuses schema version `found` when it is past the one this binary writes
/// ([`Error::SchemaTooNew`]).
fn not_newer(found: i64) -> Result<()> {
    let supported = schema_version();
    if found > supported {
        return Err(Error::SchemaTooNew { found, supported });
    }
    Ok(())
}

/// What `read` makes of each row of `sql`, in its order.
pub(crate) fn rows<T>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
    read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    Ok(conn
        .prepare(sql)?
        .query_map(params, read)?
        .collect::<rusqlite::Result<_>>()?)
}

/// The rows of each key, in their order.
pub(crate) fn grouped<K: Ord, V>(rows: Vec<(K, V)>) -> BTreeMap<K, Vec<V>> {
    let mut groups: BTreeMap<K, Vec<V>> = BTreeMap::new();
    for (key, row) in rows {
        groups.entry(key).or_default().push(row);
    }
    groups
}

/// The value of `key` in `meta`, if it is there.
pub(crate) fn meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// Sets `key` in `meta`; `None` takes it out.
pub(crate) fn set_meta(conn: &Connection, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?,
        None => conn.execute("DELETE FROM meta WHERE key = ?1", [key])?,
    };
    Ok(())
}

/// Sets `key` in `meta` to `value` if it still is `was`, as read before
/// (`None`: not there), in one statement. `false`: another connection changed
/// it since, and nothing was written.
pub(crate) fn replace_meta(
    conn: &Connection,
    key: &str,
    was: Option<&str>,
    value: &str,
) -> Result<bool> {
    let written = conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE value IS ?3",
        rusqlite::params![key, value, was],
    )?;
    Ok(written == 1)
}

/// The file of `conn`'s database; `None` in memory, where SQLite gives an
/// empty path.
pub(crate) fn file(conn: &Connection) -> Option<&Path> {
    conn.path().filter(|p| !p.is_empty()).map(Path::new)
}

/// Images attached to items live next to the database, in `files/`.
const FILES_DIR: &str = "files";

/// Directory of the attached files of `conn`'s database (`None` in memory).
pub(crate) fn files_dir(conn: &Connection) -> Option<PathBuf> {
    Some(file(conn)?.with_file_name(FILES_DIR))
}

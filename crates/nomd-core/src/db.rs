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
//!
//! Opening waits for the locks other connections hold (#476): each wait
//! up to `BUSY_TIMEOUT`, and while another connection migrates, for as
//! long as the version moves ([`migrate`]). A hook, which Claude Code
//! stops at its time limit, opens with a deadline instead ([`open_until`]):
//! no wait goes past it, however the version moves, the backup before a
//! migration and the guard's look at the version
//! ([`pending_migration_until`]) included. Its store keeps what is left of
//! it for the waits of all its statements together (`wait_in_all`,
//! [`crate::Store::open_until`]); one whose time limit covers all its work
//! keeps the deadline for every statement after the open instead
//! ([`open_within`]).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, Params, Row, Transaction, TransactionBehavior};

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

/// Makes each statement of `conn` wait up to `BUSY_TIMEOUT` for the locks
/// of other connections, as one of an open connection does.
fn each_statement_waits(conn: &Connection) -> Result<()> {
    Ok(conn.busy_timeout(BUSY_TIMEOUT)?)
}

/// Makes the statements of `conn` wait for the locks other connections
/// hold `budget` in all from now on, by the clock: each pause a statement
/// makes for a lock is taken from it, and once it is spent a statement
/// that meets a lock answers "database is locked" at once; one that meets
/// none runs. What the caller does between its statements (a hook's git,
/// its relevance judge) takes nothing from it, as it would from a
/// deadline (#476): a hook's writes after that judge still wait for a
/// lock held a moment, and all its waits together stay within its
/// budget, instead of `BUSY_TIMEOUT` each. The pauses are SQLite's, as in
/// [`wait_until`]; none goes past what is left.
pub(crate) fn wait_in_all(conn: &mut Connection, budget: Duration) -> Result<()> {
    let mut left = budget;
    conn.busy_handler(Some(move |tries: i32| {
        if left.is_zero() {
            return false;
        }
        let pause = usize::try_from(tries)
            .ok()
            .and_then(|n| PAUSES_MS.get(n))
            .unwrap_or(&100);
        let paused = Instant::now();
        std::thread::sleep(Duration::from_millis(*pause).min(left));
        left = left.saturating_sub(paused.elapsed());
        true
    }))?;
    Ok(())
}

/// How long a connection waits for a lock another one holds before SQLite
/// answers "database is locked" (`SQLITE_BUSY`). Each wait of an open
/// lasts up to it, and it waits again while another connection's
/// migration moves (#476).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long opening a database waits for the locks other connections hold
/// (#476).
#[derive(Debug, Clone, Copy)]
struct Patience {
    /// One wait: of a lock, or the whole of the WAL retry
    /// ([`BUSY_TIMEOUT`]; shorter in the unit tests).
    window: Duration,
    /// No wait goes past it, however another connection's migration
    /// moves ([`open_until`]). `None`: [`open`], which waits while it
    /// moves.
    until: Option<Instant>,
}

impl Patience {
    fn until(until: Option<Instant>) -> Self {
        Self {
            window: BUSY_TIMEOUT,
            until,
        }
    }

    /// When a wait that starts now ends: a window later, or at `until`.
    fn deadline(self) -> Instant {
        let end = Instant::now() + self.window;
        match self.until {
            Some(until) if until < end => until,
            _ => end,
        }
    }

    /// Whether `until` has passed: no more waiting.
    fn over(self) -> bool {
        self.until.is_some_and(|until| Instant::now() >= until)
    }
}

/// The pauses between tries for a lock, as SQLite's own busy handler
/// makes them (`sqliteDefaultBusyCallback`), in milliseconds: the last one
/// from there on.
const PAUSES_MS: [u64; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];

/// Makes `conn` wait for the locks other connections hold until
/// `deadline` by the clock, then answer `SQLITE_BUSY` (#476). SQLite's
/// busy timeout (`busy_timeout`) adds up the time its pauses should take,
/// not the time they take: on a loaded machine each comes back late, and
/// 150 ms of it, the last of a hook's deadline, waited 0.75 to 1.45 s
/// (Windows, 8 test binaries at once). A deadline holds only by the
/// clock. No pause goes past it; a try after it answers at once.
fn wait_until(conn: &mut Connection, deadline: Instant) -> Result<()> {
    conn.busy_handler(Some(move |tries: i32| {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let pause = usize::try_from(tries)
            .ok()
            .and_then(|n| PAUSES_MS.get(n))
            .unwrap_or(&100);
        std::thread::sleep(Duration::from_millis(*pause).min(left));
        true
    }))?;
    Ok(())
}

/// Puts the database in WAL mode, trying again while another connection
/// holds its lock, until `deadline` (#476).
///
/// On a database not yet in WAL (a new file) the pragma is a write that
/// starts as a read: it reads the header, then takes the write lock to
/// change it. A read that becomes a write may get `SQLITE_BUSY` without
/// the busy handler ever being called: SQLite answers at once, since
/// waiting could deadlock with a writer that waits for the readers to
/// leave. Two connections creating the same database together met there
/// nearly every time, and one of them failed at once with "database is
/// locked", whatever the busy timeout. The other one's change takes a
/// moment; after it the header says WAL, and the pragma only reads.
///
/// One deadline covers the whole retry: the pauses between tries, and
/// what SQLite itself waits inside a try ([`wait_until`]), as when a
/// writer that holds the lock whole keeps the next try's read waiting.
/// No pause goes past the deadline, and the try after the last one waits
/// for nothing; a busy answer once it has passed ends the retry.
fn wal(conn: &mut Connection, deadline: Instant) -> Result<()> {
    wait_until(conn, deadline)?;
    let mut pause = Duration::from_millis(1);
    loop {
        // Returns the resulting mode ("memory" for in-memory databases).
        match conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0)) {
            Ok(_) => return Ok(()),
            Err(e) if busy(&e) => {
                meanwhile("wal busy");
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(e.into());
                }
                std::thread::sleep(pause.min(left));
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

/// What a unit test does at a step of an open (`step`): when it met
/// another connection's lock, before it decides whether to wait again
/// (the other connection lets go, moves the version, or holds on); or,
/// `"migrated"`, once a step of a migration
/// committed, before the next one takes the lock (another connection moves
/// the database on); or, `"opened"`, once a store opened with a deadline
/// ([`crate::Store::open_within`], and so `open_until`) has the
/// connection, before it reads the base branch (another connection takes
/// the lock).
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
/// or newer: [`open`] refuses a newer one itself).
pub fn pending_migration(path: &Path) -> Result<Option<i64>> {
    pending(path, Patience::until(None))
}

/// [`pending_migration`] that waits for the locks of other connections
/// never past `until` ([`open_until`]): the guard of a development build
/// in a hook, before it opens the database (#476).
pub fn pending_migration_until(path: &Path, until: Instant) -> Result<Option<i64>> {
    pending(path, Patience::until(Some(until)))
}

fn pending(path: &Path, patience: Patience) -> Result<Option<i64>> {
    use rusqlite::OpenFlags;
    if !path.is_file() {
        return Ok(None);
    }
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    wait_until(&mut conn, patience.deadline())?;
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
    asks_session(path, external_id, Patience::until(None))
}

/// [`knows_session`] that waits for the locks of other connections never
/// past `until` ([`open_until`]): a hook's search for its database.
pub fn knows_session_until(path: &Path, external_id: &str, until: Instant) -> Result<bool> {
    asks_session(path, external_id, Patience::until(Some(until)))
}

fn asks_session(path: &Path, external_id: &str, patience: Patience) -> Result<bool> {
    use rusqlite::OpenFlags;
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    wait_until(&mut conn, patience.deadline())?;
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
/// It asks for the lock before reading anything: a read that becomes a
/// write may get `SQLITE_BUSY` at once, without the busy handler (see
/// `wal`), and no step, nor the reindex after them, starts as one (#476).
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
/// locked". It gives up after a timeout in which the version did not go
/// up: it stood still, or went back, which is no migration getting on.
/// Opened with a deadline ([`open_until`]), it gives up at the deadline
/// too, however the version moves: each wait is cut there.
///
/// Before the first step it applies to a database with something to keep,
/// a connection backs it up (`pre_migration_backup`), under the same lock.
/// A new one (version 0) has nothing to keep, nor one that holds only what
/// the migrations put in a new database (`nothing_to_keep`): a creation
/// under way, or stopped. Each step on a database with something to keep
/// leaves a mark of the version it reached and of what the database holds
/// then (`MIGRATING`). A connection that finds the database as a step of
/// this binary left it (another connection's, or an open's that stopped)
/// takes no copy: the one from where that migration started holds all
/// there is. One an older binary moved on or wrote to in between is copied
/// as it is then, whatever copy came before (#476). The connection that
/// took the last step itself, with no commit of another one since
/// (`PRAGMA data_version`), goes on without looking. The mark of a
/// creation that builds of before `MIGRATING` left (`CREATING`) is
/// nothing to keep, and goes with the first step. In each step, what
/// the released SQL of that migration does not handle comes before it, in
/// the same transaction (`before_migration`).
///
/// A step that rebuilds a table (`REBUILDS`) runs with foreign keys off,
/// set before its transaction, and `foreign_key_check` must find nothing
/// before it commits. The version read before the lock decides it; if the
/// one under the lock needs the other setting (another process migrated
/// meanwhile), the step lets go of the lock and starts over. Foreign keys
/// are on again when `migrate` returns, whatever happened.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let out = migrate_with(conn, Patience::until(None));
    // Its waits were the migration's: from here on each statement waits up
    // to the full timeout.
    out.and(each_statement_waits(conn))
}

fn migrate_with(conn: &mut Connection, patience: Patience) -> Result<()> {
    let out = migrate_steps(conn, patience);
    let on = conn.pragma_update(None, "foreign_keys", true);
    out.and(on.map_err(Error::from))
}

fn migrate_steps(conn: &mut Connection, patience: Patience) -> Result<()> {
    let supported = schema_version();
    wait_until(conn, patience.deadline())?;
    let mut found = user_version(conn)?;
    // What this connection's last step left (#476).
    struct Left {
        /// The version it reached.
        version: i64,
        /// `PRAGMA data_version` under its lock: another connection's
        /// commit since changes it, this one's does not.
        seen: i64,
        /// Whether the database had something to keep.
        keep: bool,
    }
    let mut left: Option<Left> = None;
    while found < supported {
        let rebuild = REBUILDS.contains(&found);
        conn.pragma_update(None, "foreign_keys", !rebuild)?;
        wait_until(conn, patience.deadline())?;
        // By a shared reference, so that the wait below can read the
        // version on this connection: the `&mut` one of
        // `transaction_with_behavior` would stay borrowed by the attempt.
        // Nothing is open on it, held here by `&mut`.
        let tx = match Transaction::new_unchecked(conn, TransactionBehavior::Immediate) {
            Ok(tx) => tx,
            Err(e) if busy(&e) => {
                meanwhile("migrate busy");
                // The wait for the lock ran out (a window, or the
                // deadline). Another connection migrating takes it again
                // right after each of its steps, before this one wakes up
                // to try: a window runs over its whole migration, not one
                // step (#476).
                // While the version goes up it is getting on: wait again,
                // unless the deadline came.
                if patience.over() {
                    return Err(e.into());
                }
                let now = user_version(conn)?;
                if now <= found {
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
        // Found as this connection's last step left it, nothing to look
        // at; otherwise a copy when the database may hold what no copy
        // does (#476, [`MIGRATING`]).
        let seen = data_version(&tx)?;
        let keep = match &left {
            Some(left) if left.version == found && left.seen == seen => left.keep,
            _ => back_up_if_needed(&tx, found, patience)?,
        };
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
        migration_reached(&tx, found, supported, keep)?;
        tx.pragma_update(None, "user_version", found)?;
        tx.commit()?;
        left = Some(Left {
            version: found,
            seen,
            keep,
        });
        meanwhile("migrated");
    }
    if found > supported {
        return Err(Error::SchemaTooNew { found, supported });
    }
    Ok(())
}

/// The key of `meta` that marks a migration by this binary of a database
/// with something to keep, under way or stopped (#476): `<N> <version>
/// <fingerprint>`, `N` the binary's schema version, `version` the one its
/// last step reached and the fingerprint of what that step left
/// (`fingerprint`). Written in the transaction of each step; the last one
/// takes it away. A creation leaves none: what the database holds says it
/// is one (`nothing_to_keep`).
///
/// A connection that first reads the database midway through another
/// connection's migration, or where an open left one that stopped, cannot
/// tell by the version alone whether it is as that migration left it:
/// copies by connections taking turns at the database, or by opens trying
/// again a migration that fails midway, would push the one from where it
/// started out of the rotation. The mark at the version, with the
/// fingerprint of what the database holds now, tells it: the copy from
/// where the migration started holds all there is, and it takes no other.
///
/// Older binaries do not write it. One that moved the database on leaves
/// the mark behind the version, or none in what was a creation; one that
/// wrote to it where it stood, at its own version (between two steps, or
/// after a migration stopped), leaves a fingerprint that no longer
/// matches, or no mark in what was a creation. Either way the database is
/// copied as it is then, whatever copy the migration took before. Without
/// the mark, a database with something to keep is at the start of a
/// migration, and copied.
const MIGRATING: &str = "migrating";

/// The key of `meta` that builds of this code before [`MIGRATING`], never
/// released, wrote in each step of a creation (#476): the version it
/// reached, taken away when it was done. One stopped midway left it, in a
/// database with nothing else but what the migrations put in. It is
/// nothing to keep (`nothing_to_keep`): taken for data, it got that
/// database a copy it did not need. Each step of this binary takes it away
/// (`migration_reached`): the version it gives is behind from then on, and
/// left at the end it would stay in the database for good.
const CREATING: &str = "creating";

/// Whether the database at `found` has something to keep, read under a
/// step's lock by a connection that did not leave it so itself (#476,
/// [`MIGRATING`]). Backed up first when the copy from where the migration
/// started may not hold it all: always, but when it has nothing to keep or
/// is as a step of this binary left it (the mark at `found`, with the
/// fingerprint of what it holds now).
fn back_up_if_needed(conn: &Connection, found: i64, patience: Patience) -> Result<bool> {
    if found == 0 || nothing_to_keep(conn)? {
        return Ok(false);
    }
    let ours = format!("{} {found} ", schema_version());
    let mark = migration_mark(conn)?;
    let left_so = match mark.as_deref().and_then(|m| m.strip_prefix(&ours)) {
        Some(print) => print == fingerprint(conn)?,
        None => false,
    };
    if !left_so {
        pre_migration_backup(conn, found, patience)?;
    }
    Ok(true)
}

/// The mark of a migration under way or stopped ([`MIGRATING`]): `None`
/// when there is none, or no `meta`.
fn migration_mark(conn: &Connection) -> Result<Option<String>> {
    if !has_table(conn, "meta")? {
        return Ok(None);
    }
    meta(conn, MIGRATING)
}

/// Marks that this binary's migration reached `version` ([`MIGRATING`]),
/// with the fingerprint of what the database holds, in the transaction of
/// the step; only in a database with something to keep (`keep`). At
/// `supported` the migration is done, and the mark goes. The mark of a
/// creation by an earlier build ([`CREATING`]) goes in any step (`meta`
/// comes with the first one).
fn migration_reached(conn: &Connection, version: i64, supported: i64, keep: bool) -> Result<()> {
    set_meta(conn, CREATING, None)?;
    if version >= supported {
        return set_meta(conn, MIGRATING, None);
    }
    if !keep {
        return Ok(());
    }
    let mark = format!("{supported} {version} {}", fingerprint(conn)?);
    set_meta(conn, MIGRATING, Some(&mark))
}

/// `PRAGMA data_version` of `conn`: another connection's commit changes
/// it, one of `conn`'s does not.
fn data_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "data_version", |r| r.get(0))?)
}

/// Whether the database of `conn` holds only what the migrations put in a
/// new one (#476): no row in its tables but the topic they create, which
/// any change to the topics moves on from (`topics_version` past 1, and an
/// event), and in `meta` that version at 1, the search index's
/// (`search_version`), the mark of a migration ([`MIGRATING`]) and that of
/// a creation by an earlier build ([`CREATING`]). The search index is
/// built from the rest (`data_tables`).
///
/// A creation under way, another connection's, or stopped: the version
/// alone does not tell it from an old database at that version, and under
/// load a connection that first read it then copied it, 2 times in 1569
/// runs of `two_connections_creating_a_database_migrate_it_once`.
fn nothing_to_keep(conn: &Connection) -> Result<bool> {
    for table in data_tables(conn)? {
        let any: bool = match table.as_str() {
            "topics" => continue,
            "meta" => conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM meta
                  WHERE key NOT IN ('search_version', ?1, ?2)
                    AND NOT (key = 'topics_version' AND value = '1'))",
                [MIGRATING, CREATING],
                |r| r.get(0),
            )?,
            _ => conn.query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM {})", quoted(&table)),
                [],
                |r| r.get(0),
            )?,
        };
        if any {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The tables of the database of `conn` that hold rows of their own, by
/// name: not SQLite's (`sqlite_*`), nor the search index, virtual tables
/// that keep theirs in tables of their own (`shadow`).
fn data_tables(conn: &Connection) -> Result<Vec<String>> {
    let names = rows(
        conn,
        r"SELECT name FROM pragma_table_list
           WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite\_%' ESCAPE '\'
           ORDER BY name",
        [],
        |r| r.get(0),
    )?;
    Ok(names)
}

/// `name` as an SQL identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// What the database of `conn` holds, in 32 hex digits (#476,
/// [`MIGRATING`]): every row of its tables (`data_tables`), in whatever
/// order they come, but the mark of a migration; not the schema. Two reads
/// give the same one unless a row was written, added or taken away in
/// between.
fn fingerprint(conn: &Connection) -> Result<String> {
    use rusqlite::types::ValueRef;
    use sha2::{Digest, Sha256};
    let mut all = Sha256::new();
    for table in data_tables(conn)? {
        let meta = table == "meta";
        let mut stmt = conn.prepare(&if meta {
            "SELECT * FROM meta WHERE key IS NOT ?1".to_owned()
        } else {
            format!("SELECT * FROM {}", quoted(&table))
        })?;
        let columns = stmt.column_count();
        let mut rows = if meta {
            stmt.query([MIGRATING])?
        } else {
            stmt.query([])?
        };
        // Each row's digest added up: the same rows give the same sum in
        // any order.
        let (mut count, mut sum) = (0u64, 0u128);
        while let Some(row) = rows.next()? {
            let mut one = Sha256::new();
            for i in 0..columns {
                match row.get_ref(i)? {
                    ValueRef::Null => one.update([0u8]),
                    ValueRef::Integer(n) => {
                        one.update([1u8]);
                        one.update(n.to_le_bytes());
                    }
                    ValueRef::Real(x) => {
                        one.update([2u8]);
                        one.update(x.to_bits().to_le_bytes());
                    }
                    ValueRef::Text(t) => {
                        one.update([3u8]);
                        one.update((t.len() as u64).to_le_bytes());
                        one.update(t);
                    }
                    ValueRef::Blob(b) => {
                        one.update([4u8]);
                        one.update((b.len() as u64).to_le_bytes());
                        one.update(b);
                    }
                }
            }
            let mut head = [0u8; 16];
            head.copy_from_slice(&one.finalize()[..16]);
            sum = sum.wrapping_add(u128::from_le_bytes(head));
            count += 1;
        }
        all.update((table.len() as u64).to_le_bytes());
        all.update(table.as_bytes());
        all.update(count.to_le_bytes());
        all.update(sum.to_le_bytes());
    }
    Ok(all.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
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

/// The rows that break a foreign key: `table row N -> parent`.
fn broken_foreign_keys(conn: &Connection) -> Result<Vec<String>> {
    let broken = rows(conn, "PRAGMA foreign_key_check", [], |r| {
        Ok(format!(
            "{} row {} -> {}",
            r.get::<_, String>(0)?,
            r.get::<_, Option<i64>>(1)?
                .map_or_else(|| "?".to_owned(), |n| n.to_string()),
            r.get::<_, String>(2)?
        ))
    })?;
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
/// Nothing to copy in memory or in a new database (version 0); nor in one
/// with nothing to keep, or as a step of this binary left it (not called
/// then: `back_up_if_needed`, [`MIGRATING`]). So a migration that fails
/// midway, tried again by every open, takes no copy at each try: the one
/// from where it started is the one the older binary opens, and the
/// rotation would push it out.
///
/// The wait for another connection's lock ends by the open's deadline
/// (#476): the write lock of the database is held all the while.
fn pre_migration_backup(conn: &Connection, found: i64, patience: Patience) -> Result<()> {
    use rusqlite::OpenFlags;
    let (Some(_), Some(path)) = (backup_dir(conn), conn.path()) else {
        return Ok(());
    };
    if found == 0 {
        return Ok(());
    }
    let mut reader = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    wait_until(&mut reader, patience.deadline())?;
    backup(
        &reader,
        &format!("pre-v{}", schema_version()),
        PRE_MIGRATION_KEEP,
    )?;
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

/// What the name of a copy being written ends with, after the name it will
/// have: [`backups`] and `nomd backup --list` pass over it.
const UNFINISHED: &str = "tmp";
/// How long since its last write an unfinished copy is left by a process
/// that died, not being written by another. The same for its journal.
const UNFINISHED_KEEP: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Consistent copy with `VACUUM INTO` (never a file copy: the WAL may hold
/// committed pages), named `<prefix>-<UTC time>.db`. Keeps the `keep`
/// newest backups with that prefix. Returns the new file.
///
/// It has that name only once whole (#298): it is written as
/// `<name>.db.tmp`, so a copy a dead process left halfway is not taken for
/// the day's backup, nor for one of the `keep`.
pub fn backup(conn: &Connection, prefix: &str, keep: usize) -> Result<PathBuf> {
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
/// ([`UNFINISHED_KEEP`]), and the rollback journal SQLite keeps beside one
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
            Some(written.elapsed().ok()? > UNFINISHED_KEEP)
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

/// Takes the daily backup if the newest one is older than a day (or there
/// is none). Returns the new file, if one was made.
pub fn daily_backup(conn: &Connection) -> Result<Option<PathBuf>> {
    if !daily_backup_due(conn)? {
        return Ok(None);
    }
    backup(conn, "daily", DAILY_KEEP).map(Some)
}

/// Whether [`daily_backup`] would take one. Never in memory.
pub(crate) fn daily_backup_due(conn: &Connection) -> Result<bool> {
    Ok(backup_dir(conn).is_some() && !within_a_day(conn, "daily")?)
}

/// Whether a backup, the daily one or one asked for (`nomd backup`), was
/// made in the last day.
pub(crate) fn backed_up_today(conn: &Connection) -> Result<bool> {
    Ok(within_a_day(conn, "daily")? || within_a_day(conn, "manual")?)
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

#[cfg(test)]
mod tests {
    //! Opening while another connection holds the lock (#476). The other
    //! connection acts when the open meets its lock ([`meanwhile`]): it
    //! lets go, moves the version, or holds on, at that point and no other,
    //! with windows of a fraction of a second instead of `BUSY_TIMEOUT`.

    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    type Hook = Box<dyn FnMut(&str)>;

    thread_local! {
        /// What the test runs at each step ([`meanwhile`]).
        pub(super) static MEANWHILE: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Runs `hook` at each step of the opens of this thread while the
    /// value it returns lives.
    fn at_each_step(hook: impl FnMut(&str) + 'static) -> Steps {
        MEANWHILE.with(|m| *m.borrow_mut() = Some(Box::new(hook)));
        Steps
    }

    struct Steps;

    impl Drop for Steps {
        fn drop(&mut self) {
            MEANWHILE.with(|m| *m.borrow_mut() = None);
        }
    }

    /// A database left at `version` by an older binary, in WAL mode like
    /// the ones nomd writes.
    fn old_database(path: &Path, version: usize) {
        let conn = Connection::open(path).unwrap();
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .unwrap();
        for sql in &MIGRATIONS[..version] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", version as i64)
            .unwrap();
    }

    /// Waits of `ms` milliseconds, none past `until`.
    fn patience(ms: u64, until: Option<Instant>) -> Patience {
        Patience {
            window: Duration::from_millis(ms),
            until,
        }
    }

    fn is_busy(e: &Error) -> bool {
        matches!(e, Error::Sqlite(e) if busy(e))
    }

    /// Another connection migrating the database at `path` a step at a
    /// time, the write lock held from the start.
    struct Migrating(Connection);

    impl Migrating {
        fn at(path: &Path) -> Rc<Self> {
            let other = Self(Connection::open(path).unwrap());
            other.hold();
            Rc::new(other)
        }

        fn hold(&self) {
            self.0.execute_batch("BEGIN IMMEDIATE").unwrap();
        }

        /// Applies the migration of the version it is at, and commits: the
        /// version goes up, and the lock is free until [`Migrating::hold`].
        fn step(&self) {
            let found = user_version(&self.0).unwrap();
            self.0
                .execute_batch(MIGRATIONS[usize::try_from(found).unwrap()])
                .unwrap();
            self.commit(found + 1);
        }

        /// Writes `version` as its version, and commits.
        fn commit(&self, version: i64) {
            self.0.pragma_update(None, "user_version", version).unwrap();
            self.0.execute_batch("COMMIT").unwrap();
        }

        fn let_go(&self) {
            self.0.execute_batch("ROLLBACK").unwrap();
        }

        /// A step of this binary's migration: [`Migrating::step`], with its
        /// mark ([`MIGRATING`]), for a database with something to keep or
        /// not (`keep`).
        fn this_binary_step(&self, keep: bool) {
            let found = user_version(&self.0).unwrap();
            self.0
                .execute_batch(MIGRATIONS[usize::try_from(found).unwrap()])
                .unwrap();
            migration_reached(&self.0, found + 1, schema_version(), keep).unwrap();
            self.commit(found + 1);
        }

        /// What an older binary, which does not know the mark of a
        /// migration, does: takes the database on to `version` a step at a
        /// time (none, at its own version), writes an item there, and lets
        /// go.
        fn older_binary_to(&self, version: i64) {
            while user_version(&self.0).unwrap() < version {
                self.step();
                self.hold();
            }
            self.0
                .execute(
                    "INSERT INTO items(kind, title, search_title) VALUES ('task', 'kept', 'kept')",
                    [],
                )
                .unwrap();
            self.0.execute_batch("COMMIT").unwrap();
        }
    }

    /// The titles of the items of the database at `path`, by id.
    fn titles(path: &Path) -> Vec<String> {
        let conn = Connection::open(path).unwrap();
        let mut stmt = conn.prepare("SELECT title FROM items ORDER BY id").unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// #476: what a connection finds under the lock of its next step. As
    /// a step of this binary left it, another connection's ("created
    /// along", "migrated along"), it takes no copy: the one from where the
    /// migration started holds all there is. One an older binary, which
    /// does not write the mark, moved on ("moved on", "created by an older
    /// binary", "copied, then moved on") or wrote to where it stood
    /// ("written where it stood", also after a step of another connection,
    /// "written after a step along", and in a database already copied,
    /// "copied, then written where it stood") is copied as it is then,
    /// with the older binary's item. Before, a connection that had read 0
    /// or had copied the database once took no other copy, whatever it
    /// found, and one that found a creation's mark at the version took
    /// none, written to or not: those writes went without a copy.
    #[test]
    fn a_database_an_older_binary_moved_on_or_wrote_to_gets_its_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let prefix = format!("pre-v{}", schema_version());
        // The version it starts at (with an item "old" past 0), the copies
        // it ends with and the items of the newest.
        let cases: [(&str, usize, usize, &[&str]); 8] = [
            ("moved on", 0, 1, &["kept"]),
            ("created by an older binary", 0, 1, &["kept"]),
            ("written where it stood", 0, 1, &["kept"]),
            ("written after a step along", 0, 1, &["kept"]),
            ("created along", 0, 0, &[]),
            ("copied, then moved on", 10, 2, &["old", "kept"]),
            (
                "copied, then written where it stood",
                10,
                2,
                &["old", "kept"],
            ),
            ("migrated along", 10, 1, &["old"]),
        ];
        for (name, start, copies, items) in cases {
            let path = tmp.path().join(name).join("state.db");
            let dir = tmp.path().join(name).join(BACKUP_DIR);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            old_database(&path, start);
            if start > 0 {
                Connection::open(&path)
                    .unwrap()
                    .execute(
                        "INSERT INTO items(kind, title, search_title) VALUES ('task', 'old', 'old')",
                        [],
                    )
                    .unwrap();
            }
            let acted = Rc::new(Cell::new(false));
            let steps = {
                let (path, acted) = (path.clone(), acted.clone());
                // Holding the lock before the open, the older binary in
                // "created by an older binary".
                let first = (name == "created by an older binary").then(|| Migrating::at(&path));
                at_each_step(move |step| {
                    match (step, acted.get()) {
                        ("migrated", true) => return,
                        ("migrate busy", false) if first.is_some() => {
                            first.as_ref().unwrap().older_binary_to(18);
                        }
                        ("migrated", false) => {
                            let other = Migrating::at(&path);
                            let here = user_version(&other.0).unwrap();
                            match name {
                                "moved on" | "copied, then moved on" => other.older_binary_to(18),
                                "written where it stood"
                                | "copied, then written where it stood" => {
                                    other.older_binary_to(here);
                                }
                                "written after a step along" => {
                                    other.this_binary_step(false);
                                    Migrating::at(&path).older_binary_to(here + 1);
                                }
                                "created along" => other.this_binary_step(false),
                                "migrated along" => other.this_binary_step(true),
                                _ => panic!("{name}: {step}"),
                            }
                        }
                        _ => panic!("{name}: {step}"),
                    }
                    acted.set(true);
                })
            };
            let conn = prepare(Connection::open(&path).unwrap(), patience(100, None))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            drop(steps);
            assert!(acted.get(), "{name}: the other connection acted");
            assert_eq!(user_version(&conn).unwrap(), schema_version(), "{name}");
            assert_eq!(migration_mark(&conn).unwrap(), None, "{name}: no mark left");
            let found = backups(&dir, &prefix).unwrap();
            assert_eq!(found.len(), copies, "{name}: {found:?}");
            if let Some(newest) = found.first() {
                assert_eq!(titles(newest), items, "{name}: {found:?}");
            }
        }
    }

    /// A database fresh at any version holds nothing to keep, with the
    /// search index built and the mark of a migration too, and with the
    /// mark of a creation an earlier build stopped there ([`CREATING`]),
    /// which taken for data got it a copy; an item, the brief, a change to
    /// the topics or a session is something to keep (#476).
    #[test]
    fn only_what_the_migrations_put_in_is_nothing_to_keep() {
        for version in 0..MIGRATIONS.len() {
            let conn = Connection::open_in_memory().unwrap();
            for sql in &MIGRATIONS[..version] {
                conn.execute_batch(sql).unwrap();
            }
            assert!(nothing_to_keep(&conn).unwrap(), "v{version}");
            if has_table(&conn, "meta").unwrap() {
                conn.execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2)",
                    rusqlite::params![CREATING, version.to_string()],
                )
                .unwrap();
                assert!(nothing_to_keep(&conn).unwrap(), "v{version}, {CREATING}");
            }
        }
        let fresh = || {
            let conn = open_in_memory().unwrap();
            migration_reached(&conn, 1, schema_version(), false).unwrap();
            conn
        };
        assert!(nothing_to_keep(&fresh()).unwrap(), "v{}", schema_version());
        for (what, sql) in [
            (
                "an item",
                "INSERT INTO items(kind, title, search_title) VALUES ('task', 't', 't')",
            ),
            (
                "the brief",
                "INSERT INTO meta(key, value) VALUES ('brief', 'b')",
            ),
            (
                "a change to the topics",
                "UPDATE meta SET value = '2' WHERE key = 'topics_version'",
            ),
            (
                "a session",
                "INSERT INTO sessions(external_id) VALUES ('s')",
            ),
        ] {
            let conn = fresh();
            conn.execute_batch(sql).unwrap();
            assert!(!nothing_to_keep(&conn).unwrap(), "{what}");
        }
    }

    /// The mark of a creation by an earlier build ([`CREATING`]) goes with
    /// any step of this binary, with something to keep or not, the last one
    /// included: before, it stayed in the database once the migration was
    /// done (#476).
    #[test]
    fn a_step_takes_away_the_mark_of_an_earlier_build() {
        let supported = schema_version();
        for (version, keep) in [(10, false), (10, true), (supported, false)] {
            let conn = open_in_memory().unwrap();
            conn.execute("INSERT INTO meta(key, value) VALUES (?1, '9')", [CREATING])
                .unwrap();
            migration_reached(&conn, version, supported, keep).unwrap();
            let left: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM meta WHERE key = ?1)",
                    [CREATING],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(!left, "v{version}, keep {keep}");
            assert_eq!(
                migration_mark(&conn).unwrap().is_some(),
                keep,
                "v{version}, keep {keep}"
            );
        }
    }

    /// The fingerprint of a database stays while nothing is written, the
    /// mark of a migration included, and moves with a row written in
    /// place, added or taken away (#476).
    #[test]
    fn a_fingerprint_moves_with_any_row_written() {
        let conn = open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO items(kind, title, search_title) VALUES ('task', 'a', 'a')",
            [],
        )
        .unwrap();
        let before = fingerprint(&conn).unwrap();
        assert_eq!(before.len(), 32);
        assert_eq!(fingerprint(&conn).unwrap(), before);
        migration_reached(&conn, 1, schema_version(), true).unwrap();
        assert_eq!(fingerprint(&conn).unwrap(), before, "the mark");
        conn.execute_batch("UPDATE items SET title = 'b'").unwrap();
        let written = fingerprint(&conn).unwrap();
        assert_ne!(written, before, "a row written in place");
        conn.execute_batch("INSERT INTO meta(key, value) VALUES ('brief', 'b')")
            .unwrap();
        assert_ne!(fingerprint(&conn).unwrap(), written, "a row added");
        conn.execute_batch("DELETE FROM meta WHERE key = 'brief'")
            .unwrap();
        assert_eq!(fingerprint(&conn).unwrap(), written, "as before the row");
        conn.execute_batch("DELETE FROM meta WHERE key = 'topics_version'")
            .unwrap();
        assert_ne!(fingerprint(&conn).unwrap(), written, "a row taken away");
    }

    /// Putting a new file in WAL is a read that becomes a write: with
    /// another connection holding the write lock, SQLite answers at once,
    /// without the busy handler. The open tries again, and once the other
    /// lets go it goes on.
    #[test]
    fn a_new_file_goes_to_wal_once_the_connection_holding_it_lets_go() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new.db");
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let met = Rc::new(Cell::new(0));
        let _steps = {
            let met = met.clone();
            at_each_step(move |step| {
                if step == "migrated" {
                    return;
                }
                assert_eq!(step, "wal busy");
                met.set(met.get() + 1);
                if met.get() == 1 {
                    holder.execute_batch("ROLLBACK").unwrap();
                }
            })
        };
        let conn = prepare(Connection::open(&path).unwrap(), Patience::until(None)).unwrap();
        assert_eq!(met.get(), 1, "it met the lock once");
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(user_version(&conn).unwrap(), schema_version());
    }

    /// The WAL retry ends by its deadline, what SQLite waits inside a try
    /// included. The first try meets a lock taken to write (at once),
    /// late in the window, 150 ms before the deadline; then the other
    /// connection holds the file whole, and the next try's read waits in
    /// the busy handler. With the busy timeout of 5 s set once for all of
    /// it, as before, that read waited 5 s past the deadline; now what was
    /// left. Only that wait is measured: how late the first try's answer
    /// comes on a loaded machine does not count.
    #[test]
    fn the_wal_retry_waits_no_longer_than_its_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new.db");
        let holder = Rc::new(Connection::open(&path).unwrap());
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let window = Duration::from_millis(500);
        let started = Instant::now();
        let held: Rc<Cell<Option<Instant>>> = Rc::default();
        let _steps = {
            let (holder, held) = (holder.clone(), held.clone());
            at_each_step(move |_| {
                if held.get().is_none() {
                    let late = started + window - Duration::from_millis(150);
                    std::thread::sleep(late.saturating_duration_since(Instant::now()));
                    holder.execute_batch("ROLLBACK; BEGIN EXCLUSIVE").unwrap();
                    held.set(Some(Instant::now()));
                }
            })
        };
        let mut conn = Connection::open(&path).unwrap();
        let err = wal(&mut conn, started + window).unwrap_err();
        let waited = held.get().expect("the first try met the lock").elapsed();
        holder.execute_batch("ROLLBACK").unwrap();
        assert!(is_busy(&err), "{err}");
        assert!(
            waited < Duration::from_secs(2),
            "{waited:?} after the file was held whole, 150 ms before the deadline"
        );
    }

    /// An open waits as long as another connection's migration goes on, a
    /// window at a time: here three windows, each one ending with the
    /// version a step up.
    #[test]
    fn an_open_waits_while_the_version_goes_up() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        old_database(&path, 10);
        let other = Migrating::at(&path);
        let met = Rc::new(Cell::new(0));
        let _steps = {
            let met = met.clone();
            at_each_step(move |step| {
                if step == "migrated" {
                    return;
                }
                assert_eq!(step, "migrate busy");
                met.set(met.get() + 1);
                other.step();
                if met.get() < 3 {
                    other.hold();
                }
            })
        };
        let conn = prepare(Connection::open(&path).unwrap(), patience(100, None)).unwrap();
        assert_eq!(met.get(), 3, "three windows waited");
        assert_eq!(user_version(&conn).unwrap(), schema_version());
    }

    /// A window in which the version stood still: the open gives up, with
    /// "database is locked".
    #[test]
    fn an_open_gives_up_after_a_window_in_which_the_version_stood_still() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        old_database(&path, 10);
        let other = Migrating::at(&path);
        let met = Rc::new(Cell::new(0));
        let _steps = {
            let met = met.clone();
            at_each_step(move |_| {
                met.set(met.get() + 1);
                // An open that waits on lets the test end.
                if met.get() == 2 {
                    other.let_go();
                }
            })
        };
        let started = Instant::now();
        let err = prepare(Connection::open(&path).unwrap(), patience(100, None)).unwrap_err();
        assert!(is_busy(&err), "{err}");
        assert_eq!(met.get(), 1, "one window, no more");
        assert!(started.elapsed() >= Duration::from_millis(100), "a window");
    }

    /// A version that went back is no migration getting on: the open gives
    /// up as when it stands still.
    #[test]
    fn a_version_gone_back_is_no_migration_getting_on() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        old_database(&path, 10);
        let other = Migrating::at(&path);
        let met = Rc::new(Cell::new(0));
        let _steps = {
            let met = met.clone();
            at_each_step(move |_| {
                met.set(met.get() + 1);
                if met.get() == 1 {
                    other.commit(9);
                    other.hold();
                } else if met.get() == 2 {
                    other.let_go();
                }
            })
        };
        let err = prepare(Connection::open(&path).unwrap(), patience(100, None)).unwrap_err();
        assert!(is_busy(&err), "{err}");
        assert_eq!(met.get(), 1, "one window, no more");
    }

    /// With a deadline (a hook's) the open gives up at it, however the
    /// version goes up: without it, this one waited until the other
    /// connection let go, a window a step.
    #[test]
    fn a_deadline_ends_the_wait_however_the_version_goes_up() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        old_database(&path, 10);
        let other = Migrating::at(&path);
        let met = Rc::new(Cell::new(0));
        let _steps = {
            let met = met.clone();
            at_each_step(move |_| {
                met.set(met.get() + 1);
                other.step();
                if met.get() < 6 {
                    other.hold();
                }
            })
        };
        let started = Instant::now();
        let until = started + Duration::from_millis(350);
        let err =
            prepare(Connection::open(&path).unwrap(), patience(100, Some(until))).unwrap_err();
        assert!(is_busy(&err), "{err}");
        assert!(met.get() < 6, "it waited until the other let go");
        assert!(Instant::now() >= until);
    }

    /// A store opened with a deadline reads its base branch within it
    /// too: it read it once the open had gone back to each statement's
    /// busy timeout, 5 s. Another connection takes the database whole
    /// after the open, before that read ("opened"). The database is
    /// SQLite's in memory (`memdb`), out of WAL: in WAL, a connection that
    /// has read keeps a shared lock on the file, and no other takes it
    /// whole while it is open. Let go, the store opens. What its
    /// statements wait after that is in
    /// `a_store_opened_with_a_deadline_waits_what_it_left_in_all`.
    #[test]
    fn a_store_opened_with_a_deadline_reads_its_base_branch_within_it() {
        let path = Path::new("file:/nomd-476-base-branch?vfs=memdb");
        // Lives while a connection to it does.
        let holder = Rc::new(Connection::open(path).unwrap());
        drop(crate::Store::open(path, crate::Actor::default()).unwrap());
        let mode: String = holder
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_ne!(mode, "wal");
        let held = Rc::new(Cell::new(false));
        let _steps = {
            let (holder, held) = (holder.clone(), held.clone());
            at_each_step(move |step| {
                if step == "opened" && !held.get() {
                    holder
                        .execute_batch("BEGIN EXCLUSIVE; UPDATE meta SET value = value;")
                        .unwrap();
                    held.set(true);
                }
            })
        };
        let started = Instant::now();
        let opened = crate::Store::open_until(
            path,
            crate::Actor::default(),
            started + Duration::from_millis(300),
        );
        let took = started.elapsed();
        holder.execute_batch("ROLLBACK").unwrap();
        assert!(held.get(), "held after the open");
        let err = opened.err().expect("it read the base branch past the lock");
        assert!(is_busy(&err), "{err}");
        assert!(took < Duration::from_secs(2), "{took:?}");
        drop(
            crate::Store::open_until(
                path,
                crate::Actor::default(),
                Instant::now() + Duration::from_secs(1),
            )
            .unwrap(),
        );
    }

    /// #476: once a store opened with a deadline (a hook's) is open, the
    /// waits of all its statements together, the hook's writes, last no
    /// more than what was left of the deadline, by the clock: each one
    /// waited the whole busy timeout (5 s) before, so a hook whose writes
    /// met a lock held long went on well past its time limit. The time
    /// between them takes nothing from it, as it would from a deadline:
    /// past the deadline, after a pause such as the relevance judge's, a
    /// write still waits for a lock another connection lets go 200 ms
    /// later. Then the other connection holds the write lock: the next
    /// write waits what is left and fails, and the one after it fails at
    /// once. One that meets no lock runs.
    #[test]
    fn a_store_opened_with_a_deadline_waits_what_it_left_in_all() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        drop(open(&path).unwrap());
        let write = |store: &crate::Store| {
            store
                .connection()
                .execute("UPDATE meta SET value = value", [])
                .map(drop)
        };
        let until = Instant::now() + Duration::from_millis(1500);
        let store = crate::Store::open_until(&path, crate::Actor::default(), until).unwrap();
        std::thread::sleep(
            until.saturating_duration_since(Instant::now()) + Duration::from_millis(200),
        );
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            holder.execute_batch("ROLLBACK").unwrap();
            holder
        });
        let waited = write(&store);
        let holder = let_go.join().unwrap();
        waited.expect("past the deadline, it waited for a lock held a moment");

        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let failed = |what: &str, within: Duration| {
            let started = Instant::now();
            let err = write(&store).unwrap_err();
            let took = started.elapsed();
            assert!(busy(&err), "{what}: {err}");
            assert!(took < within, "{what}: {took:?}");
        };
        failed("what was left", Duration::from_secs(3));
        failed("nothing left", Duration::from_secs(1));
        holder.execute_batch("ROLLBACK").unwrap();
        write(&store).unwrap();
    }

    /// #649: opened with [`open_within`], a connection's statements wait
    /// for a lock no longer than its deadline either; opened with
    /// [`open_until`], each one waited the whole busy timeout (5 s). Here
    /// another connection takes the write lock once it is open, and holds
    /// it.
    #[test]
    fn a_connection_opened_within_a_deadline_keeps_it_for_every_statement() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        drop(open(&path).unwrap());
        let until = Instant::now() + Duration::from_millis(300);
        let within = open_within(&path, until).unwrap();
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let write = |conn: &Connection| {
            let started = Instant::now();
            let err = conn
                .execute("UPDATE meta SET value = value", [])
                .unwrap_err();
            assert!(busy(&err), "{err}");
            started.elapsed()
        };
        let waited = write(&within);
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        assert!(Instant::now() >= until);
        // Past the deadline, at once.
        assert!(write(&within) < Duration::from_secs(1));
        holder.execute_batch("ROLLBACK").unwrap();
        within.execute("UPDATE meta SET value = value", []).unwrap();
    }
}

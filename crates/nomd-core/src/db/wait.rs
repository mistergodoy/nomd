//! Opening waits for the locks other connections hold (#476): each wait
//! up to `BUSY_TIMEOUT`, and while another connection migrates, for as
//! long as the version moves (`migrate_with`). A hook, which Claude Code
//! stops at its time limit, opens with a deadline instead ([`open_until`](super::open_until)):
//! no wait goes past it, however the version moves, the backup before a
//! migration and the guard's look at the version
//! ([`pending_migration`](super::pending_migration)) included. Its store keeps what is left of
//! it for the waits of all its statements together (`wait_in_all`,
//! [`crate::Store::open_until`]); one whose time limit covers all its work
//! keeps the deadline for every statement after the open instead
//! ([`open_within`](super::open_within)).

use std::time::{Duration, Instant};

use rusqlite::Connection;

use super::meanwhile;
use crate::Result;

/// Makes each statement of `conn` wait up to `BUSY_TIMEOUT` for the locks
/// of other connections, as one of an open connection does.
pub(super) fn each_statement_waits(conn: &Connection) -> Result<()> {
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
        let paused = Instant::now();
        std::thread::sleep(pause(tries, left));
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
pub(super) struct Patience {
    /// One wait: of a lock, or the whole of the WAL retry
    /// ([`BUSY_TIMEOUT`]; shorter in the unit tests).
    pub(super) window: Duration,
    /// No wait goes past it, however another connection's migration
    /// moves ([`open_until`](super::open_until)). `None`: [`open`](super::open), which waits while it
    /// moves.
    pub(super) until: Option<Instant>,
}

impl Patience {
    pub(super) fn until(until: Option<Instant>) -> Self {
        Self {
            window: BUSY_TIMEOUT,
            until,
        }
    }

    /// When a wait that starts now ends: a window later, or at `until`.
    pub(super) fn deadline(self) -> Instant {
        let end = Instant::now() + self.window;
        match self.until {
            Some(until) if until < end => until,
            _ => end,
        }
    }

    /// Whether `until` has passed: no more waiting.
    pub(super) fn over(self) -> bool {
        self.until.is_some_and(|until| Instant::now() >= until)
    }
}

/// The pauses between tries for a lock, as SQLite's own busy handler
/// makes them (`sqliteDefaultBusyCallback`), in milliseconds: the last one
/// from there on.
const PAUSES_MS: [u64; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];

/// The pause of a busy handler called `tries` times before for the same lock
/// ([`PAUSES_MS`]), never past what is `left` to wait.
fn pause(tries: i32, left: Duration) -> Duration {
    let nth = usize::try_from(tries).unwrap_or(usize::MAX);
    let ms = PAUSES_MS[nth.min(PAUSES_MS.len() - 1)];
    Duration::from_millis(ms).min(left)
}

/// Makes `conn` wait for the locks other connections hold until
/// `deadline` by the clock, then answer `SQLITE_BUSY` (#476). SQLite's
/// busy timeout (`busy_timeout`) adds up the time its pauses should take,
/// not the time they take: on a loaded machine each comes back late, and
/// 150 ms of it, the last of a hook's deadline, waited 0.75 to 1.45 s
/// (Windows, 8 test binaries at once). A deadline holds only by the
/// clock. No pause goes past it; a try after it answers at once.
pub(super) fn wait_until(conn: &mut Connection, deadline: Instant) -> Result<()> {
    conn.busy_handler(Some(move |tries: i32| {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(pause(tries, left));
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
pub(super) fn wal(conn: &mut Connection, deadline: Instant) -> Result<()> {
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
pub(super) fn busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
}

use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use super::migration::{CREATING, fingerprint, migration_mark, migration_reached, nothing_to_keep};
use super::wait::busy;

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

/// A database at version 10, in a folder of its own, that another
/// connection is migrating, the lock held.
fn being_migrated() -> (tempfile::TempDir, PathBuf, Rc<Migrating>) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    old_database(&path, 10);
    let other = Migrating::at(&path);
    (tmp, path, other)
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
        migration_reached(&self.0, found + 1, keep).unwrap();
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
                            "written where it stood" | "copied, then written where it stood" => {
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
        migration_reached(&conn, 1, false).unwrap();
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
    for (version, keep) in [(10, false), (10, true), (schema_version(), false)] {
        let conn = open_in_memory().unwrap();
        conn.execute("INSERT INTO meta(key, value) VALUES (?1, '9')", [CREATING])
            .unwrap();
        migration_reached(&conn, version, keep).unwrap();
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
    migration_reached(&conn, 1, true).unwrap();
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
    let (_tmp, path, other) = being_migrated();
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
    let (_tmp, path, other) = being_migrated();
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
    let (_tmp, path, other) = being_migrated();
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
    let (_tmp, path, other) = being_migrated();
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
    let err = prepare(Connection::open(&path).unwrap(), patience(100, Some(until))).unwrap_err();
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

/// #909: a newer nomd that records itself between the read and the write of
/// an older one stays recorded, whether or not one was there before.
#[test]
fn an_older_nomd_does_not_write_over_a_newer_one_recorded_meanwhile() {
    for before in [None, Some("0.1.0")] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        let open = || crate::Store::open(&path, crate::Actor::default()).unwrap();
        let (mut older, mut newer) = (open(), open());
        if let Some(version) = before {
            older.record_nomd(version).unwrap();
        }
        let met = Rc::new(Cell::new(0));
        let steps = {
            let met = met.clone();
            at_each_step(move |step| {
                assert_eq!(step, "newest read");
                met.set(met.get() + 1);
                newer.record_nomd("0.10.0").unwrap();
            })
        };
        older.record_nomd("0.9.0").unwrap();
        drop(steps);
        assert_eq!(met.get(), 1);
        let newest = older.newer_nomd("0.9.0").unwrap();
        assert_eq!(newest.as_deref(), Some("0.10.0"), "before: {before:?}");
    }
}

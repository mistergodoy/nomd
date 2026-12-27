//! Migrating old databases: one that more than one connection opens
//! (#243), one whose data a released migration does not handle (#246).

mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{BUSY_WAIT, open, past_the_lock};
use nomd_core::mdarchive::{MdCategory, MdStatus};
use nomd_core::verify::VerifyOptions;
use nomd_core::{ItemPatch, Kind, SessionBy, SessionKey, Status, Store, db};
use rusqlite::{Connection, OptionalExtension};

/// A database left at `version` by an older binary, in WAL mode like the
/// ones nomd writes, with one item.
fn old_database(path: &Path, version: usize) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
        .unwrap();
    for sql in &db::MIGRATIONS[..version] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", version as i64)
        .unwrap();
    conn.execute(
        "INSERT INTO items(kind, title, search_title) VALUES ('task', 'kept', 'kept')",
        [],
    )
    .unwrap();
    conn
}

fn version(path: &Path) -> i64 {
    db::user_version(&Connection::open(path).unwrap()).unwrap()
}

fn schema(path: &Path) -> Vec<(String, String, Option<String>)> {
    let conn = Connection::open(path).unwrap();
    let mut stmt = conn
        .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn pre_migration_backups(path: &Path) -> Vec<std::path::PathBuf> {
    let dir = path.parent().unwrap().join(db::BACKUP_DIR);
    db::backups(&dir, &format!("pre-v{}", db::schema_version())).unwrap()
}

/// The MCP server and the SessionStart hook open the database together at
/// the start of a session. Both read the old version, then take turns at
/// the write lock: each step reads the version again under it, so every
/// migration runs once, the database ends at this binary's version with
/// the schema of one migrated alone, and only one copy is taken, an open
/// that had to be asked again ([`open_past_the_lock`]) included.
#[test]
fn two_connections_opening_an_old_database_migrate_it_once() {
    let tmp = tempfile::tempdir().unwrap();
    let reference = tmp.path().join("alone").join("state.db");
    std::fs::create_dir_all(reference.parent().unwrap()).unwrap();
    drop(old_database(&reference, 10));
    drop(db::open(&reference).unwrap());

    let path = tmp.path().join("raced").join("state.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Holding the write lock while both open: they read version 10, then
    // wait for the lock and race for it once it is free.
    let blocker = old_database(&path, 10);
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let opens: Vec<_> = (0..2)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || open_past_the_lock(&path))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    blocker.execute_batch("ROLLBACK").unwrap();
    drop(blocker);
    let opened: Vec<_> = opens.into_iter().map(|o| o.join().unwrap()).collect();
    assert!(opened.iter().all(|(r, _)| r.is_ok()), "{}", said(&opened));

    assert_eq!(version(&path), db::schema_version());
    assert_eq!(schema(&path), schema(&reference));
    let title: String = Connection::open(&path)
        .unwrap()
        .query_row("SELECT title FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "kept");
    let pre = pre_migration_backups(&path);
    assert_eq!(pre.len(), 1, "one copy, by the connection that started");
    assert_eq!(version(&pre[0]), 10, "the copy is the old schema");
    // Opened again alone, it is up to date.
    db::open(&path).unwrap();
    assert_eq!(pre_migration_backups(&path).len(), 1);
}

/// A migration that fails after earlier steps committed leaves the
/// database between versions, and every open tries again. The copy of the
/// version it started from is the one the older binary opens: the attempts
/// that fail do not take another one, which the rotation would keep in its
/// place. The mark of its last step, with the fingerprint of what it left,
/// tells them. An older binary of the version it stopped at wrote to it
/// meanwhile ("written meanwhile", #476): the open that goes on copies it
/// first, with that write; the copy from v10 does not have it.
#[test]
fn a_migration_failing_midway_keeps_the_copy_it_started_from() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, written) in [("tried again", false), ("written meanwhile", true)] {
        let path = tmp.path().join(name).join("state.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = old_database(&path, 10);
        // 0012 adds `injections.via`: with the column already there it
        // fails, after 0011 committed.
        conn.execute_batch("ALTER TABLE injections ADD COLUMN via TEXT")
            .unwrap();
        for _ in 0..4 {
            let err = db::open(&path).unwrap_err().to_string();
            // It says it is the migration, and which one.
            assert!(
                err.contains("from schema version 11 to 12") && err.contains("duplicate column"),
                "{name}: {err}"
            );
        }
        assert_eq!(version(&path), 11);
        let mark = migrating(&path).unwrap_or_default();
        assert!(
            mark.starts_with(&format!("{} 11 ", db::schema_version())),
            "{name}: {mark}"
        );
        let pre = pre_migration_backups(&path);
        assert_eq!(pre.len(), 1, "{name}: {pre:?}");
        assert_eq!(version(&pre[0]), 10);

        // With the cause gone it goes on from where it stopped, without
        // another copy unless the database was written to meanwhile.
        conn.execute_batch("ALTER TABLE injections DROP COLUMN via")
            .unwrap();
        if written {
            conn.execute(
                "INSERT INTO items(kind, title, search_title) VALUES ('task', 'meanwhile', 'meanwhile')",
                [],
            )
            .unwrap();
        }
        drop(conn);
        drop(db::open(&path).unwrap());
        assert_eq!(version(&path), db::schema_version());
        assert_eq!(migrating(&path), None, "{name}: done");
        let pre = pre_migration_backups(&path);
        if written {
            assert_eq!(pre.len(), 2, "{name}: {pre:?}");
            assert_eq!(version(&pre[0]), 11);
            let titles: Vec<String> = Connection::open(&pre[0])
                .unwrap()
                .prepare("SELECT title FROM items ORDER BY id")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            assert_eq!(titles, ["kept", "meanwhile"], "{name}");
        } else {
            assert_eq!(pre.len(), 1, "{name}: {pre:?}");
            assert_eq!(version(&pre[0]), 10);
        }
    }
}

/// A new database (version 0) has nothing to copy; a database opened by
/// two connections at once is created once. Under load, a connection
/// whose thread first read the version after the other had committed a
/// step took it for an old database at that version and copied it, 2
/// times in 1569 runs (#476): a database that holds only what the
/// migrations put in it has nothing to keep
/// (`a_creation_stopped_midway_has_nothing_to_copy`).
#[test]
fn two_connections_creating_a_database_migrate_it_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let blocker = Connection::open(&path).unwrap();
    blocker
        .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
        .unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let opens: Vec<_> = (0..2)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || open_past_the_lock(&path))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    blocker.execute_batch("ROLLBACK").unwrap();
    drop(blocker);
    // Both joined before the check, and the message keeps what failed and
    // how long each open took (#476: one failed once, its error not kept).
    let opened: Vec<_> = opens.into_iter().map(|o| o.join().unwrap()).collect();
    assert!(opened.iter().all(|(r, _)| r.is_ok()), "{}", said(&opened));
    assert_eq!(version(&path), db::schema_version());
    let pre = pre_migration_backups(&path);
    assert!(pre.is_empty(), "{pre:?}; {}", said(&opened));
    assert_eq!(migrating(&path), None, "the creation is done");
}

/// The mark of a migration under way or stopped: this binary's version,
/// the one its last step reached and the fingerprint of what it left. A
/// creation leaves none.
fn migrating(path: &Path) -> Option<String> {
    meta(path, "migrating")
}

/// The value of `key` in `meta` of the database at `path`.
fn meta(path: &Path, key: &str) -> Option<String> {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .unwrap()
}

/// #476: a creation stopped midway is how another connection's creation
/// under way looks to one that first reads the database then: at that
/// version, with no copy before it. The open that goes on has nothing to
/// copy either, though from the version alone it is an old database at
/// that version: it holds only what the migrations put in it. One an
/// older binary of that version wrote to meanwhile ("written where it
/// stopped"), without moving the version on, is copied before it goes on,
/// with what that binary wrote: the creation's mark at the version took
/// it for one being created, and the item went without a copy. Builds of
/// before the mark of a migration left that mark of a creation where they
/// stopped (`creating` in `meta`, "stopped by an earlier build"): it is
/// nothing to keep, and goes with the open that goes on. Taken for data,
/// it got that database a copy, and stayed in it once it was done.
#[test]
fn a_creation_stopped_midway_has_nothing_to_copy() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, written, marked) in [
        ("stopped", false, false),
        ("written where it stopped", true, false),
        ("stopped by an earlier build", false, true),
        ("written where an earlier build stopped", true, true),
    ] {
        let path = tmp.path().join(name).join("state.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 0032 creates `rounds`: with the table already there the creation
        // stops at 31, after the steps before it committed.
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE rounds (id INTEGER)")
            .unwrap();
        let err = db::open(&path).unwrap_err().to_string();
        assert!(
            err.contains("from schema version 31 to 32"),
            "{name}: {err}"
        );
        assert_eq!(version(&path), 31);
        assert_eq!(migrating(&path), None, "{name}: a creation has no mark");
        assert!(pre_migration_backups(&path).is_empty(), "{name}");

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TABLE rounds").unwrap();
        if marked {
            conn.execute("INSERT INTO meta(key, value) VALUES ('creating', '31')", [])
                .unwrap();
        }
        if written {
            conn.execute(
                "INSERT INTO items(kind, title, search_title) VALUES ('task', 'kept', 'kept')",
                [],
            )
            .unwrap();
        }
        drop(conn);
        drop(db::open(&path).unwrap());
        assert_eq!(version(&path), db::schema_version(), "{name}");
        assert_eq!(migrating(&path), None, "{name}: the creation is done");
        assert_eq!(
            meta(&path, "creating"),
            None,
            "{name}: no earlier mark left"
        );
        let pre = pre_migration_backups(&path);
        if written {
            assert_eq!(pre.len(), 1, "{name}: {pre:?}");
            assert_eq!(version(&pre[0]), 31);
            let title: String = Connection::open(&pre[0])
                .unwrap()
                .query_row("SELECT title FROM items", [], |r| r.get(0))
                .unwrap();
            assert_eq!(title, "kept", "{name}");
        } else {
            assert!(pre.is_empty(), "{name}: {pre:?}");
        }
    }
}

/// Opens the database at `path` while another connection opens it too, and
/// how long that took (of an open that failed, its last try). An open waits
/// as long as the other's migration moves, but one step of it, or its
/// reindex, may take longer than the whole wait on a loaded disk: refused
/// after that, it tries again (#861, #892, [`past_the_lock`]); refused
/// before it, it failed.
fn open_past_the_lock(path: &Path) -> (nomd_core::Result<()>, Duration) {
    let started = Instant::now();
    match past_the_lock(BUSY_WAIT, || db::open(path).map(drop)) {
        Ok(()) => (Ok(()), started.elapsed()),
        Err((e, waited)) => (Err(e), waited),
    }
}

/// What each open did and how long it took, for a failure's message.
fn said(opened: &[(nomd_core::Result<()>, Duration)]) -> String {
    opened
        .iter()
        .enumerate()
        .map(|(i, (r, took))| match r {
            Ok(()) => format!("open {i}: ok in {took:?}"),
            Err(e) => format!("open {i}: failed in {took:?}: {e} ({e:?})"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// #476: putting a new file in WAL reads its header and then takes the
/// write lock to change it, and SQLite answers a lock asked for while
/// reading at once, without the busy handler. Two opens of a file that
/// does not exist yet failed nearly every time, one of them with
/// "database is locked" after a millisecond or two. They wait for it now
/// (with the lock held by another connection, which failed every time:
/// the unit test `a_new_file_goes_to_wal_once_the_connection_holding_it_lets_go`
/// in db/tests.rs). An open refused before a whole wait fails the test
/// ([`open_past_the_lock`]).
#[test]
fn two_connections_creating_a_new_file_both_open_it() {
    let tmp = tempfile::tempdir().unwrap();
    for round in 0..5 {
        let path = tmp.path().join(format!("new-{round}.db"));
        let together = std::sync::Arc::new(std::sync::Barrier::new(2));
        let opens: Vec<_> = (0..2)
            .map(|_| {
                let (path, together) = (path.clone(), together.clone());
                std::thread::spawn(move || {
                    together.wait();
                    open_past_the_lock(&path)
                })
            })
            .collect();
        let opened: Vec<_> = opens.into_iter().map(|o| o.join().unwrap()).collect();
        assert!(
            opened.iter().all(|(r, _)| r.is_ok()),
            "round {round}: {}",
            said(&opened)
        );
        assert_eq!(version(&path), db::schema_version());
    }
}

/// #476: an open with a deadline (a hook's) waits for nothing past it.
/// Here another connection holds the write lock the whole time, of an old
/// database and of one whose search index another nomd built: `open`
/// waits for it a whole busy timeout (5 s) to migrate or to reindex, this
/// one until its deadline. How it waits while another connection's
/// migration moves, and gives up when it stops, is in db/tests.rs.
#[test]
fn an_open_with_a_deadline_waits_no_longer_than_it() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("old.db");
    let reindexed = tmp.path().join("reindexed.db");
    drop(old_database(&old, 10));
    drop(db::open(&reindexed).unwrap());
    Connection::open(&reindexed)
        .unwrap()
        .execute(
            "UPDATE meta SET value = 'another' WHERE key = 'search_version'",
            [],
        )
        .unwrap();
    for path in [&old, &reindexed] {
        let blocker = Connection::open(path).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = Instant::now();
        let err = db::open_until(path, started + Duration::from_millis(300))
            .map(drop)
            .unwrap_err();
        let took = started.elapsed();
        blocker.execute_batch("ROLLBACK").unwrap();
        drop(blocker);
        assert!(err.to_string().contains("database is locked"), "{err}");
        assert!(
            took < Duration::from_secs(2),
            "{}: {took:?}",
            path.display()
        );
        // Let go, it opens.
        drop(db::open_until(path, Instant::now() + Duration::from_secs(5)).unwrap());
    }
    assert_eq!(version(&old), db::schema_version());
}

/// #476: the newest pre-v<N> copy says nothing about the database: one at
/// an older version than it may come from another database once at the
/// same path, deleted and created again by an older binary. A migration
/// takes its copy all the same, also with the old copy held by another
/// connection. Before, that copy was taken for one a migration from its
/// version left when it stopped midway, and the database went without
/// one; reading it waited for that connection, past a hook's deadline.
/// A migration that stops midway is told by its mark now
/// (`a_migration_failing_midway_keeps_the_copy_it_started_from`).
#[test]
fn a_database_past_its_newest_copy_gets_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    drop(old_database(&path, 10));
    let dir = tmp.path().join(db::BACKUP_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join(format!("pre-v{}-20261201-000000.db", db::schema_version()));
    drop(old_database(&copy, 5));
    let whole = Connection::open(&copy).unwrap();
    whole
        .execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
             UPDATE items SET title = title;",
        )
        .unwrap();
    let started = Instant::now();
    drop(db::open_until(&path, started + Duration::from_millis(300)).unwrap());
    drop(whole);
    assert_eq!(version(&path), db::schema_version());
    let copies = pre_migration_backups(&path);
    assert_eq!(copies.len(), 2, "{copies:?}");
    assert_eq!(
        version(&copies[0]),
        10,
        "a copy at the version it migrated from"
    );
}

/// Until v17 a decision or note could be in progress or blocked, with a
/// task, bug or debt open under it, and superseded by another item (#246).
/// 0018 discards what is superseded, after recreating the trigger that
/// refuses to close an item with work open under it: the migration
/// aborted, and every open failed. While that work is open the decision or
/// note still holds: it goes back to open, in the history, and the work
/// under it is left as it was. One with only closed work or knowledge
/// under it is discarded, as 0018 does.
#[test]
fn superseded_knowledge_with_work_open_under_it_goes_back_to_open() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 17);
    conn.execute_batch(
        "INSERT INTO items(id, kind, title, status, blocked_reason, parent_id,
                           claimed_by, claimed_at, closed_at, search_title) VALUES
           (2, 'decision', 'Use X', 'in_progress', NULL, NULL,
            'session-1', '2026-12-01T00:00:00Z', NULL, 'use x'),
           (3, 'task', 'Do X', 'open', NULL, 2, NULL, NULL, NULL, 'do x'),
           (4, 'note', 'X measured', 'blocked', 'waits on Y', NULL, NULL, NULL, NULL, 'x measured'),
           (5, 'bug', 'X fails', 'in_progress', NULL, 4,
            'session-1', '2026-12-01T00:00:00Z', NULL, 'x fails'),
           (6, 'decision', 'Use W', 'in_progress', NULL, NULL, NULL, NULL, NULL, 'use w'),
           (7, 'task', 'Did W', 'done', NULL, 6, NULL, NULL, '2026-12-01T00:00:00Z', 'did w'),
           (8, 'note', 'On W', 'open', NULL, 6, NULL, NULL, NULL, 'on w'),
           (9, 'decision', 'Use Z instead', 'open', NULL, NULL, NULL, NULL, NULL, 'use z instead');
         INSERT INTO links(src_id, dst_id, kind) VALUES
           (9, 2, 'supersedes'), (9, 4, 'supersedes'), (9, 6, 'supersedes');",
    )
    .unwrap();
    drop(conn);

    let s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    let status_change = |id| {
        s.item_events(id)
            .unwrap()
            .into_iter()
            .filter(|e| e.field.as_deref() == Some("status"))
            .map(|e| (e.old_value, e.new_value))
            .collect::<Vec<_>>()
    };
    let changed = |from: &str, to: &str| vec![(Some(from.to_owned()), Some(to.to_owned()))];

    let two = s.get_item(2).unwrap();
    assert_eq!((two.status, two.claimed_by), (Status::Open, None));
    assert_eq!(status_change(2), changed("in_progress", "open"));
    let four = s.get_item(4).unwrap();
    assert_eq!((four.status, four.blocked_reason), (Status::Open, None));
    assert_eq!(status_change(4), changed("blocked", "open"));
    // The work under them is left as it was.
    assert_eq!(s.get_item(3).unwrap().status, Status::Open);
    let five = s.get_item(5).unwrap();
    assert_eq!(
        (five.status, five.claimed_by.as_deref()),
        (Status::InProgress, Some("session-1"))
    );
    // Closed work and a note under it do not hold it.
    let six = s.get_item(6).unwrap();
    assert_eq!(six.status, Status::Discarded);
    assert!(six.closed_at.is_some());
    assert_eq!(status_change(6), changed("in_progress", "discarded"));
    assert_eq!(s.get_item(8).unwrap().status, Status::Open);
}

/// #295: until v17 a claim left the item open. 0018 keeps those rows, and
/// its trigger refuses to change their kind. `verify` finds the claims and,
/// with `fix`, releases them, in the history; the claim of started work
/// stays. A decision left in a state of work is reported, not changed.
#[test]
fn a_claim_on_an_open_item_from_before_0018_is_released_by_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 17);
    conn.execute_batch(
        "INSERT INTO sessions(id, started_at, ended_at) VALUES
           (1, '2020-01-01T00:00:00Z', '2020-01-02T00:00:00Z');
         INSERT INTO items(id, kind, title, status, claimed_by, claimed_at, search_title) VALUES
           (2, 'task', 'By name', 'open', 'cli', strftime('%Y-%m-%dT%H:%M:%SZ','now'), 'by name'),
           (3, 'task', 'Ended', 'open', 'session-1', '2020-01-01T00:00:00Z', 'ended'),
           (4, 'note', 'Known', 'open', 'cli', '2020-01-01T00:00:00Z', 'known'),
           (5, 'bug', 'Started', 'in_progress', 'cli',
            strftime('%Y-%m-%dT%H:%M:%SZ','now'), 'started'),
           (6, 'decision', 'Decided', 'open', NULL, NULL, 'decided');",
    )
    .unwrap();
    drop(conn);

    let mut s = open(&path);
    // As an edit outside the core would leave it.
    s.connection()
        .execute_batch(
            "INSERT INTO meta(key, value) VALUES ('restoring', '1');
             UPDATE items SET status = 'in_progress' WHERE id = 6;
             DELETE FROM meta WHERE key = 'restoring';",
        )
        .unwrap();
    let to_bug = || ItemPatch {
        kind: Some(Kind::Bug),
        ..ItemPatch::default()
    };
    assert!(s.update_item(2, to_bug()).is_err(), "the trigger refuses");

    let run = |s: &mut Store, fix| {
        s.verify(None, VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .filter(|f| ["claims", "item states"].contains(&f.check))
            .collect::<Vec<_>>()
    };
    let found = run(&mut s, false);
    // Each once: neither as a claim of an ended session nor as an old one.
    assert_eq!(found.len(), 2, "{found:?}");
    let state = found.iter().find(|f| f.check == "item states").unwrap();
    assert!(state.message.contains("#6 (decision, in_progress)"));
    assert!(!state.fixable);
    let claims = found.iter().find(|f| f.check == "claims").unwrap();
    assert!(claims.message.ends_with("#2, #3, #4"), "{claims:?}");
    assert!(claims.fixable && !claims.fixed);

    let fixed = run(&mut s, true);
    assert!(fixed.iter().any(|f| f.check == "claims" && f.fixed));
    for (id, holder) in [(2, "cli"), (3, "session-1"), (4, "cli")] {
        let item = s.get_item(id).unwrap();
        assert_eq!((item.status, item.claimed_by), (Status::Open, None));
        let events = s.item_events(id).unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.field.as_deref() == Some("claimed_by")
                    && e.old_value.as_deref() == Some(holder)
                    && e.new_value.is_none()),
            "{events:?}"
        );
    }
    assert_eq!(s.get_item(5).unwrap().claimed_by.as_deref(), Some("cli"));
    s.update_item(2, to_bug()).unwrap();

    // What the finding says to do settles it.
    assert_eq!(s.get_item(6).unwrap().status, Status::InProgress);
    s.set_status(6, Status::Open, None).unwrap();
    assert_eq!(run(&mut s, false), []);
}

/// #362: 0026 keeps with each handoff the files it named. A handoff
/// recorded before takes the files of the session's last hook, those of
/// its end when nomd wrote it: resumed with nothing new, the session keeps
/// its automatic handoff. Without them, its files read as new.
#[test]
fn a_handoff_before_0026_names_the_files_of_the_sessions_last_hook() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 25);
    conn.execute_batch(
        "INSERT INTO sessions(id, external_id, ended_at, summary, next_step, handoff_source,
                              start_files, files, start_commit, commit_hash, handoff_commit)
         VALUES (1, 'claude-old', '2026-12-01T00:00:00Z', 'last request: \"x\"', 'check',
                 'draft', '', 'src/a.rs', 'aaa', 'aaa', 'aaa'),
                (2, 'claude-none', '2026-12-01T00:00:00Z', NULL, NULL, NULL,
                 '', 'src/b.rs', 'aaa', 'aaa', NULL);",
    )
    .unwrap();
    drop(conn);

    let mut s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    let named = |s: &Store, id: i64| -> Option<String> {
        s.connection()
            .query_row(
                "SELECT handoff_files FROM sessions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(named(&s, 1).as_deref(), Some("src/a.rs"));
    assert_eq!(named(&s, 2), None, "no handoff");

    s.start_session(Some("claude-old")).unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(1).unwrap().unwrap();
    assert_eq!(h.summary.as_deref(), Some("last request: \"x\""));
    assert_eq!(h.next_step.as_deref(), Some("check"));
}

/// Every row of items, as the rebuild must keep it.
fn item_rows(conn: &Connection) -> Vec<Vec<Option<String>>> {
    let cols = "id, kind, title, body, status, blocked_reason, priority, parent_id, archived, \
                permanent, origin_branch, claimed_by, claimed_at, search_title, search_body, \
                created_at, updated_at, closed_at, due, every, resolution";
    let mut stmt = conn
        .prepare(&format!("SELECT {cols} FROM items ORDER BY id"))
        .unwrap();
    stmt.query_map([], |r| {
        (0..21)
            .map(|i| {
                r.get::<_, rusqlite::types::Value>(i).map(|v| match v {
                    rusqlite::types::Value::Null => None,
                    rusqlite::types::Value::Integer(n) => Some(n.to_string()),
                    rusqlite::types::Value::Text(t) => Some(t),
                    other => Some(format!("{other:?}")),
                })
            })
            .collect()
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

/// #591, #555: 0027 rebuilds items for the statuses review and
/// awaiting_owner. Rows, links and their foreign keys, the full-text index,
/// the to-do view and the rules on items come through it whole; the
/// connection has foreign keys on again after it; and the new statuses
/// are taken, with their rules.
#[test]
fn items_rebuilt_by_0027_keep_their_rows_links_search_and_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 26);
    conn.execute_batch(
        "INSERT INTO items(id, kind, title, body, status, blocked_reason, parent_id,
                           search_title, search_body, claimed_by, claimed_at)
         VALUES (2, 'task', 'parent', 'quokka body', 'open', NULL, NULL, 'parent',
                 'quokka body', NULL, NULL),
                (3, 'task', 'child', NULL, 'blocked', 'the vendor', 2, 'child', NULL,
                 'session-1', '2026-12-01T00:00:00Z'),
                (4, 'note', 'a note', 'kept as written', 'open', NULL, NULL, 'a note',
                 'kept as written', NULL, NULL),
                (6, 'task', 'free', NULL, 'open', NULL, NULL, 'free', NULL, NULL, NULL);
         INSERT INTO items(id, kind, title, status, closed_at, resolution, search_title,
                           search_body)
         VALUES (5, 'bug', 'fixed', 'done', '2026-12-02T00:00:00Z', 'wombat fix', 'fixed',
                 'wombat fix');
         INSERT INTO links(src_id, dst_id, kind) VALUES (5, 2, 'related'), (3, 1, 'blocks');",
    )
    .unwrap();
    let before = item_rows(&conn);
    drop(conn);

    // The migration alone: opening the database refreshes the search
    // columns.
    let mut migrated = Connection::open(&path).unwrap();
    db::migrate(&mut migrated).unwrap();
    assert_eq!(version(&path), db::schema_version());
    assert_eq!(item_rows(&migrated), before);
    drop(migrated);
    let mut s = open(&path);
    let c = s.connection();
    let on: bool = c
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert!(on, "foreign keys on again");
    let broken: i64 = c
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0);
    c.execute(
        "INSERT INTO items_fts(items_fts) VALUES ('integrity-check')",
        [],
    )
    .unwrap();
    let hits = |s: &Store, q: &str| -> Vec<i64> {
        s.search(q, 10).unwrap().iter().map(|i| i.id).collect()
    };
    assert_eq!(hits(&s, "quokka"), [2]);
    assert_eq!(hits(&s, "wombat"), [5]);
    let todo: Vec<i64> = s.todo().unwrap().iter().map(|i| i.id).collect();
    assert_eq!(todo, [6], "#1 waits on #3, #2 on its child");
    // Rules kept: links still refer to items, the deleted are refused.
    assert!(
        c.execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (1, 99, 'related')",
            []
        )
        .is_err()
    );
    assert!(c.execute("DELETE FROM items WHERE id = 4", []).is_err());
    // The new statuses, with their rules.
    let e = c
        .execute("UPDATE items SET status = 'review' WHERE id = 2", [])
        .unwrap_err()
        .to_string();
    assert!(e.contains("goes to review"), "{e}");
    let e = c
        .execute(
            "UPDATE items SET status = 'awaiting_owner' WHERE id = 2",
            [],
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("CHECK constraint failed"), "{e}");
    c.execute(
        "UPDATE items SET status = 'awaiting_owner', blocked_reason = 'which?',
                          choices = 'a' || char(9) || 'one' || char(10) || 'b' || char(9)
          WHERE id = 2",
        [],
    )
    .unwrap();
    let i = s.get_item(2).unwrap();
    assert_eq!(i.status, Status::AwaitingOwner);
    assert_eq!(i.choices.len(), 2);
    assert_eq!(i.choices[0].text.as_deref(), Some("one"));
    assert_eq!(i.choices[1].text, None);
    // The connection writes as before.
    s.set_status(1, Status::Discarded, None).unwrap();
}

/// A row that broke a foreign key before 0027 is not the rebuild's doing:
/// the database still migrates (verify names it), where a rebuild that
/// broke one would be refused and leave it at v26.
#[test]
fn a_foreign_key_broken_before_0027_does_not_stop_it() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 26);
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO links(src_id, dst_id, kind) VALUES (1, 42, 'related');",
    )
    .unwrap();
    drop(conn);
    let s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    let broken: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 1);
}

/// #421: 0028 keeps with each archived markdown file the worktree it left.
/// A row archived before keeps everything it had, with no worktree: put
/// back, it goes into the worktree asking, as before, and the answer is
/// its path alone.
#[test]
fn a_markdown_file_archived_before_0028_goes_back_into_the_worktree_asking() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 27);
    let text = "# Notas\n\n- Uma nota.\n";
    conn.execute(
        "INSERT INTO md_files(id, path, sha256, bytes, lines, parts, archive_path, status,
                              note, category, summary)
         VALUES (1, 'docs/notas.md', ?1, 21, 3, 1,
                 'abcdef012345/docs/notas.md', 'converted', 'note #9', 'other', 'Notas.')",
        [nomd_core::text::sha256_hex(text.as_bytes())],
    )
    .unwrap();
    drop(conn);

    let mut s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    let f = s.md_file(1).unwrap();
    assert_eq!(
        (
            f.path.as_str(),
            f.status,
            f.note.as_deref(),
            f.category,
            f.summary.as_deref(),
            f.parts,
        ),
        (
            "docs/notas.md",
            MdStatus::Converted,
            Some("note #9"),
            Some(MdCategory::Other),
            Some("Notas."),
            1
        )
    );
    assert_eq!(f.worktree, None);

    let archive = s.md_archive_dir().unwrap();
    let copy = archive.join(&f.archive_path);
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, text).unwrap();
    let asking = tmp.path().join("work");
    std::fs::create_dir_all(&asking).unwrap();
    let said = s.md_restore(&asking, &archive, 1, None).unwrap();
    assert_eq!(said, "docs/notas.md");
    assert_eq!(
        std::fs::read_to_string(asking.join("docs/notas.md")).unwrap(),
        text
    );
    let f = s.md_file(1).unwrap();
    assert_eq!(
        (f.status, f.note.as_deref()),
        (MdStatus::Restored, Some("note #9"))
    );
}

/// #644: 0030 keeps who opened each session. Before it, a released nomd
/// opened sessions with an id only from Claude Code's hooks: those are
/// taken as theirs, and the guess of a process that does not know its
/// session still finds them. A handoff recorded apart, with no id, was
/// opened by neither. OpenCode's (`ses_…`), which a nomd built during
/// #644 opened, are OpenCode's: its server's, or its hooks' when one of
/// the hooks that open a session ran in it (the session's log has the
/// entry of a SessionStart or a UserPromptSubmit); not when only a hook
/// that goes into an open session did (review of 0b253b4: that nomd's
/// Stop went into one its server had opened). Claude Code's server does
/// not guess them.
#[test]
fn a_session_with_an_id_before_0030_was_opened_by_claude_codes_hooks() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 29);
    conn.execute_batch(
        "INSERT INTO sessions(id, external_id, ended_at)
         VALUES (1, 'cc-old', NULL), (2, NULL, '2026-12-01T00:00:00Z'),
                (3, 'ses_server', NULL), (4, 'ses_plugin', NULL),
                (5, 'ses_stopped', NULL), (6, 'ses_started', NULL);
         INSERT INTO calls(session_id, via, name, seen_event, seen_injection, at)
         VALUES (3, 'mcp', 'claim', 0, 0, '2026-12-18T00:00:00Z'),
                (4, 'hook', 'UserPromptSubmit', 0, 0, '2026-12-18T00:00:00Z'),
                (5, 'mcp', 'claim', 0, 0, '2026-12-18T00:00:00Z'),
                (5, 'hook', 'Stop', 0, 0, '2026-12-18T00:00:00Z'),
                (5, 'hook', 'PreCompact', 0, 0, '2026-12-18T00:00:00Z'),
                (5, 'hook', 'SessionEnd', 0, 0, '2026-12-18T00:00:00Z'),
                (6, 'hook', 'SessionStart startup', 0, 0, '2026-12-18T00:00:00Z');",
    )
    .unwrap();
    drop(conn);

    let mut s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    let mut stmt = s
        .connection()
        .prepare("SELECT id, harness, opened_by FROM sessions ORDER BY id")
        .unwrap();
    let rows: Vec<(i64, Option<String>, Option<String>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(stmt);
    assert_eq!(
        rows,
        [
            (1, Some("claude".into()), Some("hook".into())),
            (2, None, None),
            (3, Some("opencode".into()), Some("mcp".into())),
            (4, Some("opencode".into()), Some("hook".into())),
            (5, Some("opencode".into()), Some("mcp".into())),
            (6, Some("opencode".into()), Some("hook".into())),
        ]
    );
    // Who ended one before 0030 is not known (review of 650dd97): no
    // server reopens it as one its last server ended.
    let ended_by: Option<String> = s
        .connection()
        .query_row("SELECT ended_by FROM sessions WHERE id = 2", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(ended_by, None);
    let first = s.see_session(SessionKey::Id(1)).unwrap().unwrap();
    assert_eq!(first.opened_by, Some(SessionBy::Hook));
    assert_eq!(s.ensure_session().unwrap(), 1);
    assert_eq!(s.newest_open_session(Some("opencode")).unwrap(), Some(6));
}

/// #664: 0033 marks nothing (review of 6146d08). The owner's answer to
/// wait, as it was written before 0033 (status, reason, alternatives taken
/// off and body, in one write), and a wait put by hand from the terminal
/// with the same texts (a `set_status`, then an `update_item` in the same
/// second) leave the same events: the log does not keep where a write
/// starts and ends. Neither is the owner's to release by the go-ahead, so
/// one put there by someone else is not; both stay blocked with their
/// reason, out of "Told to wait", and leave the wait as any blocked work
/// does (a move on the item's page, #667). The schema holds the mark to the
/// wait.
#[test]
fn what_waited_before_0033_is_not_taken_for_the_owners_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 32);
    let why = "the owner chose to wait (2026-12-14): wait: until you release it";
    let answered = "Context.\n\nOwner's answer (2026-12-14, web) to: Now?\n\
                    b) wait: until you release it [keeps it waiting]";
    conn.execute(
        "INSERT INTO items(id, kind, title, search_title, status, blocked_reason, body)
         VALUES (2, 'task', 'told', 'told', 'blocked', ?1, ?2),
                (3, 'task', 'by hand', 'by hand', 'blocked', ?1, ?2)",
        [why, answered],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO events(target_type, target_id, action, field, old_value, new_value,
                            branch, at)
         VALUES ('item', '2', 'update', 'status', 'awaiting_owner', 'blocked', 'main', ?3),
                ('item', '2', 'update', 'blocked_reason', 'Now?', ?1, 'main', ?3),
                ('item', '2', 'update', 'choices', 'a\tnow\nb\twait', NULL, 'main', ?3),
                ('item', '2', 'update', 'body', 'Context.', ?2, 'main', ?3),
                ('item', '3', 'update', 'status', 'awaiting_owner', 'blocked', 'main', ?3),
                ('item', '3', 'update', 'blocked_reason', 'Now?', ?1, 'main', ?3),
                ('item', '3', 'update', 'choices', 'a\tnow\nb\twait', NULL, 'main', ?3),
                ('item', '3', 'update', 'body', 'Context.', ?2, 'main', ?3)",
        rusqlite::params![why, answered, "2026-12-14T10:00:00Z"],
    )
    .unwrap();
    drop(conn);

    let mut s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    assert!(s.owner_waits().unwrap().is_empty());
    for id in [2, 3] {
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.blocked_reason.as_deref(), i.owner_wait),
            (Status::Blocked, Some(why), false),
            "#{id}"
        );
        let e = s
            .answer_owner(id, &nomd_core::OwnerAnswer::Release(None), "web", false)
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("only an item the owner told to wait"),
            "{e}"
        );
        s.set_status(id, Status::Open, None).unwrap();
        assert_eq!(s.get_item(id).unwrap().status, Status::Open);
    }
    // The schema holds the mark to the wait.
    let e = s
        .connection()
        .execute("UPDATE items SET owner_wait = 1 WHERE id = 2", [])
        .unwrap_err();
    assert!(e.to_string().contains("CHECK"), "{e}");
}

/// 0034 rebuilds `events` to take the targets of a review round's writes
/// (#431, review of ea568ec): every row kept as it was (its id, its
/// conversation, its mark of a reverted write), the indexes there, and
/// still append-only: only `reverted_at` set, once, and nothing deleted.
#[test]
fn events_rebuilt_by_0034_keep_their_rows_and_take_a_rounds_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 33);
    conn.execute_batch(
        "INSERT INTO events(id, target_type, target_id, action, field, old_value, new_value,
                            branch, at, agent)
         VALUES (7, 'item', '1', 'create', NULL, NULL, 'kept', 'main',
                 '2026-12-01T00:00:00Z', NULL),
                (9, 'item', '1', 'update', 'status', 'open', 'done', 'feat',
                 '2026-12-02T00:00:00Z', 'agent-1');
         UPDATE events SET reverted_at = '2026-12-03T00:00:00Z' WHERE id = 9;",
    )
    .unwrap();
    let refused = conn.execute(
        "INSERT INTO events(target_type, target_id, action) VALUES ('round', '1', 'create')",
        [],
    );
    assert!(refused.is_err(), "33 knows no round");
    let rows = |conn: &Connection| -> Vec<Vec<Option<String>>> {
        let mut stmt = conn
            .prepare(
                "SELECT CAST(id AS TEXT), target_type, target_id, action, field, old_value,
                        new_value, branch, at, reverted_at, agent
                   FROM events ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| (0..11).map(|i| r.get(i)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let before = rows(&conn);
    drop(conn);

    let s = open(&path);
    assert_eq!(version(&path), db::schema_version());
    let conn = s.connection();
    assert_eq!(rows(conn), before);
    for target in ["round", "round_batch", "round_candidate"] {
        conn.execute(
            "INSERT INTO events(target_type, target_id, action) VALUES (?1, '1', 'create')",
            [target],
        )
        .unwrap();
    }
    assert!(conn.execute("DELETE FROM events WHERE id = 7", []).is_err());
    assert!(
        conn.execute("UPDATE events SET new_value = 'x' WHERE id = 7", [])
            .is_err()
    );
    assert!(
        conn.execute("UPDATE events SET reverted_at = 'now' WHERE id = 9", [])
            .is_err(),
        "reverted once"
    );
    conn.execute("UPDATE events SET reverted_at = 'now' WHERE id = 7", [])
        .unwrap();
    let indexes: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'events' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        indexes,
        ["events_branch", "events_session", "events_target"]
    );
}

/// #294: the update that marks an event as reverted changes nothing else,
/// whatever the column, `agent` (0017) included. The columns come from the
/// table: one added later without the trigger fails here.
#[test]
fn an_event_is_marked_reverted_with_no_other_column_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 39);
    conn.execute_batch(
        "INSERT INTO events(id, target_type, target_id, action, agent)
         VALUES (7, 'item', '1', 'create', 'agent-1'), (8, 'item', '1', 'update', NULL),
                (9, 'item', '1', 'update', 'agent-1');",
    )
    .unwrap();
    let forge = "UPDATE events SET reverted_at = 'now', agent = 'forged' WHERE id = ";
    conn.execute(&format!("{forge}9"), [])
        .expect("39 let the agent change");
    drop(conn);

    let s = open(&path);
    let conn = s.connection();
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('events') WHERE name <> 'reverted_at'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(columns.iter().any(|c| c == "agent"), "{columns:?}");
    for column in &columns {
        let value = match column.as_str() {
            "id" | "session_id" => "1000",
            _ => "'forged'",
        };
        for id in [7, 8] {
            let e = conn
                .execute(
                    &format!(
                        "UPDATE events SET reverted_at = 'now', {column} = {value} WHERE id = {id}"
                    ),
                    [],
                )
                .expect_err(column);
            assert!(e.to_string().contains("append-only"), "{column}: {e}");
        }
    }
    let marked = conn
        .execute(
            "UPDATE events SET reverted_at = 'now' WHERE id IN (7, 8)",
            [],
        )
        .unwrap();
    assert_eq!(marked, 2);
}

/// What a user of the release with schema `version` (3, 10 or 14) could
/// have in the database: rows in every table of that schema, and every
/// column with a value in some row, so a copy that leaves one out shows.
/// The older the schema, the fewer columns: what a later migration added
/// is filled in apart.
fn fill_released(conn: &Connection, version: usize) {
    conn.execute_batch(
        "INSERT INTO meta(key, value) VALUES ('base_branch', 'main');
         INSERT INTO branches(name, worktree, state, created_at, resolved_at, start_commit) VALUES
           ('feature/a', '/repo-a', 'merged', '2026-12-01T00:00:00Z', '2026-12-02T00:00:00Z', 'aaa'),
           ('feature/b', '/repo-b', 'active', '2026-12-03T00:00:00Z', NULL, 'bbb');
         INSERT INTO sessions(id, external_id, started_at, ended_at, summary, next_step, branch,
                              worktree, commit_hash, context_epoch, handoff_event) VALUES
           (1, 'claude-1', '2026-12-01T00:00:00Z', '2026-12-01T01:00:00Z', 'Made A', 'Make B',
            'main', '/repo', 'aaa', 2, 3),
           (2, 'claude-2', '2026-12-02T00:00:00Z', '2026-12-02T01:00:00Z', 'Made B', 'Make C',
            'feature/b', '/repo-b', 'bbb', 0, 5),
           (3, NULL, strftime('%Y-%m-%dT%H:%M:%SZ','now'), NULL, NULL, NULL,
            'main', '/repo', 'ccc', 0, NULL);
         INSERT INTO items(id, kind, title, body, status, blocked_reason, priority, parent_id,
                           archived, permanent, origin_branch, claimed_by, claimed_at,
                           search_title, search_body, created_at, updated_at, closed_at) VALUES
           (2, 'task', 'Phase', 'The body', 'open', NULL, 1, NULL, 0, 1, 'main', NULL, NULL,
            'phase', 'body', '2026-12-01T00:00:00Z', '2026-12-01T00:00:01Z', NULL),
           (3, 'bug', 'Under it', NULL, 'in_progress', NULL, 0, 2, 0, 0, 'feature/b',
            'session-3', strftime('%Y-%m-%dT%H:%M:%SZ','now'), 'under', NULL,
            '2026-12-01T00:00:00Z', strftime('%Y-%m-%dT%H:%M:%SZ','now'), NULL),
           (4, 'debt', 'Waits', NULL, 'blocked', 'the vendor', 3, NULL, 0, 0, NULL, NULL, NULL,
            'waits', NULL, '2026-12-01T00:00:00Z', '2026-12-01T00:00:02Z', NULL),
           (5, 'task', 'Finished', 'Text' || char(10) || 'Done: it', 'done', NULL, 2, NULL, 1, 0,
            NULL, NULL, NULL, 'finish', 'text done', '2026-12-01T00:00:00Z',
            '2026-12-02T00:00:00Z', '2026-12-02T00:00:00Z'),
           (6, 'task', 'Finished twice', NULL, 'discarded', NULL, 2, NULL, 0, 0,
            NULL, NULL, NULL, 'finish twice', NULL, '2026-12-01T00:00:00Z',
            '2026-12-02T00:00:00Z', '2026-12-02T00:00:00Z'),
           (7, 'note', 'Holds', NULL, 'open', NULL, 2, NULL, 0, 0, NULL, NULL, NULL,
            'hold', NULL, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL),
           (8, 'decision', 'Use X', NULL, 'done', NULL, 2, NULL, 1, 0, NULL, NULL, NULL,
            'use x', NULL, '2026-12-01T00:00:00Z', '2026-12-02T00:00:00Z',
            '2026-12-02T00:00:00Z'),
           (9, 'decision', 'Use Y', NULL, 'done', NULL, 2, NULL, 0, 0, NULL, NULL, NULL,
            'use y', NULL, '2026-12-01T00:00:00Z', '2026-12-02T00:00:00Z',
            '2026-12-02T00:00:00Z');
         INSERT INTO links(src_id, dst_id, kind, created_at) VALUES
           (3, 4, 'blocks', '2026-12-01T00:00:00Z'), (2, 7, 'related', '2026-12-01T00:00:01Z'),
           (8, 9, 'supersedes', '2026-12-01T00:00:02Z'),
           (6, 5, 'duplicates', '2026-12-01T00:00:03Z');
         INSERT INTO refs(item_id, kind, value) VALUES
           (2, 'file', 'src/a.rs'), (2, 'commit', 'aaa'), (3, 'url', 'https://example.com/a');
         INSERT INTO tags(item_id, name) VALUES (2, 'storage'), (3, 'storage');
         INSERT INTO rules(id, scope, text, active, always, origin_branch, search_text,
                           created_at, updated_at) VALUES
           (1, 'project', 'Always this', 1, 1, 'main', 'always this',
            '2026-12-01T00:00:00Z', '2026-12-01T00:00:01Z'),
           (2, 'src/**', 'No longer', 0, 0, NULL, 'no longer',
            '2026-12-01T00:00:00Z', '2026-12-01T00:00:02Z');
         INSERT INTO events(id, target_type, target_id, action, field, old_value, new_value,
                            session_id, branch, at, reverted_at) VALUES
           (1, 'item', '2', 'create', NULL, NULL, 'Phase', 1, NULL, '2026-12-01T00:00:00Z', NULL),
           (2, 'link', '3:4:blocks', 'create', NULL, NULL, NULL, 1, NULL,
            '2026-12-01T00:00:01Z', NULL),
           (3, 'ref', '2', 'delete', 'file', 'src/old.rs', NULL, 1, NULL,
            '2026-12-01T00:00:02Z', NULL),
           (4, 'tag', '2', 'create', NULL, NULL, 'storage', 2, NULL, '2026-12-01T00:00:03Z', NULL),
           (5, 'item', '3', 'update', 'priority', '2', '0', 2, 'feature/b',
            '2026-12-01T00:00:04Z', '2026-12-01T00:00:05Z'),
           (6, 'rule', '1', 'create', NULL, NULL, 'Always this', NULL, NULL,
            '2026-12-01T00:00:06Z', NULL),
           (7, 'session', '1', 'update', 'summary', NULL, 'Made A', 1, NULL,
            '2026-12-01T00:00:07Z', NULL),
           -- With a gap in the ids: they stay as they were.
           (20, 'branch', 'feature/a', 'update', 'state', 'active', 'merged', NULL, NULL,
            '2026-12-02T00:00:00Z', NULL);
         INSERT INTO injections(id, session_id, origin, target_type, target_id, score, tokens,
                                at, epoch) VALUES
           (1, 1, 'start', 'rule', 1, NULL, 10, '2026-12-01T00:00:00Z', 0),
           (2, 1, 'prompt', 'item', 2, 1.5, 20, '2026-12-01T00:00:01Z', 1),
           (9, 2, 'pulled', 'session', 1, NULL, 30, '2026-12-02T00:00:00Z', 2),
           (10, NULL, 'pulled', 'item', 3, NULL, NULL, '2026-12-02T00:00:01Z', 0);",
    )
    .unwrap();
    if version >= 10 {
        conn.execute_batch(
            "INSERT INTO meta(key, value) VALUES ('brief', 'What the project is.');
             UPDATE meta SET value = '3' WHERE key = 'topics_version';
             INSERT INTO topics(name, description, distinctions, created_at, updated_at) VALUES
               ('storage', 'What is kept, and in which tables.', 'imported: not about files',
                '2026-12-01T00:00:00Z', '2026-12-01T00:00:01Z');
             INSERT INTO topic_aliases(alias, topic) VALUES ('database', 'storage');
             UPDATE sessions SET taken_over_at = '2026-12-02T00:30:00Z', taken_over_by = 2,
                    context_reset_at = '2026-12-01T00:30:00Z', last_prompt = 'do it',
                    activity_at = '2026-12-01T00:59:00Z', start_commit = '999',
                    start_files = 'src/z.rs', files = 'src/a.rs', transcript = '/gone/1.jsonl',
                    handoff_source = 'model', summarized_at = '2026-12-01T01:00:00Z',
                    handoff_commit = 'aaa'
              WHERE id = 1;
             INSERT INTO refs(item_id, kind, value) VALUES (2, 'image', 'shot.png');
             INSERT INTO events(id, target_type, target_id, action, field, new_value) VALUES
               (21, 'topic', 'storage', 'create', NULL, NULL),
               (22, 'project', 'brief', 'update', 'brief', 'What the project is.');
             UPDATE injections SET signals = 'cited,text' WHERE id = 2;",
        )
        .unwrap();
    }
    if version >= 14 {
        conn.execute_batch(
            "UPDATE injections SET via = 'UserPromptSubmit', message = 'do it',
                    text = '#2 Phase', title_only = 1 WHERE id = 2;
             INSERT INTO injections(id, session_id, origin, target_type, target_id, tokens,
                                    via, text, piece) VALUES
               (11, 1, 'stop', 'text', 0, 40, 'Stop', 'Record the session', 'stop');",
        )
        .unwrap();
    }
}

/// The tables with data of the database, each with its columns: not the
/// search index, nor the columns it is made of, which nomd writes again.
fn tables(conn: &Connection) -> Vec<(String, Vec<String>)> {
    conn.prepare(
        "SELECT t.name, c.name FROM sqlite_master t JOIN pragma_table_info(t.name) c
          WHERE t.type = 'table' AND t.name NOT LIKE '%\\_fts%' ESCAPE '\\'
            AND c.name NOT LIKE 'search\\_%' ESCAPE '\\'
          ORDER BY t.name, c.cid",
    )
    .unwrap()
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
    .unwrap()
    .map(Result::unwrap)
    .fold(Vec::new(), |mut all, (table, column)| {
        match all.last_mut() {
            Some((last, columns)) if *last == table => columns.push(column),
            _ => all.push((table, vec![column])),
        }
        all
    })
}

/// Every row of `table`, as text, with only `columns`.
fn rows(conn: &Connection, table: &str, columns: &[String]) -> BTreeSet<String> {
    let row: Vec<String> = columns
        .iter()
        .map(|c| format!("'{c}=' || quote({c})"))
        .collect();
    conn.prepare(&format!("SELECT {} FROM {table}", row.join(" || ' ' || ")))
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// #329: the way of who updates a released nomd: v0.1.0 left databases at
/// schema 3, v0.2.0 at 10 and v0.3.0 at 14. With rows in every table, the
/// migrations keep each one, in every column it had, but for what 0018
/// corrects (decisions closed as done), and leave the schema of a new
/// database, with nothing for `verify` to say. Before, 0006 and 0007
/// (`events`), 0010 (`refs`), 0014 and 0015 (`injections`), which copy a
/// table into a new one, only ran in the tests over empty tables.
#[test]
fn a_released_database_with_data_keeps_it_all() {
    let tmp = tempfile::tempdir().unwrap();
    let new = tmp.path().join("new.db");
    drop(db::open(&new).unwrap());
    for released in [3, 10, 14] {
        let path = tmp.path().join(format!("v{released}")).join("state.db");
        let files = path.parent().unwrap().join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("shot.png"), "image").unwrap();
        let conn = old_database(&path, released);
        if released < 11 {
            // 0001 as v0.1.0 and v0.2.0 had it: the to-do list was `ready`
            // (0011 renames it).
            let ready = db::MIGRATIONS[0]
                .split_once("CREATE VIEW todo AS")
                .map(|(_, view)| format!("DROP VIEW todo; CREATE VIEW ready AS{view}"))
                .unwrap();
            conn.execute_batch(&ready).unwrap();
        }
        fill_released(&conn, released);
        let before: Vec<_> = tables(&conn)
            .into_iter()
            .map(|(table, columns)| {
                for c in &columns {
                    let filled: bool = conn
                        .query_row(
                            &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {c} IS NOT NULL)"),
                            [],
                            |r| r.get(0),
                        )
                        .unwrap();
                    assert!(filled, "v{released}: no row fills {table}.{c}");
                }
                let rows = rows(&conn, &table, &columns);
                (table, columns, rows)
            })
            .collect();
        drop(conn);

        let mut s = open(&path);
        assert_eq!(version(&path), db::schema_version());
        assert_eq!(schema(&path), schema(&new), "v{released}");
        for (table, columns, before) in &before {
            let after = rows(s.connection(), table, columns);
            let changed: Vec<_> = before.difference(&after).collect();
            let added: Vec<_> = after.difference(before).collect();
            match table.as_str() {
                // #8 and #9, checked below.
                "items" => {
                    let is = |row: &str| row.starts_with("id=8 ") || row.starts_with("id=9 ");
                    assert!(
                        changed.len() == 2 && changed.iter().all(|r| is(r)),
                        "v{released}: {changed:#?}"
                    );
                    assert!(
                        added.len() == 2 && added.iter().all(|r| is(r)),
                        "v{released}: {added:#?}"
                    );
                }
                // The history of that: two of the status, one of `archived`.
                "events" => {
                    assert!(changed.is_empty(), "v{released}: {changed:#?}");
                    assert_eq!(added.len(), 3, "v{released}: {added:#?}");
                }
                // What nomd keeps for itself is added.
                "meta" => assert!(changed.is_empty(), "v{released}: {changed:#?}"),
                _ => assert!(
                    changed.is_empty() && added.is_empty(),
                    "v{released}, {table}: gone {changed:#?}, new {added:#?}"
                ),
            }
        }

        // 0018: what still holds is open again, what is superseded is not.
        let (holds, superseded) = (s.get_item(8).unwrap(), s.get_item(9).unwrap());
        assert_eq!((holds.status, holds.archived), (Status::Open, false));
        assert_eq!(superseded.status, Status::Discarded);
        assert_eq!(
            superseded.closed_at.as_deref(),
            Some("2026-12-02T00:00:00Z")
        );
        // 0007: a handoff with a later one was taken over by its session.
        let taken: Vec<(i64, Option<i64>)> = s
            .connection()
            .prepare("SELECT id, taken_over_by FROM sessions ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(taken, [(1, Some(2)), (2, None), (3, None)], "v{released}");

        let found = s
            .verify(
                None,
                VerifyOptions {
                    full: true,
                    fix: false,
                },
            )
            .unwrap();
        if released < 6 {
            // Before the topics (0006) a tag was any word: the person
            // registers it.
            assert_eq!(found.len(), 1, "v{released}: {found:#?}");
            assert_eq!(found[0].check, "topics");
        } else {
            assert_eq!(found, [], "v{released}");
        }
    }
}

//! Migrating old databases: one that more than one connection opens
//! (#243), one whose data a released migration does not handle (#246).

use std::path::Path;
use std::time::{Duration, Instant};

use nomd_core::{Actor, OpenedBy, Status, Store, db};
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
/// the schema of one migrated alone, and only one copy is taken.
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
            std::thread::spawn(move || db::open(&path).map(drop))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    blocker.execute_batch("ROLLBACK").unwrap();
    drop(blocker);
    for open in opens {
        open.join().unwrap().unwrap();
    }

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
/// place.
#[test]
fn a_migration_failing_midway_keeps_the_copy_it_started_from() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 10);
    // 0012 adds `injections.via`: with the column already there it fails,
    // after 0011 committed.
    conn.execute_batch("ALTER TABLE injections ADD COLUMN via TEXT")
        .unwrap();
    for _ in 0..4 {
        let err = db::open(&path).unwrap_err().to_string();
        // It says it is the migration, and which one.
        assert!(
            err.contains("from schema version 11 to 12") && err.contains("duplicate column"),
            "{err}"
        );
    }
    assert_eq!(version(&path), 11);
    let pre = pre_migration_backups(&path);
    assert_eq!(pre.len(), 1, "{pre:?}");
    assert_eq!(version(&pre[0]), 10);

    // With the cause gone it goes on from where it stopped, without
    // another copy.
    conn.execute_batch("ALTER TABLE injections DROP COLUMN via")
        .unwrap();
    drop(conn);
    drop(db::open(&path).unwrap());
    assert_eq!(version(&path), db::schema_version());
    let pre = pre_migration_backups(&path);
    assert_eq!(pre.len(), 1);
    assert_eq!(version(&pre[0]), 10);
}

/// A new database (version 0) has nothing to copy; a database opened by
/// two connections at once is created once. Under load, a connection
/// whose thread first read the version after the other had committed a
/// step took it for an old database at that version and copied it, 2
/// times in 1569 runs (#476): the creation's mark tells it now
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
            std::thread::spawn(move || {
                let started = Instant::now();
                (db::open(&path).map(drop), started.elapsed())
            })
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
    assert_eq!(creating(&path), None, "the creation is done");
}

/// The mark of a creation under way or stopped: the version it reached.
fn creating(path: &Path) -> Option<String> {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key = 'creating'", [], |r| {
            r.get(0)
        })
        .optional()
        .unwrap()
}

/// #476: a creation stopped midway is how another connection's creation
/// under way looks to one that first reads the database then: at that
/// version, with no copy before it. The open that goes on has nothing to
/// copy either, though from the version alone it is an old database at
/// that version: the creation's mark, the version it reached, tells it.
/// One whose mark is behind the version (an older binary, which does not
/// know it, migrated the database on) is an old database again, and gets
/// its copy.
#[test]
fn a_creation_stopped_midway_has_nothing_to_copy() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, moved_on) in [("stopped", false), ("moved on", true)] {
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
        assert_eq!(creating(&path).as_deref(), Some("31"), "{name}");
        assert!(pre_migration_backups(&path).is_empty(), "{name}");

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TABLE rounds").unwrap();
        if moved_on {
            conn.execute("UPDATE meta SET value = '30' WHERE key = 'creating'", [])
                .unwrap();
        }
        drop(conn);
        drop(db::open(&path).unwrap());
        assert_eq!(version(&path), db::schema_version(), "{name}");
        assert_eq!(creating(&path), None, "{name}: the creation is done");
        let pre = pre_migration_backups(&path);
        if moved_on {
            assert_eq!(pre.len(), 1, "{name}: {pre:?}");
            assert_eq!(version(&pre[0]), 31);
        } else {
            assert!(pre.is_empty(), "{name}: {pre:?}");
        }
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
/// in db.rs).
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
                    let started = Instant::now();
                    (db::open(&path).map(drop), started.elapsed())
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
/// migration moves, and gives up when it stops, is in the unit tests of
/// db.rs.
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

/// #476: before it migrates, an open reads the version of the newest
/// pre-v<N> copy (one a migration stopped midway left is not taken
/// again), holding the database's write lock. With a deadline (a hook's)
/// that read waits for another connection's lock no longer than it
/// either: here another connection holds the copy whole, and the read
/// waited SQLite's busy timeout (5 s). Busy when the deadline cut the
/// wait short, the copy is not taken for one that is not midway: the open
/// fails, migrating nothing and copying nothing (a command's, which waits
/// a whole window, goes on and takes a copy, as before: the unit test
/// `a_copy_busy_a_whole_window_is_no_midway_copy` in db.rs). Let go, it
/// migrates.
#[test]
fn the_read_of_the_last_backup_waits_no_longer_than_the_deadline() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    drop(old_database(&path, 10));
    let dir = tmp.path().join(db::BACKUP_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join(format!("pre-v{}-20261201-000000.db", db::schema_version()));
    drop(old_database(&copy, 10));
    let whole = Connection::open(&copy).unwrap();
    whole
        .execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
             UPDATE items SET title = title;",
        )
        .unwrap();
    let started = Instant::now();
    let err = db::open_until(&path, started + Duration::from_millis(300))
        .map(drop)
        .unwrap_err()
        .to_string();
    let took = started.elapsed();
    drop(whole);
    assert!(
        err.contains("database is locked") && err.contains("backup"),
        "{err}"
    );
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(version(&path), 10);
    assert_eq!(pre_migration_backups(&path), std::slice::from_ref(&copy));
    drop(db::open_until(&path, Instant::now() + Duration::from_secs(5)).unwrap());
    assert_eq!(version(&path), db::schema_version());
    let copies = pre_migration_backups(&path);
    assert_eq!(copies.len(), 2, "a copy at the version it migrated from");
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

    let s = Store::open(&path, Actor::default()).unwrap();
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

    let mut s = Store::open(&path, Actor::default()).unwrap();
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
    let mut s = Store::open(&path, Actor::default()).unwrap();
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
        s.search(q, 10).unwrap().iter().map(|h| h.item.id).collect()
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
    let s = Store::open(&path, Actor::default()).unwrap();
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
    conn.execute(
        "INSERT INTO md_files(id, path, sha256, bytes, lines, parts, archive_path, status,
                              note, category, summary)
         VALUES (1, 'docs/notas.md', 'abcdef0123456789', 21, 3, 1,
                 'abcdef012345/docs/notas.md', 'converted', 'note #9', 'other', 'Notas.')",
        [],
    )
    .unwrap();
    drop(conn);

    let mut s = Store::open(&path, Actor::default()).unwrap();
    assert_eq!(version(&path), db::schema_version());
    let f = s.md_file(1).unwrap();
    assert_eq!(
        (
            f.path.as_str(),
            f.status.as_str(),
            f.note.as_deref(),
            f.category.as_deref(),
            f.summary.as_deref(),
            f.parts,
        ),
        (
            "docs/notas.md",
            "converted",
            Some("note #9"),
            Some("other"),
            Some("Notas."),
            1
        )
    );
    assert_eq!(f.worktree, None);

    let archive = s.md_archive_dir().unwrap();
    let copy = archive.join(&f.archive_path);
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, "# Notas\n\n- Uma nota.\n").unwrap();
    let asking = tmp.path().join("work");
    std::fs::create_dir_all(&asking).unwrap();
    let said = s.md_restore(&asking, &archive, 1, None).unwrap();
    assert_eq!(said, "docs/notas.md");
    assert_eq!(
        std::fs::read_to_string(asking.join("docs/notas.md")).unwrap(),
        "# Notas\n\n- Uma nota.\n"
    );
    let f = s.md_file(1).unwrap();
    assert_eq!(
        (f.status.as_str(), f.note.as_deref()),
        ("restored", Some("note #9"))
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

    let mut s = Store::open(&path, Actor::default()).unwrap();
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
    assert_eq!(s.opened_by(1).unwrap(), Some(OpenedBy::Hook));
    assert_eq!(s.ensure_session().unwrap(), 1);
    assert_eq!(s.newest_open_session(Some("opencode")).unwrap(), Some(6));
}

/// #664: 0033 marks what the owner told to wait before the mark existed,
/// when the reason was the mark and the wait the item has is the one their
/// answer left. The answer is told by its write (review of ebf6e58): in one
/// write (events one after the other, a second apart at most, and no call
/// or delivery that saw the status without the body: review of 49c7664), to
/// blocked with the reason an answer gives, and the body ending with its
/// section (`Owner's answer (<date>, <via>) to: <question>`, the
/// alternative marked `[keeps it waiting]`, the comment after it); and no
/// change of the status or the reason since, other than one undone or a
/// branch discard.
///
/// Not marked: one blocked by hand with a reason that reads the same, from
/// in progress or (review of ebf6e58) from awaiting_owner; one whose answer
/// a branch discard undid; one whose reason changed since to a wait from
/// outside that starts with the same words (review of ace351b), or (review
/// of ebf6e58) to another and back to the owner's words; one blocked again
/// by hand with the owner's words after it moved on; one blocked by hand
/// whose body was written right after, not ending with a section; one
/// whose status, reason and body were not one write; (review of 49c7664)
/// one blocked by hand from awaiting_owner whose body got the section, word
/// for word, from an `update_item` right after: in a conversation, whose
/// call is recorded, or by a person, a minute later. Marked: the answer as
/// it was written, over a body with trailing whitespace; one a branch
/// discard put back as the answer left it; (review of 49c7664) the answer
/// whose body, question or status changed between its read and its write,
/// which the history records as what it found, not what its text was built
/// on; answers with a comment of one line (in the reason too) and of
/// several (only in the body). The marked ones are released.
#[test]
fn what_the_owner_told_to_wait_before_0033_waits_for_their_go_ahead() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let conn = old_database(&path, 32);
    let why = "the owner chose to wait (2026-12-14): wait: until you release it";
    let outside = "the owner chose to wait (2026-12-14): supplier approval";
    // What an answer appends to the body, after a blank line.
    let said = "Owner's answer (2026-12-14, web) to: Now?\n\
                b) wait: until you release it [keeps it waiting]";
    let answered = format!("Context.\n\n{said}");
    let later = format!("{said}\n\nmore context");
    conn.execute(
        "INSERT INTO items(id, kind, title, search_title, status, blocked_reason)
         VALUES (2, 'task', 'told', 'told', 'blocked', ?1),
                (3, 'task', 'by hand', 'by hand', 'blocked', ?1),
                (4, 'task', 'undone', 'undone', 'blocked', ?1),
                (5, 'task', 'outside', 'outside', 'blocked', 'the lawyer'),
                (6, 'task', 'reason changed', 'reason changed', 'blocked', ?2),
                (7, 'task', 'put back', 'put back', 'blocked', ?1),
                (8, 'task', 'again by hand', 'again by hand', 'blocked', ?1),
                (9, 'task', 'asked, by hand', 'asked, by hand', 'blocked', ?1),
                (10, 'task', 'and back', 'and back', 'blocked', ?1),
                (11, 'task', 'body apart', 'body apart', 'blocked', ?1),
                (12, 'task', 'not one write', 'not one write', 'blocked', ?1)",
        [why, outside],
    )
    .unwrap();
    // As an answer writes them: the status, the reason, the alternatives
    // taken off, then the body.
    conn.execute(
        "INSERT INTO events(target_type, target_id, action, field, old_value, new_value,
                            branch, reverted_at)
         VALUES ('item', '2', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '2', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '2', 'update', 'choices', 'a\tnow\nb\twait', NULL, 'main', NULL),
                ('item', '2', 'update', 'body', 'Context.\n  ', ?3, 'main', NULL),
                ('item', '3', 'update', 'status', 'in_progress', 'blocked', 'main', NULL),
                ('item', '3', 'update', 'blocked_reason', NULL, ?1, 'main', NULL),
                ('item', '4', 'update', 'status', 'awaiting_owner', 'blocked', 'main',
                 '2026-12-15T00:00:00Z'),
                ('item', '4', 'update', 'blocked_reason', 'Now?', ?1, 'main',
                 '2026-12-15T00:00:00Z'),
                ('item', '4', 'update', 'body', NULL, ?4, 'main', '2026-12-15T00:00:00Z'),
                ('item', '5', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '5', 'update', 'blocked_reason', 'Now?', 'the lawyer', 'main', NULL),
                ('item', '6', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '6', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '6', 'update', 'body', NULL, ?4, 'main', NULL),
                ('item', '6', 'update', 'blocked_reason', ?1, ?2, 'main', NULL),
                ('item', '7', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '7', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '7', 'update', 'body', NULL, ?4, 'main', NULL),
                ('item', '7', 'update', 'status', 'blocked', 'open', 'feat',
                 '2026-12-15T00:00:00Z'),
                ('item', '7', 'update', 'blocked_reason', ?1, NULL, 'feat',
                 '2026-12-15T00:00:00Z'),
                ('item', '7', 'update', 'status', 'open', 'blocked', 'discard:feat', NULL),
                ('item', '7', 'update', 'blocked_reason', NULL, ?1, 'discard:feat', NULL),
                ('item', '8', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '8', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '8', 'update', 'body', NULL, ?4, 'main', NULL),
                ('item', '8', 'update', 'status', 'blocked', 'open', 'main', NULL),
                ('item', '8', 'update', 'blocked_reason', ?1, NULL, 'main', NULL),
                ('item', '8', 'update', 'status', 'open', 'blocked', 'main', NULL),
                ('item', '8', 'update', 'blocked_reason', NULL, ?1, 'main', NULL),
                ('item', '9', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '9', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '9', 'update', 'choices', 'a\tnow\nb\twait', NULL, 'main', NULL),
                ('item', '10', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '10', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '10', 'update', 'body', NULL, ?4, 'main', NULL),
                ('item', '10', 'update', 'blocked_reason', ?1, 'the lawyer', 'main', NULL),
                ('item', '10', 'update', 'blocked_reason', 'the lawyer', ?1, 'main', NULL),
                ('item', '11', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '11', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '11', 'update', 'body', ?4, ?5, 'main', NULL),
                ('item', '12', 'update', 'status', 'awaiting_owner', 'blocked', 'main', NULL),
                ('item', '12', 'update', 'blocked_reason', 'Now?', ?1, 'main', NULL),
                ('item', '1', 'update', 'title', 'kept', 'kept on', 'main', NULL),
                ('item', '12', 'update', 'body', NULL, ?4, 'main', NULL)",
        rusqlite::params![why, outside, answered, said, later],
    )
    .unwrap();
    // Review of 49c7664: what a write found against what an answer's text
    // was built on, and two writes that read as one answer.
    let commented = format!("{why}; after the trip");
    let one_line = "Owner's answer (2026-12-14, chat) to: Now?\n\
                    b) wait: until you release it [keeps it waiting]\nafter the trip";
    let lines = "Owner's answer (2026-12-14, cli) to: Now?\n\
                 b) wait: until you release it [keeps it waiting]\nafter the trip\nand the audit";
    conn.execute_batch("INSERT INTO sessions(id, external_id) VALUES (1, 'one')")
        .unwrap();
    conn.execute(
        "INSERT INTO items(id, kind, title, search_title, status, blocked_reason)
         VALUES (13, 'task', 'appended in a call', 'appended in a call', 'blocked', ?1),
                (14, 'task', 'appended later', 'appended later', 'blocked', ?1),
                (15, 'task', 'body changed', 'body changed', 'blocked', ?1),
                (16, 'task', 'asked again', 'asked again', 'blocked', ?1),
                (17, 'task', 'started', 'started', 'blocked', ?1),
                (18, 'task', 'one line', 'one line', 'blocked', ?2),
                (19, 'task', 'lines', 'lines', 'blocked', ?1)",
        [why, commented.as_str()],
    )
    .unwrap();
    let t = "2026-12-14T10:00:00Z";
    conn.execute(
        "INSERT INTO events(id, target_type, target_id, action, field, old_value, new_value,
                            session_id, branch, at)
         VALUES (100, 'item', '13', 'update', 'status', 'awaiting_owner', 'blocked', 1, 'main', ?6),
                (101, 'item', '13', 'update', 'blocked_reason', 'Now?', ?1, 1, 'main', ?6),
                (102, 'item', '13', 'update', 'choices', 'a\tnow\nb\twait', NULL, 1, 'main', ?6),
                (103, 'item', '13', 'update', 'body', 'Context.', ?3, 1, 'main', ?6),
                (110, 'item', '14', 'update', 'status', 'awaiting_owner', 'blocked', NULL, 'main', ?6),
                (111, 'item', '14', 'update', 'blocked_reason', 'Now?', ?1, NULL, 'main', ?6),
                (112, 'item', '14', 'update', 'choices', 'a\tnow\nb\twait', NULL, NULL, 'main', ?6),
                (113, 'item', '14', 'update', 'body', 'Context.', ?3, NULL, 'main',
                 '2026-12-14T10:01:00Z'),
                (120, 'item', '15', 'update', 'body', 'Context.', 'Changed meanwhile.', 1, 'main', ?6),
                (121, 'item', '15', 'update', 'status', 'awaiting_owner', 'blocked', NULL, 'main', ?6),
                (122, 'item', '15', 'update', 'blocked_reason', 'Now?', ?1, NULL, 'main', ?6),
                (123, 'item', '15', 'update', 'choices', 'a\tnow\nb\twait', NULL, NULL, 'main', ?6),
                (124, 'item', '15', 'update', 'body', 'Changed meanwhile.', ?3, NULL, 'main',
                 '2026-12-14T10:00:01Z'),
                (130, 'item', '16', 'update', 'status', 'awaiting_owner', 'blocked', NULL, 'main', ?6),
                (131, 'item', '16', 'update', 'blocked_reason', 'Now, really?', ?1, NULL, 'main', ?6),
                (132, 'item', '16', 'update', 'choices', 'a\tnow\nb\twait', NULL, NULL, 'main', ?6),
                (133, 'item', '16', 'update', 'body', NULL, ?4, NULL, 'main', ?6),
                (140, 'item', '17', 'update', 'status', 'in_progress', 'blocked', 1, 'main', ?6),
                (141, 'item', '17', 'update', 'blocked_reason', NULL, ?1, 1, 'main', ?6),
                (142, 'item', '17', 'update', 'claimed_by', 'session-9', NULL, 1, 'main', ?6),
                (143, 'item', '17', 'update', 'body', NULL, ?4, 1, 'main', ?6),
                (150, 'item', '18', 'update', 'status', 'awaiting_owner', 'blocked', 1, 'main', ?6),
                (151, 'item', '18', 'update', 'blocked_reason', 'Now?', ?2, 1, 'main', ?6),
                (152, 'item', '18', 'update', 'body', NULL, ?5, 1, 'main', ?6),
                (160, 'item', '19', 'update', 'status', 'awaiting_owner', 'blocked', NULL, 'main', ?6),
                (161, 'item', '19', 'update', 'blocked_reason', 'Now?', ?1, NULL, 'main', ?6),
                (162, 'item', '19', 'update', 'body', 'Context.', ?7, NULL, 'main', ?6)",
        rusqlite::params![
            why,
            commented,
            answered,
            said,
            one_line,
            t,
            format!("Context.\n\n{lines}")
        ],
    )
    .unwrap();
    // 13's section came from an update_item, a call of its own: it saw the
    // status without the body. One that saw both, or neither, says nothing.
    conn.execute(
        "INSERT INTO calls(session_id, via, name, seen_event, seen_injection, at)
         VALUES (1, 'mcp', 'set_status', 99, 0, ?1),
                (1, 'mcp', 'update_item', 102, 0, ?1),
                (1, 'mcp', 'show', 103, 0, ?1)",
        [t],
    )
    .unwrap();
    drop(conn);

    let mut s = Store::open(&path, Actor::default()).unwrap();
    assert_eq!(version(&path), db::schema_version());
    let waits = [2, 7, 15, 16, 17, 18, 19];
    let mut told: Vec<i64> = s.owner_waits().unwrap().iter().map(|i| i.id).collect();
    told.sort_unstable();
    assert_eq!(told, waits);
    let marked: Vec<i64> = (1..=19)
        .filter(|&id| s.get_item(id).unwrap().owner_wait)
        .collect();
    assert_eq!(marked, waits);
    for id in waits {
        let r = s
            .answer_owner(id, &nomd_core::OwnerAnswer::Release(None), "cli", false)
            .unwrap();
        assert_eq!(r.status, Status::Open);
        assert!(!s.get_item(id).unwrap().owner_wait);
    }
    let e = s
        .answer_owner(6, &nomd_core::OwnerAnswer::Release(None), "cli", false)
        .unwrap_err();
    assert!(
        e.to_string()
            .contains("only an item the owner told to wait"),
        "{e}"
    );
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

    let s = Store::open(&path, Actor::default()).unwrap();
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

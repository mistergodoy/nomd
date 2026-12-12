//! Migrating a database that more than one connection opens (#243).

use std::path::Path;
use std::time::Duration;

use nomd_core::db;
use rusqlite::Connection;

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
        assert!(err.contains("duplicate column"), "{err}");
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
/// two connections at once is created once.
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
    assert!(pre_migration_backups(&path).is_empty());
}

use nomd_core::{Actor, Kind, NewItem, Store, db};
use rusqlite::Connection;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, SystemTime};

#[test]
fn backups_are_consistent_copies_and_rotate() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.create_item(NewItem::new(Kind::Task, "kept in the copy"))
        .unwrap();

    let first = db::backup(s.connection(), "manual", 2).unwrap();
    let copy = Connection::open(&first).unwrap();
    let title: String = copy
        .query_row("SELECT title FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "kept in the copy");
    // Closed before the rotation may remove it (Windows refuses to delete
    // an open file).
    drop(copy);

    db::backup(s.connection(), "manual", 2).unwrap();
    let newest = db::backup(s.connection(), "manual", 2).unwrap();
    let dir = db::backup_dir(s.connection()).unwrap();
    let kept = db::backups(&dir, "manual").unwrap();
    assert_eq!(kept.len(), 2, "rotated");
    assert_eq!(kept[0], newest, "newest first, even within one second");
    assert!(!first.exists(), "the oldest went");

    assert!(db::daily_backup(s.connection()).unwrap().is_some());
    assert!(
        db::daily_backup(s.connection()).unwrap().is_none(),
        "one a day"
    );
}

/// #765: the name the rotation freed is not taken again within the second,
/// where the new copy would count as the oldest and be removed at once.
#[test]
fn the_copy_just_made_is_never_the_one_rotated() {
    let tmp = tempfile::tempdir().unwrap();
    let s = Store::open(&tmp.path().join("state.db"), Actor::default()).unwrap();
    let dir = db::backup_dir(s.connection()).unwrap();
    for keep in [2, 2, 2, 1, 1, 1] {
        let made = db::backup(s.connection(), "manual", keep).unwrap();
        let kept = db::backups(&dir, "manual").unwrap();
        assert_eq!(kept.first(), Some(&made), "{kept:?}");
        assert!(kept.len() <= keep, "{kept:?}");
    }
}

#[test]
fn backups_sort_by_time_then_counter() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    for name in [
        "pre-v9-20261207-010203.db",
        "pre-v9-20261207-010203-2.db",
        "pre-v9-20261207-010203-10.db",
        "pre-v9-20261206-235959-3.db",
        "pre-v9-20261207-010204.db",
        "pre-v10-20261208-000000.db",
    ] {
        std::fs::write(d.join(name), "").unwrap();
    }
    let names: Vec<String> = db::backups(d, "pre-v9")
        .unwrap()
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        [
            "pre-v9-20261207-010204.db",
            "pre-v9-20261207-010203-10.db",
            "pre-v9-20261207-010203-2.db",
            "pre-v9-20261207-010203.db",
            "pre-v9-20261206-235959-3.db",
        ]
    );
}

#[test]
fn migrating_an_old_database_backs_it_up_first() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    {
        // A database left at schema version 1 by an older binary, with an
        // item: one with nothing but what the migrations put in it has
        // nothing to copy (#476).
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(db::MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute(
            "INSERT INTO items(kind, title, search_title) VALUES ('task', 'kept', 'kept')",
            [],
        )
        .unwrap();
    }
    let conn = db::open(&path).unwrap();
    assert_eq!(db::user_version(&conn).unwrap(), db::schema_version());

    let dir = db::backup_dir(&conn).unwrap();
    let pre = db::backups(&dir, &format!("pre-v{}", db::schema_version())).unwrap();
    assert_eq!(pre.len(), 1);
    let old = Connection::open(&pre[0]).unwrap();
    assert_eq!(
        db::user_version(&old).unwrap(),
        1,
        "the copy is the old schema"
    );
    let title: String = old
        .query_row("SELECT title FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "kept");
    drop(old);

    // An up-to-date database is not copied again.
    drop(conn);
    db::open(&path).unwrap();
    assert_eq!(
        db::backups(&dir, &format!("pre-v{}", db::schema_version()))
            .unwrap()
            .len(),
        1
    );
}

/// Names in `dir`, in order.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// #298: while it is written, a copy is under a name that is no backup's;
/// stopped midway, it leaves nothing, and the day's backup is still due.
#[test]
fn a_copy_stopped_midway_is_no_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let mut conn = db::open(&tmp.path().join("state.db")).unwrap();
    let dir = db::backup_dir(&conn).unwrap();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let (d, into) = (dir.clone(), seen.clone());
    conn.progress_handler(
        1,
        Some(move || {
            let now = names(&d);
            let copying = !now.is_empty();
            if copying {
                into.lock().unwrap().extend(now);
            }
            copying
        }),
    )
    .unwrap();
    assert!(db::daily_backup(&conn).is_err());
    conn.progress_handler(0, None::<fn() -> bool>).unwrap();

    let seen = seen.lock().unwrap();
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|n| n.ends_with(".db.tmp")), "{seen:?}");
    assert!(names(&dir).is_empty());
    assert!(db::daily_backup(&conn).unwrap().is_some());
}

/// #298: the half copy of a process that died does not count as the day's
/// backup; it is removed, with its journal (#754), once no process can
/// still be writing it.
#[test]
fn a_half_copy_left_behind_is_not_the_backup_of_the_day() {
    let tmp = tempfile::tempdir().unwrap();
    let s = Store::open(&tmp.path().join("state.db"), Actor::default()).unwrap();
    let conn = s.connection();
    let dir = db::backup_dir(conn).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let old = [
        "daily-29991231-000000.db.tmp",
        "daily-29991231-000000.db.tmp-journal",
    ];
    let recent = [
        "daily-29991231-000001.db.tmp",
        "daily-29991231-000001.db.tmp-journal",
    ];
    for name in old.iter().chain(&recent) {
        std::fs::write(dir.join(name), "half").unwrap();
    }
    for name in old {
        std::fs::File::options()
            .write(true)
            .open(dir.join(name))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();
    }

    let made = db::daily_backup(conn).unwrap().expect("still due");
    let made = made.file_name().unwrap().to_str().unwrap();
    assert_eq!(names(&dir), [made, recent[0], recent[1]]);
}

/// #298: backups at the same moment each get their own name, and are whole.
#[test]
fn backups_at_the_same_moment_do_not_share_a_name() {
    const AT_ONCE: usize = 8;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    drop(Store::open(&path, Actor::default()).unwrap());
    let start = Barrier::new(AT_ONCE);
    let made: HashSet<PathBuf> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                scope.spawn(|| {
                    let conn = Connection::open(&path).unwrap();
                    start.wait();
                    db::backup(&conn, "manual", AT_ONCE).unwrap()
                })
            })
            .collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(made.len(), AT_ONCE);
    assert_eq!(names(&tmp.path().join(db::BACKUP_DIR)).len(), AT_ONCE);
    for copy in made {
        let copy = Connection::open(copy).unwrap();
        assert_eq!(db::user_version(&copy).unwrap(), db::schema_version());
    }
}

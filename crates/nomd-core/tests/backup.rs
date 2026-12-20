use nomd_core::{Actor, Kind, NewItem, Store, db};
use rusqlite::Connection;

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

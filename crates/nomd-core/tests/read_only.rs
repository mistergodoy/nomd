//! `Store::open_read_only`: what `nomd web` reads through.

use nomd_core::{Actor, Kind, NewItem, Store};
use rusqlite::Connection;

#[test]
fn reads_and_refuses_every_write() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    {
        let mut s = Store::open(&path, Actor::default()).unwrap();
        s.create_item(NewItem::new(Kind::Task, "Write the parser"))
            .unwrap();
        s.start_session(Some("ext")).unwrap();
        s.record_session("did a", "do b").unwrap();
    }
    // A writer keeps the database open meanwhile, as the MCP server does.
    let mut writer = Store::open(&path, Actor::default()).unwrap();

    let mut ro = Store::open_read_only(&path).unwrap();
    assert_eq!(ro.todo().unwrap().len(), 1);
    assert_eq!(ro.search("parser", 5).unwrap().len(), 1);
    assert_eq!(
        ro.handoffs(10).unwrap()[0].summary.as_deref(),
        Some("did a")
    );

    assert!(ro.create_item(NewItem::new(Kind::Note, "nope")).is_err());
    assert!(
        ro.finish_item(
            1,
            Some("done in a test"),
            Some(&nomd_core::Kept::Nothing(
                "nothing to keep in a test".into()
            ))
        )
        .is_err()
    );
    assert!(ro.start_session(None).is_err());

    // It sees what the writer commits after it opened.
    writer
        .create_item(NewItem::new(Kind::Bug, "Found later"))
        .unwrap();
    assert_eq!(ro.todo().unwrap().len(), 2);
    assert_eq!(ro.tags_by_item().unwrap().len(), 0);
}

#[test]
fn refuses_a_database_it_would_have_to_change() {
    let tmp = tempfile::tempdir().unwrap();

    let missing = tmp.path().join("missing.db");
    assert!(Store::open_read_only(&missing).is_err());
    assert!(!missing.exists(), "never created");

    let old = tmp.path().join("old.db");
    {
        Store::open(&old, Actor::default()).unwrap();
        let c = Connection::open(&old).unwrap();
        c.pragma_update(None, "user_version", 1).unwrap();
    }
    let err = Store::open_read_only(&old).err().unwrap().to_string();
    assert!(err.contains("older"), "{err}");

    let stale = tmp.path().join("stale.db");
    {
        Store::open(&stale, Actor::default()).unwrap();
        let c = Connection::open(&stale).unwrap();
        c.execute(
            "UPDATE meta SET value = '0' WHERE key = 'search_version'",
            [],
        )
        .unwrap();
    }
    let err = Store::open_read_only(&stale).err().unwrap().to_string();
    assert!(err.contains("nomd reindex"), "{err}");
}

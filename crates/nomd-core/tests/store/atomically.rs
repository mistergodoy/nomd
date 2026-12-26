//! `Store::atomically` (#667): what it reads and writes is one transaction,
//! and what is left once it is undone.

use super::*;

/// #314: once the caller gave up, the store starts no write and records
/// nothing as given to the conversation; what it wrote before stands.
#[test]
fn a_store_whose_caller_gave_up_writes_nothing_more() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut s = store();
    s.start_session(Some("cc-314")).unwrap();
    let id = s
        .create_item(NewItem::new(Kind::Task, "Written before"))
        .unwrap();
    let gave_up = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&gave_up);
    s.set_interrupt(Some(Arc::new(move || flag.load(Ordering::SeqCst))));
    // While it goes on, the store writes.
    s.check_interrupt().unwrap();
    let on = task(&mut s, "Written while it goes on");
    gave_up.store(true, Ordering::SeqCst);

    assert!(matches!(s.check_interrupt(), Err(Error::Cancelled)));
    let after = s.create_item(NewItem::new(Kind::Task, "Written after"));
    assert!(matches!(after, Err(Error::Cancelled)), "{after:?}");
    let mark = s.event_mark().unwrap();
    let pulled = s.record_pull(id, "MCP show", "#1 Written before", mark);
    assert!(matches!(pulled, Err(Error::Cancelled)), "{pulled:?}");
    let counter = nomd_core::context::DEFAULT_COUNTER;
    let text = s.record_text(
        "pulled",
        nomd_core::context::Piece::Claim,
        Some("MCP claim"),
        "nothing",
        &counter,
    );
    assert!(matches!(text, Err(Error::Cancelled)), "{text:?}");
    let given: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM injections", [], |r| r.get(0))
        .unwrap();
    assert_eq!(given, 0);
    let items = s.list_items(&ItemFilter::default()).unwrap();
    assert_eq!(items.iter().map(|i| i.id).collect::<Vec<_>>(), [id, on]);

    s.set_interrupt(None);
    s.create_item(NewItem::new(Kind::Task, "Written again"))
        .unwrap();
    pull(&mut s, id, "MCP show", "#1 Written before");
}

/// Whether `other` takes the write lock now: it begins a write transaction
/// and ends it without writing anything, so no write goes around the
/// `Store` (decision #13).
fn takes_the_write_lock(other: &rusqlite::Connection) -> rusqlite::Result<()> {
    other.execute_batch("BEGIN IMMEDIATE; ROLLBACK")
}

/// `atomically` (#667): what `f` reads and writes is one transaction,
/// taken with the write lock from the start, so no other connection
/// writes between a check and the write it guards; a refusal anywhere in
/// `f` undoes what it wrote before; one inside another runs in it.
#[test]
fn what_is_read_atomically_is_what_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = open(&path);
    let id = task(&mut s, "Parser");
    let other = rusqlite::Connection::open(&path).unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();

    s.atomically(|s| {
        let seen = s.get_item(id)?;
        // Between the read and the write: another writer waits.
        let busy = takes_the_write_lock(&other).unwrap_err();
        assert_eq!(
            busy.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy),
            "{busy}"
        );
        s.update_item(
            id,
            ItemPatch {
                priority: Some(seen.priority + 1),
                ..ItemPatch::default()
            },
        )?;
        s.set_status(id, Status::Blocked, Some("the vendor"))
    })
    .unwrap();
    let i = s.get_item(id).unwrap();
    assert_eq!((i.priority, i.status), (3, Status::Blocked));
    // The lock is let go once it commits.
    takes_the_write_lock(&other).unwrap();

    // Refused after a write: nothing it wrote stays, nor its events.
    let events = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap()
    };
    let before = events(&s);
    let r = s.atomically(|s| {
        s.update_item(
            id,
            ItemPatch {
                title: Some("Parser, fast".into()),
                ..ItemPatch::default()
            },
        )?;
        s.atomically(|s| s.link(id, LinkKind::Related, id))
    });
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert_eq!(s.get_item(id).unwrap().title, "Parser");
    assert_eq!(events(&s), before);
    // And the store writes on as before, each write its own.
    s.update_item(
        id,
        ItemPatch {
            title: Some("Parser, fast".into()),
            ..ItemPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.get_item(id).unwrap().title, "Parser, fast");
}

/// A panic in `atomically` (review of 63415ea) rolls it back before it
/// goes on: a caller that catches it keeps neither the write lock nor a
/// store whose every later write is a savepoint of a transaction that
/// never ends.
#[test]
fn a_panic_in_atomically_rolls_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = open(&path);
    let id = task(&mut s, "Parser");
    let other = rusqlite::Connection::open(&path).unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    let retitle = |title: &str| ItemPatch {
        title: Some(title.into()),
        ..ItemPatch::default()
    };

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        s.atomically(|s| -> nomd_core::Result<()> {
            s.update_item(id, retitle("Parser, fast"))?;
            panic!("a bug in the closure, in a test");
        })
    }));
    assert!(caught.is_err());
    assert!(s.connection().is_autocommit(), "no transaction left open");
    assert_eq!(s.get_item(id).unwrap().title, "Parser");
    // The lock is let go: another connection takes it.
    takes_the_write_lock(&other).unwrap();
    // A write after it is its own transaction, committed when it returns.
    s.update_item(id, retitle("Parser, faster")).unwrap();
    let title: String = other
        .query_row("SELECT title FROM items WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "Parser, faster");
}

/// Undone, `atomically` leaves the base branch the store keeps as the
/// database has it again (review of 63415ea), not the one set inside it.
/// One inside another is a savepoint of it: its refusal undoes what it
/// wrote, base included, and the outer one goes on and commits its own.
#[test]
fn undoing_atomically_puts_back_the_base_branch() {
    let mut s = store();
    let id = task(&mut s, "Parser");
    let stored = |s: &Store| -> String {
        s.connection()
            .query_row(
                "SELECT value FROM meta WHERE key = 'base_branch'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };

    let r = s.atomically(|s| {
        s.set_base_branch("trunk")?;
        assert_eq!(s.base_branch(), Some("trunk"));
        s.link(id, LinkKind::Related, id)
    });
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert_eq!(
        (s.base_branch(), stored(&s).as_str()),
        (Some("main"), "main")
    );

    s.atomically(|s| {
        s.update_item(
            id,
            ItemPatch {
                priority: Some(1),
                ..ItemPatch::default()
            },
        )?;
        let inner = s.atomically(|s| {
            s.set_base_branch("trunk")?;
            s.update_item(
                id,
                ItemPatch {
                    title: Some("Parser, fast".into()),
                    ..ItemPatch::default()
                },
            )?;
            s.link(id, LinkKind::Related, id)
        });
        assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
        assert_eq!(s.base_branch(), Some("main"));
        assert_eq!(s.get_item(id)?.title, "Parser");
        Ok(())
    })
    .unwrap();
    let i = s.get_item(id).unwrap();
    assert_eq!((i.priority, i.title.as_str()), (1, "Parser"));
    assert_eq!(
        (s.base_branch(), stored(&s).as_str()),
        (Some("main"), "main")
    );
}

/// SQLite undoing the whole transaction by itself under one `atomically`
/// inside another (review of 52bda82; here a trigger's `RAISE(ROLLBACK)`,
/// which undoes it as an interrupt or a full disk does): the base the
/// store keeps is the one the outer began with, not the one the outer set
/// before and SQLite took away; and the outer one, if it takes the error
/// and goes on, writes nothing more (each write would be a transaction of
/// its own, committed apart from the rest) and does not say it all stayed.
#[test]
fn sqlite_undoing_the_whole_transaction_ends_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = Store::open(&path, actor("main")).unwrap();
    s.set_base_branch("main").unwrap();
    let id = task(&mut s, "Parser");
    let other = rusqlite::Connection::open(&path).unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    let stored = |c: &rusqlite::Connection| -> String {
        c.query_row(
            "SELECT value FROM meta WHERE key = 'base_branch'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let retitle = |title: &str| ItemPatch {
        title: Some(title.into()),
        ..ItemPatch::default()
    };
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER undo_all BEFORE UPDATE OF title ON items
             WHEN NEW.title = 'Parser, undone'
             BEGIN SELECT RAISE(ROLLBACK, 'undone by SQLite'); END;",
        )
        .unwrap();
    let undone = |e: &Error| {
        matches!(e, Error::Sqlite(e)
            if e.sqlite_error().map(|f| f.extended_code)
                == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
    };

    let r = s.atomically(|s| {
        s.set_base_branch("trunk")?;
        s.update_item(
            id,
            ItemPatch {
                priority: Some(1),
                ..ItemPatch::default()
            },
        )?;
        let inner = s.atomically(|s| s.update_item(id, retitle("Parser, undone")));
        assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
        assert!(s.connection().is_autocommit());
        assert_eq!(s.base_branch(), Some("main"));
        // Going on: refused, not committed by itself.
        let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
        assert!(undone(&after), "{after}");
        let nested = s.atomically(|_| Ok(())).unwrap_err();
        assert!(undone(&nested), "{nested}");
        assert!(s.connection().is_autocommit());
        Ok(())
    });
    let outer = r.unwrap_err();
    assert!(undone(&outer), "{outer}");
    let i = s.get_item(id).unwrap();
    assert_eq!((i.title.as_str(), i.priority), ("Parser", 2));
    assert_eq!(
        (s.base_branch(), stored(&other).as_str()),
        (Some("main"), "main")
    );
    takes_the_write_lock(&other).unwrap();
    // And the store writes on as before, each write its own.
    s.update_item(id, retitle("Parser, fast")).unwrap();
    let title: String = other
        .query_row("SELECT title FROM items WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "Parser, fast");
}

/// SQLite undoing the whole transaction of one `atomically`, with no
/// other inside it (review of 64b70c2): the base the store says it has,
/// from then on in `f`, is the one the database has again, not the one
/// `f` set and SQLite took away; and no write of `f` after it is
/// committed by itself, not even one that does not go through the
/// savepoints of the Store (the record of a tool call, which writes in
/// autocommit), whether `f` then fails or takes the error and goes on.
#[test]
fn nothing_is_committed_apart_once_sqlite_undid_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = Store::open(&path, actor("main")).unwrap();
    s.set_base_branch("main").unwrap();
    let id = task(&mut s, "Parser");
    let session = s.start_session(Some("conversation")).unwrap();
    s.set_session(Some(session));
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER undo_all BEFORE UPDATE OF title ON items
             WHEN NEW.title = 'Parser, undone'
             BEGIN SELECT RAISE(ROLLBACK, 'undone by SQLite'); END;",
        )
        .unwrap();
    let undo = |s: &mut Store| {
        let undone = s.update_item(
            id,
            ItemPatch {
                title: Some("Parser, undone".into()),
                ..ItemPatch::default()
            },
        );
        assert!(matches!(undone, Err(Error::Invalid(_))), "{undone:?}");
        assert!(s.connection().is_autocommit());
    };
    let refused = |e: &Error| {
        matches!(e, Error::Sqlite(e)
            if e.sqlite_error().map(|f| f.extended_code)
                == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
    };
    let calls = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM tool_calls", [], |r| r.get(0))
            .unwrap()
    };

    // `f` takes the errors and goes on.
    let r = s.atomically(|s| {
        s.set_base_branch("trunk")?;
        assert_eq!(s.base_branch(), Some("trunk"));
        undo(s);
        assert_eq!(s.base_branch(), Some("main"));
        let call = s.record_call("toolu_1", None, None, None).unwrap_err();
        assert!(refused(&call), "{call}");
        assert!(s.connection().is_autocommit());
        Ok(())
    });
    assert!(refused(&r.unwrap_err()));
    assert_eq!(s.base_branch(), Some("main"));
    assert_eq!(calls(&s), 0);

    // `f` fails with what it wrote after.
    let r: Result<(), Error> = s.atomically(|s| {
        undo(s);
        s.record_call("toolu_2", None, None, None)
    });
    assert!(refused(&r.unwrap_err()));
    assert_eq!(calls(&s), 0);
    assert_eq!(s.get_item(id).unwrap().title, "Parser");

    // Out of `atomically`, the same write is its own, as always.
    s.record_call("toolu_3", None, None, None).unwrap();
    assert_eq!(calls(&s), 1);
}

/// What `f` returns, refused at the end of `atomically` because SQLite
/// undid its transaction (review of cdc5fd9), is dropped only once the
/// transaction and the store are put back: a value whose `Drop` panics
/// does not leave, to a caller that catches the panic, a store whose
/// commit hook refuses every later write.
#[test]
fn what_atomically_returns_is_dropped_once_it_ended() {
    struct PanicsWhenDropped;
    impl Drop for PanicsWhenDropped {
        fn drop(&mut self) {
            panic!("a Drop that panics, in a test");
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = Store::open(&path, actor("main")).unwrap();
    s.set_base_branch("main").unwrap();
    let id = task(&mut s, "Parser");
    let other = rusqlite::Connection::open(&path).unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER undo_all BEFORE UPDATE OF title ON items
             WHEN NEW.title = 'Parser, undone'
             BEGIN SELECT RAISE(ROLLBACK, 'undone by SQLite'); END;",
        )
        .unwrap();
    let retitle = |title: &str| ItemPatch {
        title: Some(title.into()),
        ..ItemPatch::default()
    };

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        s.atomically(|s| {
            let undone = s.update_item(id, retitle("Parser, undone"));
            assert!(matches!(undone, Err(Error::Invalid(_))), "{undone:?}");
            Ok(PanicsWhenDropped)
        })
        .map(std::mem::forget)
    }));
    assert!(caught.is_err(), "the Drop panicked");
    assert!(s.connection().is_autocommit());
    assert_eq!(s.base_branch(), Some("main"));
    takes_the_write_lock(&other).unwrap();
    // The store writes on as before, each write its own.
    s.update_item(id, retitle("Parser, fast")).unwrap();
    let title: String = other
        .query_row("SELECT title FROM items WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "Parser, fast");
}

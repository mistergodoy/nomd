//! Work claimed, started and closed, and knowledge that is not worked on:
//! decisions and notes hold or are discarded.

use super::*;

#[test]
fn claims_are_exclusive_and_released_on_close() {
    let mut s = store();
    let a = task(&mut s, "a");
    s.claim(a, "agent-1").unwrap();
    s.claim(a, "agent-1").unwrap();
    assert!(invalid(s.claim(a, "agent-2")).contains("claimed by agent-1"));
    invalid(s.release(a, Some("agent-2")));

    done(&mut s, a).unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!((i.claimed_by, i.claimed_at), (None, None));
    invalid(s.claim(a, "agent-2"));
    invalid(s.release(a, None));
}

/// #224: a session does not change the status of an item another session
/// holds (closing would release that one's claim unseen); its own
/// subagents and a person (no session) may.
#[test]
fn the_status_of_an_item_another_session_holds_is_left_to_it() {
    let mut s = store();
    let a = task(&mut s, "a");
    let one = s.start_session(Some("one")).unwrap();
    s.claim(a, &nomd_core::session_holder(one)).unwrap();
    s.start_session(Some("two")).unwrap();
    let e = invalid(done(&mut s, a));
    assert!(e.contains(&format!("claimed by session-{one}")), "{e}");
    // Claiming started it; the other session leaves it as it is.
    invalid(s.set_status(a, Status::Blocked, Some("waiting")));
    assert_eq!(s.get_item(a).unwrap().status, Status::InProgress);

    // Its own session, a subagent of it included.
    s.set_session(Some(one));
    s.set_agent(Some("helper".into()));
    s.set_status(a, Status::Blocked, Some("waiting")).unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();
    s.set_agent(None);
    // A person, from the CLI.
    s.set_session(None);
    done(&mut s, a).unwrap();
    assert_eq!(s.get_item(a).unwrap().claimed_by, None);
}

/// #214: a claim keeps one session on a piece of work; decisions and notes
/// are not worked on, so they are not claimed.
#[test]
fn decisions_and_notes_are_not_claimed() {
    let mut s = store();
    for kind in [Kind::Decision, Kind::Note] {
        let id = s.create_item(NewItem::new(kind, "Knowledge")).unwrap();
        let e = invalid(s.claim(id, "session-1"));
        assert!(e.contains("not claimed"), "{e}");
        assert_eq!(s.get_item(id).unwrap().claimed_by, None);
    }
    for kind in [Kind::Task, Kind::Bug, Kind::Debt] {
        let id = s.create_item(NewItem::new(kind, "Work")).unwrap();
        s.claim(id, "session-1").unwrap();
    }
}

/// #215: `start` claims and moves to in_progress in one step (the next
/// to-do item by default); done on work says what was done.
#[test]
fn starting_and_finishing_work() {
    let mut s = store();
    let low = s
        .create_item(NewItem {
            priority: 3,
            ..NewItem::new(Kind::Task, "Later")
        })
        .unwrap();
    let urgent = s
        .create_item(NewItem {
            priority: 0,
            ..NewItem::new(Kind::Bug, "Now")
        })
        .unwrap();
    assert_eq!(
        s.start_next("session-1", &[], false, false).unwrap(),
        urgent
    );
    let i = s.get_item(urgent).unwrap();
    assert_eq!(i.status, Status::InProgress);
    assert_eq!(i.claimed_by.as_deref(), Some("session-1"));
    // Another holder cannot start it; the same one again is fine.
    assert!(invalid(s.start_item(urgent, "session-2")).contains("claimed by"));
    s.start_item(urgent, "session-1").unwrap();
    // The next one is the other item now.
    assert_eq!(s.start_next("session-2", &[], false, false).unwrap(), low);

    let e = invalid(s.finish_item(urgent, None, Some(&nothing())));
    assert!(e.contains("needs a summary"), "{e}");
    invalid(s.finish_item(urgent, Some("  "), Some(&nothing())));
    // What it leaves to remember is required too (#236).
    let e = invalid(s.finish_item(
        urgent,
        Some("Fixed the parser (abc1234, src/parse.rs)"),
        None,
    ));
    assert!(
        e.contains("record each as a note") || e.contains("Record each as a note"),
        "{e}"
    );
    s.finish_item(
        urgent,
        Some("Fixed the parser (abc1234, src/parse.rs)"),
        Some(&nothing()),
    )
    .unwrap();
    let i = s.get_item(urgent).unwrap();
    assert_eq!(i.status, Status::Done);
    // Its own field since v18 (#225), not the body; show prints it.
    assert_eq!(
        i.resolution.as_deref(),
        Some("Fixed the parser (abc1234, src/parse.rs)\n\nNo notes: nothing to keep in a test")
    );
    assert_eq!(i.body, None);
    let shown = s
        .show_text(urgent, nomd_core::render::History::Hidden, true)
        .unwrap();
    assert!(
        shown.contains("\nDone: Fixed the parser (abc1234, src/parse.rs)\n"),
        "{shown}"
    );
    // A decision is not done: it holds until discarded.
    let d = s
        .create_item(NewItem::new(Kind::Decision, "Use X"))
        .unwrap();
    assert!(invalid(s.finish_item(d, None, Some(&nothing()))).contains("open while it holds"));
    s.set_status(d, Status::Discarded, None).unwrap();
    // Nothing left to do.
    s.finish_item(low, Some("Done later"), Some(&nothing()))
        .unwrap();
    assert!(invalid(s.start_next("session-1", &[], false, false)).contains("nothing to do"));
}

#[test]
fn claim_is_atomic_across_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s1 = Store::open(&path, actor("main")).unwrap();
    let mut s2 = Store::open(&path, actor("main")).unwrap();
    let a = task(&mut s1, "shared");
    s1.claim(a, "one").unwrap();
    assert!(invalid(s2.claim(a, "two")).contains("claimed by one"));
}

/// Claims by conversation (#150): two subagents of a session keep off each
/// other's items; a subagent works under its main conversation's claim;
/// the main one takes back a claim of its own subagent; the end of a
/// subagent, or of the session, releases them.
#[test]
fn subagents_claim_apart_from_each_other() {
    use nomd_core::conversation_holder as holder;
    let mut s = store();
    let a = task(&mut s, "first");
    let b = task(&mut s, "second");
    let sid = s.start_session(Some("cc")).unwrap();
    let (main, one, two) = (
        holder(sid, None),
        holder(sid, Some("agent-1")),
        holder(sid, Some("agent-2")),
    );
    assert_eq!(one, format!("session-{sid}/agent-1"));

    s.claim(a, &one).unwrap();
    assert!(invalid(s.claim(a, &two)).contains("claimed by"));
    assert!(invalid(s.release(a, Some(&two))).contains("claimed by"));
    // The main conversation takes it back.
    s.claim(a, &main).unwrap();
    assert_eq!(
        s.get_item(a).unwrap().claimed_by.as_deref(),
        Some(main.as_str())
    );
    // Its subagents work under it.
    s.claim(a, &two).unwrap();
    assert_eq!(
        s.get_item(a).unwrap().claimed_by.as_deref(),
        Some(main.as_str())
    );

    // The end of a subagent releases its claims only.
    s.claim(b, &one).unwrap();
    s.end_agent("agent-2").unwrap();
    assert_eq!(
        s.get_item(b).unwrap().claimed_by.as_deref(),
        Some(one.as_str())
    );
    s.end_agent("agent-1").unwrap();
    assert_eq!(s.get_item(b).unwrap().claimed_by, None);

    // The main one releases a subagent's claim; the session's end, all.
    s.claim(b, &two).unwrap();
    s.release(b, Some(&main)).unwrap();
    s.claim(b, &two).unwrap();
    s.end_session(None).unwrap();
    assert_eq!(s.get_item(a).unwrap().claimed_by, None);
    assert_eq!(s.get_item(b).unwrap().claimed_by, None);
}

/// #225: the database holds work to what #215 asks of the code. Moving a
/// task to in_progress claims it; closing it as done needs what was done,
/// kept as its resolution. Under the code, the triggers of v18 refuse the
/// same, from now on only: what is already in progress without a claim
/// stays valid, and a claim may still be released.
#[test]
fn the_database_holds_work_to_a_claim_and_a_resolution() {
    let mut s = store();
    let a = task(&mut s, "Parser");
    // in_progress claims it for whoever moves it (no session: the CLI).
    s.set_status(a, Status::InProgress, None).unwrap();
    assert_eq!(s.get_item(a).unwrap().claimed_by.as_deref(), Some("cli"));
    // done needs what was done; the store says so before the database.
    let e = invalid(s.set_status(a, Status::Done, None));
    assert!(e.contains("needs a summary"), "{e}");

    // Under the code: the triggers.
    let b = task(&mut s, "Lexer");
    let c = s.connection();
    let e = c
        .execute("UPDATE items SET status = 'in_progress' WHERE id = ?1", [b])
        .unwrap_err();
    assert!(e.to_string().contains("claimed by whoever"), "{e}");
    // Done only from in_progress (#229), and with a resolution.
    let close = "UPDATE items SET status = 'done', closed_at = '2026-12-10T00:00:00Z',
                         claimed_by = NULL, claimed_at = NULL WHERE id = ?1";
    let e = c.execute(close, [b]).unwrap_err();
    assert!(e.to_string().contains("only from in_progress"), "{e}");
    c.execute(
        "UPDATE items SET status = 'in_progress', claimed_by = 'x',
                claimed_at = '2026-12-10T00:00:00Z' WHERE id = ?1",
        [b],
    )
    .unwrap();
    let e = c.execute(close, [b]).unwrap_err();
    assert!(e.to_string().contains("summary of what was done"), "{e}");
    // The store says so first, for open and for blocked work.
    let o = task(&mut s, "Open one");
    let e = invalid(s.finish_item(o, Some("done"), Some(&nothing())));
    assert!(e.contains("is open") && e.contains("start 3"), "{e}");
    s.set_status(o, Status::Blocked, Some("the vendor"))
        .unwrap();
    assert!(invalid(s.finish_item(o, Some("done"), Some(&nothing()))).contains("is blocked"));
    // Discarding is not finishing: from any status.
    s.set_status(o, Status::Discarded, None).unwrap();
    // A decision is not work: it is discarded, without a resolution.
    let d = s
        .create_item(NewItem::new(Kind::Decision, "Use X"))
        .unwrap();
    let c = s.connection();
    c.execute(
        "UPDATE items SET status = 'discarded', closed_at = '2026-12-10T00:00:00Z' WHERE id = ?1",
        [d],
    )
    .unwrap();
    // A blank resolution is refused by its CHECK.
    assert!(
        c.execute("UPDATE items SET resolution = '  ' WHERE id = ?1", [a])
            .is_err()
    );
    // Releasing a claim of work in progress stays possible (the session
    // that held it ended).
    s.release(a, None).unwrap();
    assert_eq!(s.get_item(a).unwrap().status, Status::InProgress);

    // Reopened, it keeps how it ended the first time, shown as such;
    // closing it again replaces it.
    s.finish_item(a, Some("First version (abc1234)"), Some(&nothing()))
        .unwrap();
    s.set_status(a, Status::Open, None).unwrap();
    let i = s.get_item(a).unwrap();
    assert!(
        i.resolution
            .as_deref()
            .unwrap()
            .starts_with("First version (abc1234)\n\nNo notes:")
    );
    let shown = s
        .show_text(a, nomd_core::render::History::Hidden, true)
        .unwrap();
    assert!(
        shown.contains("Done before: First version (abc1234)"),
        "{shown}"
    );
    // Reopened work goes through in_progress again (#229).
    s.set_status(a, Status::InProgress, None).unwrap();
    s.finish_item(a, Some("Second version (def5678)"), Some(&nothing()))
        .unwrap();
    assert_eq!(
        s.get_item(a).unwrap().resolution.as_deref(),
        Some("Second version (def5678)\n\nNo notes: nothing to keep in a test")
    );
    // The history has each resolution.
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_type = 'item' AND target_id = ?1
               AND field = 'resolution'",
            [a],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
}

/// #230: a decision or note under an item holds, it does not pend: the
/// item closes and stays in the to-do list; only work under it waits.
#[test]
fn knowledge_under_an_item_does_not_hold_it() {
    let mut s = store();
    let parent = task(&mut s, "Phase");
    for kind in [Kind::Decision, Kind::Note] {
        let mut n = NewItem::new(kind, "Holds while the phase runs");
        n.parent_id = Some(parent);
        s.create_item(n).unwrap();
    }
    let todo: Vec<i64> = s
        .todo_view(&[], false, false)
        .unwrap()
        .items
        .iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(todo, vec![parent]);
    assert!(s.waiting_on_items().unwrap().is_empty());
    done(&mut s, parent).unwrap();
    // A note can still be written under closed work; work cannot.
    let mut n = NewItem::new(Kind::Note, "Learned afterwards");
    n.parent_id = Some(parent);
    s.create_item(n).unwrap();
    let mut t = NewItem::new(Kind::Task, "More work");
    t.parent_id = Some(parent);
    assert!(s.create_item(t).is_err());
}

/// A decision or note is open while it holds and discarded when it no
/// longer does: never in progress, blocked or done, in the code and in
/// the database.
#[test]
fn knowledge_is_open_or_discarded() {
    let mut s = store();
    let d = s
        .create_item(NewItem::new(Kind::Decision, "Use X"))
        .unwrap();
    for (st, why) in [
        (Status::InProgress, None),
        (Status::Blocked, Some("waiting")),
    ] {
        assert!(invalid(s.set_status(d, st, why)).contains("open while it holds"));
    }
    assert!(
        invalid(s.finish_item(d, Some("held"), Some(&nothing()))).contains("open while it holds")
    );
    let c = s.connection();
    let e = c
        .execute(
            "UPDATE items SET status = 'done', closed_at = '2026-12-10T00:00:00Z' WHERE id = ?1",
            [d],
        )
        .unwrap_err();
    assert!(e.to_string().contains("open while it holds"), "{e}");
    let e = c
        .execute(
            "INSERT INTO items(kind, title, status, closed_at, search_title)
             VALUES ('note', 'n', 'done', '2026-12-10T00:00:00Z', 'n')",
            [],
        )
        .unwrap_err();
    assert!(e.to_string().contains("open while it holds"), "{e}");

    // Work under way does not turn into knowledge; open or discarded does.
    let t = task(&mut s, "Do Y");
    s.start_item(t, "session-1").unwrap();
    let to_note = ItemPatch {
        kind: Some(Kind::Note),
        ..Default::default()
    };
    assert!(invalid(s.update_item(t, to_note.clone())).contains("is in_progress"));
    s.set_status(t, Status::Open, None).unwrap();
    s.update_item(t, to_note).unwrap();
    s.set_status(d, Status::Discarded, None).unwrap();
}

/// A claim is held on started work only: claiming what is open starts it,
/// going back to open releases it, and the database holds no other.
#[test]
fn a_claim_is_held_on_started_work_only() {
    let mut s = store();
    let a = task(&mut s, "a");
    s.claim(a, "session-1").unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.claimed_by.as_deref()),
        (Status::InProgress, Some("session-1"))
    );
    let statuses: Vec<_> = s
        .item_events(a)
        .unwrap()
        .into_iter()
        .filter(|e| e.field.as_deref() == Some("status"))
        .map(|e| e.new_value)
        .collect();
    assert_eq!(statuses, [Some("in_progress".to_owned())]);
    // Blocked keeps it; back to open lets it go.
    s.set_status(a, Status::Blocked, Some("the vendor"))
        .unwrap();
    assert!(s.get_item(a).unwrap().claimed_by.is_some());
    s.set_status(a, Status::Open, None).unwrap();
    assert_eq!(s.get_item(a).unwrap().claimed_by, None);

    let c = s.connection();
    for sql in [
        // Open work, then knowledge, then closed work.
        "UPDATE items SET claimed_by = 'x', claimed_at = '2026-12-10T00:00:00Z' WHERE id = 1",
        "INSERT INTO items(kind, title, claimed_by, claimed_at, search_title)
         VALUES ('decision', 'd', 'x', '2026-12-10T00:00:00Z', 'd')",
        "INSERT INTO items(kind, title, status, closed_at, claimed_by, claimed_at, search_title)
         VALUES ('task', 't', 'discarded', '2026-12-10T00:00:00Z', 'x',
                 '2026-12-10T00:00:00Z', 't')",
    ] {
        let e = c.execute(sql, []).unwrap_err();
        assert!(e.to_string().contains("claim is held only"), "{sql}: {e}");
    }
}

/// Work that waits on another item does not start (nor get claimed) until
/// that one is closed: the same test as the to-do list.
#[test]
fn work_that_waits_does_not_start() {
    let mut s = store();
    let first = task(&mut s, "first");
    let then = task(&mut s, "then");
    s.link(first, LinkKind::Blocks, then).unwrap();
    for e in [
        invalid(s.start_item(then, "session-1")),
        invalid(s.claim(then, "session-1")),
        invalid(s.set_status(then, Status::InProgress, None)),
    ] {
        assert!(e.contains("it waits on #1"), "{e}");
    }
    assert_eq!(s.get_item(then).unwrap().claimed_by, None);
    let e = s
        .connection()
        .execute(
            "UPDATE items SET status = 'in_progress', claimed_by = 'x',
                    claimed_at = '2026-12-10T00:00:00Z' WHERE id = ?1",
            [then],
        )
        .unwrap_err();
    assert!(e.to_string().contains("open blocker"), "{e}");
    // Blocked while waiting is fine; once the blocker is done it starts.
    s.set_status(then, Status::Blocked, Some("on #1")).unwrap();
    done(&mut s, first).unwrap();
    s.start_item(then, "session-1").unwrap();
}

/// Migrating to schema 18 moves the decisions and notes closed as done
/// back to open (they still hold), or to discarded when another item
/// supersedes them (they no longer do), in the history.
#[test]
fn migrating_opens_the_knowledge_closed_as_done() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        for sql in &db::MIGRATIONS[..17] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 17).unwrap();
        conn.execute_batch(
            "INSERT INTO items(id, kind, title, status, closed_at, archived, search_title) VALUES
               (1, 'decision', 'Use X', 'done', '2026-12-01T00:00:00Z', 1, 'use x'),
               (2, 'note', 'Old', 'discarded', '2026-12-01T00:00:00Z', 0, 'old'),
               (3, 'task', 'Done', 'done', '2026-12-01T00:00:00Z', 0, 'done'),
               (4, 'note', 'Measured A', 'done', '2026-12-01T00:00:00Z', 0, 'measured a'),
               (5, 'decision', 'Do B instead', 'open', NULL, 0, 'do b instead');
             INSERT INTO links(src_id, dst_id, kind) VALUES (5, 4, 'supersedes');",
        )
        .unwrap();
    }
    let s = open(&path);
    let one = s.get_item(1).unwrap();
    assert_eq!(
        (one.status, one.closed_at, one.archived),
        (Status::Open, None, false)
    );
    assert_eq!(s.get_item(2).unwrap().status, Status::Discarded);
    assert_eq!(s.get_item(3).unwrap().status, Status::Done);
    let four = s.get_item(4).unwrap();
    assert_eq!(
        (four.status, four.closed_at.as_deref()),
        (Status::Discarded, Some("2026-12-01T00:00:00Z"))
    );
    assert_eq!(s.get_item(5).unwrap().status, Status::Open);
    let fields: Vec<_> = s
        .item_events(1)
        .unwrap()
        .into_iter()
        .map(|e| (e.field, e.old_value, e.new_value))
        .collect();
    assert!(fields.contains(&(
        Some("status".into()),
        Some("done".into()),
        Some("open".into())
    )));
    assert!(fields.contains(&(Some("archived".into()), Some("1".into()), Some("0".into()))));
}

/// Closing work says what it leaves to remember (#236): the notes taken
/// from it, linked to it, or why there are none.
#[test]
fn closing_work_names_its_notes_or_why_there_are_none() {
    use nomd_core::Kept;
    let mut s = store();
    let t = s
        .create_item(NewItem::new(Kind::Task, "Measure the cache"))
        .unwrap();
    let n = s
        .create_item(NewItem::new(
            Kind::Note,
            "The cache hits 92% on the real database",
        ))
        .unwrap();
    let d = s
        .create_item(NewItem::new(Kind::Decision, "Keep the cache"))
        .unwrap();
    s.set_status(t, Status::InProgress, None).unwrap();
    // Nothing said, an empty reason, an empty list: refused.
    for kept in [
        None,
        Some(Kept::Nothing("  ".into())),
        Some(Kept::Notes(vec![])),
    ] {
        let e = invalid(s.finish_item(t, Some("Measured"), kept.as_ref()));
        assert!(e.contains("no_notes"), "{e}");
    }
    // Only notes count, and not the item itself. The message is one line
    // of text, without the code's indentation inside it (#326).
    for (wrong, kind) in [(d, "decision"), (t, "task")] {
        let e = invalid(s.finish_item(t, Some("Measured"), Some(&Kept::Notes(vec![wrong]))));
        assert_eq!(
            e,
            format!(
                "#{wrong} is a {kind}, not a note: notes lists the notes recorded from this \
                 work (create_item with kind note)"
            )
        );
    }
    assert_eq!(s.get_item(t).unwrap().status, Status::InProgress);
    // The note given is linked to the work, once, and named in how it ended.
    s.finish_item(
        t,
        Some("Measured (abc1234)"),
        Some(&Kept::Notes(vec![n, n])),
    )
    .unwrap();
    let i = s.get_item(t).unwrap();
    assert_eq!(i.status, Status::Done);
    assert_eq!(
        i.resolution.as_deref(),
        Some(format!("Measured (abc1234)\n\nNotes: #{n}").as_str())
    );
    let links: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = 'related'",
            [t, n],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(links, 1);
    // Closed again after reopening, a link already there is kept as is.
    s.set_status(t, Status::InProgress, None).unwrap();
    s.finish_item(t, Some("Measured again"), Some(&Kept::Notes(vec![n])))
        .unwrap();
}

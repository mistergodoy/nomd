//! What done and review take, and the item as their write finds it.

use super::*;

/// With review required for a kind (meta, by project), done from in
/// progress is refused, pointing at review; the database refuses it too.
/// The owner approves from the CLI (no session), even work they submitted
/// there. An import closing what a file checks as done does not wait.
#[test]
fn required_review_refuses_a_direct_done() {
    let mut s = store();
    assert!(s.review_kinds().unwrap().is_empty(), "off by default");
    let invalid_kind = invalid(s.set_review_kinds(&[Kind::Note]));
    assert!(invalid_kind.contains("never done"), "{invalid_kind}");
    assert_eq!(
        s.set_review_kinds(&[Kind::Debt, Kind::Task]).unwrap(),
        [Kind::Task, Kind::Debt]
    );
    let a = task(&mut s, "Feature");
    s.set_status(a, Status::InProgress, None).unwrap();
    let e = invalid(s.finish_item(a, Some("did it"), Some(&nothing())));
    assert!(e.contains("set_status review"), "{e}");
    let e = s
        .connection()
        .execute(
            "UPDATE items SET status = 'done', resolution = 'x',
                              closed_at = '2026-12-13T00:00:00Z', claimed_by = NULL,
                              claimed_at = NULL
              WHERE id = ?1",
            [a],
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("review is required"), "{e}");
    // A bug is not in the list: done as before.
    let b = s.create_item(NewItem::new(Kind::Bug, "Crash")).unwrap();
    s.set_status(b, Status::InProgress, None).unwrap();
    s.finish_item(b, Some("fixed"), Some(&nothing())).unwrap();

    // The owner, at a terminal: submits and approves.
    s.submit_review(a, Some("did it"), Some(&nothing()))
        .unwrap();
    s.finish_item(a, Some("checked by hand"), None).unwrap();
    let r = s.get_item(a).unwrap().resolution.unwrap();
    assert!(
        r.ends_with("Reviewed by the owner (terminal, no session): checked by hand"),
        "{r}"
    );

    // Off again.
    assert!(s.set_review_kinds(&[]).unwrap().is_empty());
    let c = task(&mut s, "Small");
    s.set_status(c, Status::InProgress, None).unwrap();
    s.finish_item(c, Some("done"), Some(&nothing())).unwrap();
}

/// Work goes to review only from in progress, with a summary and what it
/// leaves to remember, and not with open work under it.
#[test]
fn review_takes_what_done_takes() {
    let mut s = store();
    let a = task(&mut s, "Parent");
    let e = invalid(s.submit_review(a, Some("x"), Some(&nothing())));
    assert!(e.contains("from in_progress"), "{e}");
    s.set_status(a, Status::InProgress, None).unwrap();
    let e = invalid(s.submit_review(a, None, Some(&nothing())));
    assert!(e.contains("needs a summary"), "{e}");
    let e = invalid(s.submit_review(a, Some("x"), None));
    assert!(e.contains("what it leaves to remember"), "{e}");
    let e = invalid(s.set_status(a, Status::Review, None));
    assert!(e.contains("needs a summary"), "{e}");
    let mut child = NewItem::new(Kind::Task, "Child");
    child.parent_id = Some(a);
    s.create_item(child).unwrap();
    let e = invalid(s.submit_review(a, Some("x"), Some(&nothing())));
    assert!(e.contains("open children"), "{e}");
    let note = s.create_item(NewItem::new(Kind::Note, "Found")).unwrap();
    let d = s
        .create_item(NewItem::new(Kind::Decision, "Chosen"))
        .unwrap();
    let e = invalid(s.submit_review(d, Some("x"), Some(&nothing())));
    assert!(e.contains("only a task, bug or debt is reviewed"), "{e}");
    let b = task(&mut s, "Other");
    s.set_status(b, Status::InProgress, None).unwrap();
    s.submit_review(b, Some("did b"), Some(&Kept::Notes(vec![note])))
        .unwrap();
    let r = s.get_item(b).unwrap().resolution.unwrap();
    assert_eq!(r, format!("did b\n\nNotes: #{note}"));
    let shown = nomd_core::render::detail(&s.show(b).unwrap());
    assert!(shown.contains("Submitted for review: did b"), "{shown}");
}

/// Closing work as done, approving it and submitting it for review each
/// write its status and the links to its notes together (#667): a link
/// refused leaves the item as it was, not closed with its notes unlinked.
#[test]
fn the_notes_are_linked_in_the_write_that_closes_the_work() {
    let mut s = store();
    let note = s
        .create_item(NewItem::new(Kind::Note, "The parser is slow on long lines"))
        .unwrap();
    let a = task(&mut s, "Parser");
    let b = task(&mut s, "Lexer");
    s.start_item(a, "cli").unwrap();
    s.start_item(b, "cli").unwrap();
    s.submit_review(b, Some("lexer written"), Some(&nothing()))
        .unwrap();
    // Every new link refused, from this connection only.
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_links BEFORE INSERT ON links
             BEGIN SELECT RAISE(ABORT, 'links refused in a test'); END",
        )
        .unwrap();
    let kept = Kept::Notes(vec![note]);
    let status_events = |s: &Store, id: i64| changes(s, id, "status").len();
    let (a_before, b_before) = (status_events(&s, a), status_events(&s, b));

    assert!(
        s.finish_item(a, Some("parser written"), Some(&kept))
            .is_err()
    );
    assert!(
        s.submit_review(a, Some("parser written"), Some(&kept))
            .is_err()
    );
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.resolution), (Status::InProgress, None));
    assert_eq!(status_events(&s, a), a_before);

    assert!(
        s.finish_item(b, Some("ran the tests"), Some(&kept))
            .is_err()
    );
    let i = s.get_item(b).unwrap();
    assert_eq!(i.status, Status::Review);
    assert!(!i.resolution.unwrap().contains("ran the tests"));
    assert_eq!(status_events(&s, b), b_before);

    s.connection()
        .execute_batch("DROP TRIGGER no_links")
        .unwrap();
    s.finish_item(b, Some("ran the tests"), Some(&kept))
        .unwrap();
    s.finish_item(a, Some("parser written"), Some(&kept))
        .unwrap();
    for id in [a, b] {
        let d = s.show(id).unwrap();
        assert_eq!(d.item.status, Status::Done);
        assert!(
            d.links
                .iter()
                .any(|l| l.kind == LinkKind::Related && l.other_id == note),
            "{:?}",
            d.links
        );
    }
}

/// Done and review read the item under the lock of their write (review of
/// 63415ea): work another process submits for review between the call and
/// its write (here, as the write is about to start) is approved, not closed
/// over the submission; and work it closes meanwhile is not sent to review.
#[test]
fn done_and_review_see_the_item_as_their_write_finds_it() {
    use std::sync::{Arc, Mutex};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = open(&path);
    s.set_base_branch("main").unwrap();
    let a = task(&mut s, "Parser");
    let b = task(&mut s, "Lexer");
    let mut other = open(&path);
    let one = other.start_session(Some("one")).unwrap();
    let me = session_holder(one);
    other.start_item(a, &me).unwrap();
    other.start_item(b, &me).unwrap();
    let other = Arc::new(Mutex::new(other));

    // Submitted for review as done is about to write.
    let submit = Mutex::new(Some(Arc::clone(&other)));
    s.set_interrupt(Some(Arc::new(move || {
        if let Some(o) = submit.lock().unwrap().take() {
            o.lock()
                .unwrap()
                .submit_review(a, Some("parser written, commit abc"), Some(&nothing()))
                .unwrap();
        }
        false
    })));
    s.finish_item(a, Some("ran the tests"), Some(&nothing()))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(i.status, Status::Done);
    let r = i.resolution.unwrap();
    assert!(r.starts_with("parser written, commit abc"), "{r}");
    assert!(
        r.ends_with("Reviewed by the owner (terminal, no session): ran the tests"),
        "{r}"
    );

    // Closed as review is about to write.
    let close = Mutex::new(Some(Arc::clone(&other)));
    s.set_interrupt(Some(Arc::new(move || {
        if let Some(o) = close.lock().unwrap().take() {
            o.lock()
                .unwrap()
                .finish_item(b, Some("lexer written elsewhere"), Some(&nothing()))
                .unwrap();
        }
        false
    })));
    let e = invalid(s.submit_review(b, Some("lexer written"), Some(&nothing())));
    assert!(e.contains("is done"), "{e}");
    s.set_interrupt(None);
    let i = s.get_item(b).unwrap();
    assert_eq!(i.status, Status::Done);
    assert!(i.resolution.unwrap().starts_with("lexer written elsewhere"));
}

/// Start reads the item under the lock of its write (#321): work another
/// process puts to the owner between the call and
/// its write (here, as the write is about to start) is refused with what it
/// waits for, not started over it.
#[test]
fn start_sees_the_item_as_its_write_finds_it() {
    use std::sync::{Arc, Mutex};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = open(&path);
    s.set_base_branch("main").unwrap();
    let a = task(&mut s, "Parser");
    let other = Arc::new(Mutex::new(open(&path)));

    let ask = Mutex::new(Some(Arc::clone(&other)));
    s.set_interrupt(Some(Arc::new(move || {
        if let Some(o) = ask.lock().unwrap().take() {
            o.lock()
                .unwrap()
                .ask_owner(a, "which grammar?", &choices(&[("LL", ""), ("LR", "")]))
                .unwrap();
        }
        false
    })));
    let e = invalid(s.start_item(a, "session-1"));
    s.set_interrupt(None);
    assert!(e.contains("waits on the owner: which grammar?"), "{e}");
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::AwaitingOwner, None));
}

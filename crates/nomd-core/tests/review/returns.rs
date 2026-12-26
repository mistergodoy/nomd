//! Work in review, approved or returned: to whom it goes back, where it waits
//! (#625), and what of it was done before.

use super::*;

/// Work submitted for review carries its proposed resolution and is let
/// go; the conversation that submitted it neither takes it to review nor
/// approves it; another one (a subagent of the same session counts) takes
/// it, and its approval closes it with both summaries.
#[test]
fn work_in_review_is_approved_by_another_conversation() {
    let mut s = store();
    let a = task(&mut s, "Parser");
    let one = s.start_session(Some("one")).unwrap();
    let me = session_holder(one);
    s.start_item(a, &me).unwrap();
    s.submit_review(a, Some("parser written, commit abc"), Some(&nothing()))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(i.status, Status::Review);
    assert_eq!(i.claimed_by, None, "the submitter lets go");
    assert!(
        i.resolution
            .as_deref()
            .unwrap()
            .starts_with("parser written")
    );
    assert_eq!(s.review_submitter(a).unwrap().as_deref(), Some(me.as_str()));
    // Out of the to-do list: finished, not to do.
    assert!(s.todo().unwrap().iter().all(|i| i.id != a));
    // Not by the same conversation.
    let e = invalid(s.start_next_review(&me, &[], false));
    assert!(e.contains("nothing to review"), "{e}");
    let e = invalid(s.start_review(a, &me));
    assert!(
        e.contains("submitted for review by this conversation"),
        "{e}"
    );
    let e = invalid(s.finish_item(a, Some("looks fine"), None));
    assert!(
        e.contains("submitted for review by this conversation"),
        "{e}"
    );
    // Not started as work, nor claimed as such.
    let e = invalid(s.start_item(a, &me));
    assert!(e.contains("is in review"), "{e}");
    let e = invalid(s.claim(a, "session-9"));
    assert!(e.contains("start it with review"), "{e}");

    // A reviewer subagent of the same session.
    s.set_agent(Some("reviewer".into()));
    let reviewer = s.actor().holder();
    assert_eq!(s.start_next_review(&reviewer, &[], false).unwrap(), a);
    assert_eq!(
        s.get_item(a).unwrap().claimed_by.as_deref(),
        Some(reviewer.as_str())
    );
    // Taken: another reviewer does not get it.
    let e = invalid(s.start_next_review("session-7", &[], false));
    assert!(e.contains("nothing to review"), "{e}");
    s.finish_item(a, Some("ran the tests, read the diff"), None)
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::Done, None));
    let r = i.resolution.unwrap();
    assert!(r.starts_with("parser written, commit abc"), "{r}");
    assert!(
        r.ends_with(&format!(
            "Reviewed by {reviewer}: ran the tests, read the diff"
        )),
        "{r}"
    );
}

/// Work in review is taken to review in the order the "awaiting review"
/// section of todo lists it (#635, its review): most urgent first, then
/// bugs, debts and tasks, then the oldest; not by when it was submitted,
/// which put the task submitted first ahead of the bug and the debt.
#[test]
fn review_is_taken_in_the_order_todo_shows_it() {
    let mut s = store();
    let new = |kind, title: &str, priority| NewItem {
        priority,
        ..NewItem::new(kind, title)
    };
    let task = s.create_item(new(Kind::Task, "Task", 2)).unwrap();
    let bug = s.create_item(new(Kind::Bug, "Bug", 2)).unwrap();
    let debt = s.create_item(new(Kind::Debt, "Debt", 2)).unwrap();
    let urgent = s.create_item(new(Kind::Task, "Urgent", 1)).unwrap();
    for id in [task, bug, debt, urgent] {
        s.start_item(id, "session-9").unwrap();
        s.submit_review(id, Some("done in a test"), Some(&nothing()))
            .unwrap();
    }
    // What the section shows that no one holds.
    let section = |s: &Store| -> Vec<i64> {
        s.work_sections(&[], false)
            .unwrap()
            .into_iter()
            .find(|(status, _)| *status == Status::Review)
            .map(|(_, items)| {
                items
                    .into_iter()
                    .filter(|i| i.claimed_by.is_none())
                    .map(|i| i.id)
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(section(&s), vec![urgent, bug, debt, task]);
    let mut taken = Vec::new();
    for n in 1..=4 {
        let first = section(&s)[0];
        let id = s
            .start_next_review(&format!("session-{n}"), &[], false)
            .unwrap();
        assert_eq!(id, first);
        taken.push(id);
    }
    assert_eq!(taken, vec![urgent, bug, debt, task]);
    let e = invalid(s.start_next_review("session-5", &[], false));
    assert!(e.contains("nothing to review"), "{e}");
}

/// Returned work goes back to the conversation that submitted it while
/// that one is open, with what the review found missing; to the to-do
/// list once it is over. A return without a reason is refused.
#[test]
fn returned_work_goes_back_with_what_is_missing() {
    let mut s = store();
    let a = task(&mut s, "Lexer");
    let one = s.start_session(Some("one")).unwrap();
    s.start_item(a, &session_holder(one)).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();

    let two = s.start_session(Some("two")).unwrap();
    s.start_review(a, &session_holder(two)).unwrap();
    let e = invalid(s.set_status(a, Status::InProgress, None));
    assert!(e.contains("what the review found missing"), "{e}");
    let e = invalid(s.set_status(a, Status::Blocked, Some("x")));
    assert!(e.contains("is in review"), "{e}");
    s.set_status(a, Status::InProgress, Some("no test for empty input"))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(i.status, Status::InProgress);
    assert_eq!(
        i.claimed_by,
        Some(session_holder(one)),
        "back to its author"
    );
    assert_eq!(i.review_note.as_deref(), Some("no test for empty input"));
    assert!(nomd_core::render::item_line(&i).contains("(returned from review: no test for empty"));

    // Submitted again, the note goes; returned after its author is over,
    // the work goes to the to-do list.
    s.set_session(Some(one));
    s.submit_review(a, Some("lexer done, empty input tested"), Some(&nothing()))
        .unwrap();
    assert_eq!(s.get_item(a).unwrap().review_note, None);
    s.end_session(None).unwrap();
    s.set_session(Some(two));
    s.set_status(a, Status::InProgress, Some("still no docs"))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::Open, None));
    assert!(s.todo().unwrap().iter().any(|t| t.id == a));
}

/// Work a subagent submitted goes to the to-do list when returned (#625),
/// though its session is open and the review asked for in_progress: not
/// to the session's main conversation, which takes work from the list.
/// The return is one change, review to open, made by the reviewer, who
/// lets go of it (no claim, no claimed_at). The next start without an id
/// (the loop's next subagent) takes it again, with what the review found
/// missing. Returned with open, the same.
#[test]
fn a_subagents_returned_work_goes_to_the_to_do_list() {
    let mut s = store();
    let a = task(&mut s, "Lexer");
    let one = s.start_session(Some("one")).unwrap();
    s.set_agent(Some("worker".into()));
    let worker = s.actor().holder();
    assert_eq!(worker, format!("{}/worker", session_holder(one)));
    assert_eq!(s.start_next(&worker, &[], false, false).unwrap(), a);
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    assert_eq!(
        s.review_submitter(a).unwrap().as_deref(),
        Some(worker.as_str())
    );

    s.set_agent(None);
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    s.start_review(a, &reviewer).unwrap();
    assert!(s.get_item(a).unwrap().claimed_at.is_some());
    s.set_status(a, Status::InProgress, Some("no test for empty input"))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.claimed_by, i.claimed_at),
        (Status::Open, None, None),
        "not to session {one}'s main conversation"
    );
    assert_eq!(i.review_note.as_deref(), Some("no test for empty input"));
    assert!(s.todo().unwrap().iter().any(|t| t.id == a));
    let w = Some("worker".to_owned());
    assert_eq!(
        changes(&s, a, "status"),
        [
            ("open -> in_progress".to_owned(), Some(one), w.clone()),
            ("in_progress -> review".to_owned(), Some(one), w.clone()),
            ("review -> open".to_owned(), Some(two), None),
        ],
        "straight to open, never in progress with the main conversation"
    );
    assert_eq!(
        changes(&s, a, "claimed_by"),
        [
            (format!("NULL -> {worker}"), Some(one), w.clone()),
            (format!("{worker} -> NULL"), Some(one), w.clone()),
            (format!("NULL -> {reviewer}"), Some(two), None),
            (format!("{reviewer} -> NULL"), Some(two), None),
        ]
    );
    assert_eq!(
        changes(&s, a, "review_note"),
        [(
            "NULL -> no test for empty input".to_owned(),
            Some(two),
            None
        )]
    );

    // The loop's next subagent, in session one, takes it with start.
    s.set_session(Some(one));
    s.set_agent(Some("worker-2".into()));
    let next = s.actor().holder();
    assert_eq!(s.start_next(&next, &[], false, false).unwrap(), a);
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.claimed_by.as_deref()),
        (Status::InProgress, Some(next.as_str()))
    );
    assert!(i.claimed_at.is_some());
    assert_eq!(i.review_note.as_deref(), Some("no test for empty input"));
    assert_eq!(
        changes(&s, a, "status").last(),
        Some(&(
            "open -> in_progress".to_owned(),
            Some(one),
            Some("worker-2".to_owned())
        ))
    );

    // Submitted again by it and returned with open: the list too.
    s.submit_review(a, Some("lexer done, empty input tested"), Some(&nothing()))
        .unwrap();
    s.set_agent(None);
    s.set_session(Some(two));
    s.start_review(a, &reviewer).unwrap();
    s.set_status(a, Status::Open, Some("still no docs"))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.claimed_by, i.claimed_at),
        (Status::Open, None, None)
    );
    assert_eq!(
        changes(&s, a, "status").last(),
        Some(&("review -> open".to_owned(), Some(two), None))
    );
}

/// Returned work that waits on other items (#625, from review): open
/// blockers, or open work under it, or both, leave it open and out of the
/// to-do list, a subagent's work as the main conversation's (whose session
/// is open: it would go back to it otherwise). Start without an id passes
/// it by, still with one of two blockers done, and takes it, with what was
/// missing, once none is left; the main conversation's work, with a
/// blocker and two pieces of work under it, still waits on the one left.
#[test]
fn returned_work_that_waits_stays_out_of_the_to_do_list() {
    let mut s = store();
    let a = task(&mut s, "Lexer");
    let b = task(&mut s, "Parser");
    let one = s.start_session(Some("one")).unwrap();
    s.set_agent(Some("worker".into()));
    let worker = s.actor().holder();
    s.start_item(a, &worker).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    s.set_agent(None);
    s.start_item(b, &session_holder(one)).unwrap();
    s.submit_review(b, Some("parser done"), Some(&nothing()))
        .unwrap();

    // While in review, a gets two open blockers; b, one of them and two
    // pieces of open work under it.
    let grammar = task(&mut s, "Grammar");
    s.link(grammar, LinkKind::Blocks, a).unwrap();
    let under_b = |s: &mut Store, title: &str| {
        let mut child = NewItem::new(Kind::Task, title);
        child.parent_id = Some(b);
        s.create_item(child).unwrap()
    };
    let recovery = under_b(&mut s, "Error recovery");
    let tokens = task(&mut s, "Tokens");
    s.link(tokens, LinkKind::Blocks, a).unwrap();
    s.link(tokens, LinkKind::Blocks, b).unwrap();
    let messages = under_b(&mut s, "Error messages");

    let two = s.start_session(Some("two")).unwrap();
    for (id, why) in [
        (a, format!("it waits on #{grammar}, #{tokens}")),
        (
            b,
            format!("it waits on #{tokens}; open work under it: #{recovery}, #{messages}"),
        ),
    ] {
        s.start_review(id, &session_holder(two)).unwrap();
        s.set_status(id, Status::InProgress, Some("no test for empty input"))
            .unwrap();
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.claimed_by, i.claimed_at),
            (Status::Open, None, None),
            "#{id}"
        );
        assert_eq!(s.waiting_reason(id).unwrap(), Some(why));
        assert!(s.todo().unwrap().iter().all(|t| t.id != id), "#{id}");
        assert_eq!(
            changes(&s, id, "status").last(),
            Some(&("review -> open".to_owned(), Some(two), None))
        );
    }

    // The loop's next subagent: not a, which cannot start; the blockers
    // first, then a.
    s.set_session(Some(one));
    s.set_agent(Some("worker-2".into()));
    let next = s.actor().holder();
    let e = invalid(s.start_item(a, &next));
    assert!(e.contains("cannot start"), "{e}");
    assert_eq!(s.start_next(&next, &[], false, false).unwrap(), grammar);
    s.finish_item(grammar, Some("grammar written"), Some(&nothing()))
        .unwrap();
    // One of two done: a still waits, out of the list.
    assert_eq!(
        s.waiting_reason(a).unwrap(),
        Some(format!("it waits on #{tokens}"))
    );
    assert!(s.todo().unwrap().iter().all(|t| t.id != a));
    let e = invalid(s.start_item(a, &next));
    assert!(e.contains(&format!("it waits on #{tokens}")), "{e}");
    s.set_status(tokens, Status::Discarded, None).unwrap();
    assert_eq!(s.waiting_reason(a).unwrap(), None);
    assert_eq!(s.start_next(&next, &[], false, false).unwrap(), a);
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.claimed_by.as_deref()),
        (Status::InProgress, Some(next.as_str()))
    );
    assert_eq!(i.review_note.as_deref(), Some("no test for empty input"));
    assert_eq!(
        s.waiting_reason(b).unwrap(),
        Some(format!("open work under it: #{recovery}, #{messages}")),
        "tokens discarded, the work under it is left"
    );
    assert!(s.todo().unwrap().iter().all(|t| t.id != b), "still waits");
}

/// Returned work waits while the to-do list sees it waiting (#625, from
/// review): while any task, bug or debt, neither done nor discarded,
/// blocks it or is under it. An item that both blocks it and is under it
/// still holds it with one of the two relations left, whichever ends
/// first; one only under it or only blocking it, made a decision or note,
/// no longer holds it, though open; and start without an id takes the
/// work then. One that is both and lets go with both relations intact:
/// `an_item_both_blocking_and_under_returned_work_lets_go_relations_intact`.
#[test]
fn returned_work_waits_while_the_list_sees_it_waiting() {
    let mut s = store();
    let a = task(&mut s, "Lexer");
    let one = s.start_session(Some("one")).unwrap();
    s.set_agent(Some("worker".into()));
    let worker = s.actor().holder();
    s.start_item(a, &worker).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    s.set_agent(None);

    // While in review: two items both under a and blocking it, one more
    // under it, one more blocking it.
    let under_a = |s: &mut Store, title: &str| {
        let mut child = NewItem::new(Kind::Task, title);
        child.parent_id = Some(a);
        s.create_item(child).unwrap()
    };
    let grammar = under_a(&mut s, "Grammar");
    let tokens = under_a(&mut s, "Tokens");
    let messages = under_a(&mut s, "Error messages");
    let spec = task(&mut s, "Spec");
    for b in [grammar, tokens, spec] {
        s.link(b, LinkKind::Blocks, a).unwrap();
    }
    let two = s.start_session(Some("two")).unwrap();
    s.start_review(a, &session_holder(two)).unwrap();
    s.set_status(a, Status::InProgress, Some("no test for empty input"))
        .unwrap();
    let in_list = |s: &Store| s.todo().unwrap().iter().any(|t| t.id == a);
    let why = |s: &Store| s.waiting_reason(a).unwrap();
    assert_eq!(
        why(&s),
        Some(format!(
            "it waits on #{grammar}, #{tokens}, #{spec}; open work under it: #{grammar}, \
             #{tokens}, #{messages}"
        ))
    );
    assert_eq!(s.get_item(a).unwrap().status, Status::Open);
    assert!(!in_list(&s));

    // grammar unlinked, still under a: it still holds it; moved from
    // under it too, no longer.
    s.unlink(grammar, LinkKind::Blocks, a).unwrap();
    assert_eq!(
        why(&s),
        Some(format!(
            "it waits on #{tokens}, #{spec}; open work under it: #{grammar}, #{tokens}, \
             #{messages}"
        ))
    );
    let off = ItemPatch {
        parent_id: Some(None),
        ..Default::default()
    };
    s.update_item(grammar, off.clone()).unwrap();
    // tokens the other way round: moved from under a, still blocking it;
    // unlinked too, no longer.
    s.update_item(tokens, off).unwrap();
    assert_eq!(
        why(&s),
        Some(format!(
            "it waits on #{tokens}, #{spec}; open work under it: #{messages}"
        ))
    );
    s.unlink(tokens, LinkKind::Blocks, a).unwrap();
    assert_eq!(
        why(&s),
        Some(format!(
            "it waits on #{spec}; open work under it: #{messages}"
        ))
    );
    assert!(!in_list(&s));
    for id in [grammar, tokens] {
        assert_eq!(s.get_item(id).unwrap().status, Status::Open, "#{id}");
    }

    // messages made a note, open and still under a: it holds, it does
    // not pend. spec made a decision, still linked: it no longer blocks.
    let kind = |k: Kind| ItemPatch {
        kind: Some(k),
        ..Default::default()
    };
    s.update_item(messages, kind(Kind::Note)).unwrap();
    assert_eq!(why(&s), Some(format!("it waits on #{spec}")));
    assert!(!in_list(&s));
    s.update_item(spec, kind(Kind::Decision)).unwrap();
    assert_eq!(why(&s), None);
    assert!(in_list(&s));
    let i = s.get_item(messages).unwrap();
    assert_eq!((i.status, i.parent_id), (Status::Open, Some(a)));

    s.set_session(Some(one));
    s.set_agent(Some("worker-2".into()));
    let next = s.actor().holder();
    assert_eq!(s.start_next(&next, &[], false, false).unwrap(), a);
    assert_eq!(
        s.get_item(a).unwrap().review_note.as_deref(),
        Some("no test for empty input")
    );
}

/// The wait of returned work does not end only when both relations of an
/// item that blocks it and is under it end (#625, from review): with both
/// intact, that item no longer holds it once done, discarded, made a
/// decision or made a note; until then, it does.
#[test]
fn an_item_both_blocking_and_under_returned_work_lets_go_relations_intact() {
    let mut s = store();
    let a = task(&mut s, "Lexer");
    let one = s.start_session(Some("one")).unwrap();
    s.set_agent(Some("worker".into()));
    let worker = s.actor().holder();
    s.start_item(a, &worker).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    s.set_agent(None);

    // While in review: four items, each both under a and blocking it.
    let mut both = Vec::new();
    for title in ["Grammar", "Tokens", "Spec", "Error messages"] {
        let mut child = NewItem::new(Kind::Task, title);
        child.parent_id = Some(a);
        let id = s.create_item(child).unwrap();
        s.link(id, LinkKind::Blocks, a).unwrap();
        both.push(id);
    }
    let [grammar, tokens, spec, messages] = both[..] else {
        unreachable!()
    };
    let two = s.start_session(Some("two")).unwrap();
    s.start_review(a, &session_holder(two)).unwrap();
    s.set_status(a, Status::InProgress, Some("no test for empty input"))
        .unwrap();
    let in_list = |s: &Store| s.todo().unwrap().iter().any(|t| t.id == a);
    let why = |s: &Store| s.waiting_reason(a).unwrap();
    let waits_on = |ids: &[i64]| {
        let ids: Vec<String> = ids.iter().map(|n| format!("#{n}")).collect();
        let ids = ids.join(", ");
        Some(format!("it waits on {ids}; open work under it: {ids}"))
    };
    assert_eq!(why(&s), waits_on(&[grammar, tokens, spec, messages]));
    assert!(!in_list(&s));

    // grammar done, still under a and blocking it: no longer holds it.
    s.set_session(Some(one));
    s.set_agent(Some("worker-2".into()));
    let next = s.actor().holder();
    s.start_item(grammar, &next).unwrap();
    s.finish_item(grammar, Some("grammar written"), Some(&nothing()))
        .unwrap();
    s.set_agent(None);
    assert_eq!(why(&s), waits_on(&[tokens, spec, messages]));
    // tokens discarded, both relations intact: no longer either.
    s.set_status(tokens, Status::Discarded, None).unwrap();
    assert_eq!(why(&s), waits_on(&[spec, messages]));
    assert!(!in_list(&s));
    // spec made a decision and messages a note, both open, both still
    // under a and blocking it: neither holds it.
    let kind = |k: Kind| ItemPatch {
        kind: Some(k),
        ..Default::default()
    };
    s.update_item(spec, kind(Kind::Decision)).unwrap();
    assert_eq!(why(&s), waits_on(&[messages]));
    assert!(!in_list(&s));
    s.update_item(messages, kind(Kind::Note)).unwrap();
    assert_eq!(why(&s), None);
    assert!(in_list(&s));

    // Every relation is still there: none was ended to free a.
    let blocks = |id: i64| -> i64 {
        s.connection()
            .query_row(
                "SELECT count(*) FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = 'blocks'",
                [id, a],
                |r| r.get(0),
            )
            .unwrap()
    };
    for (id, status) in [
        (grammar, Status::Done),
        (tokens, Status::Discarded),
        (spec, Status::Open),
        (messages, Status::Open),
    ] {
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.parent_id, blocks(id)),
            (status, Some(a), 1),
            "#{id}"
        );
    }

    // The loop's next subagent takes a again, with what was missing.
    s.set_agent(Some("worker-3".into()));
    let next = s.actor().holder();
    assert_eq!(s.start_next(&next, &[], false, false).unwrap(), a);
    assert_eq!(
        s.get_item(a).unwrap().review_note.as_deref(),
        Some("no test for empty input")
    );
}

/// A subagent's work discarded in review is closed, not returned (#625,
/// from review): no claim, no note of what was missing, out of the to-do
/// list, and start without an id does not take it again.
#[test]
fn a_subagents_work_discarded_in_review_is_not_taken_again() {
    let mut s = store();
    let a = task(&mut s, "Lexer");
    let one = s.start_session(Some("one")).unwrap();
    s.set_agent(Some("worker".into()));
    let worker = s.actor().holder();
    s.start_next(&worker, &[], false, false).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();

    s.set_agent(None);
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    s.start_review(a, &reviewer).unwrap();
    s.set_status(a, Status::Discarded, None).unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.claimed_by, i.claimed_at, i.review_note),
        (Status::Discarded, None, None, None)
    );
    assert!(i.closed_at.is_some());
    assert!(s.todo().unwrap().iter().all(|t| t.id != a));
    assert_eq!(
        changes(&s, a, "status").last(),
        Some(&("review -> discarded".to_owned(), Some(two), None))
    );
    assert_eq!(
        changes(&s, a, "claimed_by").last(),
        Some(&(format!("{reviewer} -> NULL"), Some(two), None))
    );

    s.set_session(Some(one));
    s.set_agent(Some("worker-2".into()));
    let next = s.actor().holder();
    let e = invalid(s.start_next(&next, &[], false, false));
    assert!(e.contains("nothing to do"), "{e}");
}

/// What was submitted for review and not approved is not shown as done
/// before (#619): returned, put to the owner or discarded. Work done and
/// reopened is, also after a review of it that a branch discard reverted.
#[test]
fn a_submission_not_approved_is_not_done_before() {
    const NOT_APPROVED: &str = "Submitted for review, not approved: written";
    let mut s = store();
    s.set_location(Some("main".into()), Some("/wt/main".into()));
    let one = s.start_session(Some("one")).unwrap();
    let holder = session_holder(one);
    let submitted = |s: &mut Store, title: &str| {
        let id = task(s, title);
        s.start_item(id, &holder).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
        id
    };
    let shown = |s: &Store, id| nomd_core::render::detail(&s.show(id).unwrap());

    let returned = submitted(&mut s, "Returned");
    assert!(shown(&s, returned).contains("Submitted for review: written"));
    s.set_status(returned, Status::Open, Some("no docs"))
        .unwrap();
    assert!(shown(&s, returned).contains(NOT_APPROVED));
    let asked = submitted(&mut s, "Asked");
    s.ask_owner(asked, "Which one?", &choices(&[("A", ""), ("B", "")]))
        .unwrap();
    assert!(shown(&s, asked).contains(NOT_APPROVED));
    let discarded = submitted(&mut s, "Discarded");
    s.set_status(discarded, Status::Discarded, None).unwrap();
    assert!(shown(&s, discarded).contains(NOT_APPROVED));

    let done = task(&mut s, "Done");
    s.start_item(done, &holder).unwrap();
    s.finish_item(done, Some("first"), Some(&nothing()))
        .unwrap();
    s.set_status(done, Status::Open, None).unwrap();
    assert!(shown(&s, done).contains("Done before: first"));
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    s.start_item(done, &holder).unwrap();
    s.submit_review(done, Some("written"), Some(&nothing()))
        .unwrap();
    s.set_status(done, Status::Open, Some("no docs")).unwrap();
    assert!(shown(&s, done).contains(NOT_APPROVED));
    s.set_location(Some("main".into()), Some("/wt/main".into()));
    let plan = s.discard_branch("feat").unwrap();
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    let after = shown(&s, done);
    assert!(after.contains("Done before: first"), "{after}");
}

/// A branch discard that keeps the status, changed elsewhere, and puts
/// back the resolution: the label is that of the write the resolution came
/// from, not of the last status in the history (#619).
#[test]
fn the_label_follows_the_resolution_a_discard_put_back() {
    const NOT_APPROVED: &str = "Submitted for review, not approved: ";
    let mut s = store();
    let main = || (Some("main".to_owned()), Some("/wt/main".to_owned()));
    let feat = || (Some("feat".to_owned()), Some("/wt/feat".to_owned()));
    s.set_location(main().0, main().1);
    let one = s.start_session(Some("one")).unwrap();
    let holder = session_holder(one);
    let write = |s: &mut Store, id, text: &str, review: bool| {
        s.start_item(id, &holder).unwrap();
        if review {
            s.submit_review(id, Some(text), Some(&nothing())).unwrap();
            s.set_status(id, Status::Open, Some("no docs")).unwrap();
        } else {
            s.finish_item(id, Some(text), Some(&nothing())).unwrap();
            s.set_status(id, Status::Open, None).unwrap();
        }
    };
    let shown = |s: &Store, id| nomd_core::render::detail(&s.show(id).unwrap());

    let done = task(&mut s, "Done, then submitted on the branch");
    write(&mut s, done, "first", false);
    let proposed = task(&mut s, "Submitted, then done on the branch");
    write(&mut s, proposed, "first", true);
    s.set_location(feat().0, feat().1);
    write(&mut s, done, "second", true);
    write(&mut s, proposed, "second", false);
    assert!(shown(&s, done).contains(&format!("{NOT_APPROVED}second")));
    assert!(shown(&s, proposed).contains("Done before: second"));

    s.set_location(main().0, main().1);
    for id in [done, proposed] {
        s.set_status(id, Status::Blocked, Some("the supplier"))
            .unwrap();
    }
    let plan = s.discard_branch("feat").unwrap();
    for id in [done, proposed] {
        let kept = format!("#{id} status: changed elsewhere");
        assert!(
            plan.conflicts.iter().any(|c| c.starts_with(&kept)),
            "{:?}",
            plan.conflicts
        );
    }
    let after = shown(&s, done);
    assert!(after.contains("Done before: first"), "{after}");
    let after = shown(&s, proposed);
    assert!(after.contains(&format!("{NOT_APPROVED}first")), "{after}");

    // The same text again, which records no resolution event: the status
    // of that write counts.
    for id in [done, proposed] {
        s.set_status(id, Status::Open, None).unwrap();
    }
    write(&mut s, done, "first", true);
    write(&mut s, proposed, "first", false);
    let after = shown(&s, done);
    assert!(after.contains(&format!("{NOT_APPROVED}first")), "{after}");
    let after = shown(&s, proposed);
    assert!(after.contains("Done before: first"), "{after}");
}

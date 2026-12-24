//! Review before done (#553), with the priority of what is left on a
//! return (#659), and work waiting on the owner (#554), as
//! decision #591 chose them.

use nomd_core::{
    Actor, CHANGED_WHILE_READ, Choice, Error, ItemPatch, JudgedPriority, Kept, Kind, LinkKind,
    NewItem, OwnerAnswer, PriorityBy, ReturnPriority, ReturnedPriority, Status, Store,
    session_holder,
};

fn store() -> Store {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.set_base_branch("main").unwrap();
    s
}

fn task(s: &mut Store, title: &str) -> i64 {
    s.create_item(NewItem::new(Kind::Task, title)).unwrap()
}

fn invalid(r: Result<impl std::fmt::Debug, Error>) -> String {
    match r {
        Err(Error::Invalid(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn nothing() -> Kept {
    Kept::Nothing("nothing to keep in a test".into())
}

/// The changes recorded to `field` of item `id`, oldest first: `old ->
/// new` (NULL for none), with the session and the agent that made each.
fn changes(s: &Store, id: i64, field: &str) -> Vec<(String, Option<i64>, Option<String>)> {
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT coalesce(old_value, 'NULL') || ' -> ' || coalesce(new_value, 'NULL'),
                    session_id, agent
               FROM events
              WHERE target_type = 'item' AND target_id = ?1 AND field = ?2
              ORDER BY id",
        )
        .unwrap();
    stmt.query_map([id.to_string(), field.to_owned()], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn choices(labels: &[(&str, &str)]) -> Vec<Choice> {
    labels
        .iter()
        .map(|(l, t)| Choice::new(*l, (!t.is_empty()).then(|| (*t).to_owned())))
        .collect()
}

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
    s.start_item(Some(a), &me).unwrap();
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
    let e = invalid(s.start_review(None, &me));
    assert!(e.contains("nothing to review"), "{e}");
    let e = invalid(s.start_review(Some(a), &me));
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
    let e = invalid(s.start_item(Some(a), &me));
    assert!(e.contains("is in review"), "{e}");
    let e = invalid(s.claim(a, "session-9"));
    assert!(e.contains("start it with review"), "{e}");

    // A reviewer subagent of the same session.
    s.set_agent(Some("reviewer".into()));
    let reviewer = s.actor().holder();
    assert_eq!(s.start_review(None, &reviewer).unwrap(), a);
    assert_eq!(
        s.get_item(a).unwrap().claimed_by.as_deref(),
        Some(reviewer.as_str())
    );
    // Taken: another reviewer does not get it.
    let e = invalid(s.start_review(None, "session-7"));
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
        s.start_item(Some(id), "session-9").unwrap();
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
    s.start_item(Some(a), &session_holder(one)).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();

    let two = s.start_session(Some("two")).unwrap();
    s.start_review(Some(a), &session_holder(two)).unwrap();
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
    assert_eq!(s.start_item(None, &worker).unwrap(), a);
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    assert_eq!(
        s.review_submitter(a).unwrap().as_deref(),
        Some(worker.as_str())
    );

    s.set_agent(None);
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    s.start_review(Some(a), &reviewer).unwrap();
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
    assert_eq!(s.start_item(None, &next).unwrap(), a);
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
    s.start_review(Some(a), &reviewer).unwrap();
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

/// The priority of what is left goes with the return from review (#659):
/// written in the same write as what is missing, its change recorded by
/// the reviewer right after the status; the to-do list reads it (the item
/// returned behind work it was ahead of). Refused for a status other than
/// a return, out of range, without a reason and for an item not in
/// review, each leaving the items as they were. The current priority
/// keeps it, with no change recorded. The return answers with the
/// priority it found and the one it left, and `returned_priority` says
/// both afterwards, whatever the priority became since.
#[test]
fn a_return_from_review_reassesses_the_priority() {
    let mut s = store();
    let new = |title: &str, priority| NewItem {
        priority,
        ..NewItem::new(Kind::Task, title)
    };
    let a = s.create_item(new("Lexer", 1)).unwrap();
    let b = s.create_item(new("Parser", 2)).unwrap();
    let one = s.start_session(Some("one")).unwrap();
    s.start_item(Some(a), &session_holder(one)).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    // Its author is over: returned, it goes to the to-do list.
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    s.start_review(Some(a), &session_holder(two)).unwrap();

    let e = invalid(s.return_review(a, Status::Done, Some("x"), ReturnPriority::Given(3)));
    assert!(e.contains("to in_progress or open, not done"), "{e}");
    let e = invalid(s.return_review(a, Status::Open, Some("x"), ReturnPriority::Given(5)));
    assert!(e.contains("out of range"), "{e}");
    let e = invalid(s.return_review(a, Status::Open, None, ReturnPriority::Given(3)));
    assert!(e.contains("what the review found missing"), "{e}");
    let e = invalid(s.return_review(b, Status::InProgress, Some("x"), ReturnPriority::Given(3)));
    assert!(e.contains("#2 is open, not in review"), "{e}");
    assert!(e.contains("update_item with priority"), "{e}");
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.priority), (Status::Review, 1));
    let i = s.get_item(b).unwrap();
    assert_eq!((i.status, i.priority), (Status::Open, 2));
    assert!(changes(&s, a, "priority").is_empty());
    assert!(changes(&s, b, "priority").is_empty());
    assert_eq!(s.returned_priority(a).unwrap(), None);
    assert_eq!(
        s.todo().unwrap().iter().map(|i| i.id).collect::<Vec<_>>(),
        [b]
    );

    let given = s
        .return_review(
            a,
            Status::Open,
            Some("no test for empty input"),
            ReturnPriority::Given(3),
        )
        .unwrap();
    let three_from_one = ReturnedPriority {
        before: 1,
        given: 3,
        by: Some(PriorityBy::Given),
    };
    assert_eq!(given, three_from_one);
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.priority), (Status::Open, 3));
    assert_eq!(i.review_note.as_deref(), Some("no test for empty input"));
    assert_eq!(
        changes(&s, a, "priority"),
        [("1 -> 3".to_owned(), Some(two), None)]
    );
    // Right after the status, in the same write.
    let fields: Vec<String> = s
        .connection()
        .prepare(
            "SELECT field FROM events
              WHERE target_type = 'item' AND target_id = ?1
                AND id >= (SELECT max(id) FROM events
                            WHERE target_type = 'item' AND target_id = ?1
                              AND field = 'status')
              ORDER BY id",
        )
        .unwrap()
        .query_map([a.to_string()], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(fields[..2], ["status", "priority"], "{fields:?}");
    assert!(fields.contains(&"review_note".to_owned()), "{fields:?}");
    assert_eq!(
        s.returned_priority(a).unwrap(),
        Some(three_from_one.clone())
    );
    // The list reads it: the parser, P2, comes first now.
    assert_eq!(
        s.todo().unwrap().iter().map(|i| i.id).collect::<Vec<_>>(),
        [b, a]
    );
    // Changed after the return: not what the return gave.
    let set = |s: &mut Store, p| {
        s.update_item(
            a,
            ItemPatch {
                priority: Some(p),
                ..ItemPatch::default()
            },
        )
        .unwrap();
    };
    set(&mut s, 2);
    assert_eq!(
        s.returned_priority(a).unwrap(),
        Some(three_from_one.clone())
    );

    // Submitted again and returned with the priority it has: kept, and
    // nothing recorded.
    let three = s.start_session(Some("three")).unwrap();
    s.start_item(Some(a), &session_holder(three)).unwrap();
    s.submit_review(a, Some("empty input tested"), Some(&nothing()))
        .unwrap();
    s.end_session(None).unwrap();
    s.set_session(Some(two));
    s.start_review(Some(a), &session_holder(two)).unwrap();
    let kept = ReturnedPriority {
        before: 2,
        given: 2,
        by: Some(PriorityBy::Given),
    };
    assert_eq!(
        s.return_review(
            a,
            Status::Open,
            Some("still no docs"),
            ReturnPriority::Given(2)
        )
        .unwrap(),
        kept
    );
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.priority), (Status::Open, 2));
    assert_eq!(i.review_note.as_deref(), Some("still no docs"));
    assert_eq!(changes(&s, a, "priority").len(), 2);
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
    // Changed right after the return by the reviewer itself, the same
    // session in the same second, then by whoever takes the work up again,
    // and put back: what the return left.
    set(&mut s, 4);
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
    let four = s.start_session(Some("four")).unwrap();
    s.start_item(Some(a), &session_holder(four)).unwrap();
    set(&mut s, 3);
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
    set(&mut s, 2);
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
}

/// A branch discarded after a return does not make up the priority the
/// work had then (#659): returned keeping P2, made P4 on another branch,
/// that branch discarded. The discard puts P2 back, its change P2 -> P4
/// undone and its own P4 -> P2 recorded: the return found P2, and left
/// P2. The same when the return gave a priority, and when the branch
/// undone held the return itself, which leaves it in review: the return
/// before it counts. Nor is a submission undone a return: the discard
/// puts the work back in progress, from review.
#[test]
fn a_discarded_branch_does_not_change_the_priority_of_a_return() {
    let mut s = store();
    let on = |s: &mut Store, branch: &str| {
        s.set_location(Some(branch.into()), Some(format!("/wt/{branch}")));
    };
    let set = |s: &mut Store, id, p| {
        s.update_item(
            id,
            ItemPatch {
                priority: Some(p),
                ..ItemPatch::default()
            },
        )
        .unwrap();
    };
    on(&mut s, "main");
    let a = task(&mut s, "Lexer");
    let b = task(&mut s, "Parser");
    let one = s.start_session(Some("one")).unwrap();
    for id in [a, b] {
        s.start_item(Some(id), &session_holder(one)).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    s.start_review(Some(a), &reviewer).unwrap();
    s.return_review(a, Status::Open, Some("no docs"), ReturnPriority::Given(2))
        .unwrap();
    s.start_review(Some(b), &reviewer).unwrap();
    s.return_review(b, Status::Open, Some("no docs"), ReturnPriority::Given(3))
        .unwrap();
    let kept = ReturnedPriority {
        before: 2,
        given: 2,
        by: Some(PriorityBy::Given),
    };
    let three_from_two = ReturnedPriority {
        before: 2,
        given: 3,
        by: Some(PriorityBy::Given),
    };
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(three_from_two.clone())
    );

    on(&mut s, "feat");
    set(&mut s, a, 4);
    set(&mut s, b, 4);
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
    on(&mut s, "main");
    let plan = s.discard_branch("feat").unwrap();
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    assert_eq!(s.get_item(a).unwrap().priority, 2);
    assert_eq!(s.get_item(b).unwrap().priority, 3);
    assert_eq!(
        changes(&s, a, "priority")
            .into_iter()
            .map(|c| c.0)
            .collect::<Vec<_>>(),
        ["2 -> 4", "4 -> 2"]
    );
    assert_eq!(s.returned_priority(a).unwrap(), Some(kept.clone()));
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(three_from_two.clone())
    );

    // The return itself on a branch discarded: back in review, P3 again.
    let three = s.start_session(Some("three")).unwrap();
    s.start_item(Some(b), &session_holder(three)).unwrap();
    s.submit_review(b, Some("docs written"), Some(&nothing()))
        .unwrap();
    s.end_session(None).unwrap();
    s.set_session(Some(two));
    on(&mut s, "review");
    s.start_review(Some(b), &reviewer).unwrap();
    s.return_review(
        b,
        Status::Open,
        Some("docs wrong"),
        ReturnPriority::Given(1),
    )
    .unwrap();
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(ReturnedPriority {
            before: 3,
            given: 1,
            by: Some(PriorityBy::Given),
        })
    );
    on(&mut s, "main");
    let plan = s.discard_branch("review").unwrap();
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    let i = s.get_item(b).unwrap();
    assert_eq!((i.status, i.priority), (Status::Review, 3));
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(three_from_two.clone())
    );

    // A submission on a branch discarded: the discard puts back the work
    // in progress (review -> in_progress), which is not a return.
    s.return_review(
        b,
        Status::Open,
        Some("docs wrong"),
        ReturnPriority::Given(1),
    )
    .unwrap();
    let one_from_three = ReturnedPriority {
        before: 3,
        given: 1,
        by: Some(PriorityBy::Given),
    };
    let four = s.start_session(Some("four")).unwrap();
    s.start_item(Some(b), &session_holder(four)).unwrap();
    on(&mut s, "again");
    s.submit_review(b, Some("docs fixed"), Some(&nothing()))
        .unwrap();
    on(&mut s, "main");
    let plan = s.discard_branch("again").unwrap();
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    let i = s.get_item(b).unwrap();
    assert_eq!(
        (i.status, i.review_note.as_deref()),
        (Status::InProgress, Some("docs wrong"))
    );
    assert_eq!(
        changes(&s, b, "status").last().map(|c| c.0.as_str()),
        Some("review -> in_progress")
    );
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(one_from_three.clone())
    );
}

/// What a return did to the priority is what it recorded, in its own write
/// (#659), not read from the events after it. Changed right after the
/// return by the reviewer itself (the same session, in the same second),
/// it is still what the return left, whether the return kept the
/// priority or gave another. The events cannot tell: the same ones (the
/// status, the claim let go, what is missing and P1 -> P3, all by the
/// reviewer in one second) are 16418dc's return giving P3 and a return
/// keeping P1 with a change right after it. Without a record (a return
/// recorded before schema 31) they read as a return that kept P1; with
/// one, as the record says. The record is never changed nor deleted.
#[test]
fn what_a_return_did_to_the_priority_is_what_it_recorded() {
    let mut s = store();
    let new = |title: &str, priority| NewItem {
        priority,
        ..NewItem::new(Kind::Task, title)
    };
    let a = s.create_item(new("Lexer", 2)).unwrap();
    let b = s.create_item(new("Parser", 1)).unwrap();
    let one = s.start_session(Some("one")).unwrap();
    for id in [a, b] {
        s.start_item(Some(id), &session_holder(one)).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    let set = |s: &mut Store, id, p| {
        s.update_item(
            id,
            ItemPatch {
                priority: Some(p),
                ..ItemPatch::default()
            },
        )
        .unwrap();
    };
    s.start_review(Some(a), &reviewer).unwrap();
    s.return_review(a, Status::Open, Some("no docs"), ReturnPriority::Given(2))
        .unwrap();
    set(&mut s, a, 4);
    s.start_review(Some(b), &reviewer).unwrap();
    s.return_review(
        b,
        Status::Open,
        Some("no test for empty input"),
        ReturnPriority::Given(3),
    )
    .unwrap();
    set(&mut s, b, 2);
    assert_eq!(
        changes(&s, a, "priority"),
        [("2 -> 4".to_owned(), Some(two), None)]
    );
    assert_eq!(
        changes(&s, b, "priority"),
        [
            ("1 -> 3".to_owned(), Some(two), None),
            ("3 -> 2".to_owned(), Some(two), None)
        ]
    );
    assert_eq!(
        s.returned_priority(a).unwrap(),
        Some(ReturnedPriority {
            before: 2,
            given: 2,
            by: Some(PriorityBy::Given),
        })
    );
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(ReturnedPriority {
            before: 1,
            given: 3,
            by: Some(PriorityBy::Given),
        })
    );
    // Each return's record, under its status event.
    let records: Vec<(String, String, u8, u8)> = s
        .connection()
        .prepare(
            "SELECT e.target_id, e.field || ': ' || e.old_value || ' -> ' || e.new_value,
                    x.priority_before, x.priority_given
               FROM review_returns x JOIN events e ON e.id = x.event
              ORDER BY x.event",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let returned = "status: review -> open".to_owned();
    assert_eq!(
        records,
        [
            (a.to_string(), returned.clone(), 2, 2),
            (b.to_string(), returned, 1, 3)
        ]
    );
    for change in [
        "DELETE FROM review_returns",
        "UPDATE review_returns SET priority_given = 0",
    ] {
        let e = s.connection().execute(change, []).unwrap_err();
        assert!(e.to_string().contains("append-only"), "{e}");
    }

    // The same events, recorded as they are, with no record or with one;
    // the item at P3, as they leave it.
    let recorded = |s: &mut Store, record: Option<(u8, u8)>| {
        let id = s.create_item(new("Docs", 3)).unwrap();
        let conn = s.connection();
        let mut status = None;
        for (field, old, new) in [
            ("status", Some("review"), Some("open")),
            ("claimed_by", Some(reviewer.as_str()), None),
            ("review_note", None, Some("no test for empty input")),
            ("priority", Some("1"), Some("3")),
        ] {
            conn.execute(
                "INSERT INTO events(target_type, target_id, action, field, old_value, new_value,
                                    session_id, branch, at)
                 VALUES ('item', ?1, 'update', ?2, ?3, ?4, ?5, 'main', '2026-12-18T22:11:00Z')",
                rusqlite::params![id.to_string(), field, old, new, two],
            )
            .unwrap();
            status = status.or(Some(conn.last_insert_rowid()));
        }
        if let Some((before, given)) = record {
            conn.execute(
                "INSERT INTO review_returns(event, priority_before, priority_given)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![status, before, given],
            )
            .unwrap();
        }
        s.returned_priority(id).unwrap()
    };
    // Recorded before schema 36: who decided it is not said.
    let kept = Some(ReturnedPriority {
        before: 1,
        given: 1,
        by: None,
    });
    assert_eq!(recorded(&mut s, None), kept);
    assert_eq!(recorded(&mut s, Some((1, 1))), kept);
    assert_eq!(
        recorded(&mut s, Some((1, 3))),
        Some(ReturnedPriority {
            before: 1,
            given: 3,
            by: None,
        })
    );
}

/// #691: what a return leaves to the priority, and who decided it. Jev's
/// pick of the item as it is is written with the return; one of an item
/// another write changed while Jev read it (its text, what was submitted,
/// its priority) is not, and the priority stays, saying why; so does a
/// return with no judge, with why, and one through `set_status`, with no
/// word. Each is what `returned_priority` reads and what the history says
/// with the return's status. A pick for an item that left review is
/// refused, nothing changed. `return_check` gives the item only for a
/// return the write would take: none for one not in review, refused
/// without what is missing, with a secret or a line break in it, and for
/// an item another session holds. The record keeps a probability only
/// with Jev's pick and a reason only with a priority kept.
#[test]
fn jev_picks_the_priority_of_what_is_left_unless_it_is_given() {
    let mut s = store();
    let new = |title: &str, priority| NewItem {
        priority,
        ..NewItem::new(Kind::Task, title)
    };
    let ids: Vec<i64> = ["Lexer", "Parser", "Docs", "Tests", "Bench", "Fuzz"]
        .into_iter()
        .map(|t| s.create_item(new(t, 1)).unwrap())
        .collect();
    let one = s.start_session(Some("one")).unwrap();
    for id in &ids {
        s.start_item(Some(*id), &session_holder(one)).unwrap();
        s.submit_review(*id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    let pick = |s: &Store, id: i64, priority: u8| {
        ReturnPriority::Judged(Box::new(JudgedPriority {
            priority,
            probability: 0.72,
            read: s.get_item(id).unwrap(),
        }))
    };
    let (lexer, parser, docs, tests, bench, fuzz) =
        (ids[0], ids[1], ids[2], ids[3], ids[4], ids[5]);

    // Checked before the judge reads it.
    assert!(
        s.return_check(lexer, Status::Done, Some("x"))
            .unwrap()
            .is_none()
    );
    s.start_review(Some(lexer), &reviewer).unwrap();
    let e = invalid(s.return_check(lexer, Status::Open, Some("  ")));
    assert!(e.contains("what the review found missing"), "{e}");
    let e = invalid(s.return_check(lexer, Status::Open, Some("no\ntest")));
    assert!(e.contains("line break"), "{e}");
    let e = invalid(s.return_check(
        lexer,
        Status::Open,
        Some("use ghp_0123456789abcdefghijABCDEFGHIJ012345"),
    ));
    assert!(e.contains("secret") || e.contains("token"), "{e}");
    s.start_session(Some("three")).unwrap();
    let e = invalid(s.return_check(lexer, Status::Open, Some("no test")));
    assert!(e.contains(&format!("claimed by {reviewer}")), "{e}");
    s.set_session(Some(two));
    let read = s
        .return_check(lexer, Status::Open, Some("no test"))
        .unwrap()
        .expect("a return");
    assert_eq!((read.item.id, read.item.status), (lexer, Status::Review));

    // Jev's pick, of the item as it is, in the submission checked.
    let p = pick(&s, lexer, 3);
    let r = s
        .return_checked(&read, Status::Open, Some("no test"), p)
        .unwrap();
    let jev = ReturnedPriority {
        before: 1,
        given: 3,
        by: Some(PriorityBy::Jev(0.72)),
    };
    assert_eq!(r, jev);
    assert_eq!(s.get_item(lexer).unwrap().priority, 3);
    assert_eq!(s.returned_priority(lexer).unwrap(), Some(jev.clone()));
    let shown =
        nomd_core::render::detail_with(&s.show(lexer).unwrap(), nomd_core::render::History::Cut);
    assert!(
        shown.contains(
            "status: review -> open  (priority of what is left: P1 -> P3, Jev's pick (0.72))\n"
        ),
        "{shown}"
    );

    // Picked while another write changed its body, or its priority: kept.
    s.start_review(Some(parser), &reviewer).unwrap();
    let p = pick(&s, parser, 4);
    s.update_item(
        parser,
        ItemPatch {
            body: Some(Some("Recursive descent.".into())),
            ..ItemPatch::default()
        },
    )
    .unwrap();
    let r = s
        .return_review(parser, Status::Open, Some("no errors"), p)
        .unwrap();
    let changed = ReturnedPriority {
        before: 1,
        given: 1,
        by: Some(PriorityBy::Kept(Some(CHANGED_WHILE_READ.into()))),
    };
    assert_eq!(r, changed);
    assert_eq!(s.get_item(parser).unwrap().priority, 1);
    s.start_review(Some(docs), &reviewer).unwrap();
    let p = pick(&s, docs, 4);
    s.update_item(
        docs,
        ItemPatch {
            priority: Some(2),
            ..ItemPatch::default()
        },
    )
    .unwrap();
    let r = s
        .return_review(docs, Status::Open, Some("no index"), p)
        .unwrap();
    assert_eq!((r.before, r.given), (2, 2));
    assert_eq!(s.get_item(docs).unwrap().priority, 2);
    assert_eq!(
        s.returned_priority(docs).unwrap().unwrap().by,
        Some(PriorityBy::Kept(Some(CHANGED_WHILE_READ.into())))
    );

    // No judge: kept, and why.
    s.start_review(Some(tests), &reviewer).unwrap();
    let why = "no judge picked it (TYPESAFE_API_KEY is not set)";
    let r = s
        .return_review(
            tests,
            Status::Open,
            Some("no fuzzing"),
            ReturnPriority::Kept(Some(why.into())),
        )
        .unwrap();
    assert_eq!(r.by, Some(PriorityBy::Kept(Some(why.into()))));
    let shown =
        nomd_core::render::detail_with(&s.show(tests).unwrap(), nomd_core::render::History::Cut);
    assert!(
        shown.contains(&format!(
            "status: review -> open  (priority of what is left: P1 kept: {why})\n"
        )),
        "{shown}"
    );

    // set_status: kept, no one said why.
    s.start_review(Some(bench), &reviewer).unwrap();
    s.set_status(bench, Status::Open, Some("no baseline"))
        .unwrap();
    assert_eq!(
        s.returned_priority(bench).unwrap(),
        Some(ReturnedPriority {
            before: 1,
            given: 1,
            by: Some(PriorityBy::Kept(None)),
        })
    );

    // A pick for an item that left review meanwhile: refused.
    s.start_review(Some(fuzz), &reviewer).unwrap();
    let p = pick(&s, fuzz, 4);
    s.finish_item(fuzz, Some("read it"), None).unwrap();
    let e = invalid(s.return_review(fuzz, Status::Open, Some("x"), p));
    assert!(
        e.contains("is done now, not in review: it left review while the judge read it"),
        "{e}"
    );
    let i = s.get_item(fuzz).unwrap();
    assert_eq!((i.status, i.priority), (Status::Done, 1));

    // What the record keeps, and refuses.
    let rows: Vec<(String, Option<f64>, Option<String>)> = s
        .connection()
        .prepare("SELECT x.decided_by, x.probability, x.why FROM review_returns x ORDER BY x.event")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            ("jev".to_owned(), Some(0.72), None),
            ("kept".to_owned(), None, Some(CHANGED_WHILE_READ.to_owned())),
            ("kept".to_owned(), None, Some(CHANGED_WHILE_READ.to_owned())),
            ("kept".to_owned(), None, Some(why.to_owned())),
            ("kept".to_owned(), None, None),
        ]
    );
    // A probability only with Jev's pick, which always has one, and a
    // reason only with a priority kept: a row that says no one decided
    // (NULL, as before schema 36) has neither (the review of 919dece:
    // `decided_by = 'jev'` is NULL there, and a NULL CHECK passes).
    for wrong in [
        "('given', 0.5, NULL)",
        "('kept', 0.5, NULL)",
        "('jev', 1.5, NULL)",
        "('jev', -0.1, NULL)",
        "('jev', 0.5, 'why')",
        "('jev', NULL, NULL)",
        "('given', NULL, 'why')",
        "('kept', NULL, '  ')",
        "('maybe', NULL, NULL)",
        "(NULL, 0.5, NULL)",
        "(NULL, NULL, 'why')",
        "(NULL, 0.5, 'why')",
    ] {
        let e = s
            .connection()
            .execute(
                &format!(
                    "INSERT INTO review_returns(event, priority_before, priority_given, \
                     decided_by, probability, why) VALUES (999999, 1, 1, {})",
                    &wrong[1..wrong.len() - 1]
                ),
                [],
            )
            .unwrap_err();
        assert!(e.to_string().contains("CHECK"), "{wrong}: {e}");
    }
    for (event, right) in [
        "(NULL, NULL, NULL)",
        "('given', NULL, NULL)",
        "('kept', NULL, NULL)",
        "('kept', NULL, 'no judge')",
        "('jev', 0, NULL)",
        "('jev', 1, NULL)",
    ]
    .into_iter()
    .enumerate()
    {
        s.connection()
            .execute(
                &format!(
                    "INSERT INTO review_returns(event, priority_before, priority_given, \
                     decided_by, probability, why) VALUES ({}, 1, 1, {})",
                    999_000 + event,
                    &right[1..right.len() - 1]
                ),
                [],
            )
            .unwrap_or_else(|e| panic!("{right}: {e}"));
    }
}

/// #691, the review of 919dece: a return decided outside the write lock
/// (the judge's read) is of the submission it checked. Returned by another
/// reviewer and submitted again while the judge read it, with the same
/// text, resolution and priority, the item is another submission: the
/// return is refused, Jev's pick and Jev's failure alike, and nothing
/// changes (the new submission stays in review, with no review note and
/// no return of its own). A change the check found is no return
/// (`set_status_not_returning`) is refused for an item submitted since,
/// instead of returning it without the judge; for an item still out of
/// review it is any change. Why a priority stayed is kept in one line,
/// its secrets masked, as the return says it and the history shows it.
#[test]
fn a_return_decided_outside_the_lock_is_of_the_submission_it_checked() {
    let mut s = store();
    let ids: Vec<i64> = ["Lexer", "Parser", "Docs", "Bench"]
        .into_iter()
        .map(|t| task(&mut s, t))
        .collect();
    let (lexer, parser, docs, bench) = (ids[0], ids[1], ids[2], ids[3]);
    let one = s.start_session(Some("one")).unwrap();
    for id in [lexer, parser, bench] {
        s.start_item(Some(id), &session_holder(one)).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.start_item(Some(docs), &session_holder(one)).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    let returns = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM review_returns", [], |r| r.get(0))
            .unwrap()
    };

    // Checked; meanwhile someone else returns it and its author submits
    // it again, the same in every field Jev read.
    for (id, how) in [
        (
            lexer,
            ReturnPriority::Judged(Box::new(JudgedPriority {
                priority: 4,
                probability: 0.9,
                read: s.get_item(lexer).unwrap(),
            })),
        ),
        (
            parser,
            ReturnPriority::Kept(Some("Jev did not pick it (calling Jev: timed out)".into())),
        ),
    ] {
        s.set_session(Some(two));
        s.start_review(Some(id), &reviewer).unwrap();
        let check = s
            .return_check(id, Status::Open, Some("no test"))
            .unwrap()
            .expect("a return");
        let read = s.get_item(id).unwrap();
        s.set_session(None);
        s.set_status(id, Status::Open, Some("no docs")).unwrap();
        s.set_session(Some(one));
        s.start_item(Some(id), &session_holder(one)).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
        let again = s.get_item(id).unwrap();
        assert_eq!(
            (&again.title, &again.body, &again.resolution, again.priority),
            (&read.title, &read.body, &read.resolution, read.priority)
        );
        let before = returns(&s);
        s.set_session(Some(two));
        let e = invalid(s.return_checked(&check, Status::Open, Some("no test"), how));
        assert!(
            e.contains(&format!(
                "#{id} left review and was submitted again after this return was checked"
            )) && e.contains("nothing changed"),
            "{e}"
        );
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.priority, i.review_note, i.claimed_by),
            (Status::Review, read.priority, None, None)
        );
        assert_eq!(returns(&s), before);
    }

    // Checked as no return, then submitted: refused, nothing changed.
    assert!(
        s.return_check(docs, Status::Open, Some("x"))
            .unwrap()
            .is_none()
    );
    s.set_session(Some(one));
    s.submit_review(docs, Some("written"), Some(&nothing()))
        .unwrap();
    s.set_session(None);
    let before = returns(&s);
    let e = invalid(s.set_status_not_returning(docs, Status::Open, Some("no index")));
    assert!(
        e.contains(&format!(
            "#{docs} was submitted for review after this change was checked"
        )) && e.contains("nothing changed"),
        "{e}"
    );
    let i = s.get_item(docs).unwrap();
    assert_eq!((i.status, i.review_note), (Status::Review, None));
    assert_eq!(returns(&s), before);
    // Out of review, it is any change.
    let free = task(&mut s, "Fuzz");
    s.set_status_not_returning(free, Status::Blocked, Some("a fuzzer"))
        .unwrap();
    s.set_status_not_returning(free, Status::Open, None)
        .unwrap();
    assert_eq!(s.get_item(free).unwrap().status, Status::Open);

    // Why it stayed: one line, masked.
    s.set_session(Some(two));
    s.start_review(Some(bench), &reviewer).unwrap();
    let check = s
        .return_check(bench, Status::Open, Some("no baseline"))
        .unwrap()
        .expect("a return");
    let why = "Jev did not pick it (Jev answered 500: echo\n password=hunter22 and \
               ghp_0123456789abcdefghijABCDEFGHIJ012345)";
    let r = s
        .return_checked(
            &check,
            Status::Open,
            Some("no baseline"),
            ReturnPriority::Kept(Some(why.into())),
        )
        .unwrap();
    let Some(PriorityBy::Kept(Some(kept))) = &r.by else {
        panic!("{r:?}")
    };
    assert!(
        kept.starts_with("Jev did not pick it (Jev answered 500: echo password=[secret: ")
            && kept.ends_with(" and [secret: a GitHub token])"),
        "{kept}"
    );
    assert_eq!(s.returned_priority(bench).unwrap(), Some(r.clone()));
    let recorded: String = s
        .connection()
        .query_row(
            "SELECT why FROM review_returns ORDER BY event DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(&recorded, kept);
    let shown =
        nomd_core::render::detail_with(&s.show(bench).unwrap(), nomd_core::render::History::Cut);
    assert!(
        !shown.contains("hunter22") && !shown.contains("ghp_"),
        "{shown}"
    );
    assert!(shown.contains(&format!("P2 kept: {kept})\n")), "{shown}");
}

/// #691, the review of 7c6645a: why a priority stayed, of any size (a
/// judge's failure that quotes a whole error page), is kept masked, in one
/// line and cut, and only its start is read: masking all of a text of many
/// assignments took longer than the return may wait. A password in JSON,
/// with no digit, is masked too.
#[test]
fn why_a_priority_stayed_is_read_only_at_its_start() {
    let mut s = store();
    let ids: Vec<i64> = ["Bench", "Fuzz"]
        .into_iter()
        .map(|t| s.create_item(NewItem::new(Kind::Task, t)).unwrap())
        .collect();
    let one = s.start_session(Some("one")).unwrap();
    for id in &ids {
        s.start_item(Some(*id), &session_holder(one)).unwrap();
        s.submit_review(*id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);

    s.start_review(Some(ids[0]), &reviewer).unwrap();
    let why = format!(
        "Jev did not pick it ({})",
        "password=hunter22 ".repeat(1_000_000)
    );
    let start = std::time::Instant::now();
    let r = s
        .return_review(
            ids[0],
            Status::Open,
            Some("no baseline"),
            ReturnPriority::Kept(Some(why)),
        )
        .unwrap();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    let Some(PriorityBy::Kept(Some(kept))) = &r.by else {
        panic!("{r:?}")
    };
    assert!(
        kept.starts_with("Jev did not pick it (password=[secret: ")
            && kept.ends_with('…')
            && kept.chars().count() == 501
            && !kept.contains("hunter22"),
        "{kept}"
    );

    s.start_review(Some(ids[1]), &reviewer).unwrap();
    let r = s
        .return_review(
            ids[1],
            Status::Open,
            Some("no corpus"),
            ReturnPriority::Kept(Some(
                r#"Jev did not pick it (Jev answered 500: {"password":"riverstone"})"#.into(),
            )),
        )
        .unwrap();
    assert_eq!(
        r.by,
        Some(PriorityBy::Kept(Some(
            "Jev did not pick it (Jev answered 500: {\"password\":\"[secret: a password or \
             token assigned to a name]\"})"
                .into()
        )))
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
    s.start_item(Some(a), &worker).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    s.set_agent(None);
    s.start_item(Some(b), &session_holder(one)).unwrap();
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
        s.start_review(Some(id), &session_holder(two)).unwrap();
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
    let e = invalid(s.start_item(Some(a), &next));
    assert!(e.contains("cannot start"), "{e}");
    assert_eq!(s.start_item(None, &next).unwrap(), grammar);
    s.finish_item(grammar, Some("grammar written"), Some(&nothing()))
        .unwrap();
    // One of two done: a still waits, out of the list.
    assert_eq!(
        s.waiting_reason(a).unwrap(),
        Some(format!("it waits on #{tokens}"))
    );
    assert!(s.todo().unwrap().iter().all(|t| t.id != a));
    let e = invalid(s.start_item(Some(a), &next));
    assert!(e.contains(&format!("it waits on #{tokens}")), "{e}");
    s.set_status(tokens, Status::Discarded, None).unwrap();
    assert_eq!(s.waiting_reason(a).unwrap(), None);
    assert_eq!(s.start_item(None, &next).unwrap(), a);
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
    s.start_item(Some(a), &worker).unwrap();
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
    s.start_review(Some(a), &session_holder(two)).unwrap();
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
    assert_eq!(s.start_item(None, &next).unwrap(), a);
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
    s.start_item(Some(a), &worker).unwrap();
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
    s.start_review(Some(a), &session_holder(two)).unwrap();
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
    s.start_item(Some(grammar), &next).unwrap();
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
    assert_eq!(s.start_item(None, &next).unwrap(), a);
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
    s.start_item(None, &worker).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();

    s.set_agent(None);
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    s.start_review(Some(a), &reviewer).unwrap();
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
    let e = invalid(s.start_item(None, &next));
    assert!(e.contains("nothing to do"), "{e}");
}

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

/// A question for the owner carries its alternatives; the item waits,
/// out of the to-do list, keeping its claim. The owner's choice is
/// recorded in the body and the item goes back to work; what it blocks is
/// named, to start once it is done.
#[test]
fn the_owner_picks_one_of_the_alternatives() {
    let mut s = store();
    let a = task(&mut s, "Pick a storage");
    let after = task(&mut s, "Build on it");
    s.link(a, LinkKind::Blocks, after).unwrap();
    let one = s.start_session(Some("one")).unwrap();
    s.start_item(Some(a), &session_holder(one)).unwrap();
    let e = invalid(s.set_status(a, Status::AwaitingOwner, Some("Which one?")));
    assert!(e.contains("at least two"), "{e}");
    let e = invalid(s.ask_owner(
        a,
        "Which one?",
        &choices(&[("SQLite", "one file"), ("sqlite", "")]),
    ));
    assert!(e.contains("two alternatives are labeled"), "{e}");
    let e = invalid(s.ask_owner(
        a,
        "Which one?",
        &choices(&[("SQLite", "one\nfile"), ("Postgres", "")]),
    ));
    assert!(e.contains("line break"), "{e}");
    let e = invalid(s.ask_owner(a, "two\nlines", &choices(&[("A", ""), ("B", "")])));
    assert!(e.contains("line break"), "{e}");
    s.ask_owner(
        a,
        "Which storage?",
        &choices(&[
            ("SQLite", "one file per repository"),
            ("Postgres", "a server"),
        ]),
    )
    .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(i.status, Status::AwaitingOwner);
    assert_eq!(i.blocked_reason.as_deref(), Some("Which storage?"));
    assert_eq!(i.claimed_by, Some(session_holder(one)), "kept");
    assert!(nomd_core::render::item_line(&i).contains("(asks the owner: Which storage?)"));
    let shown = nomd_core::render::detail(&s.show(a).unwrap());
    assert!(
        shown.contains("asks the owner: Which storage?\n  a) SQLite: one file per repository\n  b) Postgres: a server\n"),
        "{shown}"
    );
    assert!(s.todo().unwrap().iter().all(|t| t.id != a));
    assert_eq!(
        s.awaiting_owner()
            .unwrap()
            .iter()
            .map(|i| i.id)
            .collect::<Vec<_>>(),
        [a]
    );
    let e = invalid(s.start_item(Some(a), &session_holder(one)));
    assert!(e.contains("waits on the owner"), "{e}");
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Choice(2, None), "web", false));
    assert!(e.contains("no alternative c"), "{e}");

    // On the web: a person, no session; the claim of the session does not
    // stop the owner.
    s.set_session(None);
    let done = s
        .answer_owner(
            a,
            &OwnerAnswer::Choice(0, Some("keep it simple".into())),
            "web",
            false,
        )
        .unwrap();
    assert_eq!(done.status, Status::Open);
    assert_eq!(done.waiting, [after]);
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (
            i.status,
            i.claimed_by.as_deref(),
            i.blocked_reason.as_deref()
        ),
        (Status::Open, None, None)
    );
    assert!(i.choices.is_empty());
    let body = i.body.unwrap();
    assert!(body.starts_with("Owner's answer ("), "{body}");
    assert!(
        body.ends_with(
            ", web) to: Which storage?\na) SQLite: one file per repository\nkeep it simple"
        ),
        "{body}"
    );
    assert!(s.todo().unwrap().iter().any(|t| t.id == a));
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Choice(0, None), "web", false));
    assert!(e.contains("not waiting on the owner"), "{e}");
}

/// Something else than the alternatives sends the proposal back to be
/// made again, with what the owner said and what was offered; answered
/// in chat, the conversation that records it may take the work back.
#[test]
fn another_answer_sends_the_proposal_back() {
    let mut s = store();
    let a = task(&mut s, "Name the command");
    s.create_item(NewItem::new(Kind::Note, "unrelated"))
        .unwrap();
    s.ask_owner(a, "Which name?", &choices(&[("start", ""), ("begin", "")]))
        .unwrap();
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Other("  ".into()), "chat", true));
    assert!(e.contains("empty"), "{e}");
    let two = s.start_session(Some("two")).unwrap();
    let r = s
        .answer_owner(
            a,
            &OwnerAnswer::Other("neither: call it go".into()),
            "chat",
            true,
        )
        .unwrap();
    assert_eq!(r.status, Status::InProgress);
    let i = s.get_item(a).unwrap();
    assert_eq!(i.claimed_by, Some(session_holder(two)));
    let body = i.body.unwrap();
    assert!(
        body.ends_with(
            "chat) to: Which name?\nNone of the alternatives offered (a) start; b) begin). \
             Instead: neither: call it go"
        ),
        "{body}"
    );
    // The draft of the session that asked names what it left waiting.
    let b = task(&mut s, "Another question");
    s.ask_owner(b, "Go?", &choices(&[("yes", ""), ("no", "")]))
        .unwrap();
    let draft = s.draft(two).unwrap();
    assert_eq!(draft.asked, [b]);
    assert!(
        draft
            .summary()
            .contains(&format!("left waiting on the owner #{b}"))
    );
    assert!(
        draft
            .next_step()
            .contains(&format!("the owner answers #{b}"))
    );
}

/// An alternative that only defers the item (#595) is marked as such, and
/// picked it leaves the item blocked with it as the reason, held by no
/// one, out of the to-do list, even when the conversation recording it
/// asked to take the work; not all the alternatives may defer it.
#[test]
fn an_alternative_that_waits_keeps_the_item_out_of_the_to_do_list() {
    let mut s = store();
    let a = task(&mut s, "Publish");
    let after = task(&mut s, "Announce it");
    s.link(a, LinkKind::Blocks, after).unwrap();
    let one = s.start_session(Some("one")).unwrap();
    s.start_item(Some(a), &session_holder(one)).unwrap();
    let e = invalid(s.ask_owner(
        a,
        "Publish now?",
        &[
            Choice::new("later", None).waiting(),
            Choice::new("much later", None).waiting(),
        ],
    ));
    assert!(e.contains("every alternative is marked wait"), "{e}");
    s.ask_owner(
        a,
        "Publish now?",
        &[
            Choice::new("publish", Some("today".into())),
            Choice::new("wait", Some("not for now".into())).waiting(),
        ],
    )
    .unwrap();
    let i = s.get_item(a).unwrap();
    assert_eq!(
        i.choices.iter().map(|c| c.wait).collect::<Vec<_>>(),
        [false, true]
    );
    let shown = nomd_core::render::detail(&s.show(a).unwrap());
    assert!(
        shown.contains("  a) publish: today\n  b) wait: not for now [keeps it waiting]\n"),
        "{shown}"
    );
    let r = s
        .answer_owner(
            a,
            &OwnerAnswer::Choice(1, Some("until the licenses are in".into())),
            "chat",
            true,
        )
        .unwrap();
    assert_eq!(r.status, Status::Blocked);
    assert_eq!(r.waiting, [after]);
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by.as_deref()), (Status::Blocked, None));
    assert!(i.choices.is_empty());
    let why = i.blocked_reason.unwrap();
    assert!(why.starts_with("the owner chose to wait ("), "{why}");
    assert!(
        why.ends_with("): wait: not for now; until the licenses are in"),
        "{why}"
    );
    let body = i.body.unwrap();
    assert!(
        body.ends_with(
            "chat) to: Publish now?\nb) wait: not for now [keeps it waiting]\nuntil the \
             licenses are in"
        ),
        "{body}"
    );
    assert!(s.todo().unwrap().iter().all(|t| t.id != a));

    // What the owner adds over more than one line stays in the body only:
    // the reason of a wait is one line.
    let b = task(&mut s, "Rename");
    s.ask_owner(
        b,
        "Rename now?",
        &[Choice::new("yes", None), Choice::new("no", None).waiting()],
    )
    .unwrap();
    s.set_session(None);
    let r = s
        .answer_owner(
            b,
            &OwnerAnswer::Choice(1, Some("first line\nsecond line".into())),
            "web",
            false,
        )
        .unwrap();
    assert_eq!(r.status, Status::Blocked);
    let why = s.get_item(b).unwrap().blocked_reason.unwrap();
    assert!(why.ends_with("): no"), "{why}");
}

/// What the owner told to wait waits for their go-ahead (#664): it is
/// listed as such, takes no other answer, and released it goes back to
/// work as an answer sends it, the release and what the owner adds in its
/// body. An item blocked by something outside, or one with a question, is
/// not released.
#[test]
fn the_owner_releases_what_they_told_to_wait() {
    let mut s = store();
    let a = task(&mut s, "Publish");
    let after = task(&mut s, "Announce it");
    s.link(a, LinkKind::Blocks, after).unwrap();
    let outside = task(&mut s, "Sign the contract");
    s.set_status(outside, Status::Blocked, Some("the lawyer"))
        .unwrap();
    let wait = [
        Choice::new("publish", Some("today".into())),
        Choice::new("wait", Some("until you release it".into())).waiting(),
    ];
    s.ask_owner(a, "Publish now?", &wait).unwrap();
    // A question takes an answer, not a go-ahead.
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Release(None), "web", false));
    assert!(e.contains("answer to a question"), "{e}");
    s.answer_owner(a, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert!(i.waits_for_owner_release(), "{i:?}");
    assert!(!s.get_item(outside).unwrap().waits_for_owner_release());
    let told: Vec<i64> = s.owner_waits().unwrap().iter().map(|i| i.id).collect();
    assert_eq!(told, [a]);
    assert!(s.awaiting_owner().unwrap().is_empty());

    // Only the go-ahead: no alternative is left to pick.
    for given in [
        OwnerAnswer::Choice(0, None),
        OwnerAnswer::Other("publish it".into()),
    ] {
        let e = invalid(s.answer_owner(a, &given, "web", false));
        assert!(e.contains("--release"), "{e}");
    }
    let e = invalid(s.answer_owner(outside, &OwnerAnswer::Release(None), "web", false));
    assert!(e.contains("only an item the owner told to wait"), "{e}");
    let e = invalid(s.answer_owner(
        a,
        &OwnerAnswer::Release(Some("use ghp_0123456789abcdefghijABCDEFGHIJ012345".into())),
        "web",
        false,
    ));
    assert!(e.contains("secret") || e.contains("token"), "{e}");

    let r = s
        .answer_owner(
            a,
            &OwnerAnswer::Release(Some("the licenses are in".into())),
            "web",
            false,
        )
        .unwrap();
    assert_eq!(r.status, Status::Open);
    assert_eq!(r.waiting, [after]);
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (
            i.status,
            i.blocked_reason.as_deref(),
            i.claimed_by.as_deref()
        ),
        (Status::Open, None, None)
    );
    let body = i.body.unwrap();
    assert!(
        body.contains("web) from: the owner chose to wait (",)
            && body.ends_with("): wait: until you release it\nthe licenses are in"),
        "{body}"
    );
    assert!(body.contains("\n\nReleased by the owner ("), "{body}");
    assert!(s.todo().unwrap().iter().any(|t| t.id == a));
    assert!(s.owner_waits().unwrap().is_empty());
    // Once released, it waits on no one.
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Release(None), "web", false));
    assert!(e.contains("only an item the owner told to wait"), "{e}");

    // Released in a conversation that takes the work, with nothing added.
    let b = task(&mut s, "Rename");
    s.ask_owner(b, "Rename now?", &wait).unwrap();
    s.answer_owner(b, &OwnerAnswer::Choice(1, None), "chat", false)
        .unwrap();
    let one = s.start_session(Some("one")).unwrap();
    let r = s
        .answer_owner(b, &OwnerAnswer::Release(Some("  ".into())), "chat", true)
        .unwrap();
    assert_eq!(r.status, Status::InProgress);
    let i = s.get_item(b).unwrap();
    assert_eq!(i.claimed_by.as_deref(), Some(session_holder(one).as_str()));
    assert!(i.body.unwrap().ends_with("): wait: until you release it"),);
}

/// The owner's wait is a mark the answer leaves (#664), not the words of
/// the reason: an item blocked by hand with a reason that reads as the
/// owner's wait is not released, and one the owner told to wait, blocked
/// again by something outside, loses the mark and is not released either:
/// its reason stays. The history records the mark, on and off.
#[test]
fn only_the_owners_answer_marks_what_waits_for_their_go_ahead() {
    let mut s = store();
    let posing = task(&mut s, "Supplier");
    let lookalike = "the owner chose to wait (2026-12-19): supplier approval";
    s.set_status(posing, Status::Blocked, Some(lookalike))
        .unwrap();
    let i = s.get_item(posing).unwrap();
    assert!(!i.owner_wait && !i.waits_for_owner_release(), "{i:?}");
    assert!(s.owner_waits().unwrap().is_empty());
    let e = invalid(s.answer_owner(posing, &OwnerAnswer::Release(None), "web", false));
    assert!(e.contains("only an item the owner told to wait"), "{e}");
    let i = s.get_item(posing).unwrap();
    assert_eq!(
        (i.status, i.blocked_reason.as_deref()),
        (Status::Blocked, Some(lookalike))
    );

    let a = task(&mut s, "Publish");
    let wait = [
        Choice::new("publish", None),
        Choice::new("wait", None).waiting(),
    ];
    s.ask_owner(a, "Publish now?", &wait).unwrap();
    s.answer_owner(a, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    assert!(s.get_item(a).unwrap().owner_wait);
    let told: Vec<i64> = s.owner_waits().unwrap().iter().map(|i| i.id).collect();
    assert_eq!(told, [a]);
    // Something outside takes the place of the owner's wait.
    s.set_status(a, Status::Blocked, Some("supplier approval"))
        .unwrap();
    let i = s.get_item(a).unwrap();
    assert!(!i.owner_wait && !i.waits_for_owner_release(), "{i:?}");
    assert!(s.owner_waits().unwrap().is_empty());
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Release(None), "web", false));
    assert!(e.contains("only an item the owner told to wait"), "{e}");
    assert_eq!(
        s.get_item(a).unwrap().blocked_reason.as_deref(),
        Some("supplier approval")
    );
    let marks: Vec<String> = changes(&s, a, "owner_wait")
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(marks, ["0 -> 1", "1 -> 0"]);
    assert!(changes(&s, posing, "owner_wait").is_empty());
}

/// The release is checked under the write's lock (#664): another process
/// that puts a wait from outside in place of the owner's between the call
/// and its write (here, as the write is about to start) is not overwritten.
/// The item stays blocked with the new reason, and the release is refused.
#[test]
fn a_wait_from_outside_put_in_meanwhile_is_not_released() {
    use std::sync::{Arc, Mutex};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.set_base_branch("main").unwrap();
    let a = task(&mut s, "Publish");
    s.ask_owner(
        a,
        "Publish now?",
        &[
            Choice::new("publish", None),
            Choice::new("wait", None).waiting(),
        ],
    )
    .unwrap();
    s.answer_owner(a, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    assert!(s.get_item(a).unwrap().waits_for_owner_release());

    let other = Mutex::new(Some(Store::open(&path, Actor::default()).unwrap()));
    s.set_interrupt(Some(Arc::new(move || {
        if let Some(mut o) = other.lock().unwrap().take() {
            o.set_status(a, Status::Blocked, Some("supplier approval"))
                .unwrap();
        }
        false
    })));
    let e = invalid(s.answer_owner(a, &OwnerAnswer::Release(None), "web", false));
    assert!(e.contains("only an item the owner told to wait"), "{e}");
    s.set_interrupt(None);
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.status, i.blocked_reason.as_deref(), i.owner_wait),
        (Status::Blocked, Some("supplier approval"), false)
    );
    assert!(!i.body.unwrap_or_default().contains("Released by the owner"));
}

/// The alternatives are stored one per line, a tab between the label and
/// the text, and another tab and `wait` for one that defers the item
/// (#595); a line of two columns, as before, does not.
#[test]
fn alternatives_that_wait_are_stored_and_read_back() {
    let cs = [
        Choice::new("publish", Some("today".into())),
        Choice::new("wait", None).waiting(),
    ];
    let stored = Choice::stored(&cs).unwrap();
    assert_eq!(stored, "publish\ttoday\nwait\t\twait");
    assert_eq!(Choice::parse(Some(&stored)), cs);
    assert_eq!(
        Choice::parse(Some("SQLite\tone file\nPostgres\t")),
        [
            Choice::new("SQLite", Some("one file".into())),
            Choice::new("Postgres", None)
        ]
    );
}

/// A label and a text that only joined read as a secret are refused when
/// asked, not when the owner picks them; a question kept from before that
/// check still takes its answer, the reason masked (#614).
#[test]
fn an_alternative_that_joined_reads_as_a_secret_never_stops_the_answer() {
    let mut s = store();
    let a = task(&mut s, "Rotate the key");
    for deferring in [false, true] {
        let mut second = Choice::new("token", Some("release-2026".into()));
        second.wait = deferring;
        let e = invalid(s.ask_owner(a, "Which?", &[Choice::new("now", None), second]));
        assert!(
            e.contains("the alternative \"token\"") && !e.contains("release-2026"),
            "{e}"
        );
    }
    assert_eq!(s.get_item(a).unwrap().status, Status::Open);

    s.ask_owner(
        a,
        "Which?",
        &[
            Choice::new("now", None),
            Choice::new("later", None).waiting(),
        ],
    )
    .unwrap();
    s.connection()
        .execute(
            "UPDATE items SET choices = ?1 WHERE id = ?2",
            ("now\t\ntoken\trelease-2026\twait", a),
        )
        .unwrap();
    let r = s
        .answer_owner(a, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    assert_eq!(r.status, Status::Blocked);
    let why = s.get_item(a).unwrap().blocked_reason.unwrap();
    assert!(
        why.starts_with("the owner chose to wait (") && why.contains("): token: [secret: "),
        "{why}"
    );
}

/// A tab or a line break around a label does not move the columns (#614).
#[test]
fn alternatives_are_stored_trimmed() {
    let cs = [
        Choice::new("publish\t", Some("wait".into())),
        Choice::new("later\n", Some(" next week ".into())).waiting(),
    ];
    assert_eq!(
        Choice::parse(Choice::stored(&cs).as_deref()),
        [
            Choice::new("publish", Some("wait".into())),
            Choice::new("later", Some("next week".into())).waiting()
        ]
    );
}

/// A decision or note never waits on the owner nor goes to review; the
/// owner's answer is refused with a secret in it.
#[test]
fn knowledge_and_secrets_are_refused() {
    let mut s = store();
    let d = s
        .create_item(NewItem::new(Kind::Decision, "Chosen"))
        .unwrap();
    let e = invalid(s.ask_owner(d, "Still?", &choices(&[("yes", ""), ("no", "")])));
    assert!(e.contains("decision or note"), "{e}");
    let a = task(&mut s, "Token");
    s.ask_owner(a, "Which key?", &choices(&[("old", ""), ("new", "")]))
        .unwrap();
    let e = invalid(s.answer_owner(
        a,
        &OwnerAnswer::Other("use ghp_0123456789abcdefghijABCDEFGHIJ012345".into()),
        "web",
        false,
    ));
    assert!(e.contains("secret") || e.contains("token"), "{e}");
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
    s.start_item(Some(a), "cli").unwrap();
    s.start_item(Some(b), "cli").unwrap();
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
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.set_base_branch("main").unwrap();
    let a = task(&mut s, "Parser");
    let b = task(&mut s, "Lexer");
    let mut other = Store::open(&path, Actor::default()).unwrap();
    let one = other.start_session(Some("one")).unwrap();
    let me = session_holder(one);
    other.start_item(Some(a), &me).unwrap();
    other.start_item(Some(b), &me).unwrap();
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
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.set_base_branch("main").unwrap();
    let a = task(&mut s, "Parser");
    let other = Arc::new(Mutex::new(Store::open(&path, Actor::default()).unwrap()));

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
    let e = invalid(s.start_item(Some(a), "session-1"));
    s.set_interrupt(None);
    assert!(e.contains("waits on the owner: which grammar?"), "{e}");
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::AwaitingOwner, None));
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
        s.start_item(Some(id), &holder).unwrap();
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
    s.start_item(Some(done), &holder).unwrap();
    s.finish_item(done, Some("first"), Some(&nothing()))
        .unwrap();
    s.set_status(done, Status::Open, None).unwrap();
    assert!(shown(&s, done).contains("Done before: first"));
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    s.start_item(Some(done), &holder).unwrap();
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
        s.start_item(Some(id), &holder).unwrap();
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

//! The priority of what is left on a return (#659) and who decided it: the
//! reviewer, Jev, or no one (#691).

use super::*;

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
    s.start_item(a, &session_holder(one)).unwrap();
    s.submit_review(a, Some("lexer done"), Some(&nothing()))
        .unwrap();
    // Its author is over: returned, it goes to the to-do list.
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    s.start_review(a, &session_holder(two)).unwrap();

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
        after: 3,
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
    s.start_item(a, &session_holder(three)).unwrap();
    s.submit_review(a, Some("empty input tested"), Some(&nothing()))
        .unwrap();
    s.end_session(None).unwrap();
    s.set_session(Some(two));
    s.start_review(a, &session_holder(two)).unwrap();
    let kept = ReturnedPriority {
        before: 2,
        after: 2,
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
    s.start_item(a, &session_holder(four)).unwrap();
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
        s.start_item(id, &session_holder(one)).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);
    s.start_review(a, &reviewer).unwrap();
    s.return_review(a, Status::Open, Some("no docs"), ReturnPriority::Given(2))
        .unwrap();
    s.start_review(b, &reviewer).unwrap();
    s.return_review(b, Status::Open, Some("no docs"), ReturnPriority::Given(3))
        .unwrap();
    let kept = ReturnedPriority {
        before: 2,
        after: 2,
        by: Some(PriorityBy::Given),
    };
    let three_from_two = ReturnedPriority {
        before: 2,
        after: 3,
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
    s.start_item(b, &session_holder(three)).unwrap();
    s.submit_review(b, Some("docs written"), Some(&nothing()))
        .unwrap();
    s.end_session(None).unwrap();
    s.set_session(Some(two));
    on(&mut s, "review");
    s.start_review(b, &reviewer).unwrap();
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
            after: 1,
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
        after: 1,
        by: Some(PriorityBy::Given),
    };
    let four = s.start_session(Some("four")).unwrap();
    s.start_item(b, &session_holder(four)).unwrap();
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
        s.start_item(id, &session_holder(one)).unwrap();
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
    s.start_review(a, &reviewer).unwrap();
    s.return_review(a, Status::Open, Some("no docs"), ReturnPriority::Given(2))
        .unwrap();
    set(&mut s, a, 4);
    s.start_review(b, &reviewer).unwrap();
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
            after: 2,
            by: Some(PriorityBy::Given),
        })
    );
    assert_eq!(
        s.returned_priority(b).unwrap(),
        Some(ReturnedPriority {
            before: 1,
            after: 3,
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
        after: 1,
        by: None,
    });
    assert_eq!(recorded(&mut s, None), kept);
    assert_eq!(recorded(&mut s, Some((1, 1))), kept);
    assert_eq!(
        recorded(&mut s, Some((1, 3))),
        Some(ReturnedPriority {
            before: 1,
            after: 3,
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
        s.start_item(*id, &session_holder(one)).unwrap();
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
    s.start_review(lexer, &reviewer).unwrap();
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
        after: 3,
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
    s.start_review(parser, &reviewer).unwrap();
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
        after: 1,
        by: Some(PriorityBy::Kept(Some(CHANGED_WHILE_READ.into()))),
    };
    assert_eq!(r, changed);
    assert_eq!(s.get_item(parser).unwrap().priority, 1);
    s.start_review(docs, &reviewer).unwrap();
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
    assert_eq!((r.before, r.after), (2, 2));
    assert_eq!(s.get_item(docs).unwrap().priority, 2);
    assert_eq!(
        s.returned_priority(docs).unwrap().unwrap().by,
        Some(PriorityBy::Kept(Some(CHANGED_WHILE_READ.into())))
    );

    // No judge: kept, and why.
    s.start_review(tests, &reviewer).unwrap();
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
    s.start_review(bench, &reviewer).unwrap();
    s.set_status(bench, Status::Open, Some("no baseline"))
        .unwrap();
    assert_eq!(
        s.returned_priority(bench).unwrap(),
        Some(ReturnedPriority {
            before: 1,
            after: 1,
            by: Some(PriorityBy::Kept(None)),
        })
    );

    // A pick for an item that left review meanwhile: refused.
    s.start_review(fuzz, &reviewer).unwrap();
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
        s.start_item(id, &session_holder(one)).unwrap();
        s.submit_review(id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.start_item(docs, &session_holder(one)).unwrap();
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
        s.start_review(id, &reviewer).unwrap();
        let check = s
            .return_check(id, Status::Open, Some("no test"))
            .unwrap()
            .expect("a return");
        let read = s.get_item(id).unwrap();
        s.set_session(None);
        s.set_status(id, Status::Open, Some("no docs")).unwrap();
        s.set_session(Some(one));
        s.start_item(id, &session_holder(one)).unwrap();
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
    s.start_review(bench, &reviewer).unwrap();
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
        s.start_item(*id, &session_holder(one)).unwrap();
        s.submit_review(*id, Some("written"), Some(&nothing()))
            .unwrap();
    }
    s.end_session(None).unwrap();
    let two = s.start_session(Some("two")).unwrap();
    let reviewer = session_holder(two);

    s.start_review(ids[0], &reviewer).unwrap();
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

    s.start_review(ids[1], &reviewer).unwrap();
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

//! Work waiting on the owner (#554): the alternatives, the answer, and one
//! that defers the work until their go-ahead (#595, #664).

use super::*;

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
    s.start_item(a, &session_holder(one)).unwrap();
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
    let e = invalid(s.start_item(a, &session_holder(one)));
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
    s.start_item(a, &session_holder(one)).unwrap();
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
    let mut s = open(&path);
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

    let other = Mutex::new(Some(open(&path)));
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

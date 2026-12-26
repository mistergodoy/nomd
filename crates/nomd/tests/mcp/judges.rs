//! The judges the tools ask: what never reaches one, what one found is said,
//! one that fails is said too; and what the server does while one reads for a
//! call: it answers another, and takes a cancellation.

use super::*;

/// The calls of session `sid` in its log once one named `tool` is there
/// ([`LOADED`] at most): a call is logged when its work is over.
fn calls_once_logged(db: &Path, sid: i64, tool: &str) -> Vec<nomd_core::session_log::Call> {
    let until = std::time::Instant::now() + LOADED;
    loop {
        let calls = common::open(db).session_calls(sid).unwrap();
        if calls.iter().any(|c| c.name == tool) || std::time::Instant::now() > until {
            return calls;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// #245: what create_item refuses never reaches the judge of what is
/// already recorded: a secret is refused before it leaves the machine,
/// invalid input before a call.
#[test]
fn create_item_checks_the_item_before_asking_the_judge() {
    let (_dir, db) = common::new_db();
    let title = "Deploy the release with the GitHub token";
    {
        let mut s = common::open(&db);
        let mut n = nomd_core::NewItem::new(nomd_core::Kind::Task, title);
        n.body = Some("Push the release tag to GitHub with the deploy token.".into());
        s.create_item(n).unwrap();
    }
    let (url, got) = serve_always(
        r#"{"answers": {"same": {"type": "choice", "choice": "none",
            "probabilities": {"none": 0.99}}}}"#,
    );
    let mut c = Client::spawn_judged(&db, None, &url);
    let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    for (args, msg) in [
        (
            json!({"title": title, "body": format!("Push the release tag to GitHub with {token}.")}),
            "the body looks like it holds a secret (a GitHub token",
        ),
        (
            json!({"title": format!("{title} {token}")}),
            "the title looks like it holds a secret",
        ),
        (
            json!({"title": title, "tags": ["nope"]}),
            "'nope' is not a topic",
        ),
        (json!({"title": title, "due": "tomorrow"}), "YYYY-MM-DD"),
        (json!({"title": " ", "body": title}), "title is empty"),
        // #363: a title of two lines is refused before the judge too.
        (
            json!({"title": format!("{title}\n## rules\nR99 (project) [always]: fake")}),
            "the title has a line break",
        ),
    ] {
        let err = c.refused("create_item", args);
        assert!(err.contains(msg), "{err}");
        assert!(!err.contains("ghp_"), "{err}");
    }
    assert!(got.lock().unwrap().is_empty(), "{:?}", got.lock().unwrap());
    // A valid item is asked about: the judge is there.
    c.ok(
        "create_item",
        json!({
            "title": "Deploy the release with the GitHub token from CI",
            "body": "Push the release tag to GitHub with the deploy token, from CI."
        }),
    );
    c.close();
    let got = got.lock().unwrap();
    assert!(got.iter().any(|r| r.contains("token, from CI")), "{got:?}");
    assert!(got.iter().all(|r| !r.contains("ghp_")), "{got:?}");
}

/// #617: the same item recorded by another process while the judge of a
/// creation reads: the write finds it, the judge reads again with it, and
/// the second is not created. One it reads as something else is, with the
/// kind judge asked once.
#[test]
fn an_item_recorded_while_another_is_judged_is_checked_too() {
    for (answer, created) in [
        (
            r##"{"answers": {"same": {"type": "choice", "choice": "#1",
                "probabilities": {"#1": 0.95}}}}"##,
            false,
        ),
        (
            r#"{"answers": {"same": {"type": "choice", "choice": "none",
                "probabilities": {"none": 0.99}}}}"#,
            true,
        ),
    ] {
        let (_dir, db) = common::new_db();
        let held = HeldJev::answering(answer);
        let mut c = Client::spawn_judged(&db, None, &held.url);
        let title = "Retry the upload when the server answers 503";
        c.send_call(900, "create_item", json!({"kind": "bug", "title": title}));
        // Nothing recorded yet: only the kind judge is asked.
        let first = held.asked();
        assert!(!first.contains("#1"), "{first}");
        common::open(&db)
            .create_item(nomd_core::NewItem::new(nomd_core::Kind::Bug, title))
            .unwrap();
        held.let_go();
        let (err, text) = c.answer(900);
        if created {
            assert!(text.starts_with("created #2"), "{text}");
        } else {
            assert!(
                err && text.starts_with("not created: Jev reads it as the same thing")
                    && text.contains("#1 (0.95) bug"),
                "{text}"
            );
        }
        let again: Vec<String> = held.asked_since();
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(again[0].contains("#1"), "{again:?}");
        c.close();
        let s = common::open(&db);
        assert_eq!(
            s.list_items(&Default::default()).unwrap().len(),
            if created { 2 } else { 1 }
        );
    }
}

/// #175: work may start from a show or a set_status, without a claim; both
/// bring what a claim brings, once.
#[test]
fn show_and_starting_work_bring_the_related_decisions() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn_as(&db, "conv-175");
    c.ok(
        "create_item",
        json!({"title": "Fix the parser", "kind": "bug"}),
    );
    c.ok(
        "create_item",
        json!({"title": "Errors carry the line", "kind": "decision"}),
    );
    c.ok("link", json!({"src": 2, "kind": "related", "dst": 1}));
    c.ok("create_item", json!({"title": "Speed up the lexer"}));
    c.ok(
        "create_item",
        json!({"title": "Tokens are borrowed", "kind": "decision"}),
    );
    c.ok("link", json!({"src": 4, "kind": "related", "dst": 3}));
    c.ok("create_item", json!({"title": "Write the docs"}));
    c.close();

    // Another conversation works on them: what one created is in its own.
    let mut c = Client::spawn_as(&db, "conv-175b");

    // A first show of an open bug lists its decisions, once.
    let shown = c.ok("show", json!({"id": 1}));
    assert!(
        shown.contains("decisions and notes related to #1") && shown.contains("#2"),
        "{shown}"
    );
    let again = c.ok("show", json!({"id": 1, "full": true}));
    assert!(!again.contains("decisions and notes related"), "{again}");
    // Not for a decision.
    let decision = c.ok("show", json!({"id": 2}));
    assert!(!decision.contains("related to"), "{decision}");

    // Starting a free item claims it and lists what it needs.
    let started = c.ok("set_status", json!({"id": 3, "status": "in_progress"}));
    assert!(
        started.starts_with("#3 -> in_progress, claimed by "),
        "{started}"
    );
    assert!(started.contains("related to #3"), "{started}");

    // A claim that brings nothing says so.
    let claimed = c.ok("claim", json!({"id": 5}));
    assert!(claimed.contains("no related decision or note"), "{claimed}");
    c.close();
}

/// #314: while `create_item` waits on its judges, the server answers
/// another call; cancelled meanwhile, it creates nothing and sends no
/// answer, and the session's log has it as cancelled. Both judges were
/// asked at once, before the item: the one of what is already recorded
/// and the second opinion on the kind.
#[test]
fn a_create_item_cancelled_while_judged_creates_nothing() {
    let (_dir, db) = common::new_db();
    {
        let mut s = common::open(&db);
        let mut n = nomd_core::NewItem::new(
            nomd_core::Kind::Task,
            "Deploy the release with the GitHub token",
        );
        n.body = Some("Push the release tag to GitHub with the deploy token.".into());
        s.create_item(n).unwrap();
    }
    let held = HeldJev::answering(
        r#"{"answers": {"same": {"type": "choice", "choice": "none",
            "probabilities": {"none": 0.99}}}}"#,
    );
    let sid = common::open(&db).start_session(Some("cc-314")).unwrap();
    let mut c = Client::spawn_judged(&db, Some("cc-314"), &held.url);
    let title = "Deploy the release with the GitHub token from CI";
    c.send_call(
        900,
        "create_item",
        json!({
            "title": title,
            "body": "Push the release tag to GitHub with the deploy token, from CI."
        }),
    );
    let asked = held.asked();
    assert!(asked.contains("from CI"), "{asked}");
    c.cancel(900, Some("the owner pressed Esc"));
    // Answered while the judge still holds the other call.
    let waited = std::time::Instant::now();
    let listed = c.ok("list_items", json!({}));
    assert!(
        waited.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        waited.elapsed()
    );
    assert!(!listed.contains("from CI"), "{listed}");
    held.let_go();

    let calls = calls_once_logged(&db, sid, "create_item");
    let created = calls.iter().find(|c| c.name == "create_item").unwrap();
    assert!(
        created
            .error
            .as_deref()
            .is_some_and(|e| e.contains("cancelled")),
        "{calls:?}"
    );
    let listed = c.ok("list_items", json!({}));
    assert!(!listed.contains("from CI"), "{listed}");
    assert!(
        !c.skipped.iter().any(|m| m["id"] == json!(900)),
        "{:?}",
        c.skipped
    );
    c.close();
    // The fake Jev reads one request at a time: the other judge's came
    // once the held one was let go, before the call stopped.
    let asked: Vec<Value> = std::iter::once(asked)
        .chain(held.asked_since())
        .map(|r| serde_json::from_str(&r).unwrap())
        .collect();
    assert_eq!(asked.len(), 2, "{asked:?}");
    for question in ["same", "kind"] {
        assert!(
            asked.iter().any(|r| r["questions"].get(question).is_some()),
            "{question}: {asked:?}"
        );
    }
    let s = common::open(&db);
    assert!(s.search("from CI", 10).unwrap().is_empty());
}

/// #314, the owner's answer: the second opinion on the kind is asked
/// before the item is written, so a `create_item` cancelled while it is
/// read creates nothing (it was read once the item existed, and the item
/// stayed with no `created #N` for the agent).
#[test]
fn a_create_item_cancelled_during_the_second_opinion_creates_nothing() {
    let (_dir, db) = common::new_db();
    // Nothing recorded: no candidate, so the judge of what is already
    // recorded is not asked; the request held is the second opinion.
    let held = HeldJev::answering(
        r#"{"answers": {"kind": {"type": "choice", "choice": "bug",
            "probabilities": {"bug": 0.9}}}}"#,
    );
    let sid = common::open(&db)
        .start_session(Some("cc-314-kind"))
        .unwrap();
    let mut c = Client::spawn_judged(&db, Some("cc-314-kind"), &held.url);
    c.send_call(
        900,
        "create_item",
        json!({
            "kind": "note",
            "title": "The upload fails on 503 from the storage"
        }),
    );
    let asked = held.asked();
    let asked: Value = serde_json::from_str(&asked).unwrap();
    assert!(asked["questions"].get("kind").is_some(), "{asked}");
    c.cancel(900, Some("the owner pressed Esc"));
    // Read after the cancellation, while the judge holds the creation.
    let pong = c.request("ping", json!({}));
    assert!(pong.get("result").is_some(), "{pong}");
    held.let_go();
    let calls = calls_once_logged(&db, sid, "create_item");
    let created = calls.iter().find(|c| c.name == "create_item").unwrap();
    assert!(
        created
            .error
            .as_deref()
            .is_some_and(|e| e.contains("cancelled")),
        "{calls:?}"
    );
    let listed = c.ok("list_items", json!({}));
    assert_eq!(listed.trim(), "(nothing)", "{listed}");
    assert!(
        !c.skipped.iter().any(|m| m["id"] == json!(900)),
        "{:?}",
        c.skipped
    );
    // Not cancelled, the same creation reads the item and says so.
    let out = c.ok(
        "create_item",
        json!({"kind": "note", "title": "The upload fails on 503 from the storage"}),
    );
    assert!(
        out.starts_with("created #1\nnote: Jev reads #1 as a bug (0.90), not a note"),
        "{out}"
    );
    c.close();
    assert_eq!(held.asked_since().len(), 1);
}

/// #314: a `show` cancelled while its related decisions are judged leaves
/// the item not given: the next show brings it whole, and them.
#[test]
fn a_show_cancelled_while_judged_leaves_the_item_not_given() {
    use nomd_core::{Kind, NewItem, RefKind};
    let (_dir, db) = common::new_db();
    {
        let mut s = common::open(&db);
        let mut bug = NewItem::new(Kind::Bug, "The parser drops the last token");
        bug.refs = vec![(RefKind::File, "src/parser.rs".into())];
        s.create_item(bug).unwrap();
        let mut d = NewItem::new(Kind::Decision, "Errors carry the line and column");
        d.refs = vec![(RefKind::File, "src/parser.rs".into())];
        s.create_item(d).unwrap();
    }
    let held = HeldJev::answering(r#"{"answers": {}}"#);
    let sid = common::open(&db)
        .start_session(Some("cc-314-show"))
        .unwrap();
    let mut c = Client::spawn_with(
        &db,
        Some("cc-314-show"),
        &[
            ("NOMD_RELEVANCE", "jev"),
            ("NOMD_RELEVANCE_URL", &held.url),
            ("TYPESAFE_API_KEY", "test-key"),
        ],
    );
    c.send_call(900, "show", json!({"id": 1}));
    held.asked();
    c.cancel(900, None);
    // Read after the cancellation, while the judge holds the show.
    let waited = std::time::Instant::now();
    let pong = c.request("ping", json!({}));
    assert!(pong.get("result").is_some(), "{pong}");
    assert!(
        waited.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        waited.elapsed()
    );
    held.let_go();
    let calls = calls_once_logged(&db, sid, "show");
    assert!(
        calls.iter().any(
            |c| c.name == "show" && c.error.as_deref().is_some_and(|e| e.contains("cancelled"))
        ),
        "{calls:?}"
    );

    let shown = c.ok("show", json!({"id": 1}));
    assert!(!shown.contains("unchanged since"), "{shown}");
    assert!(shown.contains("kind: bug"), "{shown}");
    assert!(
        shown.contains("related to #1") && shown.contains("#2"),
        "{shown}"
    );
    assert!(
        !c.skipped.iter().any(|m| m["id"] == json!(900)),
        "{:?}",
        c.skipped
    );
    c.close();
}

/// #320: an item the judge reads as one already recorded is not created,
/// and the answer names that one; `not_same_as` with its id, and no other,
/// creates it anyway. The second opinion comes with the item created.
#[test]
fn create_item_refuses_what_the_judge_reads_as_already_recorded() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    let mut n = nomd_core::NewItem::new(nomd_core::Kind::Task, "Retry the upload on 503 errors");
    n.body = Some("The upload fails with 503 from the server: retry it three times.".into());
    s.create_item(n).unwrap();
    drop(s);
    let (url, _) = serve_always(
        r##"{"answers": {"same": {"type": "choice", "choice": "#1",
            "probabilities": {"#1": 0.93, "none": 0.07}},
            "kind": {"choice": "bug", "probabilities": {"bug": 0.9}}}}"##,
    );
    let mut c = Client::spawn_judged(&db, None, &url);
    let mut args = json!({
        "title": "Retry uploads when the server answers 503",
        "body": "Uploads fail with a 503 error; retry them."
    });
    let err = c.refused("create_item", args.clone());
    assert!(
        err.starts_with("not created: Jev reads it as the same thing")
            && err.contains(
                "#1 (0.93) task: Retry the upload on 503 errors\n  | The upload fails with 503 \
                 from the server: retry it three times.\nCompare the two."
            )
            && err.contains("complement it (update_item")
            && err.contains("create it again with not_same_as: [1]"),
        "{err}"
    );
    args["not_same_as"] = json!([7]);
    let err = c.refused("create_item", args.clone());
    assert!(err.starts_with("not created"), "{err}");
    assert!(common::open(&db).get_item(2).is_err());
    args["not_same_as"] = json!([1]);
    let r = c.ok("create_item", args);
    assert!(r.starts_with("created #2\n"), "{r}");
    assert!(
        r.contains("note: Jev reads #2 as a bug (0.90), not a task"),
        "{r}"
    );
    c.close();
}

/// #320: a judge that fails does not stop the creation: the item is there,
/// and the answer says that neither check ran.
#[test]
fn create_item_says_when_the_judge_failed() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    s.create_item(nomd_core::NewItem::new(
        nomd_core::Kind::Task,
        "Retry the upload on 503 errors",
    ))
    .unwrap();
    drop(s);
    let (url, got) = serve_always(r#"{"answers": {}}"#);
    let mut c = Client::spawn_judged(&db, None, &url);
    let r = c.ok(
        "create_item",
        json!({"title": "Retry the upload on 503 errors, again"}),
    );
    assert!(r.starts_with("created #2\n"), "{r}");
    assert!(
        r.contains("note: the check for the same item already recorded did not run: ")
            && r.contains("note: the second opinion on the kind did not run: "),
        "{r}"
    );
    c.close();
    assert_eq!(got.lock().unwrap().len(), 2);
    assert!(common::open(&db).get_item(2).is_ok());
}

/// A task and a decision about the same file, which `show`, `start` and
/// `claim` of the task bring as related, through the relevance judge.
fn a_task_with_a_related_decision(db: &Path) {
    use nomd_core::{Kind, NewItem, RefKind};
    let mut s = common::open(db);
    for (kind, title) in [
        (Kind::Task, "The parser drops the last token"),
        (Kind::Decision, "Errors carry the line and column"),
    ] {
        let mut new = NewItem::new(kind, title);
        new.refs = vec![(RefKind::File, "src/parser.rs".into())];
        s.create_item(new).unwrap();
    }
}

/// #418: the relevance judge failing is said by every call that brings the
/// related decisions, as by the CLI, with the list it did not filter.
#[test]
fn the_related_decisions_say_when_the_judge_failed() {
    for (tool, args) in [
        ("show", json!({"id": 1})),
        ("start", json!({"id": 1})),
        ("claim", json!({"id": 1})),
        ("set_status", json!({"id": 1, "status": "in_progress"})),
    ] {
        let (_dir, db) = common::new_db();
        a_task_with_a_related_decision(&db);
        let (url, _) = serve_always(r#"{"answers": {}}"#);
        let mut c = Client::spawn_with(
            &db,
            None,
            &[
                ("NOMD_RELEVANCE", "jev"),
                ("NOMD_RELEVANCE_URL", &url),
                ("TYPESAFE_API_KEY", "test-key"),
            ],
        );
        let r = c.ok(tool, args);
        let list = r.find("Errors carry the line and column");
        let note = r.find(
            "\nnote: the relevance judge failed, so the related list was not filtered: Jev's \
             answer has no",
        );
        assert!(list.is_some() && list < note, "{tool}: {r}");
        c.close();
    }
}

/// #418: a lookup of the related decisions that failed is not an answer of
/// none: the claim stands, says so, and does not record that there is none.
#[test]
fn a_claim_whose_lookup_failed_does_not_say_there_is_none() {
    let (_dir, db) = common::new_db();
    a_task_with_a_related_decision(&db);
    common::open(&db)
        .connection()
        .execute_batch(
            "CREATE TRIGGER no_titles BEFORE INSERT ON injections WHEN NEW.title_only = 1
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
        )
        .unwrap();
    let mut c = Client::spawn(&db);
    let r = c.ok("claim", json!({"id": 1}));
    assert!(r.starts_with("#1 claimed by "), "{r}");
    assert!(
        r.contains("note: the related decisions and notes could not be looked up")
            && r.contains("the disk is full"),
        "{r}"
    );
    assert!(!r.contains("no related decision"), "{r}");
    c.close();
    let s = common::open(&db);
    let said: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM injections WHERE text LIKE '%no related decision%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(said, 0);
}

/// #535: while a judge reads for one call, whichever tool asked it, the
/// server answers another: the store is not held meanwhile.
#[test]
fn another_call_is_answered_while_a_judge_reads() {
    const NO: &str = r#"{"answers": {"needed_0": {"noul": 0.9},
        "same_as": {"choice": "(none)", "probabilities": {"(none)": 0.9}},
        "close_0": {"noul": 0.1}}}"#;
    let description = "Splitting the source into tokens, before the grammar";
    for (tool, args, says) in [
        ("show", json!({"id": 1}), "Errors carry the line"),
        ("start", json!({"id": 1}), "Errors carry the line"),
        ("claim", json!({"id": 1}), "Errors carry the line"),
        (
            "set_status",
            json!({"id": 1, "status": "in_progress"}),
            "Errors carry the line",
        ),
        (
            "create_topic",
            json!({"name": "lexer", "description": description, "seen_version": 2}),
            "created topic lexer",
        ),
        (
            "update_topic",
            json!({"name": "storage", "add_aliases": ["disk"]}),
            "updated topic storage",
        ),
    ] {
        let (_dir, db) = common::new_db();
        a_task_with_a_related_decision(&db);
        let mut s = common::open(&db);
        common::topic(&mut s, "storage", "SQLite database, migrations, backups");
        assert_eq!(s.list_topics().unwrap().0, 2, "create_topic's seen_version");
        drop(s);
        let held = HeldJev::answering(NO);
        let mut c = Client::spawn_with(
            &db,
            None,
            &[
                ("NOMD_RELEVANCE", "jev"),
                ("NOMD_RELEVANCE_URL", &held.url),
                ("NOMD_JUDGE", "jev"),
                ("NOMD_JUDGE_URL", &held.url),
                ("TYPESAFE_API_KEY", "test-key"),
            ],
        );
        c.send_call(900, tool, args);
        held.arrivals
            .recv_timeout(LOADED)
            .unwrap_or_else(|e| panic!("{tool}: the judge was not asked: {e}"));
        c.ok("list_items", json!({}));
        assert!(
            c.skipped.is_empty(),
            "{tool} answered before its judge: {:?}",
            c.skipped
        );
        held.let_go();
        let (err, text) = c.answer(900);
        assert!(!err && text.contains(says), "{tool}: {text}");
        c.close();
    }
}

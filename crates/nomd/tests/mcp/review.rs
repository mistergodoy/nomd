//! Work in review and work waiting on the owner (#553, #554): where returned
//! work goes (#625) and the priority of what is left (#659, #691).

use super::*;

/// #553, #554 over MCP (decision #591): with review required, done is
/// refused and work goes to review; the conversation that submitted it
/// does not review it, another one takes it with start and review and
/// approves it. A question for the owner carries its alternatives; todo
/// shows the sections in order; the owner's answer recorded in another
/// conversation sends the work back to it, naming what waits.
#[test]
fn review_and_the_owners_answer_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(
        &mut s,
        2,
        &["Write the parser", "Pick a storage", "Build on it"],
    );
    s.link(2, nomd_core::LinkKind::Blocks, 3).unwrap();
    s.set_review_kinds(&[nomd_core::Kind::Task]).unwrap();
    let first = s.start_session(Some("cc-a")).unwrap();
    s.start_session(Some("cc-b")).unwrap();
    drop(s);

    let mut a = Client::spawn_as(&db, "cc-a");
    a.ok("start", json!({"id": 1}));
    let err = a.refused(
        "set_status",
        json!({"id": 1, "status": "done", "summary": "Parser written", "no_notes": "x"}),
    );
    assert!(err.contains("set_status review"), "{err}");
    let r = a.ok(
        "set_status",
        json!({"id": 1, "status": "review", "summary": "Parser written (abc1234)", "no_notes": "x"}),
    );
    assert!(r.contains("#1 -> review"), "{r}");
    let err = a.refused("start", json!({"review": true}));
    assert!(err.contains("nothing to review"), "{err}");

    a.ok("start", json!({"id": 2}));
    let err = a.refused(
        "set_status",
        json!({"id": 2, "status": "awaiting_owner", "reason": "Which storage?"}),
    );
    assert!(err.contains("at least two"), "{err}");
    let err = a.refused(
        "set_status",
        json!({"id": 2, "status": "blocked", "reason": "x", "choices": ["a", "b"]}),
    );
    assert!(err.contains("choices are only accepted"), "{err}");
    let r = a.ok(
        "set_status",
        json!({
            "id": 2,
            "status": "awaiting_owner",
            "reason": "Which storage?",
            "choices": [{"label": "SQLite", "text": "one file"}, "Postgres: a server"]
        }),
    );
    assert!(r.contains("AskUserQuestion"), "{r}");
    let todo = a.ok("todo", json!({}));
    let at = |w: &str| todo.find(w).unwrap_or_else(|| panic!("{w}: {todo}"));
    assert!(at("awaiting review:\n#1") < at("waiting on the owner:\n#2"));
    assert!(at("waiting on the owner:") < at("todo:\n"));
    assert!(todo.contains("(asks the owner: Which storage?)"), "{todo}");
    let shown = a.ok("show", json!({"id": 2, "full": true}));
    assert!(shown.contains("  b) Postgres: a server"), "{shown}");
    a.close();

    let mut b = Client::spawn_as(&db, "cc-b");
    let r = b.ok("start", json!({"review": true}));
    assert!(
        r.contains(&format!("#1 in review (submitted by session-{first})")),
        "{r}"
    );
    assert!(r.contains("To review it:"), "{r}");
    let r = b.ok(
        "set_status",
        json!({"id": 1, "status": "done", "summary": "Read the diff, ran the tests"}),
    );
    assert!(r.contains("#1 -> done: approved"), "{r}");
    let r = b.ok(
        "set_status",
        json!({"id": 2, "status": "in_progress", "choice": "b", "answer": "a small one"}),
    );
    assert!(r.contains("#2 -> in_progress: the owner chose b"), "{r}");
    assert!(r.contains("waiting on it: #3"), "{r}");
    let shown = b.ok("show", json!({"id": 2, "full": true}));
    assert!(
        shown.contains("b) Postgres: a server\na small one"),
        "{shown}"
    );
    // An alternative marked wait (#595): picked, the item is blocked, out
    // of the to-do list, though the answer asked for in_progress.
    b.ok(
        "set_status",
        json!({
            "id": 3,
            "status": "awaiting_owner",
            "reason": "Build it now?",
            "choices": [
                {"label": "build", "text": "now"},
                {"label": "wait", "text": "not for now", "wait": true}
            ]
        }),
    );
    let shown = b.ok("show", json!({"id": 3}));
    assert!(
        shown.contains("  b) wait: not for now [keeps it waiting]"),
        "{shown}"
    );
    let r = b.ok(
        "set_status",
        json!({"id": 3, "status": "in_progress", "choice": "b"}),
    );
    assert!(
        r.contains("#3 -> blocked: the owner chose b, to wait"),
        "{r}"
    );
    let shown = b.ok("show", json!({"id": 3, "full": true}));
    assert!(shown.contains("status: blocked"), "{shown}");
    assert!(
        shown.contains("waiting on: the owner chose to wait ("),
        "{shown}"
    );
    // The owner's go-ahead in chat (#664): answer alone releases it; a
    // pick is refused, there being nothing left to pick.
    let err = b.refused(
        "set_status",
        json!({"id": 3, "status": "open", "choice": "a"}),
    );
    assert!(err.contains("no alternatives left"), "{err}");
    let r = b.ok(
        "set_status",
        json!({"id": 3, "status": "open", "answer": "build it now"}),
    );
    assert!(
        r.contains("#3 -> open: released by the owner, who had told it to wait"),
        "{r}"
    );
    let shown = b.ok("show", json!({"id": 3, "full": true}));
    assert!(shown.contains("status: open"), "{shown}");
    assert!(
        shown.contains("chat) from: the owner chose to wait (") && shown.contains("\nbuild it now"),
        "{shown}"
    );
    b.close();
}

/// Tasks are reviewed before they are done, and two conversations are
/// open: cc-main, which does the work and whose session this returns, and
/// cc-r, which reviews it.
fn with_a_reviewer(mut s: Store) -> i64 {
    s.set_review_kinds(&[nomd_core::Kind::Task]).unwrap();
    let main = s.start_session(Some("cc-main")).unwrap();
    s.start_session(Some("cc-r")).unwrap();
    main
}

/// cc-main starts and submits each of `ids`.
fn submit(db: &Path, ids: &[i64]) {
    let mut a = Client::spawn_as(db, "cc-main");
    for &id in ids {
        a.ok("start", json!({"id": id}));
        a.ok("set_status", submission(id));
    }
    a.close();
}

/// As [`submit`], with the hook that says before each call which subagent
/// makes it, or that the main conversation does (none).
fn submit_by(db: &Path, work: &[(i64, Option<&str>)]) {
    let mut a = Client::spawn_as(db, "cc-main");
    for &(id, agent) in work {
        for (tool, args) in [("start", json!({"id": id})), ("set_status", submission(id))] {
            let call = format!("tu-{tool}-{id}");
            pre_tool_use(db, "cc-main", &call, agent);
            a.ok_call(tool, args, &call);
        }
    }
    a.close();
}

/// Item `id`, taken to review, returned as `status` for `reason`: what the
/// answer says.
fn give_back(c: &mut Client, id: i64, status: &str, reason: &str) -> String {
    c.ok("start", json!({"id": id, "review": true}));
    c.ok(
        "set_status",
        json!({"id": id, "status": status, "reason": reason}),
    )
}

/// The next subagent of cc-main, whose session is `main`, is given item
/// `id` by a start without one: what the answer says.
#[track_caller]
fn next_subagent_takes(db: &Path, main: i64, id: i64) -> String {
    let mut a = Client::spawn_as(db, "cc-main");
    pre_tool_use(db, "cc-main", "tu-next", Some("agent-b"));
    let r = a.ok_call("start", json!({}), "tu-next");
    assert!(
        r.starts_with(&format!(
            "#{id} -> in_progress, claimed by session-{main}/agent-b"
        )),
        "{r}"
    );
    a.close();
    r
}

/// The answer of a return from review with no priority given, while no
/// judge runs (the tests turn it off), without the line that says the
/// priority stayed and why (#691), which it must end with: these tests
/// check where the work went.
fn went(r: &str) -> String {
    const KEPT: &str = "\npriority P2 kept for what is left: no judge picked it (turned off by \
                        NOMD_KIND_JUDGE=off); if what is left calls for another, update_item \
                        with priority";
    r.strip_suffix(KEPT)
        .unwrap_or_else(|| panic!("no line on the priority kept: {r}"))
        .to_owned()
}

/// #625 over MCP: work a subagent submitted, returned from review with
/// in_progress while its session is open, goes to the to-do list, and the
/// answer says why; the next start without an id, by the session's next
/// subagent, takes it again. The main conversation's own work still goes
/// back to it.
#[test]
fn a_subagents_work_returned_from_review_goes_to_the_to_do_list() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(&mut s, 2, &["Write the parser", "Write the lexer"]);
    let main = with_a_reviewer(s);
    let pre = |call: &str, agent: Option<&str>| pre_tool_use(&db, "cc-main", call, agent);

    // A subagent takes #1 with start and submits it; the main
    // conversation, #2.
    let mut a = Client::spawn_as(&db, "cc-main");
    pre("tu-1", Some("agent-a"));
    let r = a.ok_call("start", json!({}), "tu-1");
    assert!(
        r.starts_with(&format!(
            "#1 -> in_progress, claimed by session-{main}/agent-a"
        )),
        "{r}"
    );
    pre("tu-2", Some("agent-a"));
    a.ok_call("set_status", submission(1), "tu-2");
    pre("tu-3", None);
    a.ok_call("start", json!({"id": 2}), "tu-3");
    pre("tu-4", None);
    a.ok_call("set_status", submission(2), "tu-4");
    a.close();

    let mut b = Client::spawn_as(&db, "cc-r");
    let r = b.ok("start", json!({"id": 1, "review": true}));
    assert!(
        r.contains(
            "it goes back in progress to the main conversation that submitted it while that one \
             is open and the work waits on no other item; otherwise, a subagent's work included, \
             it is left open: in the to-do list, except where a worktree's focus has none of its \
             topics (todo and start without an id there leave it out; the reply says which), or \
             out of it while any task, bug or debt, neither done nor discarded, blocks it or is \
             under it)"
        ),
        "{r}"
    );
    let r = b.ok(
        "set_status",
        json!({"id": 1, "status": "in_progress", "reason": "no test for empty input"}),
    );
    assert_eq!(
        went(&r),
        format!(
            "#1 returned from review -> open: in the to-do list (a subagent submitted it, \
             session-{main}/agent-a)"
        )
    );
    let r = give_back(&mut b, 2, "in_progress", "no docs");
    assert_eq!(
        went(&r),
        format!("#2 returned from review -> in_progress, claimed by session-{main}")
    );
    b.close();

    // The loop's next subagent takes #1 again, with what was missing.
    let r = next_subagent_takes(&db, main, 1);
    assert!(r.contains("no test for empty input"), "{r}");
}

/// #918: what the `queue` workflow asks of the subagents of one conversation,
/// through a plan with review on. The list ends at the first step, which in
/// review holds the next; `todo` says so, and another subagent than the one
/// that did it approves it, until the plan's own task is what is left. Work
/// returned with open is back in the list, the main conversation's own too
/// (with in_progress it would go back to it, out of the list), and is then
/// the main conversation's to set blocked.
#[test]
fn a_plan_goes_on_when_another_subagent_approves_each_step() {
    let (_dir, db) = common::new_db();
    let main = with_a_reviewer(common::open(&db));
    let mut a = Client::spawn_as(&db, "cc-main");
    a.ok(
        "create_plan",
        json!({"title": "The plan", "body": "Why", "steps": [{"title": "One"}, {"title": "Two"}]}),
    );
    let mut calls = 0;
    let mut by = |a: &mut Client, agent: Option<&str>, tool: &str, args: Value| {
        calls += 1;
        let call = format!("tu-{calls}");
        pre_tool_use(&db, "cc-main", &call, agent);
        let meta = json!({"claudecode/toolUseId": call});
        let params = json!({"name": tool, "arguments": args, "_meta": meta});
        let (err, text) = answered(&a.request("tools/call", params));
        (!err, text)
    };
    for (step, next, waits) in [
        (2, 3, "#1 (open children #2, #3), #3 (waits on #2)"),
        (3, 1, "#1 (open child #3)"),
    ] {
        let (_, r) = by(&mut a, Some("worker"), "start", json!({}));
        let taken = format!("#{step} -> in_progress, claimed by session-{main}/worker");
        assert!(r.starts_with(&taken), "{r}");
        by(&mut a, Some("worker"), "set_status", submission(step));

        let (_, todo) = by(&mut a, None, "todo", json!({}));
        assert!(
            todo.contains(&format!("awaiting review:\n#{step} ")),
            "{todo}"
        );
        assert!(
            todo.contains(&format!("waiting on another item: {waits}\n")),
            "{todo}"
        );
        let (ok, r) = by(&mut a, None, "start", json!({}));
        assert!(!ok && r.contains("nothing to do"), "{r}");

        let review = json!({"id": step, "review": true});
        let (ok, r) = by(&mut a, Some("worker"), "start", review.clone());
        assert!(
            !ok && r.contains("submitted for review by this conversation"),
            "{r}"
        );
        let (ok, r) = by(&mut a, Some("reviewer"), "start", review);
        assert!(ok, "{r}");
        let approved = json!({"id": step, "status": "done", "summary": "Read it"});
        let (_, r) = by(&mut a, Some("reviewer"), "set_status", approved);
        assert!(r.contains(&format!("#{step} -> done: approved")), "{r}");
        let (_, todo) = by(&mut a, None, "todo", json!({}));
        assert!(todo.contains(&format!("todo:\n#{next} ")), "{todo}");
    }

    by(&mut a, None, "start", json!({}));
    by(&mut a, None, "set_status", submission(1));
    let review = json!({"id": 1, "review": true});
    by(&mut a, Some("reviewer"), "start", review);
    let returned = json!({"id": 1, "status": "open", "reason": "no docs"});
    let (_, r) = by(&mut a, Some("reviewer"), "set_status", returned);
    assert!(r.contains("#1 returned from review -> open"), "{r}");
    let (_, todo) = by(&mut a, None, "todo", json!({}));
    assert!(todo.contains("todo:\n#1 "), "{todo}");
    let stuck = json!({"id": 1, "status": "blocked", "reason": "returned twice: no docs"});
    let (ok, r) = by(&mut a, None, "set_status", stuck);
    assert!(ok && r.contains("#1 -> blocked"), "{r}");
    a.close();
}

/// #659 over MCP: the reviewer is asked, when the review starts, for the
/// priority of what is left with what is missing; given with the return,
/// it is said in the answer (changed, or kept when it is the item's) and
/// recorded in the history right after the status. Refused by name with
/// another status or with the owner's answer, and for an item not in
/// review, each leaving the item as it was. start of returned work says
/// the priority the return left and to reassess it, changed by the review
/// or not, and the one now when it changed since, right after the return
/// by the reviewer itself included; of other work, nothing.
#[test]
fn a_return_from_review_takes_the_priority_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    for (title, priority) in [
        ("Write the parser", 1),
        ("Write the lexer", 2),
        ("Write the docs", 2),
        ("Write the tests", 2),
        ("Write the bench", 1),
    ] {
        s.create_item(nomd_core::NewItem {
            priority,
            ..nomd_core::NewItem::new(nomd_core::Kind::Task, title)
        })
        .unwrap();
    }
    let main = with_a_reviewer(s);

    submit(&db, &[1, 2, 4, 5]);

    let mut b = Client::spawn_as(&db, "cc-r");
    let e = b.refused(
        "set_status",
        json!({"id": 1, "status": "done", "summary": "read it", "priority": 3}),
    );
    assert!(
        e.contains("priority is only accepted returning work from review")
            && e.contains("not done"),
        "{e}"
    );
    let e = b.refused(
        "set_status",
        json!({"id": 1, "status": "in_progress", "choice": "a", "priority": 3}),
    );
    assert!(e.contains("not together"), "{e}");
    let e = b.refused(
        "set_status",
        json!({"id": 3, "status": "in_progress", "reason": "x", "priority": 3}),
    );
    assert!(e.contains("#3 is open, not in review"), "{e}");
    let r = b.ok("start", json!({"id": 1, "review": true}));
    assert!(
        r.contains(
            "Jev picks from that reason the priority of what is left (what was urgent is often \
             what was fixed), and priority gives yours instead (with no judge, the current one \
             stays unless you give it)"
        ),
        "{r}"
    );
    for id in [1, 3] {
        let shown = b.ok("show", json!({"id": id, "full": true}));
        assert!(
            shown.contains(if id == 1 {
                "status: review   priority: P1"
            } else {
                "status: open   priority: P2"
            }),
            "{shown}"
        );
    }
    let r = b.ok(
        "set_status",
        json!({"id": 1, "status": "in_progress", "reason": "no test for empty input", "priority": 3}),
    );
    assert_eq!(
        r,
        format!(
            "#1 returned from review -> in_progress, claimed by session-{main}\npriority P1 -> \
             P3, that of what is left"
        )
    );
    let history = b.ok("show", json!({"id": 1, "history": true, "full": true}));
    let lines: Vec<&str> = history.lines().collect();
    let status = lines
        .iter()
        .position(|l| {
            l.ends_with(
                "status: review -> in_progress  (priority of what is left: P1 -> P3, given with \
                 the return)",
            )
        })
        .unwrap_or_else(|| panic!("{history}"));
    assert!(lines[status + 1].ends_with("priority: 1 -> 3"), "{history}");
    assert!(
        history.contains("review_note: - -> no test for empty input"),
        "{history}"
    );
    b.ok("start", json!({"id": 2, "review": true}));
    let r = b.ok(
        "set_status",
        json!({"id": 2, "status": "open", "reason": "no docs", "priority": 2}),
    );
    assert_eq!(
        r,
        "#2 returned from review -> open: in the to-do list\npriority P2 kept for what is left"
    );
    // Kept, or given, then changed right after the return by the reviewer
    // itself, the same session in the same second.
    b.ok("start", json!({"id": 4, "review": true}));
    let r = b.ok(
        "set_status",
        json!({"id": 4, "status": "open", "reason": "no fuzzing", "priority": 2}),
    );
    assert!(r.ends_with("\npriority P2 kept for what is left"), "{r}");
    b.ok("update_item", json!({"id": 4, "priority": 4}));
    b.ok("start", json!({"id": 5, "review": true}));
    let r = b.ok(
        "set_status",
        json!({"id": 5, "status": "open", "reason": "no baseline", "priority": 3}),
    );
    assert!(
        r.ends_with("\npriority P1 -> P3, that of what is left"),
        "{r}"
    );
    b.ok("update_item", json!({"id": 5, "priority": 2}));
    b.close();

    let mut a = Client::spawn_as(&db, "cc-main");
    let r = a.ok("start", json!({"id": 1}));
    assert!(
        r.starts_with(&format!(
            "#1 -> in_progress, claimed by session-{main}\nreturned from review at P3, P1 before \
             the review: reassess it if what is left calls for another (update_item with \
             priority)\n\n"
        )),
        "{r}"
    );
    let r = a.ok("start", json!({"id": 2}));
    assert!(
        r.starts_with(&format!(
            "#2 -> in_progress, claimed by session-{main}\nreturned from review at P2, its \
             priority before the review: what was urgent may be what was fixed, and what is left \
             worth less. Reassess it (update_item with priority)\n\n"
        )),
        "{r}"
    );
    let r = a.ok("start", json!({"id": 3}));
    assert!(
        r.starts_with(&format!(
            "#3 -> in_progress, claimed by session-{main}\n\n#3 Write the docs\n"
        )),
        "{r}"
    );
    let r = a.ok("start", json!({"id": 4}));
    assert!(
        r.starts_with(&format!(
            "#4 -> in_progress, claimed by session-{main}\nreturned from review at P2, its \
             priority before the review, P4 now: reassess it if what is left calls for another \
             (update_item with priority)\n\n"
        )),
        "{r}"
    );
    let r = a.ok("start", json!({"id": 5}));
    assert!(
        r.starts_with(&format!(
            "#5 -> in_progress, claimed by session-{main}\nreturned from review at P3, P1 before \
             the review, P2 now: reassess it if what is left calls for another (update_item with \
             priority)\n\n"
        )),
        "{r}"
    );
    a.close();
}

/// #691 over MCP: work returned from review with no priority gets Jev's
/// pick for what is left, said in the answer and at start; Jev reads the
/// item, what was submitted, what is missing and the priority before. A
/// return refused for a secret in its reason asks Jev nothing. Jev's pick
/// of an item another write changed while it read is not taken: the
/// priority stays, and the answer says why.
#[test]
fn jev_picks_the_priority_of_work_returned_over_mcp() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(&mut s, 1, &["Write the parser", "Write the lexer"]);
    let main = with_a_reviewer(s);
    submit(&db, &[1, 2]);
    let jev = |url: &str| Client::spawn_judged(&db, Some("cc-r"), url);

    let (url, got) = serve_always(
        r#"{"answers": {"priority": {"type": "choice", "choice": "P3",
            "probabilities": {"P0": 0.01, "P1": 0.05, "P2": 0.2, "P3": 0.72, "P4": 0.02}}}}"#,
    );
    let mut b = jev(&url);
    let r = give_back(&mut b, 1, "in_progress", "no test for empty input");
    assert_eq!(
        r,
        format!(
            "#1 returned from review -> in_progress, claimed by session-{main}\npriority P1 -> \
             P3, that of what is left: Jev's pick (0.72)"
        )
    );
    let asked = got.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "{asked:?}");
    let req: Value = serde_json::from_str(&asked[0]).unwrap();
    let state = &req["state"];
    assert_eq!(state["kind"], "task");
    assert_eq!(state["title"], "Write the parser");
    assert_eq!(state["missing"], "no test for empty input");
    assert_eq!(state["priority_before"], "P1");
    assert!(
        state["submitted"]
            .as_str()
            .unwrap()
            .contains("Written (abc1234)"),
        "{state}"
    );
    assert_eq!(req["questions"]["priority"]["type"], "choice");
    // A secret in the reason: refused, and nothing sent.
    b.ok("start", json!({"id": 2, "review": true}));
    let e = b.refused(
        "set_status",
        json!({"id": 2, "status": "in_progress",
               "reason": "use ghp_0123456789abcdefghijABCDEFGHIJ012345"}),
    );
    assert!(e.contains("secret") || e.contains("token"), "{e}");
    assert_eq!(got.lock().unwrap().len(), 1);
    b.close();

    // Changed while Jev read it: the priority stays.
    let held = HeldJev::answering(
        r#"{"answers": {"priority": {"type": "choice", "choice": "P4",
            "probabilities": {"P4": 0.9}}}}"#,
    );
    let mut b = jev(&held.url);
    b.send_call(
        900,
        "set_status",
        json!({"id": 2, "status": "in_progress", "reason": "no error messages"}),
    );
    held.asked();
    common::open(&db)
        .update_item(
            2,
            nomd_core::ItemPatch {
                body: Some(Some("Hand-written, no generator.".into())),
                ..nomd_core::ItemPatch::default()
            },
        )
        .unwrap();
    held.let_go();
    let (_, text) = b.answer(900);
    assert!(
        text.ends_with(
            "\npriority P1 kept for what is left: Jev's pick was of the item as it was before \
             another write changed it; if what is left calls for another, update_item with \
             priority"
        ),
        "{text}"
    );
    b.close();

    let mut a = Client::spawn_as(&db, "cc-main");
    let r = a.ok("start", json!({"id": 1}));
    assert!(
        r.starts_with(&format!(
            "#1 -> in_progress, claimed by session-{main}\nreturned from review at P3, Jev's \
             pick for what is left (0.72), P1 before the review\n\n"
        )),
        "{r}"
    );
    a.close();
}

/// #691 over MCP, the review of 919dece. An item recorded before nomd
/// refused secrets goes to Jev with its key masked. An error from Jev that
/// echoes a key keeps the priority, and why, masked in the answer and the
/// history. A bare choice, with no probability, is Jev's failure: the
/// priority stays, never a pick with a probability made up. A return whose
/// item was returned by someone else and submitted again while Jev read it
/// (the same text, resolution and priority) is refused, nothing changed.
#[test]
fn a_return_over_mcp_sends_no_secret_and_is_of_the_submission_jev_read() {
    const KEY: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(
        &mut s,
        1,
        &[
            "Rotate the deploy key",
            "Write the parser",
            "Write the lexer",
            "Write the docs",
        ],
    );
    // Recorded before nomd refused secrets.
    s.connection()
        .execute(
            "UPDATE items SET body = ?1 WHERE id = 1",
            [format!("The old one was {KEY}")],
        )
        .unwrap();
    let main = with_a_reviewer(s);
    submit(&db, &[1, 2, 3, 4]);
    let jev = |url: &str| Client::spawn_judged(&db, Some("cc-r"), url);

    // The key in the body goes masked.
    let (url, got) = serve_always(
        r#"{"answers": {"priority": {"type": "choice", "choice": "P3",
            "probabilities": {"P3": 0.7}}}}"#,
    );
    let mut b = jev(&url);
    let r = give_back(&mut b, 1, "open", "no test for the rotation");
    assert!(
        r.ends_with("\npriority P1 -> P3, that of what is left: Jev's pick (0.70)"),
        "{r}"
    );
    let asked = got.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(!asked[0].contains("ghp_"), "{}", asked[0]);
    let req: Value = serde_json::from_str(&asked[0]).unwrap();
    assert_eq!(
        req["state"]["body"],
        "The old one was [secret: a GitHub token]"
    );
    b.close();

    // An error that echoes a key: kept, and why, masked.
    let (url, _) = serve_once(
        "500 Internal Server Error",
        format!("{{\"detail\": \"bad input:\n{KEY}\"}}"),
    );
    let mut b = jev(&url);
    let r = give_back(&mut b, 2, "open", "no error messages");
    let why = "Jev did not pick it (Jev answered 500: {\"detail\": \"bad input: [secret: a GitHub \
               token]\"})";
    assert!(
        r.ends_with(&format!(
            "\npriority P1 kept for what is left: {why}; if what is left calls for another, \
             update_item with priority"
        )),
        "{r}"
    );
    let history = b.ok("show", json!({"id": 2, "history": true, "full": true}));
    assert!(!history.contains("ghp_"), "{history}");
    assert!(
        history.contains(&format!(
            "status: review -> open  (priority of what is left: P1 kept: {why})"
        )),
        "{history}"
    );
    b.close();

    // A bare choice: kept, no probability made up.
    let (url, _) = serve_always(r#"{"answers": {"priority": {"type": "choice", "choice": "P4"}}}"#);
    let mut b = jev(&url);
    let r = give_back(&mut b, 3, "open", "no recovery");
    assert!(
        r.ends_with(
            "\npriority P1 kept for what is left: Jev did not pick it (Jev's answer has no \
             probability for \"P4\"); if what is left calls for another, update_item with priority"
        ),
        "{r}"
    );
    assert!(
        b.ok("show", json!({"id": 3, "full": true}))
            .contains("status: open   priority: P1")
    );
    b.close();

    // Returned by someone else and submitted again while Jev read it.
    let held = HeldJev::answering(
        r#"{"answers": {"priority": {"type": "choice", "choice": "P4",
            "probabilities": {"P4": 0.9}}}}"#,
    );
    let mut b = jev(&held.url);
    b.ok("start", json!({"id": 4, "review": true}));
    b.send_call(
        900,
        "set_status",
        json!({"id": 4, "status": "open", "reason": "no index"}),
    );
    held.asked();
    let mut other = common::open(&db);
    let read = other.get_item(4).unwrap();
    other
        .set_status(4, nomd_core::Status::Open, Some("no tests"))
        .unwrap();
    other.set_session(Some(main));
    other
        .start_item(4, &nomd_core::session_holder(main))
        .unwrap();
    other
        .submit_review(
            4,
            Some("Written (abc1234)"),
            Some(&nomd_core::Kept::Nothing("x".into())),
        )
        .unwrap();
    let again = other.get_item(4).unwrap();
    assert_eq!(
        (&again.body, &again.resolution, again.priority, again.status),
        (&read.body, &read.resolution, read.priority, read.status)
    );
    drop(other);
    held.let_go();
    let (err, text) = b.answer(900);
    assert!(
        err && text
            .contains("#4 left review and was submitted again after this return was checked")
            && text.contains("nothing changed"),
        "{text}"
    );
    let shown = b.ok("show", json!({"id": 4, "full": true}));
    assert!(shown.contains("status: review   priority: P1"), "{shown}");
    assert!(!shown.contains("no index"), "{shown}");
    b.close();
}

/// #691, the review of 7c6645a, over MCP: a password in JSON, in quotes
/// after a name in quotes, does not go to Jev for want of a digit; the key
/// TypeSafe was called with, echoed by its error (it has no shape the
/// detector knows), is neither in the answer nor in why the priority
/// stayed; and an error page of any size is masked only at its start, so
/// the return comes in time.
#[test]
fn a_return_over_mcp_keeps_no_quoted_password_nor_the_typesafe_key() {
    const KEY: &str = "tsk-riverstone-meadowlark-quartz-91";
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(
        &mut s,
        1,
        &["Wire the config", "Write the parser", "Write the docs"],
    );
    // Recorded before nomd read it as a secret.
    s.connection()
        .execute(
            "UPDATE items SET body = ?1 WHERE id = 1",
            [r#"The config: {"password":"riverstone"}"#],
        )
        .unwrap();
    with_a_reviewer(s);
    submit(&db, &[1, 2, 3]);
    let jev = |url: &str| {
        Client::spawn_with(
            &db,
            Some("cc-r"),
            &[
                ("NOMD_KIND_JUDGE", "jev"),
                ("NOMD_KIND_JUDGE_URL", url),
                ("TYPESAFE_API_KEY", KEY),
            ],
        )
    };

    // The password in JSON goes masked.
    let (url, got) = serve_always(
        r#"{"answers": {"priority": {"type": "choice", "choice": "P2",
            "probabilities": {"P2": 0.6}}}}"#,
    );
    let mut b = jev(&url);
    give_back(&mut b, 1, "open", "no test for the config");
    let asked = got.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(!asked[0].contains("riverstone"), "{}", asked[0]);
    let req: Value = serde_json::from_str(&asked[0]).unwrap();
    assert_eq!(
        req["state"]["body"],
        "The config: {\"password\":\"[secret: a password or token assigned to a name]\"}"
    );
    b.close();

    // An error that echoes the request's headers, the key with them.
    let url = serve(|request| {
        let auth = request
            .head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
            .unwrap();
        let body = format!("{{\"error\": \"upstream failed\", \"echo\": \"{auth}\"}}");
        ("500 Internal Server Error", body)
    });
    let mut b = jev(&url);
    let r = give_back(&mut b, 2, "open", "no error messages");
    assert!(!r.contains("riverstone"), "{r}");
    let why = "Jev did not pick it (Jev answered 500: {\"error\": \"upstream failed\", \"echo\": \
               \"authorization: Bearer [secret: the TypeSafe API key]\"})";
    assert!(
        r.to_ascii_lowercase().contains(&why.to_ascii_lowercase()),
        "{r}"
    );
    let history = b.ok("show", json!({"id": 2, "history": true, "full": true}));
    assert!(!history.contains("riverstone"), "{history}");
    assert!(
        history.contains("[secret: the TypeSafe API key]"),
        "{history}"
    );
    b.close();

    // An error page of many assignments: in time, masked, cut.
    let (url, _) = serve_once(
        "500 Internal Server Error",
        "password=hunter22 ".repeat(400_000),
    );
    let mut b = jev(&url);
    b.ok("start", json!({"id": 3, "review": true}));
    let start = std::time::Instant::now();
    let r = b.ok(
        "set_status",
        json!({"id": 3, "status": "open", "reason": "no index"}),
    );
    let took = start.elapsed();
    assert!(took < std::time::Duration::from_secs(8), "{took:?}");
    assert!(!r.contains("hunter22"), "{r}");
    assert!(
        r.contains(
            "\npriority P1 kept for what is left: Jev did not pick it (Jev answered 500: \
                    password=[secret: "
        ) && r.contains("…); if what is left calls for another, update_item with priority"),
        "{r}"
    );
    b.close();
}

/// #625 over MCP, from review: work returned that waits on other items
/// (open blockers, open work under it, both on one item, several of each)
/// says so, and that it stays out of the to-do list while any task, bug or
/// debt, neither done nor discarded, blocks it or is under it, never that
/// start takes it, a subagent's work as the main conversation's; start
/// without an id passes it by, and still does once only one of its
/// blockers is done. The list reads the links and parents now: here no
/// item both blocks it and is under it, so a blocker unlinked, or work
/// moved from under it, no longer holds it, though open (one that is
/// both, unlinked, still holds it while under it:
/// `returned_work_waits_while_the_list_sees_it_waiting`).
/// Work discarded in review says only that it is discarded, and nothing
/// takes it again.
#[test]
fn returned_work_that_waits_and_discarded_work_say_where_they_went() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(
        &mut s,
        2,
        &["Write the lexer", "Write the parser", "Write the docs"],
    );
    let main = with_a_reviewer(s);

    // A subagent submits #1 and #3; the main conversation, #2.
    submit_by(
        &db,
        &[(1, Some("agent-a")), (2, None), (3, Some("agent-a"))],
    );

    // While in review, #1 gets two open blockers (#4, #6); #2, one of
    // them (#6) and two pieces of open work under it (#5, #7).
    let mut s = common::open(&db);
    let blocker = s
        .create_item(nomd_core::NewItem::new(
            nomd_core::Kind::Task,
            "Pick a grammar",
        ))
        .unwrap();
    s.link(blocker, nomd_core::LinkKind::Blocks, 1).unwrap();
    let under_2 = |s: &mut Store, title: &str| {
        let mut child = nomd_core::NewItem::new(nomd_core::Kind::Task, title);
        child.parent_id = Some(2);
        s.create_item(child).unwrap()
    };
    let child = under_2(&mut s, "Error recovery");
    let tokens = s
        .create_item(nomd_core::NewItem::new(
            nomd_core::Kind::Task,
            "List the tokens",
        ))
        .unwrap();
    s.link(tokens, nomd_core::LinkKind::Blocks, 1).unwrap();
    s.link(tokens, nomd_core::LinkKind::Blocks, 2).unwrap();
    let messages = under_2(&mut s, "Error messages");
    drop(s);

    let mut b = Client::spawn_as(&db, "cc-r");
    let returned =
        |b: &mut Client, id: i64| went(&give_back(b, id, "in_progress", "no test for empty input"));
    assert_eq!(
        returned(&mut b, 1),
        format!(
            "#1 returned from review -> open: it waits on #{blocker}, #{tokens}, so it stays out \
             of the to-do list while any task, bug or debt, neither done nor discarded, blocks it \
             or is under it"
        )
    );
    assert_eq!(
        returned(&mut b, 2),
        format!(
            "#2 returned from review -> open: it waits on #{tokens}; open work under it: \
             #{child}, #{messages}, so it stays out of the to-do list while any task, bug or \
             debt, neither done nor discarded, blocks it or is under it"
        ),
        "not back to session-{main}, though it is open"
    );
    b.ok("start", json!({"id": 3, "review": true}));
    let r = b.ok("set_status", json!({"id": 3, "status": "discarded"}));
    assert_eq!(r, "#3 -> discarded");
    b.close();

    // The loop's next subagent takes the blocker, not #1, #2 or #3.
    next_subagent_takes(&db, main, blocker);
    let mut s = common::open(&db);
    for id in [1, 2] {
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.claimed_by),
            (nomd_core::Status::Open, None),
            "#{id}"
        );
    }
    let i = s.get_item(3).unwrap();
    assert_eq!(
        (i.status, i.claimed_by),
        (nomd_core::Status::Discarded, None)
    );
    // One blocker closed is not the end of the wait; the other unlinked,
    // still open, is: the list reads the links now.
    let in_list = |s: &Store, id: i64| s.todo().unwrap().iter().any(|t| t.id == id);
    s.set_status(blocker, nomd_core::Status::Discarded, None)
        .unwrap();
    assert_eq!(
        s.waiting_reason(1).unwrap(),
        Some(format!("it waits on #{tokens}"))
    );
    assert!(!in_list(&s, 1));
    s.unlink(tokens, nomd_core::LinkKind::Blocks, 1).unwrap();
    assert_eq!(s.waiting_reason(1).unwrap(), None);
    assert!(in_list(&s, 1));
    // #2: one piece of work moved from under it, the other discarded, and
    // it still waits on the tokens, open; those discarded, nothing is left.
    s.update_item(
        child,
        nomd_core::ItemPatch {
            parent_id: Some(None),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        s.waiting_reason(2).unwrap(),
        Some(format!(
            "it waits on #{tokens}; open work under it: #{messages}"
        ))
    );
    s.set_status(messages, nomd_core::Status::Discarded, None)
        .unwrap();
    assert_eq!(
        s.waiting_reason(2).unwrap(),
        Some(format!("it waits on #{tokens}"))
    );
    assert!(!in_list(&s, 2));
    s.set_status(tokens, nomd_core::Status::Discarded, None)
        .unwrap();
    assert!(in_list(&s, 2));
}

/// #625 over MCP, from review: returned work waits while the to-do list
/// sees it waiting, as the line says (any task, bug or debt, neither done
/// nor discarded, that blocks it or is under it), not until one of the
/// ways out named. An item that both blocks it and is under it still
/// holds it once unlinked, and no longer once moved from under it too;
/// open work under it made a note no longer holds it, though open, and
/// the loop's next subagent takes it again.
#[test]
fn returned_work_waits_while_the_list_sees_it_waiting() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(&mut s, 2, &["Write the lexer"]);
    let main = with_a_reviewer(s);
    // A subagent submits #1.
    submit_by(&db, &[(1, Some("agent-a"))]);

    // While in review: #2 under #1 and blocking it, #3 under it.
    let mut b = Client::spawn_as(&db, "cc-r");
    for title in ["Pick a grammar", "Error messages"] {
        b.ok(
            "create_item",
            json!({"title": title, "kind": "task", "parent_id": 1}),
        );
    }
    b.ok("link", json!({"src": 2, "kind": "blocks", "dst": 1}));
    let r = give_back(&mut b, 1, "in_progress", "no test for empty input");
    assert_eq!(
        went(&r),
        "#1 returned from review -> open: it waits on #2; open work under it: #2, #3, so it \
         stays out of the to-do list while any task, bug or debt, neither done nor discarded, \
         blocks it or is under it"
    );
    let waits = |why: Option<&str>| {
        let s = common::open(&db);
        assert_eq!(s.waiting_reason(1).unwrap().as_deref(), why);
        let i = s.get_item(1).unwrap();
        assert_eq!((i.status, i.claimed_by), (nomd_core::Status::Open, None));
        s.todo().unwrap().iter().any(|t| t.id == 1)
    };

    // #2 unlinked is still under it: it still holds #1.
    b.ok(
        "link",
        json!({"src": 2, "kind": "blocks", "dst": 1, "remove": true}),
    );
    assert!(!waits(Some("open work under it: #2, #3")));
    // Moved from under it too, #2 no longer holds it, though open.
    b.ok("update_item", json!({"id": 2, "clear_parent": true}));
    assert!(!waits(Some("open work under it: #3")));
    // #3 made a note, open and still under it: not work that pends.
    b.ok("update_item", json!({"id": 3, "kind": "note"}));
    assert!(waits(None));
    b.close();

    // The loop's next subagent takes #1 again, with what was missing.
    let r = next_subagent_takes(&db, main, 1);
    assert!(r.contains("no test for empty input"), "{r}");
}

/// #625 over MCP, from review: the main conversation's work returned with
/// open goes to the to-do list, said so, while that conversation is open
/// and the work waits on nothing (returned with in_progress then, it goes
/// back to it); returned after its session is over, to the list as well,
/// with why. Neither says that start takes it.
#[test]
fn work_returned_to_a_conversation_that_is_over_or_with_open_is_in_the_to_do_list() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(
        &mut s,
        2,
        &["Write the lexer", "Write the parser", "Write the docs"],
    );
    let main = with_a_reviewer(s);

    // The main conversation submits #1, #2 and #3.
    submit_by(&db, &[(1, None), (2, None), (3, None)]);

    // Its session open, nothing to wait on: #2 returned with open goes to
    // the list, #3 returned with in_progress back to it.
    let mut b = Client::spawn_as(&db, "cc-r");
    let r = give_back(&mut b, 2, "open", "no docs");
    assert_eq!(
        went(&r),
        "#2 returned from review -> open: in the to-do list",
        "not back to session-{main}, though it is open"
    );
    let r = give_back(&mut b, 3, "in_progress", "no examples");
    assert_eq!(
        went(&r),
        format!("#3 returned from review -> in_progress, claimed by session-{main}")
    );
    b.close();
    let mut s = common::open(&db);
    assert_eq!(s.waiting_reason(2).unwrap(), None);
    let i = s.get_item(2).unwrap();
    assert_eq!((i.status, i.claimed_by), (nomd_core::Status::Open, None));
    let todo: Vec<i64> = s.todo().unwrap().iter().map(|t| t.id).collect();
    assert_eq!(todo, [2]);

    // Then its session ends, and #1 is returned.
    s.set_session(Some(main));
    s.end_session(None).unwrap();
    drop(s);
    let mut b = Client::spawn_as(&db, "cc-r");
    let r = give_back(&mut b, 1, "in_progress", "no test for empty input");
    assert_eq!(
        went(&r),
        "#1 returned from review -> open: in the to-do list (the conversation that submitted \
         it is over)",
        "not back to session-{main}, which is over"
    );
    b.close();

    let s = common::open(&db);
    let todo: Vec<i64> = s.todo().unwrap().iter().map(|t| t.id).collect();
    assert_eq!(todo, [1, 2]);
    for id in [1, 2] {
        let i = s.get_item(id).unwrap();
        assert_eq!((i.status, i.claimed_by), (nomd_core::Status::Open, None));
    }
}

/// #625 over MCP, from review: work returned to the to-do list says so with
/// the focus of each worktree that has none of its topics, this one first,
/// then the others by their root, since todo and start without an id there
/// leave it out; work that waits says it too, and that they leave it out even
/// once the wait ends, while todo with all topics lists it in the to-do list
/// only then; with a topic of every focus, only that it is in the list. Here
/// todo leaves out the work outside this worktree's focus, todo with all
/// topics lists it, and the loop's next subagent takes the first of the list
/// within the focus, not the oldest of it.
#[test]
fn work_returned_out_of_a_worktrees_focus_says_so() {
    let (dir, db) = common::new_db();
    let mut s = common::open(&db);
    for (name, description) in [
        ("parser", "Lexer, parser and syntax errors of the input"),
        ("cli", "Command line flags, exit codes and terminal output"),
    ] {
        common::topic(&mut s, name, description);
    }
    for (title, tags) in [
        ("Write the lexer", vec!["parser"]),
        ("Add --json", vec!["cli"]),
        ("Write the README", vec![]),
        ("Parse the flags", vec!["parser", "cli"]),
        ("Write the man page", vec![]),
        ("Pick the flags", vec!["cli"]),
    ] {
        let mut new = nomd_core::NewItem::new(nomd_core::Kind::Task, title);
        new.tags = tags.into_iter().map(str::to_owned).collect();
        s.create_item(new).unwrap();
    }
    let main = with_a_reviewer(s);
    // This worktree works on the cli, as `nomd focus` run here sets it;
    // another one, on the parser.
    focus_on_the_cli(dir.path(), &db);
    let other = Actor {
        worktree: Some("/repo/feature".into()),
        ..Actor::default()
    };
    Store::open(&db, other)
        .unwrap()
        .set_focus(&["parser".into()])
        .unwrap();

    // A subagent submits #1, #2, #4 and #5; the main conversation, #3.
    submit_by(
        &db,
        &[
            (1, Some("agent-a")),
            (2, Some("agent-a")),
            (3, None),
            (4, Some("agent-a")),
            (5, Some("agent-a")),
        ],
    );

    let mut b = Client::spawn_as(&db, "cc-r");
    let returned = |b: &mut Client, id: i64, status: &str| {
        went(&give_back(b, id, status, "no test for empty input"))
    };
    let subagent = format!("a subagent submitted it, session-{main}/agent-a");
    let leave = "where todo and start without an id leave it out (todo with all topics lists it)";
    assert_eq!(
        returned(&mut b, 1, "in_progress"),
        format!(
            "#1 returned from review -> open: in the to-do list ({subagent}), but outside the \
             focus of this worktree (cli), {leave}"
        )
    );
    assert_eq!(
        returned(&mut b, 2, "in_progress"),
        format!(
            "#2 returned from review -> open: in the to-do list ({subagent}), but outside the \
             focus of worktree /repo/feature (parser), {leave}"
        )
    );
    assert_eq!(
        returned(&mut b, 3, "open"),
        format!(
            "#3 returned from review -> open: in the to-do list, but outside the focus of this \
             worktree (cli) and of worktree /repo/feature (parser), {leave}"
        ),
        "not back to session-{main}, returned with open"
    );
    assert_eq!(
        returned(&mut b, 4, "in_progress"),
        format!("#4 returned from review -> open: in the to-do list ({subagent})")
    );
    // #6, open (never started), blocks #5, linked while #5 is in review:
    // #5 waits, and the focus of both worktrees leaves it out even once
    // the wait ends; todo with all topics, which only lifts the focus,
    // lists it in the to-do list only then.
    b.ok("link", json!({"src": 6, "kind": "blocks", "dst": 5}));
    assert_eq!(
        returned(&mut b, 5, "in_progress"),
        "#5 returned from review -> open: it waits on #6, so it stays out of the to-do list \
         while any task, bug or debt, neither done nor discarded, blocks it or is under it, and \
         outside the focus of this worktree (cli) and of worktree /repo/feature (parser), where \
         todo and start without an id leave it out even once the wait ends (todo with all \
         topics lists it in the to-do list only once the wait ends)"
    );

    // Here todo leaves out #1 and #3, and says so; with all topics, it
    // lists them. #5 waits: in the line of what waits, not in the list,
    // with all topics too.
    let todo = b.ok("todo", json!({}));
    assert!(
        todo.contains("\n#2 ")
            && todo.contains("\n#4 ")
            && todo.contains("\n#6 ")
            && !todo.contains("\n#1 ")
            && !todo.contains("\n#3 ")
            && !todo.contains("\n#5 ")
            && todo.contains("outside the focus: 2 more"),
        "{todo}"
    );
    let todo = b.ok("todo", json!({"all_topics": true}));
    assert!(
        [1, 2, 3, 4, 6]
            .iter()
            .all(|id| todo.contains(&format!("\n#{id} ")))
            && !todo.contains("\n#5 ")
            && todo.contains("waiting on another item: #5 (waits on #6)"),
        "{todo}"
    );
    // Once the wait ends, the focus here still leaves #5 out; with all
    // topics, it is in the list.
    b.ok(
        "link",
        json!({"src": 6, "kind": "blocks", "dst": 5, "remove": true}),
    );
    let todo = b.ok("todo", json!({}));
    assert!(
        !todo.contains("\n#5 ")
            && !todo.contains("waiting on another item")
            && todo.contains("outside the focus: 3 more"),
        "{todo}"
    );
    let todo = b.ok("todo", json!({"all_topics": true}));
    assert!(todo.contains("\n#5 "), "{todo}");
    b.close();

    // The loop's next subagent takes #2, the first within the focus, not
    // #1, the oldest.
    next_subagent_takes(&db, main, 2);
}

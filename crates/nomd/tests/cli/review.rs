//! Work in review and work waiting on the owner (#553, #554): where returned
//! work goes (#625) and the priority of what is left (#659, #691).

use super::*;

/// Begins work on task `id`, and submits it for review.
fn submit(d: &Path, db: &Path, id: &str) {
    ok(d, db, &["start", id]);
    let to_review = ["review", "--summary", "written", "--no-notes", "x"];
    ok(d, db, &[&["status", id][..], &to_review].concat());
}

/// #553, #554 from the command line (decision #591): review turned on
/// for a kind refuses a direct done; the owner, at a terminal, approves
/// work in review; a question for the owner takes its alternatives as
/// `label: text`, `nomd todo` shows the sections before the list, and
/// `nomd answer` records the choice.
#[test]
fn review_and_the_owners_answer_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let (d, db) = (dir.path(), dir.path().join("state.db"));
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Write the parser"]); // #1
    ok(d, &db, &["add", "Pick a storage"]); // #2
    ok(d, &db, &["add", "Later"]); // #3
    let on = ok(d, &db, &["review", "on", "task"]);
    assert!(on.contains("review: required for task"), "{on}");
    let out = nomd(d, &db, &["review", "on", "note"]);
    assert!(!out.status.success());

    ok(d, &db, &["start", "1"]);
    let done = [
        "status",
        "1",
        "done",
        "--summary",
        "written",
        "--no-notes",
        "x",
    ];
    let out = nomd(d, &db, &done);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("set_status review"), "{err}");
    let r = ok(
        d,
        &db,
        &[
            "status",
            "1",
            "review",
            "--summary",
            "written",
            "--no-notes",
            "x",
        ],
    );
    assert!(r.contains("#1 -> review"), "{r}");
    assert!(ok(d, &db, &["show", "1"]).contains("Submitted for review: written"));

    ok(d, &db, &["start", "2"]);
    let r = ok(
        d,
        &db,
        &[
            "status",
            "2",
            "awaiting_owner",
            "--reason",
            "Which storage?",
            "--choice",
            "SQLite: one file",
            "--choice",
            "Postgres",
        ],
    );
    assert!(r.contains("#2 -> awaiting_owner"), "{r}");
    let todo = ok(d, &db, &["todo"]);
    let at = |w: &str| todo.find(w).unwrap_or_else(|| panic!("{w}: {todo}"));
    assert!(
        at("awaiting review:\n#1") < at("waiting on the owner:\n#2"),
        "{todo}"
    );
    assert!(at("waiting on the owner:") < at("todo:\n#3"), "{todo}");
    let asked = ok(d, &db, &["answer"]);
    assert!(
        asked.contains("Which storage?\n    a) SQLite: one file\n    b) Postgres\n"),
        "{asked}"
    );
    let r = ok(d, &db, &["answer", "2", "a", "--text", "keep it small"]);
    assert!(r.contains("#2 -> open: the owner chose a"), "{r}");
    let shown = ok(d, &db, &["show", "2"]);
    assert!(
        shown.contains(
            "terminal, no session) to: Which storage?\na) SQLite: one file\nkeep it small"
        ),
        "{shown}"
    );

    // An alternative that only defers it (#595): `--wait` marks it, and
    // picked it leaves the item blocked, out of the to-do list.
    ok(d, &db, &["start", "3"]);
    let ask = |wait: &str| {
        nomd(
            d,
            &db,
            &[
                "status",
                "3",
                "awaiting_owner",
                "--reason",
                "Now?",
                "--choice",
                "go: today",
                "--choice",
                "wait: not for now",
                "--wait",
                wait,
            ],
        )
    };
    let out = ask("c");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--wait takes the letter"), "{err}");
    assert!(ask("b").status.success());
    let asked = ok(d, &db, &["answer", "3"]);
    assert!(
        asked.contains("    b) wait: not for now [keeps it waiting]\n"),
        "{asked}"
    );
    // An answer that would be dropped is refused, not taken for a question
    // (#837): words with no item, --start with no answer, a blank one.
    for (args, says) in [
        (&["answer", "--text", "not now"][..], "<ID>"),
        (&["answer", "--start"], "--text <TEXT>"),
        (&["answer", "3", "--start"], "--text <TEXT>"),
        (&["answer", "3", "--text", " "], "the answer is empty"),
        (&["answer", "3", "", "--start"], "the answer is empty"),
    ] {
        let out = nomd(d, &db, args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains(says),
            "{args:?}: {err}"
        );
    }
    assert_eq!(ok(d, &db, &["answer", "3"]), asked);
    let r = ok(d, &db, &["answer", "3", "b", "--start"]);
    assert!(
        r.contains("#3 -> blocked: the owner chose b, to wait"),
        "{r}"
    );
    let shown = ok(d, &db, &["show", "3"]);
    assert!(shown.contains("status: blocked"), "{shown}");
    assert!(
        shown.contains("waiting on: the owner chose to wait ("),
        "{shown}"
    );
    let todo = ok(d, &db, &["todo"]);
    assert!(todo.contains("#3 "), "{todo}");
    assert!(!todo.contains("todo:\n#3 "), "{todo}");

    // It waits for the owner's go-ahead (#664): listed with how to give
    // it, which takes no pick, and released, it is back in the list.
    let asked = ok(d, &db, &["answer"]);
    assert!(
        asked.contains("#3 Later\n  the owner chose to wait (")
            && asked.contains("  release: nomd answer 3 --release [--text \"...\"]\n"),
        "{asked}"
    );
    let out = nomd(d, &db, &["answer", "3", "a"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nomd answer 3 --release"), "{err}");
    let out = nomd(d, &db, &["answer", "--release"]);
    assert!(!out.status.success());
    let r = ok(
        d,
        &db,
        &["answer", "3", "--release", "--text", "the licenses are in"],
    );
    assert!(
        r.contains("#3 -> open: released by the owner, who had told it to wait"),
        "{r}"
    );
    let shown = ok(d, &db, &["show", "3"]);
    assert!(
        shown.contains("terminal, no session) from: the owner chose to wait (")
            && shown.contains("\nthe licenses are in"),
        "{shown}"
    );
    let todo = ok(d, &db, &["todo"]);
    let list = &todo[todo.find("todo:").unwrap_or_else(|| panic!("{todo}"))..];
    assert!(list.contains("#3 "), "{todo}");
    assert!(!todo.contains("the owner chose to wait"), "{todo}");

    // The owner approves at a terminal (no session).
    let r = ok(d, &db, &["status", "1", "done", "--summary", "read it"]);
    assert!(r.contains("#1 -> done: approved"), "{r}");
    // The item and its history say where it came from (#593).
    assert!(r.contains("(terminal, no session)"), "{r}");
    let shown = ok(d, &db, &["show", "1", "--history"]);
    assert!(
        shown.contains("Reviewed by the owner (terminal, no session): read it"),
        "{shown}"
    );
    assert!(
        shown.contains("status: review -> done  (approved at the terminal, no session)"),
        "{shown}"
    );
    let shown = ok(d, &db, &["show", "2", "--history"]);
    assert!(
        shown.contains("awaiting_owner -> open  (answered at the terminal, no session)"),
        "{shown}"
    );
    let shown = ok(d, &db, &["show", "3", "--history"]);
    assert!(
        shown.contains("blocked -> open  (answered at the terminal, no session)"),
        "{shown}"
    );
    assert!(ok(d, &db, &["review", "off"]).contains("review: off"));
}

/// #903 (decision #907): a database `nomd init` creates requires review for
/// every kind of work, refusing a direct done, and `review off` lasts over
/// another init. One that was there before, with no setting, stays off.
#[test]
fn init_turns_review_on_only_in_a_database_it_creates() {
    let dir = tempfile::tempdir().unwrap();
    let (d, db) = (dir.path(), dir.path().join("state.db"));
    let init = ok(d, &db, &["init"]);
    assert!(init.contains("review before done: on"), "{init}");
    let review = ok(d, &db, &["review"]);
    assert!(review.contains("required for task, bug, debt"), "{review}");
    let done = ["done", "--summary", "written", "--no-notes", "x"];
    for (id, kind) in [("1", "task"), ("2", "bug"), ("3", "debt")] {
        ok(d, &db, &["add", &format!("Some {kind}"), "-k", kind]);
        ok(d, &db, &["start", id]);
        let out = nomd(d, &db, &[&["status", id][..], &done].concat());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{kind} done with no review");
        assert!(err.contains("set_status review"), "{err}");
    }
    ok(d, &db, &["review", "off"]);
    let again = ok(d, &db, &["init"]);
    assert!(!again.contains("review before done"), "{again}");
    assert!(ok(d, &db, &["review"]).contains("review: off"));

    let old = d.join("old.db");
    drop(nomd_core::Store::open(&old, nomd_core::Actor::default()).unwrap());
    let init = ok(d, &old, &["init"]);
    assert!(init.contains("already initialized"), "{init}");
    assert!(ok(d, &old, &["review"]).contains("review: off"));
    ok(d, &old, &["add", "Old work"]);
    ok(d, &old, &["start", "1"]);
    ok(d, &old, &[&["status", "1"][..], &done].concat());
}

/// The day written in the owner's answer, in the wait it leaves and in the
/// go-ahead is the local one of who answers (#848), not UTC's: 26 hours
/// apart, two time zones are never on the same day.
#[test]
fn the_owners_answer_is_dated_with_the_local_day() {
    let dir = tempfile::tempdir().unwrap();
    let (d, db) = (dir.path(), dir.path().join("state.db"));
    ok(d, &db, &["init"]);
    let days = |id: &str, tz: &str| -> [String; 3] {
        ok(d, &db, &["add", &format!("Publish {id}")]);
        let ask = ["status", id, "awaiting_owner", "--reason", "Now?"];
        let choices = ["--choice", "go", "--choice", "later", "--wait", "b"];
        ok(d, &db, &[&ask[..], &choices].concat());
        for args in [&["answer", id, "b"][..], &["answer", id, "--release"]] {
            let out = common::command(env!("CARGO_BIN_EXE_nomd"))
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env("NOMD_DB", &db)
                .env("TZ", tz)
                .args(args)
                .current_dir(d)
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{args:?}: {err}");
        }
        let shown = ok(d, &db, &["show", id]);
        [
            "Owner's answer (",
            "the owner chose to wait (",
            "Released by the owner (",
        ]
        .map(|head| {
            let (_, rest) = shown
                .split_once(head)
                .unwrap_or_else(|| panic!("{head}: {shown}"));
            rest[..10].to_owned()
        })
    };
    // POSIX signs: `-14` is 14 hours ahead of UTC.
    let (ahead, behind) = (days("1", "AAA-14"), days("2", "BBB+12"));
    for (a, b) in ahead.iter().zip(&behind) {
        assert!(a > b, "{ahead:?} {behind:?}");
    }
}

/// #625 from the command line, from review: work returned that waits on
/// another item says so, and what keeps it out of the list, not that
/// start takes it. The list reads it now: the blocker unlinked, still
/// under it, holds it; moved from under it too, no longer; the other
/// piece of work under it made a note, though open, holds it no more,
/// and it is in the list. Returned with nothing to wait on, it is in the
/// list too; discarded in review, only that.
#[test]
fn work_leaving_review_from_the_cli_says_where_it_went() {
    let dir = tempfile::tempdir().unwrap();
    let (d, db) = (dir.path(), dir.path().join("state.db"));
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Write the lexer"]); // #1
    ok(d, &db, &["add", "Write the docs"]); // #2
    ok(d, &db, &["add", "Write the tests"]); // #3
    ok(d, &db, &["add", "Pick a grammar"]); // #4
    ok(d, &db, &["review", "on", "task"]);
    for id in ["1", "2", "3"] {
        submit(d, &db, id);
    }
    ok(d, &db, &["link", "4", "blocks", "1"]);
    ok(d, &db, &["update", "4", "--parent", "1"]);
    ok(d, &db, &["add", "Error messages", "--parent", "1"]); // #5
    let back = |id: &str| {
        ok(
            d,
            &db,
            &[
                "status",
                id,
                "in_progress",
                "--reason",
                "no test for empty input",
            ],
        )
    };
    // No judge in the tests: the priority stays, and the answer says why
    // (#691).
    let kept = |id: &str| {
        format!(
            "\npriority P2 kept for what is left: no judge picked it (turned off by \
             NOMD_KIND_JUDGE=off); if what is left calls for another, nomd update {id} --priority N"
        )
    };
    assert_eq!(
        back("1").trim_end(),
        format!(
            "#1 returned from review -> open: it waits on #4; open work under it: #4, #5, so it \
             stays out of the to-do list while any task, bug or debt, neither done nor \
             discarded, blocks it or is under it{}",
            kept("1")
        )
    );
    let todo = ok(d, &db, &["todo"]);
    assert!(
        todo.contains("todo:\n#4 ") && !todo.contains("\n#1 "),
        "{todo}"
    );
    assert!(
        todo.contains("waiting on another item: #1 (waits on #4; open children #4, #5)"),
        "{todo}"
    );
    // The list reads the links, parents and kinds now: #4 unlinked, still
    // under #1, holds it.
    ok(d, &db, &["unlink", "4", "blocks", "1"]);
    let todo = ok(d, &db, &["todo"]);
    assert!(
        todo.contains("waiting on another item: #1 (open children #4, #5)"),
        "{todo}"
    );
    // Moved from under it too, #4 holds it no more; #5 does.
    ok(d, &db, &["update", "4", "--clear-parent"]);
    let todo = ok(d, &db, &["todo"]);
    assert!(
        todo.contains("waiting on another item: #1 (open child #5)"),
        "{todo}"
    );
    // #5 made a note, open and still under #1: it holds, it does not pend.
    ok(d, &db, &["update", "5", "--kind", "note"]);
    let todo = ok(d, &db, &["todo"]);
    assert!(
        todo.contains("\n#1 ") && !todo.contains("waiting on another item"),
        "{todo}"
    );
    assert_eq!(
        ok(d, &db, &["status", "2", "discarded"]).trim_end(),
        "#2 -> discarded"
    );
    // Submitted at a terminal, no conversation to go back to.
    assert_eq!(
        back("3").trim_end(),
        format!(
            "#3 returned from review -> open: in the to-do list (submitted outside a \
             conversation){}",
            kept("3")
        )
    );
}

/// #659 from the command line: returning work from review, --priority
/// gives that of what is left, said in the answer and recorded in the
/// history right after the status, and the to-do list reads it; the
/// current one keeps it, with nothing recorded. Refused by name with
/// another status, and for an item not in review, each leaving the item
/// as it was. start of returned work says the priority the return left
/// and to reassess it, changed by the review or not, and the one now when
/// it changed since; of other work, nothing.
#[test]
fn a_return_from_review_takes_the_priority_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let (d, db) = (dir.path(), dir.path().join("state.db"));
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Write the lexer", "-p", "1"]); // #1
    ok(d, &db, &["add", "Write the parser"]); // #2
    ok(d, &db, &["add", "Write the docs"]); // #3
    ok(d, &db, &["add", "Write the tests", "-p", "1"]); // #4
    ok(d, &db, &["review", "on", "task"]);
    for id in ["1", "2", "4"] {
        submit(d, &db, id);
    }
    let refused = |args: &[&str]| {
        let out = nomd(d, &db, args);
        assert!(!out.status.success(), "nomd {args:?} should have failed");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let e = refused(&[
        "status",
        "1",
        "done",
        "--summary",
        "read it",
        "--priority",
        "3",
    ]);
    assert!(
        e.contains("--priority is only accepted returning work from review")
            && e.contains("not done"),
        "{e}"
    );
    let e = refused(&["status", "3", "in_progress", "--reason", "x", "-p", "3"]);
    assert!(e.contains("#3 is open, not in review"), "{e}");
    assert!(e.contains("nomd update 3 --priority N"), "{e}");
    refused(&["status", "1", "open", "--reason", "x", "--priority", "5"]);
    assert!(ok(d, &db, &["show", "1"]).contains("status: review   priority: P1"));
    assert!(ok(d, &db, &["show", "3"]).contains("status: open   priority: P2"));

    let r = ok(
        d,
        &db,
        &[
            "status",
            "1",
            "open",
            "--reason",
            "no test for empty input",
            "--priority",
            "3",
        ],
    );
    assert_eq!(
        r.trim_end(),
        "#1 returned from review -> open: in the to-do list\npriority P1 -> P3, that of what is \
         left"
    );
    let history = ok(d, &db, &["show", "1", "--history"]);
    let lines: Vec<&str> = history.lines().collect();
    let status = lines
        .iter()
        .position(|l| {
            l.ends_with(
                "status: review -> open  (priority of what is left: P1 -> P3, given with the \
                 return)",
            )
        })
        .unwrap_or_else(|| panic!("{history}"));
    assert!(lines[status + 1].ends_with("priority: 1 -> 3"), "{history}");
    assert!(
        history.contains("review_note: - -> no test for empty input"),
        "{history}"
    );
    let r = ok(
        d,
        &db,
        &[
            "status",
            "2",
            "open",
            "--reason",
            "no docs",
            "--priority",
            "2",
        ],
    );
    assert_eq!(
        r.trim_end(),
        "#2 returned from review -> open: in the to-do list\npriority P2 kept for what is left"
    );
    let history = ok(d, &db, &["show", "2", "--history"]);
    assert!(history.contains("  review_note: - -> no docs"), "{history}");
    assert!(
        !history
            .lines()
            .any(|l| l.starts_with("  ") && l.contains("priority:")),
        "{history}"
    );
    // The lexer, P1 before, now comes after the P2 work.
    let todo = ok(d, &db, &["todo"]);
    let at = |id: &str| {
        todo.lines()
            .position(|l| l.starts_with(&format!("#{id} ")))
            .unwrap_or_else(|| panic!("{todo}"))
    };
    assert!(at("2") < at("3") && at("3") < at("1"), "{todo}");

    let r = ok(d, &db, &["start", "1"]);
    assert!(
        r.starts_with("#1 -> in_progress, claimed by ")
            && r.contains(
                "\nreturned from review at P3, P1 before the review: reassess it if what is left \
             calls for another (nomd update 1 --priority N)\n\n#1 Write the lexer\n"
            ),
        "{r}"
    );
    let r = ok(d, &db, &["start", "2"]);
    assert!(
        r.contains(
            "\nreturned from review at P2, its priority before the review: what was urgent may \
             be what was fixed, and what is left worth less. Reassess it (nomd update 2 \
             --priority N)\n\n#2 Write the parser\n"
        ),
        "{r}"
    );
    let r = ok(d, &db, &["start", "3"]);
    assert!(!r.contains("returned from review"), "{r}");
    // Changed after the return: the one the return left, and the one now.
    ok(
        d,
        &db,
        &["status", "4", "open", "--reason", "no fuzzing", "-p", "3"],
    );
    ok(d, &db, &["update", "4", "--priority", "2"]);
    let r = ok(d, &db, &["start", "4"]);
    assert!(
        r.contains(
            "\nreturned from review at P3, P1 before the review, P2 now: reassess it if what is \
             left calls for another (nomd update 4 --priority N)\n\n#4 Write the tests\n"
        ),
        "{r}"
    );
}

/// #691 from the command line: work returned from review with no
/// --priority gets Jev's pick for what is left, said in the answer, in the
/// history with the return and at start, with no reminder to reassess it.
/// When Jev fails the return is written all the same, the priority kept
/// and why. A return the write would refuse (a secret in the reason) is
/// refused before anything goes to Jev.
#[test]
fn jev_picks_the_priority_of_work_returned_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let (d, db) = (dir.path(), dir.path().join("state.db"));
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Write the lexer", "-p", "1"]); // #1
    ok(d, &db, &["add", "Write the parser", "-p", "1"]); // #2
    ok(d, &db, &["review", "on", "task"]);
    for id in ["1", "2"] {
        submit(d, &db, id);
    }
    let with_jev = |url: &str, args: &[&str]| nomd_with_jev(d, &db, url, args);
    let said = |out: Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let (url, _) = serve_once(
        "200 OK",
        r#"{"answers": {"priority": {"type": "choice", "choice": "P3",
            "probabilities": {"P0": 0.01, "P1": 0.05, "P2": 0.2, "P3": 0.72, "P4": 0.02}}}}"#,
    );
    let r = said(with_jev(
        &url,
        &["status", "1", "open", "--reason", "no test for empty input"],
    ));
    assert_eq!(
        r.trim_end(),
        "#1 returned from review -> open: in the to-do list\npriority P1 -> P3, that of what is \
         left: Jev's pick (0.72)"
    );
    let history = ok(d, &db, &["show", "1", "--history"]);
    assert!(
        history.contains(
            "status: review -> open  (priority of what is left: P1 -> P3, Jev's pick (0.72))\n"
        ),
        "{history}"
    );
    let r = ok(d, &db, &["start", "1"]);
    assert!(
        r.contains(
            "\nreturned from review at P3, Jev's pick for what is left (0.72), P1 before the \
             review\n\n#1 Write the lexer\n"
        ) && !r.contains("reassess"),
        "{r}"
    );

    // A port nothing listens on: Jev fails, the return is written.
    let gone = listen().1;
    let r = said(with_jev(
        &gone,
        &["status", "2", "open", "--reason", "no errors"],
    ));
    assert!(
        r.starts_with(
            "#2 returned from review -> open: in the to-do list\npriority P1 kept for what is \
             left: Jev did not pick it (calling Jev: "
        ) && r
            .trim_end()
            .ends_with("); if what is left calls for another, nomd update 2 --priority N"),
        "{r}"
    );
    assert!(ok(d, &db, &["show", "2"]).contains("status: open   priority: P1"));

    // Refused before the judge: a listener that never accepts sees no
    // connection.
    ok(d, &db, &["start", "2"]);
    ok(
        d,
        &db,
        &[
            "status",
            "2",
            "review",
            "--summary",
            "errors",
            "--no-notes",
            "x",
        ],
    );
    let (listener, url) = listen();
    let out = with_jev(
        &url,
        &[
            "status",
            "2",
            "open",
            "--reason",
            "use ghp_0123456789abcdefghijABCDEFGHIJ012345",
        ],
    );
    assert!(!out.status.success());
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(e.contains("secret") || e.contains("token"), "{e}");
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().map(drop).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the judge was asked"
    );
    assert!(ok(d, &db, &["show", "2"]).contains("status: review   priority: P1"));

    // A bare choice, with no probability (the review of 919dece): Jev's
    // failure, the priority kept, never P4 with a made-up 0.00.
    let (url, _) = serve_once(
        "200 OK",
        r#"{"answers": {"priority": {"type": "choice", "choice": "P4"}}}"#,
    );
    let r = said(with_jev(
        &url,
        &["status", "2", "open", "--reason", "no recovery"],
    ));
    assert_eq!(
        r.trim_end(),
        "#2 returned from review -> open: in the to-do list\npriority P1 kept for what is left: \
         Jev did not pick it (Jev's answer has no probability for \"P4\"); if what is left calls \
         for another, nomd update 2 --priority N"
    );
    assert!(ok(d, &db, &["show", "2"]).contains("status: open   priority: P1"));
}

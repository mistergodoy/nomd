//! The commands that read and write items, topics and rules.

use super::*;

#[test]
fn basic_flow() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("nested").join("state.db");
    let d = dir.path();

    // Commands other than init refuse a missing database.
    let out = nomd(d, &db, &["ls"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("nomd init"));

    assert!(ok(d, &db, &["init"]).contains("initialized"));
    assert!(ok(d, &db, &["init"]).contains("already initialized"));
    // Done directly, with no review (#903).
    ok(d, &db, &["review", "off"]);

    assert!(
        ok(
            d,
            &db,
            &[
                "add",
                "Write the parser",
                "-p",
                "1",
                "--file",
                "src/parser.rs"
            ]
        )
        .contains("#1")
    );
    assert!(
        ok(
            d,
            &db,
            &[
                "add",
                "Parser design",
                "-k",
                "decision",
                "-b",
                "Recursive descent"
            ]
        )
        .contains("#2")
    );
    assert!(ok(d, &db, &["add", "Ship it"]).contains("#3"));
    ok(d, &db, &["link", "1", "blocks", "3"]);

    let todo = ok(d, &db, &["todo"]);
    assert!(
        todo.contains("Write the parser") && !todo.contains("Ship it"),
        "{todo}"
    );

    let out = nomd(d, &db, &["link", "3", "blocks", "1"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("cycle"));

    let out = nomd(d, &db, &["status", "1", "blocked"]);
    assert!(!out.status.success());
    ok(
        d,
        &db,
        &["status", "1", "blocked", "--reason", "waiting for grammar"],
    );
    // A piece of work closes with what was done (#225).
    let out = nomd(d, &db, &["status", "1", "done"]);
    assert!(!out.status.success());
    // And only from in_progress (#229): blocked goes through it first.
    let out = nomd(
        d,
        &db,
        &["status", "1", "done", "--summary", "grammar written"],
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("Start it first"));
    ok(d, &db, &["start", "1"]);
    // And with what it leaves to remember (#236).
    let out = nomd(
        d,
        &db,
        &["status", "1", "done", "--summary", "grammar written"],
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("--no-notes"));
    ok(
        d,
        &db,
        &[
            "status",
            "1",
            "done",
            "--summary",
            "grammar written",
            "--no-notes",
            "nothing found",
        ],
    );
    assert!(ok(d, &db, &["show", "1"]).contains("Done: grammar written"));
    assert!(ok(d, &db, &["todo"]).contains("Ship it"));

    // A limit (#166): only the next N, then how many more; positional or
    // -l, the same. P1 comes before the older P2.
    ok(d, &db, &["add", "Fix the crash", "-k", "bug", "-p", "1"]);
    ok(d, &db, &["add", "Write the docs"]);
    let todo = ok(d, &db, &["todo", "1"]);
    assert_eq!(todo.lines().count(), 2, "{todo}");
    assert!(todo.contains("Fix the crash"), "{todo}");
    assert!(todo.ends_with("... and 2 more\n"), "{todo}");
    assert_eq!(ok(d, &db, &["todo", "-l", "1"]), todo);
    let todo = ok(d, &db, &["todo", "2"]);
    assert!(
        todo.contains("Ship it") && !todo.contains("Write the docs"),
        "{todo}"
    );
    assert!(todo.ends_with("... and 1 more\n"), "{todo}");
    // As many as there are, or more, or 0: the whole list, no line.
    assert_eq!(ok(d, &db, &["todo", "3"]), ok(d, &db, &["todo"]));
    assert_eq!(ok(d, &db, &["todo", "9"]), ok(d, &db, &["todo"]));
    assert_eq!(ok(d, &db, &["todo", "0"]), ok(d, &db, &["todo"]));
    assert!(!nomd(d, &db, &["todo", "1", "-l", "2"]).status.success());

    let show = ok(d, &db, &["show", "1"]);
    assert!(show.contains("file: src/parser.rs"), "{show}");
    // The other item with its kind (#543), on both sides of the link.
    assert!(
        show.contains("  this blocks #3 task: Ship it (open)\n"),
        "{show}"
    );
    let show = ok(d, &db, &["show", "3"]);
    assert!(
        show.contains("  #1 task blocks this: Write the parser (done)\n"),
        "{show}"
    );
    let show = ok(d, &db, &["show", "1"]);
    // The history only when asked for.
    assert!(!show.contains("status: open -> blocked"), "{show}");
    assert!(show.contains("change(s), not shown"), "{show}");
    let show = ok(d, &db, &["show", "1", "--history"]);
    assert!(show.contains("status: open -> blocked"), "{show}");

    let hits = ok(d, &db, &["search", "parser"]);
    assert!(hits.contains("#1") && hits.contains("#2"), "{hits}");

    assert!(!ok(d, &db, &["ls"]).contains("Write the parser"));
    assert!(ok(d, &db, &["ls", "--all"]).contains("Write the parser"));

    let out = nomd(d, &db, &["add", "x", "-k", "epic"]);
    assert!(!out.status.success());
}

#[test]
fn due_dates_from_the_cli() {
    // #122.
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &[
            "add",
            "Weekly review",
            "--due",
            "2026-01-05",
            "--every",
            "7",
        ],
    );
    assert!(ok(d, &db, &["show", "1"]).contains("due: 2026-01-05 (every 7 days)"));
    // Long overdue: reviewed, it moves past today in steps of 7 days.
    let out = ok(d, &db, &["due", "1", "--reviewed"]);
    assert!(out.contains("reviewed, next due 20"), "{out}");
    assert!(ok(d, &db, &["due", "1", "2030-01-01", "--every", "0"]).contains("due 2030-01-01"));
    assert!(ok(d, &db, &["show", "1"]).contains("due: 2030-01-01\n"));
    assert!(ok(d, &db, &["due", "1", "--clear"]).contains("no due date"));
    let out = nomd(d, &db, &["due", "1", "--reviewed"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("not recurring"));
    let out = nomd(d, &db, &["add", "x", "--every", "7"]);
    assert!(!out.status.success(), "--every needs --due");
}

#[test]
fn an_argument_with_spaces_is_searched_as_a_phrase() {
    // #365: the shell takes the quotes off `nomd search "relevance judge"`,
    // which arrives as one argument with a space.
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Relevance judge for the context"]);
    ok(
        d,
        &db,
        &["add", "Ranking", "-b", "The judge weighs the relevance"],
    );
    let ids = |out: &str| -> Vec<String> {
        out.lines()
            .filter_map(|l| l.split_whitespace().next())
            .map(str::to_owned)
            .collect()
    };

    // Separate arguments: any of the words.
    let words = ok(d, &db, &["search", "relevance", "judge"]);
    assert_eq!(ids(&words), ["#1", "#2"], "{words}");
    // One argument with a space: the phrase, in order.
    let phrase = ok(d, &db, &["search", "relevance judge"]);
    assert_eq!(ids(&phrase), ["#1"], "{phrase}");
    // Quotes that reach the program: the query syntax, as before.
    assert_eq!(ok(d, &db, &["search", "\"relevance judge\""]), phrase);
    // Beside the phrase, a word only ranks (#287).
    assert_eq!(ok(d, &db, &["search", "relevance judge", "stale"]), phrase);
    // With a prefix, words.
    let prefix = ok(d, &db, &["search", "relev* judge"]);
    assert_eq!(ids(&prefix), ["#1", "#2"], "{prefix}");

    // No match for a phrase: how to search for any of its words.
    let none = ok(d, &db, &["search", "judge relevance"]);
    assert!(none.starts_with("(no matches)\n"), "{none}");
    assert!(
        none.contains("\"judge relevance\" was searched as a phrase"),
        "{none}"
    );
    // Words that match nothing: no hint.
    assert_eq!(ok(d, &db, &["search", "zebra", "quokka"]), "(no matches)\n");
}

/// #380: a limit of 0 answered `(no matches)` and `(no sessions with
/// context yet)`, read as nothing recorded; the search takes 1 to 100, as
/// the MCP tool. A list whose default is all (`todo`, `citations`) reads 0
/// as all.
#[test]
fn a_limit_that_would_hide_the_answer_is_refused() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Upload retries"]);
    ok(d, &db, &["add", "Upload queue", "--body", "Unlike #1."]);

    for (args, says) in [
        (vec!["search", "-l", "0", "upload"], "0 is not in 1..=100"),
        (
            vec!["search", "--limit", "101", "upload"],
            "101 is not in 1..=100",
        ),
        (vec!["stats", "-l", "0"], "give 1 or more"),
    ] {
        let out = nomd(d, &db, &args);
        assert!(!out.status.success(), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(says), "{args:?}: {err}");
    }
    let all = ok(d, &db, &["search", "upload"]);
    assert_eq!(all.lines().count(), 2, "{all}");
    assert_eq!(ok(d, &db, &["search", "-l", "100", "upload"]), all);
    assert_eq!(
        ok(d, &db, &["search", "-l", "1", "upload"]).lines().count(),
        1
    );
    assert_eq!(
        ok(d, &db, &["citations", "-l", "0"]),
        ok(d, &db, &["citations"])
    );
}

/// #167: `todo --tag` and the worktree's focus.
#[test]
fn todo_by_topic_and_the_focus() {
    let (dir, db) = new_project();
    let d = dir.path();
    // `imported` is a topic every database has.
    ok(d, &db, &["add", "From the old TODO", "--tag", "imported"]);
    ok(d, &db, &["add", "New work"]);
    let todo = ok(d, &db, &["todo", "--tag", "imported"]);
    assert!(
        todo.contains("From the old TODO") && !todo.contains("New work"),
        "{todo}"
    );
    assert!(!nomd(d, &db, &["todo", "--tag", "nope"]).status.success());

    assert_eq!(ok(d, &db, &["focus"]), "no focus: todo lists every topic\n");
    assert_eq!(ok(d, &db, &["focus", "imported"]), "focus: imported\n");
    let todo = ok(d, &db, &["todo"]);
    assert!(todo.starts_with("focus: imported\n"), "{todo}");
    assert!(!todo.contains("New work"), "{todo}");
    assert!(todo.contains("outside the focus: 1 more"), "{todo}");
    assert!(ok(d, &db, &["todo", "--all-topics"]).contains("New work"));
    ok(d, &db, &["focus", "--clear"]);
    assert!(ok(d, &db, &["todo"]).contains("New work"));
}

/// #635: `start` without an id takes from the list `todo` shows with the
/// same options: `--tag` by a topic's name or alias, past this worktree's
/// focus; an unknown word refused with the nearest topics; the focus
/// without it, `--all-topics` past it; and with `--review`, `--tag` keeps
/// the work in review of a topic.
#[test]
fn start_by_topic_and_the_focus() {
    let (dir, db) = new_project();
    let d = dir.path();
    let mut s = common::open(&db);
    common::parser_and_cli(&mut s);
    drop(s);
    ok(d, &db, &["add", "Write the README"]);
    ok(d, &db, &["add", "Add --json", "--tag", "cli"]);
    ok(d, &db, &["add", "Write the lexer", "--tag", "parser"]);
    ok(d, &db, &["add", "Parse the flags", "--tag", "parser"]);
    ok(d, &db, &["focus", "cli"]);
    let refused = |args: &[&str]| {
        let out = nomd(d, &db, args);
        assert!(!out.status.success(), "nomd {args:?} was not refused");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };

    // --tag passes over the focus, by name or alias.
    let r = ok(d, &db, &["start", "--tag", "parser"]);
    assert!(r.starts_with("#3 -> in_progress"), "{r}");
    let r = ok(d, &db, &["start", "--tag", "grammar"]);
    assert!(r.starts_with("#4 -> in_progress"), "{r}");
    let err = refused(&["start", "--tag", "parsr"]);
    assert!(
        err.contains("'parsr' is not a topic") && err.contains("Did you mean 'parser'"),
        "{err}"
    );
    let err = refused(&["start", "--tag", "parser"]);
    assert!(
        err.contains("nothing to do in the topics given (parser)"),
        "{err}"
    );
    // The filters pick from a list: an id names the item.
    refused(&["start", "1", "--tag", "cli"]);
    refused(&["start", "1", "--all-topics"]);

    // Without --tag, the focus; then past it.
    let r = ok(d, &db, &["start"]);
    assert!(r.starts_with("#2 -> in_progress"), "{r}");
    let err = refused(&["start"]);
    assert!(
        err.contains("nothing to do in this worktree's focus (cli)")
            && err.contains("outside the focus: 1 more"),
        "{err}"
    );
    let r = ok(d, &db, &["start", "--all-topics"]);
    assert!(r.starts_with("#1 -> in_progress"), "{r}");

    // Review: --tag keeps the work in review of a topic, the first in
    // review (#2) left for another one.
    ok(d, &db, &["review", "on"]);
    for id in ["2", "3"] {
        ok(
            d,
            &db,
            &[
                "status",
                id,
                "review",
                "--summary",
                "written",
                "--no-notes",
                "x",
            ],
        );
    }
    let r = ok(d, &db, &["start", "--review", "--tag", "grammar"]);
    assert!(r.starts_with("#3 in review"), "{r}");
    let err = refused(&["start", "--review", "--tag", "parser"]);
    assert!(
        err.contains("nothing to review in the topics given (parser)"),
        "{err}"
    );
    refused(&["start", "--review", "--all-topics"]);
    let r = ok(d, &db, &["start", "--review"]);
    assert!(r.starts_with("#2 in review"), "{r}");
}

#[test]
fn file_adds_and_removes_references() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Pilot", "--file", "docs/DESIGN.md"]);

    assert_eq!(
        ok(
            d,
            &db,
            &[
                "file",
                "1",
                "--add",
                "src/context.rs",
                "--remove",
                "docs/DESIGN.md"
            ]
        ),
        "updated #1\n"
    );
    let shown = ok(d, &db, &["show", "1"]);
    assert!(
        shown.contains("src/context.rs") && !shown.contains("docs/DESIGN.md"),
        "{shown}"
    );
    assert_eq!(
        ok(d, &db, &["file", "1", "--remove", "docs/DESIGN.md"]),
        "#1: nothing changed\n"
    );
    assert!(
        !nomd(d, &db, &["file", "9", "--remove", "x"])
            .status
            .success()
    );
}

/// `nomd tag` is one write (#253): a topic refused keeps the tag that
/// --remove took off before it.
#[test]
fn tag_refused_keeps_the_tag_removed_before() {
    let (dir, db) = new_project();
    let d = dir.path();
    add_net(d, &db);
    ok(d, &db, &["add", "Retry uploads", "--tag", "net"]);

    let out = nomd(d, &db, &["tag", "1", "--remove", "net", "--add", "lexer"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not a topic"), "{err}");
    let shown = ok(d, &db, &["show", "1"]);
    assert!(shown.contains("tags: net"), "{shown}");
    assert_eq!(ok(d, &db, &["tag", "1", "--remove", "net"]), "updated #1\n");
}

/// #372: `nomd topic update` adds and removes aliases, and `nomd topic
/// merge` refuses what is not two topics.
#[test]
fn topic_aliases_change_and_topics_merge() {
    let (dir, db) = new_project();
    let d = dir.path();
    let topics = || {
        nomd_core::Store::open_read_only(&db)
            .unwrap()
            .list_topics()
            .unwrap()
    };
    let aliases = |name: &str| {
        let (_, topics) = topics();
        topics.into_iter().find(|t| t.name == name).unwrap().aliases
    };
    for (name, description) in [
        ("net", "Uploads, retries, HTTP errors and timeouts"),
        ("parser", "Tokens, grammar and syntax of the source files"),
    ] {
        let seen = topics().0.to_string();
        ok(
            d,
            &db,
            &["topic", "add", name, description, "--seen", &seen],
        );
    }
    let refused = |args: &[&str], why: &str| {
        let out = nomd(d, &db, args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(why), "{args:?}: {err}");
    };

    let add = [
        "topic", "update", "net", "--alias", "wire", "--alias", "sockets",
    ];
    ok(d, &db, &add);
    assert_eq!(aliases("net"), ["sockets", "wire"]);
    let remove = ["topic", "update", "net", "--remove-alias", "wire"];
    let out = ok(d, &db, &remove);
    assert!(out.starts_with("updated topic net\n"), "{out}");
    assert_eq!(aliases("net"), ["sockets"]);
    refused(&remove, "'wire' is not an alias of 'net'");

    refused(&["topic", "merge", "net", "net"], "into a different one");
    refused(
        &["topic", "merge", "sockets", "parser"],
        "no topic 'sockets'",
    );
    assert_eq!(
        ok(d, &db, &["topic", "merge", "net", "parser"]),
        "merged net into parser (0 item(s) retagged)\n"
    );
    assert_eq!(aliases("parser"), ["net", "sockets"]);
}

/// #379: a change that asks for nothing is refused, on an item that exists
/// and on one that does not, instead of `#N: nothing changed` with code 0;
/// and a change asked of an item that does not exist says so.
#[test]
fn a_change_with_nothing_to_change_is_refused() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Pilot"]);

    for id in ["1", "999"] {
        for (args, says) in [
            (vec!["tag", id], "--add"),
            (vec!["file", id], "--add"),
            (vec!["update", id], "give what changes"),
            (vec!["due", id], "give a date"),
        ] {
            let out = nomd(d, &db, &args);
            assert!(!out.status.success(), "{args:?}");
            assert!(out.stdout.is_empty(), "{args:?}");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(err.contains(says), "{args:?}: {err}");
        }
    }
    for args in [
        vec!["tag", "999", "--add", "x"],
        vec!["file", "999", "--remove", "x"],
        vec!["update", "999", "--kind", "bug"],
        vec!["due", "999", "--clear"],
        vec!["due", "999", "--reviewed"],
    ] {
        let out = nomd(d, &db, &args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("item 999 not found"), "{args:?}: {err}");
    }
    // What is already so stays an answer, not an error.
    assert_eq!(
        ok(d, &db, &["due", "1", "--clear"]),
        "#1: nothing changed\n"
    );
}

/// Work closes with the notes taken from it, linked to it (#236).
#[test]
fn done_names_the_notes_taken_from_the_work() {
    let (dir, db) = new_project();
    let d = dir.path();
    // Done directly, with no review (#903).
    ok(d, &db, &["review", "off"]);
    ok(d, &db, &["add", "Measure the cache"]); // #1
    ok(d, &db, &["add", "Cache hits 92%", "-k", "note"]); // #2
    ok(d, &db, &["start", "1"]);
    let out = nomd(
        d,
        &db,
        &[
            "status",
            "1",
            "done",
            "--summary",
            "measured",
            "--note",
            "1",
        ],
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a note"));
    ok(
        d,
        &db,
        &[
            "status",
            "1",
            "done",
            "--summary",
            "measured",
            "--note",
            "2",
        ],
    );
    let shown = ok(d, &db, &["show", "1"]);
    assert!(shown.contains("Notes: #2"), "{shown}");
    assert!(shown.contains("#2"), "{shown}");
    let out = nomd(d, &db, &["status", "2", "open", "--note", "1"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("only accepted with done"));
}

/// #315: an option left empty is not given, and one given with a status
/// it does not go with is refused by name.
#[test]
fn status_reads_an_empty_option_as_not_given() {
    let (dir, db) = new_project();
    let d = dir.path();
    // Done directly, with no review (#903).
    ok(d, &db, &["review", "off"]);
    ok(d, &db, &["add", "Fix the parser", "-k", "bug"]); // #1
    ok(d, &db, &["start", "1"]);
    let done = [
        "status",
        "1",
        "done",
        "--summary",
        "fixed",
        "--no-notes",
        "a typo",
    ];
    let out = nomd(d, &db, &[&done[..], &["--reason", "r"]].concat());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--reason is only accepted with blocked, awaiting_owner or discarded")
            && err.contains("not done"),
        "{err}"
    );
    ok(d, &db, &[&done[..], &["--reason", ""]].concat());
    assert!(ok(d, &db, &["show", "1"]).contains("Done: fixed"));
}

/// A text that cites `#N` with no link gets the link suggested (#239).
#[test]
fn a_citation_without_a_link_is_suggested() {
    let (dir, db) = new_project();
    let d = dir.path();
    // Done directly, with no review (#903).
    ok(d, &db, &["review", "off"]);
    ok(d, &db, &["add", "Retry three times", "-k", "decision"]); // #1
    ok(d, &db, &["add", "Queue the uploads"]); // #2
    let out = ok(
        d,
        &db,
        &["add", "Upload loops", "-k", "bug", "--body", "Breaks #1."],
    );
    assert!(
        out.starts_with(
            "created #3\nnote: #3 cites #1 (decision: Retry three times) with no link between them."
        ),
        "{out}"
    );
    ok(d, &db, &["link", "3", "related", "1"]);
    ok(d, &db, &["start", "3"]);
    let out = ok(
        d,
        &db,
        &[
            "status",
            "3",
            "done",
            "--summary",
            "fixed as #1 says; the queue is #2",
            "--no-notes",
            "nothing found",
        ],
    );
    assert!(
        out.contains("note: #3 cites #2 (task: Queue the uploads) with no link"),
        "{out}"
    );
    assert!(!out.contains("#1 ("), "{out}");
}

/// The review of citations with no link already written (#240).
#[test]
fn citations_lists_what_is_cited_with_no_link() {
    let (dir, db) = new_project();
    let d = dir.path();
    assert_eq!(ok(d, &db, &["citations"]), "(every citation has a link)\n");
    ok(d, &db, &["add", "Retry three times", "-k", "decision"]); // #1
    ok(d, &db, &["add", "Queue uploads", "--body", "As #1 says."]); // #2
    ok(
        d,
        &db,
        &[
            "add",
            "Upload loops",
            "-k",
            "bug",
            "--body",
            "See #1 and #2; #9 is gone.",
        ],
    ); // #3
    let out = ok(d, &db, &["citations"]);
    assert_eq!(
        out,
        "#2 task/open: Queue uploads\n  cites #1 decision/open: Retry three times\n\
         #3 bug/open: Upload loops\n  cites #1 decision/open: Retry three times\n  \
         cites #2 task/open: Queue uploads\n\
         3 citation(s) with no link in 2 item(s). A suggestion: link the ones that bear on \
         each other (nomd link 2 related 1); a passing mention needs nothing.\n"
    );
    ok(d, &db, &["link", "2", "related", "1"]);
    let out = ok(d, &db, &["citations", "--limit", "1"]);
    assert!(out.starts_with("#3 bug/open"), "{out}");
    assert!(
        out.contains("2 citation(s) with no link in 1 item(s)"),
        "{out}"
    );
    let out = ok(d, &db, &["citations", "2"]);
    assert_eq!(out, "(every citation has a link)\n");
    // Cited both ways: once, under the first item.
    ok(
        d,
        &db,
        &["add", "Retry docs", "-k", "note", "--body", "See #5."],
    ); // #4
    ok(
        d,
        &db,
        &["add", "Retry guide", "-k", "note", "--body", "See #4."],
    ); // #5
    let out = ok(d, &db, &["citations"]);
    assert!(
        out.contains("#4 note/open: Retry docs\n  cites #5 "),
        "{out}"
    );
    assert!(!out.contains("\n#5 "), "{out}");
    assert!(
        out.contains("3 citation(s) with no link in 2 item(s)"),
        "{out}"
    );
}

/// #493: run by the agent of a Claude Code session, `nomd start` shows the
/// item as `nomd show` does: one its conversation already got comes as what
/// changed since (its own claim included), not whole a second time.
#[test]
fn start_in_a_session_brings_only_what_changed_since_a_show() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &[
            "add",
            "Fix the parser",
            "-k",
            "bug",
            "--body",
            "the body only a whole item has",
        ],
    );
    let mut s = common::open(&db);
    s.start_session(Some("cc-493")).unwrap();
    drop(s);
    // Where the session notes its databases (#449): not the user's own.
    let state = d.join("nomd-state");
    let in_session = |args: &[&str]| {
        let out = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env("CLAUDE_CODE_SESSION_ID", "cc-493")
            .env("NOMD_STATE_DIR", &state)
            .env("NOMD_DB", &db)
            .args(args)
            .current_dir(d)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "nomd {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    assert!(in_session(&["show", "1"]).contains("the body only"));
    let started = in_session(&["start", "1"]);
    assert!(
        started.starts_with("#1 -> in_progress, claimed by ")
            && started.contains("changed since you got it")
            && started.contains("status: open -> in_progress"),
        "{started}"
    );
    assert!(!started.contains("the body only"), "whole again: {started}");
    // Outside a session there is no conversation: whole.
    ok(
        d,
        &db,
        &["add", "Write the docs", "--body", "the docs body"],
    );
    assert!(ok(d, &db, &["show", "2"]).contains("the docs body"));
    assert!(ok(d, &db, &["start", "2"]).contains("the docs body"));
}

/// #836: a path that is not Unicode does not stop the command in a session,
/// whose log keeps the command line: it did its work and then panicked. The
/// file is made only where the system takes such a name (not on macOS).
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_path_that_is_not_unicode_goes_into_the_sessions_log() {
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt as _;
        // A surrogate without its pair.
        std::ffi::OsString::from_wide(&[u16::from(b'a'), 0xD800, u16::from(b'b')])
    };
    #[cfg(target_os = "linux")]
    let name = {
        use std::os::unix::ffi::OsStringExt as _;
        std::ffi::OsString::from_vec(b"a\xFFb".to_vec())
    };
    let (dir, db) = new_project();
    let d = dir.path();
    std::fs::write(d.join(&name), "the body of the file").unwrap();
    let mut s = common::open(&db);
    s.start_session(Some("cc-836")).unwrap();
    drop(s);
    let out = common::command(env!("CARGO_BIN_EXE_nomd"))
        .env("CLAUDE_CODE_SESSION_ID", "cc-836")
        .env("NOMD_STATE_DIR", d.join("nomd-state"))
        .env("NOMD_DB", &db)
        .args(["add", "Found", "-k", "note", "--body-file"])
        .arg(&name)
        .current_dir(d)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}, stderr: {stderr}", out.status);
    assert!(ok(d, &db, &["show", "1"]).contains("the body of the file"));
    let logged: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT args FROM calls", [], |r| r.get(0))
        .unwrap();
    assert_eq!(logged, "add Found -k note --body-file a\u{FFFD}b");
}

/// #376: a reader that closes the pipe before the end (`nomd export | head`,
/// a pager quit with `q`) stops the output: no panic message on stderr, and
/// exit code 0, which `set -o pipefail` does not take for a failure of
/// nomd's. The output is longer than any pipe's buffer, and the pipe is
/// closed before nomd writes, so the write fails however the two race.
#[test]
fn a_reader_that_closes_the_pipe_ends_the_output_quietly() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let body: String = (0..12_000)
        .map(|n| format!("line {n} of a long body\n"))
        .collect();
    let mut s = common::open(&db);
    s.create_item(nomd_core::NewItem {
        body: Some(body),
        ..nomd_core::NewItem::new(nomd_core::Kind::Note, "A long note")
    })
    .unwrap();
    drop(s);
    for args in [&["export"][..], &["show", "1", "--full"]] {
        let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_DB", &db)
            .args(args)
            .current_dir(d)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stderr.is_empty(),
            "nomd {args:?}: {:?}, stderr: {stderr}",
            out.status
        );
    }
}

/// #378: `nomd update` changes what the MCP tool update_item changes, in
/// one write; --append complements the body, from an argument or from a
/// file (Windows PowerShell 5.1 splits an argument with quotes).
#[test]
fn update_changes_an_item_as_update_item_does() {
    use nomd_core::{Kind, Store};
    let (dir, db) = new_project();
    let d = dir.path();
    add_net(d, &db);
    ok(
        d,
        &db,
        &["add", "Retry the upload", "--body", "Fails on 503."],
    ); // #1
    ok(d, &db, &["add", "Uploads"]); // #2
    let item = |id| Store::open_read_only(&db).unwrap().get_item(id).unwrap();

    // Complemented from a file as Windows PowerShell 5.1 writes one (a
    // byte order mark, CRLF), with quotes; what it cites gets the link
    // suggested, as a command of the CLI.
    let file = d.join("found.md");
    std::fs::write(
        &file,
        "\u{feff}Also on 502: \"Bad Gateway\".\r\nSee #2.\r\n",
    )
    .unwrap();
    let path = file.to_str().unwrap();
    let out = ok(d, &db, &["update", "1", "--append", "--body-file", path]);
    assert_eq!(
        out,
        "updated #1\nnote: #1 cites #2 (task: Uploads) with no link between them. A \
         suggestion: you decide. Link the ones it bears on: nomd link 1 related 2.\n"
    );
    assert_eq!(
        item(1).body.as_deref(),
        Some("Fails on 503.\n\nAlso on 502: \"Bad Gateway\".\nSee #2.")
    );
    ok(d, &db, &["update", "1", "--append", "-b", "Seen again."]);
    assert!(item(1).body.unwrap().ends_with("See #2.\n\nSeen again."));
    // Replaced, removed, and with no body --append gives it one.
    ok(d, &db, &["update", "1", "-b", "Only this."]);
    assert_eq!(item(1).body.as_deref(), Some("Only this."));
    ok(d, &db, &["update", "1", "--clear-body"]);
    assert_eq!(item(1).body, None);
    ok(d, &db, &["update", "1", "--append", "-b", "First."]);
    assert_eq!(item(1).body.as_deref(), Some("First."));

    // The other fields, in one write.
    let out = ok(
        d,
        &db,
        &[
            "update",
            "1",
            "-t",
            "Retry the upload on 502",
            "-k",
            "bug",
            "-p",
            "1",
            "--parent",
            "2",
            "--permanent",
            "--add-tag",
            "net",
            "--add-file",
            "src/upload.rs",
        ],
    );
    assert_eq!(out, "updated #1\n");
    let i = item(1);
    assert_eq!(
        (
            i.title.as_str(),
            i.kind,
            i.priority,
            i.parent_id,
            i.permanent
        ),
        ("Retry the upload on 502", Kind::Bug, 1, Some(2), true)
    );
    let shown = ok(d, &db, &["show", "1", "--full"]);
    assert!(
        shown.contains("tags: net") && shown.contains("src/upload.rs"),
        "{shown}"
    );
    ok(
        d,
        &db,
        &[
            "update",
            "1",
            "--clear-parent",
            "--permanent",
            "false",
            "--remove-tag",
            "net",
            "--remove-file",
            "src/upload.rs",
        ],
    );
    let i = item(1);
    assert_eq!((i.parent_id, i.permanent), (None, false));
    let shown = ok(d, &db, &["show", "1", "--full"]);
    assert!(
        !shown.contains("tags: net") && !shown.contains("src/upload.rs"),
        "{shown}"
    );
    assert_eq!(
        ok(d, &db, &["update", "1", "-p", "1"]),
        "#1: nothing changed\n"
    );
    // A tag refused leaves the fields as they were (#253).
    let out = nomd(d, &db, &["update", "1", "-p", "3", "--add-tag", "parser"]);
    assert!(!out.status.success());
    assert_eq!(item(1).priority, 1);
    // A recurring item reviewed with what the review found (#316).
    ok(
        d,
        &db,
        &["update", "2", "--due", "2026-01-05", "--every", "7"],
    );
    let out = ok(
        d,
        &db,
        &[
            "update",
            "2",
            "--reviewed",
            "--append",
            "-b",
            "Reviewed: fine.",
        ],
    );
    assert!(out.starts_with("updated #2: reviewed, next due "), "{out}");
    let i = item(2);
    assert!(i.due.as_deref() > Some("2026-01-05"), "{:?}", i.due);
    assert_eq!(i.body.as_deref(), Some("Reviewed: fine."));
    ok(d, &db, &["update", "2", "--clear-due"]);
    assert_eq!((item(2).due, item(2).every), (None, None));

    // Refused: nothing to change, an empty body (it would clear the body
    // by mistake), a file with no text or not UTF-8, --append with no text.
    let empty = d.join("empty.md");
    std::fs::write(&empty, "\r\n").unwrap();
    let latin = d.join("latin.md");
    std::fs::write(&latin, b"a\xe7\xe3o\n").unwrap();
    for (args, says) in [
        (vec!["update", "1"], "give what changes"),
        (vec!["update", "1", "-b", " "], "use --clear-body"),
        (
            vec!["update", "1", "--body-file", empty.to_str().unwrap()],
            "has no text",
        ),
        (
            vec!["update", "1", "--body-file", latin.to_str().unwrap()],
            "not UTF-8",
        ),
        (vec!["update", "1", "--append"], "--body"),
        (
            vec!["update", "1", "--clear-body", "-b", "x"],
            "cannot be used with",
        ),
    ] {
        let out = nomd(d, &db, &args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(says), "{args:?}: {err}");
    }
    assert_eq!(item(1).body.as_deref(), Some("First."));
}

/// #378: `nomd add` takes the body from a file too.
#[test]
fn add_reads_the_body_from_a_file() {
    use nomd_core::Store;
    let (dir, db) = new_project();
    let d = dir.path();
    // UTF-16 with its byte order mark: the `>` of Windows PowerShell 5.1.
    let file = d.join("found.md");
    std::fs::write(&file, common::utf16("Ação \"rápida\"\r\n")).unwrap();
    let path = file.to_str().unwrap();
    assert!(
        ok(d, &db, &["add", "Found", "-k", "note", "--body-file", path]).starts_with("created #1")
    );
    let s = Store::open_read_only(&db).unwrap();
    assert_eq!(
        s.get_item(1).unwrap().body.as_deref(),
        Some("Ação \"rápida\"")
    );
    let out = nomd(d, &db, &["add", "Both", "-b", "x", "--body-file", path]);
    assert!(!out.status.success());
}

/// #382: the one-line commands say what they did and fail with code 1,
/// nothing on stdout, when there is nothing to do it to.
#[test]
fn one_line_commands_say_what_they_did_or_fail() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    let refused = |args: &[&str], why: &str| {
        let out = nomd(d, &db, args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(err.contains(why), "{args:?}: {err}");
    };
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Retry uploads"]);
    ok(d, &db, &["add", "Ship it"]);

    // tag
    let topic = [
        "topic",
        "add",
        "net",
        "Uploads, retries and timeouts",
        "--seen",
        "1",
    ];
    assert!(ok(d, &db, &topic).starts_with("created topic net\n"));
    let tag = ["tag", "1", "--add", "net"];
    assert_eq!(ok(d, &db, &tag), "updated #1\n");
    assert!(ok(d, &db, &["show", "1"]).contains("tags: net"));
    assert_eq!(ok(d, &db, &tag), "#1: nothing changed\n");

    // topic merge
    let seen = nomd_core::Store::open_read_only(&db)
        .unwrap()
        .list_topics()
        .unwrap()
        .0
        .to_string();
    let topic = [
        "topic",
        "add",
        "parser",
        "Tokens, grammar and syntax",
        "--seen",
        &seen,
    ];
    ok(d, &db, &topic);
    assert_eq!(
        ok(d, &db, &["topic", "merge", "net", "parser"]),
        "merged net into parser (1 item(s) retagged)\n"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("tags: parser"));

    // link and unlink
    assert_eq!(ok(d, &db, &["link", "1", "blocks", "2"]), "#1 blocks #2\n");
    let unlink = ["unlink", "1", "blocks", "2"];
    assert_eq!(ok(d, &db, &unlink), "removed #1 blocks #2\n");
    assert!(!ok(d, &db, &["show", "2"]).contains("blocks"));
    refused(&unlink, "link 1 blocks 2 does not exist");

    // release
    ok(d, &db, &["start", "1"]);
    assert!(ok(d, &db, &["show", "1"]).contains("claimed by:"));
    assert_eq!(ok(d, &db, &["release", "1"]), "#1 released\n");
    assert!(!ok(d, &db, &["show", "1"]).contains("claimed by:"));
    refused(&["release", "1"], "item 1 is not claimed");

    // rule off, on and when
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    assert_eq!(ok(d, &db, &["rule", "off", "1"]), "R1 deactivated\n");
    assert_eq!(ok(d, &db, &["rule", "ls"]), "(no rules)\n");
    assert!(ok(d, &db, &["rule", "ls", "--all"]).contains("Answer in Portuguese"));
    assert_eq!(ok(d, &db, &["rule", "on", "1"]), "R1 activated\n");
    assert!(ok(d, &db, &["rule", "ls"]).contains("Answer in Portuguese"));
    refused(&["rule", "off", "9"], "rule 9");
    ok(d, &db, &["rule", "add", "Write the notes by hand"]);
    assert_eq!(
        ok(d, &db, &["rule", "when", "2", "--word", "release"]),
        "R2 comes with: \"release\"\n"
    );
    assert_eq!(
        ok(d, &db, &["rule", "when", "2"]),
        "R2: no triggers, it comes by search only\n"
    );

    // Words on an always rule never bring it: said (#604).
    let unused = "note: R1 is always injected, at the start of every session, so its words (\"x\")";
    let said = ok(d, &db, &["rule", "when", "1", "--word", "x"]);
    assert!(said.contains(unused), "{said}");
    let said = ok(d, &db, &["rule", "edit", "1", "--always", "false"]);
    assert_eq!(said, "updated R1\n");
    let said = ok(d, &db, &["rule", "edit", "1", "--always", "true"]);
    assert!(said.contains(unused), "{said}");
    let said = ok(d, &db, &["rule", "add", "B", "--always", "--when", "y"]);
    assert!(said.contains("note: R3 is always injected"), "{said}");

    // handoff --close
    ok(
        d,
        &db,
        &["handoff", "--summary", "Did the lexer", "--next", "Go on"],
    );
    assert!(ok(d, &db, &["handoff"]).contains("Did the lexer"));
    let close = ["handoff", "--close", "1"];
    assert_eq!(ok(d, &db, &close), "handoff of session 1 closed\n");
    assert_eq!(ok(d, &db, &["handoff"]), "(no pending handoff)\n");
    refused(&close, "the handoff of session 1 was already taken over");
    refused(&["handoff", "--close", "9"], "session 9 left no handoff");

    // brief
    assert!(ok(d, &db, &["brief"]).contains("(no brief yet"));
    let set = ["brief", "--set", "A parser."];
    assert_eq!(ok(d, &db, &set), "brief updated\n");
    assert_eq!(ok(d, &db, &set), "brief unchanged\n");
    assert_eq!(ok(d, &db, &["brief"]), "A parser.\n");
    // A file saved with a byte order mark (#475): the same text.
    std::fs::write(d.join("brief.md"), "\u{feff}\r\n\r\nA parser.\r\n").unwrap();
    let file = ["brief", "--file", "brief.md"];
    assert_eq!(ok(d, &db, &file), "brief unchanged\n");
    // UTF-16, as `>` writes in Windows PowerShell 5.1, is read; a file that is
    // not text, or has none, is refused and leaves what was there (#841).
    ok(d, &db, &["objective", "--set", "Parse it all."]);
    for (what, was) in [("brief", "A parser."), ("objective", "Parse it all.")] {
        let file = [what, "--file", "given.md"];
        std::fs::write(d.join("given.md"), "\u{feff}\r\n").unwrap();
        refused(&file, "given.md has no text");
        std::fs::write(d.join("given.md"), b"Vers\xe3o").unwrap();
        refused(&file, "save it as UTF-8");
        refused(&[what, "--set", " "], "has only spaces");
        assert!(ok(d, &db, &[what]).starts_with(was), "{what}");
        std::fs::write(d.join("given.md"), common::utf16("Versão nova.\r\n")).unwrap();
        assert_eq!(ok(d, &db, &file), format!("{what} updated\n"));
        assert!(ok(d, &db, &[what]).starts_with("Versão nova.\n"), "{what}");
    }
    // An objective kept with CRLF, as an older nomd recorded it, is the same
    // when its file is applied again, with the same version.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = 'objective'",
            ["Parse it all.\r\nFast."],
        )
        .unwrap();
    let version = nomd_core::objective_version("Parse it all.\nFast.");
    std::fs::write(d.join("given.md"), "Parse it all.\r\nFast.\r\n").unwrap();
    assert_eq!(
        ok(d, &db, &["objective", "--file", "given.md"]),
        "objective unchanged\n"
    );
    assert!(ok(d, &db, &["objective"]).ends_with(&format!("(version {version})\n")));
    // The help of every command that reads such a file says the encodings.
    for what in ["brief", "objective", "stats", "calibrate"] {
        let help = ok(d, &db, &[what, "--help"]);
        assert!(help.contains("UTF-16"), "{what}: {help}");
    }
    assert_eq!(ok(d, &db, &["brief", "--clear"]), "brief cleared\n");
    assert!(ok(d, &db, &["brief"]).contains("(no brief yet"));

    // reindex: what the index lost is found again.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("UPDATE items SET search_title = '' WHERE id = 2")
        .unwrap();
    assert_eq!(ok(d, &db, &["search", "ship"]), "(no matches)\n");
    assert_eq!(ok(d, &db, &["reindex"]), "search index rebuilt\n");
    assert!(ok(d, &db, &["search", "ship"]).contains("#2"));
}

/// #859: a closed item is archived out of the lists and taken back, still
/// found by its number and the search; an open one, or one archived already,
/// is refused.
#[test]
fn archive_takes_a_closed_item_out_of_the_lists() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    let refused = |args: &[&str], why: &str| {
        let out = nomd(d, &db, args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.contains(why), "{args:?}: {err}");
    };
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Retry uploads"]);
    refused(
        &["archive", "1"],
        "item 1 is open: only done or discarded items can be archived",
    );
    refused(&["archive", "1", "--undo"], "item 1 is not archived");
    ok(d, &db, &["status", "1", "discarded"]);

    let list = ["ls", "--status", "discarded"];
    assert!(ok(d, &db, &list).contains("Retry uploads"));
    assert_eq!(ok(d, &db, &["archive", "1"]), "#1 archived\n");
    assert!(!ok(d, &db, &list).contains("Retry uploads"));
    refused(&["archive", "1"], "item 1 is already archived");
    assert!(ok(d, &db, &["ls", "--all"]).contains("[archived]"));
    assert!(ok(d, &db, &["show", "1"]).contains("(archived)"));
    assert!(ok(d, &db, &["search", "uploads"]).contains("#1"));

    assert_eq!(
        ok(d, &db, &["archive", "1", "--undo"]),
        "#1 is no longer archived\n"
    );
    assert!(ok(d, &db, &list).contains("Retry uploads"));
}

/// #905: `nomd plan` records what create_plan does, from a file.
#[test]
fn a_plan_comes_from_json() {
    let (dir, db) = common::new_db();
    let d = dir.path();
    let file = d.join("plan.json");
    let write = |text: &str| std::fs::write(&file, text).unwrap();
    let args = ["plan", "--input", file.to_str().unwrap()];

    write("\u{feff}{\"title\": \"P\", \"body\": \"Why\", \"step\": []}");
    let out = nomd(d, &db, &args);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(err.contains("unknown field `step`"), "{err}");

    write(r#"{"title": "P", "body": "Why", "steps": [{"title": "One"}, {"title": "Two"}]}"#);
    assert_eq!(
        ok(d, &db, &args).trim_end(),
        "created #1, the plan, and its steps:\n#2 One\n#3 Two"
    );
    let todo = ok(d, &db, &["todo"]);
    assert!(todo.contains("One") && !todo.contains("Two"), "{todo}");
}

/// #905: the files of a plan are from the root, as its fields say and
/// create_plan reads them, also run in a folder that has one of that name.
#[test]
fn the_files_of_a_plan_are_from_the_root() {
    let (dir, db) = common::new_db();
    let d = dir.path();
    common::new_repo(d, "main");
    let sub = d.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(d.join("y.rs"), "").unwrap();
    std::fs::write(sub.join("y.rs"), "").unwrap();
    let file = d.join("plan.json");
    let plan = r#"{"title": "P", "body": "Why", "files": ["y.rs"],
        "steps": [{"title": "One", "files": ["./y.rs"]}]}"#;
    std::fs::write(&file, plan).unwrap();
    ok(&sub, &db, &["plan", "--input", file.to_str().unwrap()]);
    for id in ["1", "2"] {
        let shown = ok(d, &db, &["show", id]);
        assert!(shown.contains("file: y.rs\n"), "{shown}");
    }
}

/// #920: `nomd status discarded` says what no longer waits, for links made by
/// hand too, with the command that keeps the order.
#[test]
fn discarding_a_blocker_says_what_no_longer_waits() {
    let (dir, db) = common::new_db();
    let d = dir.path();
    for title in ["One", "Two", "Three"] {
        ok(d, &db, &["add", title]);
    }
    ok(d, &db, &["link", "1", "blocks", "2"]);
    ok(d, &db, &["link", "2", "blocks", "3"]);
    assert_eq!(
        ok(d, &db, &["status", "2", "discarded"]).trim_end(),
        "#2 -> discarded\nnote: #3 no longer waits on #1, as it did through #2. To keep that \
         order: nomd link 1 blocks 3"
    );
    assert_eq!(
        ok(d, &db, &["status", "1", "discarded"]).trim_end(),
        "#1 -> discarded"
    );
}

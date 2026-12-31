//! `nomd round` (#431) as the agents of a round run it: the candidates as
//! JSON on the standard input or in a file, a batch per reviewer, one
//! verdict per command, and the promotion, the only step that asks the
//! judge of what is already recorded.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;
#[path = "common/fake_api.rs"]
mod fake_api;

use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};

use fake_api::{serve_always, serve_recorded};

fn command(dir: &Path, db: &Path, args: &[&str], env: &[(&str, &str)]) -> std::process::Command {
    let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    cmd.env_remove("CLAUDE_CODE_SESSION_ID")
        .envs(env.iter().copied())
        .args(args)
        .current_dir(dir)
        .env("NOMD_DB", db);
    cmd
}

fn run(dir: &Path, db: &Path, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Output {
    let mut child = command(dir, db, args, env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(&mut child, stdin);
    child.wait_with_output().unwrap()
}

fn ok_with(dir: &Path, db: &Path, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> String {
    let out = run(dir, db, args, stdin, env);
    assert!(
        out.status.success(),
        "nomd {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn ok(dir: &Path, db: &Path, args: &[&str]) -> String {
    ok_with(dir, db, args, "", &[])
}

fn failed(dir: &Path, db: &Path, args: &[&str], stdin: &str) -> String {
    let out = run(dir, db, args, stdin, &[]);
    assert!(!out.status.success(), "nomd {args:?} did not fail");
    String::from_utf8(out.stderr).unwrap()
}

/// A folder with a new database in it, made by `nomd init`, and its path.
fn new_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    ok(dir.path(), &db, &["init"]);
    (dir, db)
}

/// A whole round from the command line, with a judge turned on: nothing
/// before `promote` asks it (the dry run included), and nothing of the
/// round shows where the items are read until it is promoted. The judge
/// leaves out a candidate it reads as an item already recorded; looked
/// at and not the same, it is promoted. Promoted again: nothing twice.
#[test]
fn a_round_from_the_command_line_asks_the_judge_only_at_the_promotion() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(
        d,
        &db,
        &[
            "add",
            "Lexer drops the final token on files without a newline",
            "-k",
            "bug",
        ],
    );
    ok(d, &db, &["add", "Review the parser"]);
    let (url, asked) = serve_always(
        r##"{"answers": {"same": {"type": "choice", "choice": "#1",
            "probabilities": {"#1": 0.93, "none": 0.07}}}}"##,
    );
    let jev: [(&str, &str); 3] = [
        ("NOMD_KIND_JUDGE", "jev"),
        ("NOMD_KIND_JUDGE_URL", &url),
        ("TYPESAFE_API_KEY", "test-key"),
    ];
    let ok = |args: &[&str]| ok_with(d, &db, args, "", &jev);
    let add = |args: &[&str], json: &str| ok_with(d, &db, args, json, &jev);

    assert!(ok(&["round", "open", "--for", "2"]).starts_with("opened review round 1 for #2"));
    let out = add(
        &["round", "add", "1", "--as", "finder-1"],
        r##"[
          {"title": "Lexer drops the final token without a newline at the end of a file",
           "severity": "high", "files": ["src/lexer.rs"], "cites": ["#1"],
           "evidence": "lexer.rs:40 returns before pushing qwxzylo", "scenario": "echo -n a"},
          {"title": "Qwxzylo buffer grows without bound", "kind": "debt", "lead": true,
           "severity": "low", "unit": "src/buffer.rs", "related": ["C1"]},
          {"title": "Final token lost by the lexer when the file has no newline at the end",
           "files": ["./src/lexer.rs", "src/x/../lexer.rs"]}
        ]"##,
    );
    assert!(out.starts_with("added C1, C2, C3 to round 1"), "{out}");
    // Recorded from the root, however they came (#722).
    let third = ok(&["round", "show", "C3"]);
    assert!(third.contains("files: src/lexer.rs\n"), "{third}");
    // The same finding twice: the second writer is told at once.
    assert!(out.contains("C3 is close in words to"), "{out}");
    // A secret is refused at the entry, never echoed, and nothing added.
    let err = failed(
        d,
        &db,
        &["round", "add", "1"],
        r#"{"title": "Token in the config", "evidence": "token = ghp_1234567890abcdefghijklmnopqrstuvwxyzAB"}"#,
    );
    assert!(
        err.contains("the evidence looks like it holds a secret"),
        "{err}"
    );
    assert!(!err.contains("ghp_"), "{err}");
    let err = failed(
        d,
        &db,
        &["round", "add", "1"],
        r#"{"title": "x", "sevrity": "high"}"#,
    );
    assert!(err.contains("unknown field `sevrity`"), "{err}");

    let made = ok(&["round", "batch", "1", "--size", "2"]);
    assert!(made.contains("made 2 batch(es)"), "{made}");
    let next = ok(&["round", "next", "1", "--as", "checker-1"]);
    assert!(
        next.starts_with("B1 for checker-1: src/buffer.rs"),
        "{next}"
    );
    assert!(
        next.contains("C2 low debt lead: Qwxzylo buffer grows"),
        "{next}"
    );
    let next = ok(&["round", "next", "1", "--as", "checker-2"]);
    assert!(
        next.starts_with("B2 for checker-2: src/lexer.rs, 2 of 2"),
        "{next}"
    );
    let shown = ok(&["round", "show", "C1"]);
    assert!(shown.contains("cites: #1"), "{shown}");
    assert!(shown.contains("Evidence:\nlexer.rs:40"), "{shown}");
    let close = ok(&["round", "similar", "C3"]);
    assert!(close.starts_with("C1 high bug: Lexer drops"), "{close}");
    // 0 would hide C1 and answer that nothing is close (#839).
    let err = failed(d, &db, &["round", "similar", "C3", "--limit", "0"], "");
    assert!(err.contains("give 1 or more"), "{err}");
    assert_eq!(ok(&["round", "similar", "C3", "--limit", "1"]), close);
    ok(&[
        "round",
        "verdict",
        "C1",
        "confirmed",
        "--note",
        "reproduced",
        "--as",
        "checker-2",
    ]);
    ok(&[
        "round",
        "verdict",
        "C3",
        "duplicate",
        "--of",
        "C1",
        "--as",
        "checker-2",
    ]);
    ok(&["round", "verdict", "2", "confirmed", "--as", "checker-1"]);
    let pending = ok(&["round", "ls", "1", "--verdict", "pending"]);
    assert_eq!(pending, "(no candidate)\n");
    let status = ok(&["round", "status", "1"]);
    assert!(
        status.contains("candidates: 3 (1 lead(s)): 2 confirmed, 1 duplicate"),
        "{status}"
    );
    assert!(status.contains("confirmed to promote: 2"), "{status}");

    // Nothing of the round where the items are read.
    for args in [
        &["todo"][..],
        &["ls", "--all"],
        &["search", "qwxzylo"],
        &["export"],
        &["context"],
    ] {
        let out = ok(args);
        assert!(!out.to_lowercase().contains("qwxzylo"), "{args:?}: {out}");
    }
    let dry = ok(&["round", "promote", "1", "--dry-run"]);
    assert!(
        dry.contains("C1 -> bug P1 [no topic]: Lexer drops the final token"),
        "{dry}"
    );
    assert!(dry.contains("C2 -> debt P3"), "{dry}");
    assert!(
        dry.contains("nothing was written and no judge was asked"),
        "{dry}"
    );
    assert!(
        asked.lock().unwrap().is_empty(),
        "no request before the promotion"
    );

    let out = ok(&["round", "promote", "1"]);
    assert!(
        out.contains("C1 not promoted: Jev reads it as the same thing"),
        "{out}"
    );
    // What it is read as comes with the start of its body, if any (#778).
    assert!(
        out.contains(
            "  #1 (0.93) bug: Lexer drops the final token on files without a newline\n    (no \
             body)\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("nomd round verdict 1 duplicate --item 1"),
        "{out}"
    );
    assert!(
        out.contains("nomd round verdict 1 confirmed --not-same-as 1"),
        "{out}"
    );
    // #1 is no debt: the debt is promoted.
    assert!(out.contains("C2 -> #3 debt P3"), "{out}");
    assert!(!asked.lock().unwrap().is_empty());
    ok(&[
        "round",
        "verdict",
        "C1",
        "confirmed",
        "--not-same-as",
        "1",
        "--note",
        "reproduced",
    ]);
    let out = ok(&["round", "promote", "1"]);
    assert!(
        out.contains("C1 -> #4 bug P1 [no topic]: Lexer drops the final token without a newline at the end of a file, related to #1, #3"),
        "{out}"
    );
    assert!(
        ok(&["round", "promote", "1"]).starts_with("nothing to promote in round 1: 2 promoted")
    );
    assert!(ok(&["ls"]).contains("#4"));
    assert!(!ok(&["ls"]).contains("#5"));
    let item = ok(&["show", "4"]);
    assert!(
        item.contains("From review round 1 (#2), candidate C1"),
        "{item}"
    );
    assert!(item.contains("file: src/lexer.rs"), "{item}");
    assert!(ok(&["search", "qwxzylo"]).contains("#4"));

    let summary = ok(&["round", "summary", "1"]);
    assert!(
        summary.contains("Promoted: 2 item(s) (1 high, 1 low)."),
        "{summary}"
    );
    ok(&["round", "close", "1"]);
    let err = failed(d, &db, &["round", "next", "1", "--as", "late"], "");
    assert!(err.contains("closed"), "{err}");
    assert!(ok(&["round", "ls"]).starts_with("round 1 for #2 (closed "));
}

/// #927: the promotion links the item to what the candidate cites, and puts
/// one of a refactoring round under its task: what the judge reads as
/// bearing on it is suggested only for the others.
#[test]
fn a_promotion_suggests_no_link_it_has_just_made() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Refactor the lexer token reader"]); // #1
    for title in [
        "Lexer token reader drops the last token", // #2
        "Lexer token reader is slow",              // #3
    ] {
        ok(d, &db, &["add", title, "-k", "bug"]);
    }
    let (url, asked) = serve_always(
        r#"{"answers": {"related_1": {"noul": 0.97}, "related_2": {"noul": 0.96},
            "related_3": {"noul": 0.95}}}"#,
    );
    let jev: [(&str, &str); 3] = [
        ("NOMD_KIND_JUDGE", "jev"),
        ("NOMD_KIND_JUDGE_URL", &url),
        ("TYPESAFE_API_KEY", "test-key"),
    ];
    ok(
        d,
        &db,
        &["round", "open", "--for", "1", "--kind", "refactor"],
    );
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r##"{"title": "Lexer token reader copied twice", "cites": ["#2"]}"##,
        &[],
    );
    ok(d, &db, &["round", "verdict", "C1", "confirmed"]);
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &jev);
    let asked = asked.lock().unwrap();
    for question in ["related_1", "related_2", "related_3"] {
        assert!(asked.iter().any(|r| r.contains(question)), "{asked:?}");
    }
    assert!(out.contains("related to #2\n"), "{out}");
    assert!(out.contains("nomd link 4 related 3"), "{out}");
    assert_eq!(out.matches("Jev suggests").count(), 1, "{out}");
}

/// #668: a decision promoted from a round is checked against the project
/// objective as a new one is: with no judge, every one goes to the owner;
/// Jev reading a divergence puts it to them; Jev not answering leaves it
/// out, confirmed, for the next promote. Another kind is promoted as
/// always.
#[test]
fn a_decision_promoted_from_a_round_is_checked_against_the_objective() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Review the uploads"]);
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r#"[
          {"title": "Uploads are dropped when the disk is full", "kind": "decision"},
          {"title": "Qwxzylo retry loop never ends", "kind": "bug"},
          {"title": "Uploads skip the checksum", "kind": "decision"},
          {"title": "Uploads wait for the night", "kind": "decision"}
        ]"#,
        &[],
    );
    for c in ["C1", "C2", "C3", "C4"] {
        ok(d, &db, &["round", "verdict", c, "confirmed"]);
    }
    // Jev does not answer the objective: the decisions wait, the bug goes.
    let (url, _) = serve_always(r#"{"answers": {}}"#);
    let jev = |url: &str| -> Vec<(String, String)> {
        vec![
            ("NOMD_KIND_JUDGE".into(), "jev".into()),
            ("NOMD_KIND_JUDGE_URL".into(), url.into()),
            ("TYPESAFE_API_KEY".into(), "test-key".into()),
        ]
    };
    let env = jev(&url);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(
        out.contains(
            "C1 not promoted: the check of the decision did not run (Jev's answer has no \
             'objective'), and the project has an objective"
        ) && out
            .contains("the candidate stays confirmed, and a promote once the check runs makes it"),
        "{out}"
    );
    assert!(out.contains("C2 -> #2 bug"), "{out}");
    // Jev reads a divergence: promoted with the question to the owner.
    let (url, _) = serve_always(
        r#"{"answers": {"same": {"choice": "none", "probabilities": {"none": 0.99}},
            "objective": {"noul": 0.9}}}"#,
    );
    let env = jev(&url);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(
        out.contains("C1 -> #3 decision")
            && out.contains(
                "note: Jev reads decision #3 as diverging from the project objective (0.90): the \
                 owner settles it. Task #4 waits on them (awaiting_owner)"
            ),
        "{out}"
    );
    assert!(ok(d, &db, &["show", "4"]).contains("status: awaiting_owner"));
    assert!(
        out.contains("C3 -> #5 decision") && out.contains("C4 -> #7 decision"),
        "{out}"
    );
    // No judge: every decision goes to the owner, as an import's does.
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r#"{"title": "Uploads are kept a week", "kind": "decision"}"#,
        &[],
    );
    ok(d, &db, &["round", "verdict", "C5", "confirmed"]);
    let out = ok(d, &db, &["round", "promote", "1"]);
    assert!(
        out.contains("C5 -> #9 decision")
            && out.contains("note: decision #9 was not checked against the project objective"),
        "{out}"
    );
    let task = ok(d, &db, &["show", "10"]);
    assert!(
        task.contains(
            "was promoted from a review round with no check against the project objective"
        ) && task.contains("status: awaiting_owner"),
        "{task}"
    );
}

/// Review of 39a57ad (#668): the owner clears the objective while Jev,
/// asked about a promoted decision against it, fails to read it. The
/// decision is not promoted: what refuses it is the objective Jev was
/// given, not one read again after (cleared, it let the decision through
/// unread). The next promote, with no objective, makes it.
#[test]
fn a_decision_jev_could_not_read_is_not_promoted_when_the_objective_is_cleared_meanwhile() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Review the uploads"]);
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r#"{"title": "Uploads are dropped when the disk is full", "kind": "decision"}"#,
        &[],
    );
    ok(d, &db, &["round", "verdict", "C1", "confirmed"]);
    let cleared = db.clone();
    let (url, asked) = serve_recorded(move |_| {
        common::open(&cleared).set_objective("").unwrap();
        ("200 OK", r#"{"answers": {}}"#.into())
    });
    let env = [
        ("NOMD_KIND_JUDGE", "jev"),
        ("NOMD_KIND_JUDGE_URL", url.as_str()),
        ("TYPESAFE_API_KEY", "test-key"),
    ];
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(
        asked.lock().unwrap()[0].contains("Never lose an upload."),
        "Jev was given the objective"
    );
    assert!(
        out.contains(
            "C1 not promoted: the check of the decision did not run (Jev's answer has no \
             'objective'), and the project has an objective"
        ) && out.contains("promoted 0; 1 not"),
        "{out}"
    );
    assert!(ok(d, &db, &["objective"]).starts_with("(no objective yet"));
    let ls = ok(d, &db, &["ls", "--all"]);
    assert!(!ls.contains("Uploads are dropped"), "{ls}");
    // No objective now: Jev is not asked about one, and it is promoted.
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(out.contains("C1 -> #2 decision"), "{out}");
}

/// #617: another process records an item close in words each time Jev
/// reads a new one: `add` has it read again, and gives up after three
/// readings with nothing created; `round promote` leaves the candidate for
/// the next promote.
#[test]
fn items_recorded_at_every_reading_stop_the_creation() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    let title = "Uploads are dropped when the disk is full";
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", title, "--kind", "bug"]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        &format!(r#"{{"title": "{title}", "kind": "bug"}}"#),
        &[],
    );
    ok(d, &db, &["round", "verdict", "C1", "confirmed"]);
    let other = db.clone();
    let (url, asked) = serve_recorded(move |_| {
        common::open(&other)
            .create_item(nomd_core::NewItem::new(nomd_core::Kind::Bug, title))
            .unwrap();
        let none = r#"{"answers": {"same": {"choice": "none", "probabilities": {"none": 0.99}}}}"#;
        ("200 OK", none.into())
    });
    let env = [
        ("NOMD_KIND_JUDGE", "jev"),
        ("NOMD_KIND_JUDGE_URL", url.as_str()),
        ("TYPESAFE_API_KEY", "test-key"),
    ];
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(
        out.contains("C1 not promoted: #2 (bug: Uploads are dropped") && out.contains("; 1 not"),
        "{out}"
    );
    // Out of the candidates, which are at most five.
    ok(d, &db, &["status", "2", "discarded"]);
    asked.lock().unwrap().clear();
    let out = run(d, &db, &["add", title, "--kind", "bug"], "", &env);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("each of the 3 times Jev read it"), "{err}");
    let asked = asked.lock().unwrap();
    let same = asked.iter().filter(|r| r.contains(r#""same""#)).count();
    assert_eq!(same, 3, "{asked:?}");
    // The first two, and one per request: none of the command's.
    let s = common::open(&db);
    assert_eq!(
        s.last_item_id().unwrap(),
        2 + i64::try_from(asked.len()).unwrap()
    );
}

/// Review of abed461 (#668): the search for a candidate's look-alikes
/// fails (here the rules' index, which only a decision's search reads, is
/// gone). That candidate's check failed, not the promote: the bug is
/// promoted, and the decision waits, confirmed, while the project has an
/// objective, as one Jev could not read does. With no objective, it is
/// promoted with the note that the check did not run.
#[test]
fn a_search_that_fails_leaves_out_only_its_candidate() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Review the uploads"]);
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r#"[
          {"title": "Uploads are dropped when the disk is full", "kind": "decision"},
          {"title": "Qwxzylo retry loop never ends", "kind": "bug"}
        ]"#,
        &[],
    );
    for c in ["C1", "C2"] {
        ok(d, &db, &["round", "verdict", c, "confirmed"]);
    }
    common::open(&db)
        .connection()
        .execute_batch(
            "DROP TRIGGER rules_fts_ai; DROP TRIGGER rules_fts_au;
             DROP TABLE rules_fts;",
        )
        .unwrap();
    let (url, asked) = serve_always(
        r#"{"answers": {"same": {"choice": "none", "probabilities": {"none": 0.99}}}}"#,
    );
    let env = [
        ("NOMD_KIND_JUDGE", "jev"),
        ("NOMD_KIND_JUDGE_URL", url.as_str()),
        ("TYPESAFE_API_KEY", "test-key"),
    ];
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(
        out.contains("C1 not promoted: the check of the decision did not run (")
            && out.contains("rules_fts")
            && out.contains("and the project has an objective"),
        "{out}"
    );
    assert!(out.contains("C2 -> #2 bug"), "{out}");
    assert!(out.contains("promoted 1; 1 not"), "{out}");
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .all(|r| !r.contains("Uploads are dropped")),
        "Jev is not asked about the decision whose search failed"
    );
    // No objective: the decision goes, with the note.
    ok(d, &db, &["objective", "--clear"]);
    let out = ok_with(d, &db, &["round", "promote", "1"], "", &env);
    assert!(
        out.contains(
            "note: the check for the same item already recorded, and for what the \
                      decision diverges from or contradicts, did not run"
        ) && out.contains("C1 -> #3 decision"),
        "{out}"
    );
}

/// Two reviewers, each its own process, asking at once: never the same
/// batch.
#[test]
fn two_processes_asking_at_once_get_two_batches() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Review"]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    let list: Vec<String> = (0..6)
        .map(|n| format!(r#"{{"title": "Finding {n}"}}"#))
        .collect();
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        &format!("[{}]", list.join(",")),
        &[],
    );
    ok(
        d,
        &db,
        &["round", "batch", "1", "--size", "3", "--by", "none"],
    );
    let spawn = |name: &str| -> Child {
        command(d, &db, &["round", "next", "1", "--as", name], &[])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (a, b) = (spawn("checker-a"), spawn("checker-b"));
    let first = |c: Child| {
        let out = c.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()[..3].to_owned()
    };
    let mut got = [first(a), first(b)];
    got.sort();
    assert_eq!(got, ["B1 ".to_owned(), "B2 ".to_owned()]);
}

/// `cites` takes items and `related` candidates: the id of the other kind
/// is refused, naming the field it goes in, instead of read by its number
/// as something else (#840). A bare number is of the field's kind.
#[test]
fn an_id_of_the_other_kind_is_refused() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Review the parser"]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    let add = ["round", "add", "1"];
    ok_with(d, &db, &add, r#"{"title": "First finding"}"#, &[]);
    for (json, why) in [
        (r#""cites": ["C1"]"#, "C1 is a candidate"),
        (r#""cites": [1, " c1 "]"#, "give it in related"),
        (r##""related": ["#1"]"##, "#1 is an item"),
        (r##""related": ["C1", "#1"]"##, "give it in cites"),
        (r#""cites": ["Cx"]"#, "\"Cx\" is not an id"),
    ] {
        let err = failed(d, &db, &add, &format!(r#"{{"title": "Second", {json}}}"#));
        assert!(err.contains(why), "{json}: {err}");
    }
    let out = ok_with(
        d,
        &db,
        &add,
        r##"[{"title": "Unclosed string hangs the parser", "cites": ["#1"], "related": ["c1"]},
            {"title": "Wrong column in the report", "cites": ["1"], "related": [1]}]"##,
        &[],
    );
    // Nothing of the refused ones was added.
    assert!(out.starts_with("added C2, C3 to round 1"), "{out}");
    for c in ["C2", "C3"] {
        let shown = ok(d, &db, &["round", "show", c]);
        assert!(shown.contains("cites: #1"), "{shown}");
        assert!(shown.contains("bears on: C1"), "{shown}");
    }
}

/// #904: a refactoring round prints its script, again with `guide`; its
/// candidates are debts by default, and the ones promoted go under its task,
/// which waits for them, but for a bug, whose fix is no refactoring.
#[test]
fn a_refactoring_round_has_a_script_and_promotes_under_its_task() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Refactor the parser"]);
    let opened = ok(
        d,
        &db,
        &["round", "open", "--for", "1", "--kind", "refactor"],
    );
    let script = opened
        .strip_prefix("opened refactoring round 1 for #1\n\n")
        .unwrap_or_else(|| panic!("{opened}"));
    assert!(script.contains("nomd round add 1 --as"), "{script}");
    assert!(script.contains("become items under #1:"), "{script}");
    assert!(!script.contains(['{', '}']), "{script}");
    assert_eq!(ok(d, &db, &["round", "guide", "1"]), script);

    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r#"[{"title": "Two token readers do the same", "category": "duplication"},
            {"title": "Lexer drops the final token", "kind": "bug"}]"#,
        &[],
    );
    for c in ["C1", "C2"] {
        ok(d, &db, &["round", "verdict", c, "confirmed"]);
    }
    let dry = ok(d, &db, &["round", "promote", "1", "--dry-run"]);
    assert!(
        dry.contains("C1 -> debt P2 [no topic]: Two token readers do the same (under #1)\n"),
        "{dry}"
    );
    assert!(
        dry.contains("C2 -> bug P2 [no topic]: Lexer drops the final token\n"),
        "{dry}"
    );
    ok(d, &db, &["round", "promote", "1"]);
    let debt = ok(d, &db, &["show", "2"]);
    assert!(
        debt.contains("From refactoring round 1 (#1), candidate C1"),
        "{debt}"
    );
    let todo = ok(d, &db, &["todo"]);
    assert!(todo.contains("open child #2"), "{todo}");
    assert!(ok(d, &db, &["round", "summary", "1"]).starts_with("Refactoring round 1 for #1"));
    assert!(ok(d, &db, &["round", "ls"]).starts_with("round 1 for #1 (refactoring, open): "));
    assert!(ok(d, &db, &["round", "close", "1"]).starts_with("closed refactoring round 1:"));

    // A review round has no script.
    ok(d, &db, &["round", "open", "--for", "1"]);
    let err = failed(d, &db, &["round", "guide", "2"], "");
    assert!(err.contains("round 2 is a review round"), "{err}");
}

/// #904: what the script says of batches and of a duplicate is what the
/// commands do: small modules share a batch, one over the size is split, and
/// a duplicate names what it repeats.
#[test]
fn the_refactoring_script_says_what_its_commands_do() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Refactor the parser"]);
    let script = ok(
        d,
        &db,
        &["round", "open", "--for", "1", "--kind", "refactor"],
    );
    assert!(script.contains("small modules share one"), "{script}");
    assert!(script.contains("more than --size (default 8)"), "{script}");
    assert!(
        script.contains("nomd round verdict <C> confirmed|refuted|uncertain --note"),
        "{script}"
    );
    assert!(
        script.contains("nomd round verdict <C> duplicate --of <C>|--item <item> --note"),
        "{script}"
    );

    // Two small modules, and one of nine candidates.
    let mut found = vec![
        r#"{"title": "Reader copied", "unit": "a"}"#.to_owned(),
        r#"{"title": "Writer too long", "unit": "b"}"#.to_owned(),
    ];
    found.extend((1..=9).map(|n| format!(r#"{{"title": "Unused field {n}", "unit": "c"}}"#)));
    let json = format!("[{}]", found.join(","));
    ok_with(d, &db, &["round", "add", "1"], &json, &[]);
    let batches = ok(d, &db, &["round", "batch", "1"]);
    assert!(batches.contains("B1 a, b: 2 candidate(s)"), "{batches}");
    assert!(batches.contains("B2 c: 8 candidate(s)"), "{batches}");
    assert!(batches.contains("B3 c: 1 candidate(s)"), "{batches}");

    let duplicate = ["round", "verdict", "C2", "duplicate", "--note", "same"];
    failed(d, &db, &duplicate, "");
    ok(d, &db, &[&duplicate[..], &["--of", "C1"]].concat());
    ok(d, &db, &[&duplicate[..], &["--item", "1"]].concat());
}

/// #919: the verdicts the end of `next` gives, which every reviewer reads,
/// are ones the command takes: a duplicate names what it repeats.
#[test]
fn next_gives_a_duplicate_with_what_it_repeats() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Review the parser"]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    ok_with(
        d,
        &db,
        &["round", "add", "1"],
        r#"[{"title": "Lexer drops the final token"}, {"title": "Final token lost"}]"#,
        &[],
    );
    ok(d, &db, &["round", "batch", "1"]);
    let next = ok(d, &db, &["round", "next", "1", "--as", "r1"]);
    let last = next.lines().last().unwrap();
    assert!(
        last.contains(
            "nomd round verdict <C> confirmed|refuted|uncertain --note \"...\" --as r1, or"
        ),
        "{last}"
    );
    assert!(
        last.contains(
            "nomd round verdict <C> duplicate --of <C>|--item <item> --note \"...\" --as r1;"
        ),
        "{last}"
    );

    let duplicate = [
        "round",
        "verdict",
        "C2",
        "duplicate",
        "--note",
        "same",
        "--as",
        "r1",
    ];
    failed(d, &db, &duplicate, "");
    ok(d, &db, &[&duplicate[..], &["--of", "C1"]].concat());
    ok(d, &db, &[&duplicate[..], &["--item", "1"]].concat());
}

/// The JSON from a file in UTF-16, as Windows PowerShell 5.1 writes it
/// with `>`: read whole, accents and all.
#[test]
fn candidates_come_from_a_utf16_file() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Revisão"]);
    ok(d, &db, &["round", "open", "--for", "1"]);
    let json = r#"{"title": "Migração deixa o índice desatualizado", "severity": "critical"}"#;
    let mut raw = vec![0xFF, 0xFE];
    for unit in json.encode_utf16() {
        raw.extend(unit.to_le_bytes());
    }
    let file = d.join("found.json");
    std::fs::write(&file, raw).unwrap();
    let out = ok(
        d,
        &db,
        &["round", "add", "1", "--input", file.to_str().unwrap()],
    );
    assert!(out.starts_with("added C1"), "{out}");
    assert!(
        ok(d, &db, &["round", "ls", "1"])
            .contains("C1 critical bug: Migração deixa o índice desatualizado — to check")
    );
}

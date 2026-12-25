#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Output;
use std::sync::{Arc, Mutex};

fn nomd(dir: &Path, db: &Path, args: &[&str]) -> Output {
    common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .env("NOMD_RELEVANCE", "off")
        .args(args)
        .current_dir(dir)
        .env("NOMD_DB", db)
        .output()
        .unwrap()
}

fn ok(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = nomd(dir, db, args);
    assert!(
        out.status.success(),
        "nomd {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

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
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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

#[test]
fn markdown_files_are_inventoried_archived_and_converted() {
    // #133, end to end from the CLI.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let git = |args: &[&str]| {
        assert!(
            common::command("git")
                .args(args)
                .current_dir(d)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    // The database inside the worktree: its archive is never scanned.
    let db = d.join("state.db");
    std::fs::write(d.join("README.md"), "# Project\n").unwrap();
    std::fs::write(d.join("CLAUDE.md"), "# Rules\n\n- Answer in Portuguese.\n").unwrap();
    std::fs::write(d.join("TODO.md"), "- [ ] Ship it\n").unwrap();
    // Empty: archived as converted, nothing to read (#354).
    std::fs::write(d.join("zz-empty.md"), "\n").unwrap();
    std::fs::create_dir_all(d.join(".claude/skills/x")).unwrap();
    std::fs::write(d.join(".claude/skills/x/SKILL.md"), "a skill\n").unwrap();
    ok(d, &db, &["init"]);

    let plan = ok(d, &db, &["md", "scan"]);
    assert!(plan.contains("archive, to convert"), "{plan}");
    assert!(plan.contains("keep: Claude Code configuration"), "{plan}");
    assert!(
        plan.contains("archive, empty: nothing to convert"),
        "{plan}"
    );
    assert!(plan.contains("nothing moved yet"), "{plan}");
    assert!(d.join("CLAUDE.md").exists());

    // README too: the agent judges it by its content, not its name.
    let done = ok(d, &db, &["md", "scan", "--apply"]);
    assert!(done.contains("moved 4 file(s)"), "{done}");
    assert!(done.contains("3 to convert"), "{done}");
    assert!(!d.join("CLAUDE.md").exists() && !d.join("README.md").exists());
    assert!(d.join(".claude/skills/x/SKILL.md").exists());
    assert!(d.join("archive").is_dir());
    // Scanning again finds nothing new: the archive is skipped.
    assert!(ok(d, &db, &["md", "scan"]).contains("nothing to archive"));

    // The start tells the agent, of the files to convert only.
    let start = ok(d, &db, &["context"]);
    assert!(start.contains("3 markdown file(s) archived"), "{start}");
    assert!(!start.contains("zz-empty.md"), "{start}");
    let empty = ok(d, &db, &["md", "read", "4"]);
    assert!(empty.contains("md #4 zz-empty.md is empty"), "{empty}");

    // The skim and the category (#136): CLAUDE.md first, then by category.
    assert!(ok(d, &db, &["md", "read", "3", "--skim"]).contains("not counted as read"));
    ok(
        d,
        &db,
        &["md", "classify", "3", "todo", "--summary", "the backlog"],
    );
    let ls = ok(d, &db, &["md", "ls"]);
    assert!(
        ls.contains("1. md #1   first") && ls.contains("2. md #3   todo"),
        "{ls}"
    );
    let out = nomd(d, &db, &["md", "classify", "2", "epic", "--summary", "x"]);
    assert!(!out.status.success());

    let part = ok(d, &db, &["md", "read", "1"]);
    assert!(part.contains("md #1 CLAUDE.md, part 1 of 1"), "{part}");
    assert!(part.contains("Answer in Portuguese."), "{part}");
    ok(d, &db, &["md", "done", "1", "--note", "rule R1"]);
    let out = nomd(d, &db, &["md", "done", "3", "--note", "x"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("not read"));
    assert!(ok(d, &db, &["md", "restore", "2"]).contains("put back at README.md"));
    assert!(d.join("README.md").exists());
    ok(d, &db, &["md", "read", "3"]);
    ok(d, &db, &["md", "done", "3", "--note", "task #1"]);
    let ls = ok(d, &db, &["md", "ls"]);
    assert!(
        ls.contains("converted") && ls.contains("rule R1") && ls.contains("restored"),
        "{ls}"
    );
    assert!(!ok(d, &db, &["context"]).contains("markdown file(s) archived"));
}

/// A database one schema version behind this binary.
fn old_database(path: &Path) -> i64 {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let conn = rusqlite::Connection::open(path).unwrap();
    let old = nomd_core::db::schema_version() - 1;
    for sql in &nomd_core::db::MIGRATIONS[..old as usize] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", old).unwrap();
    old
}

fn version(path: &Path) -> i64 {
    let conn = rusqlite::Connection::open(path).unwrap();
    nomd_core::db::user_version(&conn).unwrap()
}

/// #165: the test binary is a development build. It does not migrate the
/// database it finds by itself (the installed nomd would stop opening it),
/// unless the database is given explicitly or NOMD_ALLOW_MIGRATE=1.
#[test]
fn a_development_build_does_not_migrate_the_database_it_found() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    // Outside git: the database found is .nomd/state.db.
    let db = d.join(".nomd").join("state.db");
    let old = old_database(&db);
    let found = |env: &[(&str, &str)]| {
        let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
        cmd.env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_KIND_JUDGE", "off")
            .env_remove("NOMD_DB")
            .env_remove("NOMD_ALLOW_MIGRATE")
            .env("NOMD_RELEVANCE", "off");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.arg("ls").current_dir(d).output().unwrap()
    };

    let out = found(&[]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("development build"), "{err}");
    assert!(err.contains("NOMD_ALLOW_MIGRATE=1"), "{err}");
    assert_eq!(version(&db), old, "nothing migrated");
    // Nor through init, which opens it too.
    let out = common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("NOMD_DB")
        .env_remove("NOMD_ALLOW_MIGRATE")
        .arg("init")
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(version(&db), old);

    // Allowed: migrated.
    let out = found(&[("NOMD_ALLOW_MIGRATE", "1")]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(version(&db), nomd_core::db::schema_version());

    // Given explicitly (--db or NOMD_DB): migrated, as the tests do.
    let copy = d.join("copy.db");
    old_database(&copy);
    ok(d, &copy, &["ls"]);
    assert_eq!(version(&copy), nomd_core::db::schema_version());
}

/// #167: `todo --tag` and the worktree's focus.
#[test]
fn todo_by_topic_and_the_focus() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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
    use nomd_core::topics::{NewTopic, NoJudge};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let mut s = nomd_core::Store::open(&db, nomd_core::Actor::default()).unwrap();
    for (name, description, aliases) in [
        (
            "parser",
            "Lexer, parser and syntax errors of the input",
            vec!["grammar".to_owned()],
        ),
        (
            "cli",
            "Command line flags, exit codes and terminal output",
            vec![],
        ),
    ] {
        let seen = s.list_topics().unwrap().0;
        let new = NewTopic {
            name: name.into(),
            description: description.into(),
            aliases,
            seen_version: Some(seen),
            ..Default::default()
        };
        s.create_topic(new, &NoJudge).unwrap();
    }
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

/// #194: `git init` in a project that used `.nomd/state.db`: `nomd init`
/// does not make a second database in the git directory.
#[test]
fn init_after_git_init_keeps_the_one_database() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("NOMD_DB")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_KIND_JUDGE", "off")
            .args(args)
            .current_dir(d)
            .output()
            .unwrap()
    };
    assert!(run(&["init"]).status.success());
    assert!(d.join(".nomd").join("state.db").is_file());
    assert!(run(&["add", "Before git"]).status.success());
    assert!(
        common::command("git")
            .args(["init", "-q"])
            .current_dir(d)
            .status()
            .unwrap()
            .success()
    );
    let out = run(&["init"]);
    assert!(
        !out.status.success(),
        "a second database was made: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("already has a database"), "{err}");
    assert!(!d.join(".git").join("nomd").exists());
    // Every command still finds it.
    let ls = run(&["ls"]);
    assert!(String::from_utf8_lossy(&ls.stdout).contains("Before git"));
}

/// #374: outside git, `nomd init` (with `--hooks` or not) in a subfolder
/// of a project with a database does not make a second one, which would
/// hide the project's from that folder down; `--db` still makes one for a
/// project of its own nested there.
#[test]
fn init_in_a_subfolder_outside_git_keeps_the_one_database() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let sub = d.join("src");
    std::fs::create_dir(&sub).unwrap();
    let run = |cwd: &Path, args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("NOMD_DB")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
    };
    let stdout = |out: Output| String::from_utf8(out.stdout).unwrap();
    assert!(run(d, &["init"]).status.success());
    assert!(run(d, &["add", "At the root"]).status.success());

    for args in [&["init"][..], &["init", "--hooks"]] {
        let out = run(&sub, args);
        assert!(
            !out.status.success(),
            "{args:?} made a second database: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("nomd init --hooks") && err.contains("nomd --db .nomd/state.db init"),
            "{err}"
        );
    }
    assert!(!sub.join(".nomd").exists());
    assert!(!sub.join(".claude").exists());
    // Every command there still finds the project's.
    assert!(stdout(run(&sub, &["ls"])).contains("At the root"));

    // A project of its own in the subfolder, as the refusal says.
    assert!(
        run(&sub, &["--db", ".nomd/state.db", "init"])
            .status
            .success()
    );
    assert!(sub.join(".nomd").join("state.db").is_file());
    assert!(!stdout(run(&sub, &["ls"])).contains("At the root"));
    assert!(stdout(run(&sub, &["init"])).contains("already initialized"));
    assert!(stdout(run(d, &["ls"])).contains("At the root"));
}

/// #575: outside git, in a subfolder, the project's root is the folder of
/// the `.nomd` the commands use: its hooks are the ones looked for (by the
/// rule commands, the message hook and the MCP server) and the paths of
/// files, scanned and imported markdown are from it.
#[test]
fn in_a_subfolder_outside_git_the_root_is_the_folder_of_the_database() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let sub = d.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let run = |cwd: &Path, args: &[&str], stdin: &str| {
        let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("NOMD_DB")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, stdin);
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "nomd {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    run(d, &["init"], "");
    let rule = ["rule", "add", "Tag by hand", "--when-cmd", "git tag*"];
    // Not installed anywhere: the note is right.
    let out = run(&sub, &rule, "");
    assert!(out.contains("nomd init --hooks"), "{out}");
    run(d, &["init", "--hooks"], "");
    let out = run(&sub, &rule, "");
    assert!(!out.contains("nomd init --hooks"), "{out}");
    let out = run(&sub, &["rule", "when", "1", "--cmd", "git push*"], "");
    assert!(!out.contains("nomd init --hooks"), "{out}");

    // The server's instructions: the pointer, not the whole guide.
    let hello = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"},
        },
    });
    let answer = |cwd: &Path| {
        let out = run(cwd, &["mcp"], &format!("{hello}\n"));
        let line: serde_json::Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        line["result"]["instructions"].as_str().unwrap().to_owned()
    };
    assert_eq!(answer(&sub), nomd_core::context::GUIDE_POINTER);

    // The start hook is there and did not run: the message says so.
    let message = serde_json::json!({
        "session_id": "s", "cwd": sub, "hook_event_name": "UserPromptSubmit", "prompt": "hello",
    });
    let out = run(&sub, &["hook", "prompt"], &message.to_string());
    assert!(out.contains("did not reach this conversation"), "{out}");

    // One path for one file, whichever folder the command runs in.
    std::fs::write(sub.join("TODO.md"), "- [ ] Write the parser\n").unwrap();
    for (cwd, file) in [(d, "sub/TODO.md"), (&*sub, "TODO.md")] {
        let out = run(cwd, &["import-md", file], "");
        assert!(out.starts_with("sub/TODO.md ("), "{out}");
        let out = run(cwd, &["md", "scan"], "");
        assert!(out.contains("sub/TODO.md"), "{out}");
    }
    run(&sub, &["add", "Parser", "--file", "TODO.md"], "");
    let out = run(&sub, &["search", "Parser"], "");
    let id = out.split('#').nth(1).unwrap().split(' ').next().unwrap();
    let out = run(&sub, &["show", id], "");
    assert!(out.contains("file: sub/TODO.md"), "{out}");
}

#[test]
fn file_adds_and_removes_references() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &[
            "topic",
            "add",
            "net",
            "Networking: uploads, retries, HTTP errors and timeouts.",
            "--seen",
            "1",
        ],
    );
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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

/// Serves one HTTP response with `body` on a local port.
fn serve_once(body: String) -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut req = vec![0; length];
        reader.read_exact(&mut req).unwrap();
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    url
}

#[test]
fn add_brings_the_second_opinion_on_the_kind() {
    // #231.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    let add = |url: &str, args: &[&str]| {
        let out = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    // A note that describes a defect: created as asked, with the advice.
    let url = serve_once(
        r#"{"answers": {"kind": {"type": "choice", "choice": "bug",
            "probabilities": {"bug": 0.9, "note": 0.1}}}}"#
            .into(),
    );
    let out = add(&url, &["add", "Upload fails on 503", "--kind", "note"]);
    assert!(
        out.starts_with("created #1\nnote: Jev reads #1 as a bug (0.90)"),
        "{out}"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("kind: note"));

    // A task that also sets a decision.
    let url = serve_once(
        r#"{"answers": {"kind": {"choice": "task", "probabilities": {"task": 0.8}},
            "also_decision": {"noul": 0.9}}}"#
            .into(),
    );
    let out = add(&url, &["add", "List only open items in the TODO"]);
    assert!(out.contains("as also holding a decision (0.90)"), "{out}");

    // Jev out of reach (it hangs up on every call): the item is there all
    // the same.
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/systemone", gone.local_addr().unwrap());
    std::thread::spawn(move || gone.incoming().for_each(drop));
    let out = add(&url, &["add", "Write the docs"]);
    assert!(
        out.starts_with("created #3\nnote: the second opinion on the kind did not run"),
        "{out}"
    );
    assert!(ok(d, &db, &["show", "3"]).contains("Write the docs"));
}

/// #393: a judge's endpoint on this machine is reached with a proxy in the
/// environment, which would look for it on its own.
#[test]
fn a_local_endpoint_is_called_without_the_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    ok(dir.path(), &db, &["init"]);
    let url = serve_once(
        r#"{"answers": {"kind": {"choice": "bug", "probabilities": {"bug": 0.9}}}}"#.into(),
    );
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", proxy.local_addr().unwrap());
    std::thread::spawn(move || proxy.incoming().for_each(drop));
    let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    for var in ["NO_PROXY", "no_proxy", "CLAUDE_CODE_SESSION_ID"] {
        cmd.env_remove(var);
    }
    for var in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        cmd.env(var, &at);
    }
    let out = cmd
        .env("NOMD_RELEVANCE", "off")
        .env("NOMD_KIND_JUDGE", "jev")
        .env("NOMD_KIND_JUDGE_URL", &url)
        .env("TYPESAFE_API_KEY", "test-key")
        .env("NOMD_DB", &db)
        .current_dir(dir.path())
        .args(["add", "Upload fails on 503", "--kind", "note"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("note: Jev reads #1 as a bug (0.90)"),
        "{text}"
    );
}

/// Work closes with the notes taken from it, linked to it (#236).
#[test]
fn done_names_the_notes_taken_from_the_work() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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

/// A Jev that answers every request with `body`.
fn serve_always(body: String) -> String {
    serve_recorded(body).0
}

/// [`serve_always`], with the body of every request it got, kept before
/// the answer goes.
fn serve_recorded(body: String) -> (String, Arc<Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    let got = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&got);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut req = vec![0; length];
            reader.read_exact(&mut req).unwrap();
            kept.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&req).into_owned());
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, got)
}

/// #515: `update` of a decision and `rule add` name what the new text
/// contradicts, with the CLI's calls; a judge that fails stops neither.
#[test]
fn an_edited_decision_and_a_rule_name_what_they_contradict() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    for title in [
        "Uploads retry 503 errors three times",
        "Uploads log 503 errors to the console",
    ] {
        ok(d, &db, &["add", title, "--kind", "decision"]);
    }
    let run = |url: &str, args: &[&str]| {
        let out = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_DB", &db)
            .env("NOMD_RELEVANCE", "off")
            .current_dir(d)
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", url)
            .env("TYPESAFE_API_KEY", "test-key")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let url = serve_always(
        r#"{"answers": {"conflict_1": {"noul": 0.95}, "conflict_2": {"noul": 0.1}}}"#.into(),
    );
    let text = "Uploads never retry 503 errors";
    let edit = ["update", "2", "--body", text];
    let similar = run(&url, &["similar", "2", "--body", text]);
    assert!(
        similar.contains("#1 0.95 decision: Uploads retry 503 errors three times  contradicts"),
        "{similar}"
    );
    // With no judge, what is close in words (#809).
    let close = "#1 decision: Uploads retry 503 errors three times";
    for args in [
        &["similar", "2", "--body", text][..],
        &["similar", "--rule", text][..],
    ] {
        let out = ok(d, &db, args);
        assert!(
            out.contains(close) && out.contains("(no judge: close in words only)"),
            "{out}"
        );
    }
    let out = run(&url, &edit);
    assert!(
        out.contains("note: Jev reads decision #2 as diverging from or contradicting #1 (0.95)")
            && out.contains("nomd status 1 discarded"),
        "{out}"
    );
    assert!(run(&url, &["similar", "--rule", text]).contains("#1 0.95"));
    let out = run(&url, &["rule", "add", text]);
    assert!(
        out.contains("created rule R1\nnote: Jev reads rule R1 as diverging")
            && out.contains("nomd rule edit 1"),
        "{out}"
    );
    // No answer to read: written, and said not to be checked.
    let broken = serve_always("{}".into());
    for (args, what) in [
        (
            &["update", "2", "--title", "Uploads hide 503 errors"][..],
            "decision",
        ),
        (&["rule", "add", "Uploads hide 503 errors"][..], "rule"),
    ] {
        let out = run(&broken, args);
        assert!(
            out.contains(&format!(
                "note: the check for what the {what} diverges from or contradicts did not run: "
            )),
            "{out}"
        );
    }
}

/// What is already recorded is complemented, not created again (#237).
#[test]
fn add_refuses_what_is_already_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &[
            "add",
            "Retry the upload on 503 errors",
            "--body",
            "The upload fails with 503 from the server: retry it three times.",
        ],
    );
    let url = serve_always(
        r##"{"answers": {"same": {"type": "choice", "choice": "#1",
            "probabilities": {"#1": 0.93, "none": 0.07}}}}"##
            .into(),
    );
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let again = [
        "add",
        "Retry uploads when the server answers 503",
        "--body",
        "Uploads fail with a 503 error; retry them.",
    ];
    let out = run(&again);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not created"), "{err}");
    assert!(
        err.contains(
            "#1 (0.93) task: Retry the upload on 503 errors\n  | The upload fails with 503 from \
             the server: retry it three times.\nCompare the two."
        ),
        "{err}"
    );
    assert!(err.contains("--not-same-as 1"), "{err}");
    // How to complement it, with a command the CLI has (#378).
    assert!(
        err.contains("complement it with what is new (nomd update 1 --append --body"),
        "{err}"
    );
    assert!(!err.contains("update_item"), "{err}");
    assert!(!ok(d, &db, &["ls"]).contains("Retry uploads"));
    // Looked at and not the same: created.
    let mut args = again.to_vec();
    args.extend(["--not-same-as", "1"]);
    let out = run(&args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("created #2"));
    // What the check sees, for an item already there.
    let out = run(&["similar", "2"]);
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.contains("#1 0.93 Retry the upload on 503 errors  same"),
        "{shown}"
    );
    // Without a judge, only what is close in words.
    let shown = ok(d, &db, &["similar", "2"]);
    assert!(
        shown.contains("#1 Retry the upload on 503 errors"),
        "{shown}"
    );
    assert!(shown.contains("(no judge"), "{shown}");
}

/// #668: `nomd objective` sets, shows and clears the objective; a
/// decision `nomd add` records that Jev reads as diverging from it goes to
/// the owner as a task waiting on them, and `nomd similar` shows the
/// reading.
#[test]
fn a_decision_against_the_objective_goes_to_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    assert!(ok(d, &db, &["objective"]).starts_with("(no objective yet"));
    let objective = "A local memory for coding agents, for any harness.";
    assert_eq!(
        ok(d, &db, &["objective", "--set", objective]),
        "objective updated\n"
    );
    // Shown with its version, which a reading of a decision names.
    assert_eq!(
        ok(d, &db, &["objective"]),
        format!(
            "{objective}\n(version {})\n",
            nomd_core::objective_version(objective)
        )
    );
    let url = serve_always(r#"{"answers": {"objective": {"noul": 0.88}}}"#.into());
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&[
        "add",
        "Only Claude Code is supported",
        "-k",
        "decision",
        "--body",
        "Codex and OpenCode are refused.",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.starts_with("created #1\n"), "{said}");
    assert!(
        said.contains(
            "note: Jev reads decision #1 as diverging from the project objective (0.88): the \
             owner settles it. Task #2 waits on them (awaiting_owner)"
        ) && said.contains("(nomd answer 2 <letter>)"),
        "{said}"
    );
    let task = ok(d, &db, &["show", "2"]);
    assert!(
        task.contains("status: awaiting_owner") && task.contains("Keep the decision"),
        "{task}"
    );
    // The owner keeps it: the task goes to the to-do list with the answer.
    ok(d, &db, &["answer", "2", "a"]);
    let task = ok(d, &db, &["show", "2"]);
    assert!(
        task.contains("status: open") && task.contains("Owner's answer"),
        "{task}"
    );
    let shown = String::from_utf8_lossy(&run(&["similar", "1"]).stdout).into_owned();
    assert!(
        shown.contains("the project objective 0.88  diverges: a question to the owner"),
        "{shown}"
    );
    assert_eq!(ok(d, &db, &["objective", "--clear"]), "objective cleared\n");
    assert!(ok(d, &db, &["objective"]).starts_with("(no objective yet"));
}

/// #668: while the project has an objective, a decision whose check did
/// not run is not recorded (one that diverges from it is the owner's to
/// settle); other items are, as before. With no judge at all, the agent
/// checks it: refused without its reading (`--objective`), and recorded
/// with a question to the owner when it reads a divergence.
#[test]
fn a_decision_unchecked_against_the_objective_is_not_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    // An answer without the objective's reading: the check did not run.
    let url = serve_always(r#"{"answers": {}}"#.into());
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["add", "Uploads are never retried", "-k", "decision"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "not created: the check of the decision did not run (Jev's answer has no \
             'objective'), and the project has an objective"
        ),
        "{err}"
    );
    assert_eq!(ok(d, &db, &["ls"]).trim(), "(nothing)");
    // A task is not checked against the objective: created, with the note.
    let out = run(&["add", "Retry the upload"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("created #1\n"));
    // No judge: the agent checks it (the owner's answer of 20/12/2026).
    // Without its reading, refused, with the objective to read it against.
    let out = nomd(
        d,
        &db,
        &["add", "Uploads are never retried", "-k", "decision"],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    let version = nomd_core::objective_version("Never lose an upload.");
    let again =
        format!("--objective agrees or --objective diverges, and --objective-version {version}");
    assert!(
        err.contains("not created: no judge runs here")
            && err.contains(&again)
            && err.contains(&format!(
                "The objective, version {version}:\nNever lose an upload."
            )),
        "{err}"
    );
    // A reading with no version, or of another version (the objective
    // changed since it was read): refused, with the objective as it is.
    let out = nomd(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective",
            "diverges",
        ],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("does not name the version of the objective you read") && err.contains(&again),
        "{err}"
    );
    let out = nomd(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective",
            "agrees",
            "--objective-version",
            "0badc0de",
        ],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(&format!(
            "is of its version 0badc0de, and the objective is version {version} now"
        )),
        "{err}"
    );
    // A version with no reading is not taken.
    let out = nomd(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective-version",
            &version,
        ],
    );
    assert!(!out.status.success());
    assert_eq!(ok(d, &db, &["ls", "-k", "decision"]).trim(), "(nothing)");
    // Read as diverging: recorded with the question to the owner.
    let said = ok(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
        ],
    );
    assert!(
        said.starts_with(
            "created #2\nnote: you read decision #2 as diverging from the project objective: \
             the owner settles it. Task #3 waits on them (awaiting_owner)"
        ) && said.contains("(nomd answer 3 <letter>)"),
        "{said}"
    );
    assert!(ok(d, &db, &["show", "3"]).contains("status: awaiting_owner"));
    // Read as agreeing: recorded alone.
    let said = ok(
        d,
        &db,
        &[
            "add",
            "Failed uploads are kept",
            "-k",
            "decision",
            "--objective",
            "agrees",
            "--objective-version",
            &version,
        ],
    );
    assert_eq!(said, "created #4\n");
    // Without an objective, nothing changes for a decision.
    ok(d, &db, &["objective", "--clear"]);
    let said = ok(
        d,
        &db,
        &["add", "Uploads go through the queue", "-k", "decision"],
    );
    assert_eq!(said, "created #5\n");
    let out = run(&["add", "Uploads wait in the queue", "-k", "decision"]);
    assert!(out.status.success());
}

/// Review of aff91a9 (#668): `nomd update --kind decision` checks the item
/// against the objective as `add` checks a new decision: with no judge,
/// refused without the agent's reading, and asked when it reads a
/// divergence; with Jev, asked when Jev reads one, and refused when the
/// check does not run. Nothing changes when it is refused.
#[test]
fn an_item_made_a_decision_is_checked_against_the_objective() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    let version = nomd_core::objective_version("Never lose an upload.");
    assert_eq!(
        ok(
            d,
            &db,
            &["add", "Uploads are dropped when full", "-k", "note"]
        ),
        "created #1\n"
    );
    let out = nomd(d, &db, &["update", "1", "--kind", "decision"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    // The reading names the version of the item's text too (review of
    // abed461), which the refusal shows with the text.
    let item = nomd_core::item_version("Uploads are dropped when full", None);
    assert!(
        err.contains("not changed: no judge runs here")
            && err.contains(&format!(
                "make it a decision again with --objective agrees or --objective diverges, \
                 --objective-version {version} and --item-version {item}"
            ))
            && err.contains(&format!(
                "The objective, version {version}:\nNever lose an upload.\n\nThe item as the \
                 update leaves it, version {item}:\nUploads are dropped when full"
            )),
        "{err}"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("kind: note"));
    // Without --item-version: refused, nothing changed.
    let out = nomd(
        d,
        &db,
        &[
            "update",
            "1",
            "--kind",
            "decision",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
        ],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "not changed: your reading does not name the version of the item's title and body \
             you read"
        ) && err.contains(&format!("--item-version {item}")),
        "{err}"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("kind: note"));
    let said = ok(
        d,
        &db,
        &[
            "update",
            "1",
            "--kind",
            "decision",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
            "--item-version",
            &item,
        ],
    );
    assert!(
        said.starts_with(
            "updated #1\nnote: you read decision #1 as diverging from the project objective: \
             the owner settles it. Task #2 waits on them (awaiting_owner)"
        ) && said.contains("(nomd answer 2 <letter>)"),
        "{said}"
    );
    let shown = ok(d, &db, &["show", "2"]);
    assert!(shown.contains("status: awaiting_owner"), "{shown}");
    assert!(ok(d, &db, &["show", "1"]).contains("kind: decision"));
    // Review of fc18780: --kind decision on an item that is a decision
    // already (another write may have made it one since it was read) is
    // refused, nothing changed; without --kind, an edit.
    let out = nomd(
        d,
        &db,
        &["update", "1", "--kind", "decision", "-b", "Then dropped."],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("not changed: item 1 is a decision already")
            && err.contains(
                "update it without --kind. An edit is not checked against the project objective: \
                 a change you read as diverging from it goes to the owner first, as a task linked \
                 to the decision waiting on them."
            ),
        "{err}"
    );
    assert!(!ok(d, &db, &["show", "1"]).contains("Then dropped."));
    // Review of 4455366: with the agent's reading of it as diverging, the
    // refusal does not send it to an edit, which would write it with no
    // question, but to the owner first; nothing changed. Review of
    // 1c9799a: task #2, linked to the decision and waiting on the owner,
    // asks about making it one, not about this change, which it does not
    // spare a question of its own; and the decision is shown whole
    // (--full), the tasks linked to it with their status.
    let dropped = nomd_core::item_version("Uploads are dropped when full", Some("Then dropped."));
    let out = nomd(
        d,
        &db,
        &[
            "update",
            "1",
            "--kind",
            "decision",
            "-b",
            "Then dropped.",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
            "--item-version",
            &dropped,
        ],
    );
    assert!(!out.status.success());
    // Review of 1d18ed2: compared whole (a check of fragments would pass a
    // refusal that added another wording offering the edit), and it says
    // to read each linked task's question, which its title and status in
    // the decision's links do not tell.
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        err.trim_end(),
        "nomd: not changed: item 1 is a decision already, and the update says it makes it one \
         (#668): another write may have made it one since you read it, and what the update gives \
         would be written over that decision with no check against the project objective. You \
         read what the update makes of it as diverging from the objective: that is the owner's \
         to settle, and an edit of the decision (nomd update without --kind) is neither checked \
         against the objective nor put to them, so do not change it with one. Look at the \
         decision as it is now, whole, with its links (nomd show 1 --full). If it diverges, or \
         would with your change, put it to them before you change it, unless a task linked to it \
         already waits on them about this same change. What such a task asks is in its question, \
         not in the title and status the decision's links show: two tasks with one title may ask \
         opposite things. Open each task linked to it that waits on them whole (nomd show <that \
         task> --full) and read its question (asks the owner), its alternatives and its body \
         before you decide: such a task asks about your change only if they say that change, \
         what you meant to write. The question the project puts when a decision is recorded or \
         made one (Decision #1 ...: does it hold, or does the objective change?) asks whether the \
         decision as it was then holds, not about a change of it made after; nor does one about \
         another change, or one not waiting on them, ask about yours. Unless you can confirm \
         that one asks about your change, put yours to them: a task (nomd add --kind task) that \
         says what diverges and the change you meant, linked to the decision (nomd link 1 \
         related <that task>) and moved to awaiting_owner (nomd status <that task> awaiting_owner \
         --reason <the question> --choice <each alternative>), with the alternatives: keep the \
         decision as it is, change it so, or change the objective. Change the decision as they \
         answer."
    );
    let whole = ok(d, &db, &["show", "1", "--full"]);
    assert!(
        !whole.contains("Then dropped.")
            && whole.contains("#2 task")
            && whole.contains("(awaiting_owner)")
            && !whole.contains("asks the owner"),
        "{whole}"
    );
    // Task #2 opened whole, as the refusal says: its question is about
    // making decision 1 one, read as diverging, not about this change.
    // Review of a8bebc8: it is the question the project puts, in the form
    // the refusal cites; its alternatives, the whole block compared (a show
    // that lost them passed a check of the question alone), and its body,
    // which names the decision by its title, say nothing of the change of
    // the body either, so it does not spare a question about it.
    let task = ok(d, &db, &["show", "2", "--full"]);
    assert!(
        task.contains(
            "asks the owner: Decision #1 diverges from the project objective (the agent's \
             reading): does it hold, or does the objective change?\n  a) Keep the decision: It \
             holds as recorded, and the objective stays as it is.\n  b) Discard the decision: It \
             goes against where the project is going: #1 is discarded.\n  c) Change the \
             objective: The decision is where the project is going now: the objective is \
             rewritten to take it in.\n"
        ) && task.contains("Decision #1: Uploads are dropped when full\n")
            && !task.contains("Then dropped."),
        "{task}"
    );
    // Not confirmed to ask about the change, so the agent puts it to the
    // owner, as the refusal says: task #3, linked to the decision.
    ok(
        d,
        &db,
        &[
            "add",
            "Decision 1: uploads dropped diverges from the objective",
            "-k",
            "task",
            "-b",
            "The change meant, of the body of decision #1: Then dropped.",
        ],
    );
    ok(d, &db, &["link", "1", "related", "3"]);
    let mine = "Uploads dropped: does decision 1 change so?";
    ok(
        d,
        &db,
        &[
            "status",
            "3",
            "awaiting_owner",
            "--reason",
            mine,
            "--choice",
            "keep: the decision as it is",
            "--choice",
            "change it so: then dropped",
            "--choice",
            "objective: change the objective",
        ],
    );
    let task = ok(d, &db, &["show", "3", "--full"]);
    assert!(
        task.contains(&format!(
            "asks the owner: {mine}\n  a) keep: the decision as it is\n  b) change it so: then \
             dropped\n  c) objective: change the objective\n"
        )),
        "{task}"
    );
    assert!(!ok(d, &db, &["show", "1"]).contains("Then dropped."));
    // The owner answers change it so: the decision changed as they answer,
    // without --kind, an edit (not checked, #673).
    ok(d, &db, &["answer", "3", "b"]);
    ok(d, &db, &["update", "1", "-b", "Then dropped."]);
    assert!(ok(d, &db, &["show", "1"]).contains("Then dropped."));
    // With Jev: what it reads decides, as for a new decision.
    let judged = |body: &str, args: &[&str]| {
        let url = serve_always(body.into());
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    ok(d, &db, &["add", "Uploads skip the retry", "-k", "note"]);
    let out = judged(
        r#"{"answers": {"objective": {"noul": 0.88}}}"#,
        &["update", "4", "--kind", "decision"],
    );
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.starts_with(
            "updated #4\nnote: Jev reads decision #4 as diverging from the project objective \
             (0.88)"
        ),
        "{said}"
    );
    ok(d, &db, &["add", "Uploads wait for the night", "-k", "note"]);
    let out = judged(r#"{"answers": {}}"#, &["update", "6", "--kind", "decision"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("not changed: the check of the decision did not run"),
        "{err}"
    );
    assert!(ok(d, &db, &["show", "6"]).contains("kind: note"));
}

/// #668: `import-md` checks each decision it brings against the objective
/// before it writes it, as `add` does; a check that does not run stops
/// the import there, and importing again goes on from it. With no judge,
/// every decision goes to the owner.
#[test]
fn import_md_checks_each_decision_against_the_objective() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(
        d.join("decisions.md"),
        "# Decisions\n\n## Only Claude Code is supported\n\nCodex is refused.\n\n\
         ## Items live in SQLite\n\nOne file, no server.\n",
    )
    .unwrap();
    let import = |db: &Path, body: &str| {
        let url = serve_always(body.into());
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", db)
            .current_dir(d)
            .args(["import-md", "decisions.md", "--apply"])
            .output()
            .unwrap()
    };
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &["objective", "--set", "A local memory for any harness."],
    );
    let out = import(&db, r#"{"answers": {"objective": {"noul": 0.9}}}"#);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains(
            "Jev reads decision #1 as diverging from the project objective: the owner settles \
             it. Task #2 waits on them (awaiting_owner)"
        ) && said.contains("Task #4 waits on them"),
        "{said}"
    );
    assert!(ok(d, &db, &["show", "2"]).contains("status: awaiting_owner"));

    // A check that does not run: nothing of the decision, the import
    // stops; once the check runs, importing again brings it.
    let stopped = d.join("stopped.db");
    ok(d, &stopped, &["init"]);
    ok(
        d,
        &stopped,
        &["objective", "--set", "A local memory for any harness."],
    );
    let out = import(&stopped, r#"{"answers": {}}"#);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("was not imported, nor what follows it: its check against the project objective did not run (Jev's answer has no 'objective')"),
        "{err}"
    );
    assert_eq!(ok(d, &stopped, &["ls"]).trim(), "(nothing)");
    let out = import(&stopped, r#"{"answers": {"objective": {"noul": 0.1}}}"#);
    assert!(out.status.success());
    assert_eq!(
        ok(d, &stopped, &["ls", "-k", "decision"]).lines().count(),
        2
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("diverging"));

    // No judge: every decision comes in with a question to the owner (the
    // owner's answer of 20/12/2026).
    let off = d.join("off.db");
    ok(d, &off, &["init"]);
    ok(
        d,
        &off,
        &["objective", "--set", "A local memory for any harness."],
    );
    let said = ok(d, &off, &["import-md", "decisions.md", "--apply"]);
    assert!(
        said.contains(
            "decision #1 was not checked against the project objective: no judge runs here"
        ) && said.contains("the owner settles it. Task #2 waits on them (awaiting_owner)")
            && said.contains("decision #3 was not checked")
            && said.contains("Task #4 waits on them"),
        "{said}"
    );
    let task = ok(d, &off, &["show", "2"]);
    assert!(
        task.contains("status: awaiting_owner")
            && task
                .contains("Decision #1 was imported with no check against the project objective"),
        "{task}"
    );
}

/// #782: with an unknown NOMD_KIND_JUDGE, an import and an update that
/// makes an item a decision say why no judge read it against the project
/// objective; with the judge off, or no objective, they say nothing of it.
#[test]
fn an_unknown_judge_is_said_by_import_md_and_by_an_update_to_a_decision() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(
        d.join("decisions.md"),
        "# Decisions\n\n## Items live in SQLite\n\nOne file, no server.\n\n\
         ## Texts are UTF-8\n\nNothing else is read.\n",
    )
    .unwrap();
    let note = "note: the check against the project objective did not run: unknown \
                NOMD_KIND_JUDGE=\"on\" (use jev, claude or off)";
    let objective = "A local memory for any harness.";
    for (judge, with_objective, said) in [("on", true, 1), ("off", true, 0), ("on", false, 0)] {
        let db = d.join(format!("{judge}-{with_objective}.db"));
        let run = |args: &[&str]| {
            let out = common::command(env!("CARGO_BIN_EXE_nomd"))
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env("NOMD_RELEVANCE", "off")
                .env("NOMD_KIND_JUDGE", judge)
                .env("TYPESAFE_API_KEY", "")
                .current_dir(d)
                .arg("--db")
                .arg(&db)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        run(&["init"]);
        run(&["add", "Exports are JSON", "--kind", "note"]);
        let version = nomd_core::objective_version(objective);
        let item = nomd_core::item_version("Exports are JSON", None);
        let mut update = vec!["update", "1", "--kind", "decision"];
        if with_objective {
            run(&["objective", "--set", objective]);
            update.extend(["--objective", "agrees", "--objective-version", &version]);
            update.extend(["--item-version", &item]);
        }
        let out = run(&update);
        assert!(out.starts_with("updated #1"), "{out}");
        assert_eq!(out.matches(note).count(), said, "{judge}: {out}");
        // Once, however many decisions it brings.
        let out = run(&["import-md", "decisions.md", "--apply"]);
        assert!(out.contains("imported: 2 item(s)"), "{out}");
        assert_eq!(out.matches(note).count(), said, "{judge}: {out}");
        // Nothing left to import, nothing unchecked.
        let out = run(&["import-md", "decisions.md", "--apply"]);
        assert!(!out.contains("did not run"), "{judge}: {out}");
    }
}

/// #245: what `add` refuses never reaches the judge: a secret is refused
/// before it leaves the machine, invalid input before a call.
#[test]
fn add_checks_the_item_before_asking_the_judge() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    let title = "Deploy the release with the GitHub token";
    ok(
        d,
        &db,
        &[
            "add",
            title,
            "--body",
            "Push the release tag to GitHub with the deploy token.",
        ],
    );
    let (url, got) = serve_recorded(
        r#"{"answers": {"same": {"type": "choice", "choice": "none",
            "probabilities": {"none": 0.99}}}}"#
            .into(),
    );
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let body = "Push the release tag to GitHub with ghp_1234567890abcdefghijABCDEFGHIJ123456.";
    for (args, msg) in [
        (
            ["add", title, "--body", body],
            "the body looks like it holds a secret (a GitHub token",
        ),
        (["add", title, "--tag", "nope"], "'nope' is not a topic"),
        (["add", title, "--due", "tomorrow"], "YYYY-MM-DD"),
    ] {
        let out = run(&args);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(msg), "{err}");
        assert!(!err.contains("ghp_"), "{err}");
    }
    assert!(got.lock().unwrap().is_empty(), "{:?}", got.lock().unwrap());
    assert_eq!(ok(d, &db, &["ls"]).lines().count(), 1);
    // A valid item is asked about: the judge is there.
    let out = run(&[
        "add",
        "Deploy the release with the GitHub token from CI",
        "--body",
        "Push the release tag to GitHub with the deploy token, from CI.",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got = got.lock().unwrap();
    assert!(got.iter().any(|r| r.contains("token, from CI")), "{got:?}");
    assert!(got.iter().all(|r| !r.contains("ghp_")), "{got:?}");
}

/// A new item comes with the items it bears on and its missing topic (#238).
#[test]
fn add_names_what_to_link_and_the_topic_missing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &[
            "topic",
            "add",
            "net",
            "Networking: uploads, retries, HTTP errors and timeouts.",
            "--seen",
            "1",
        ],
    );
    ok(
        d,
        &db,
        &[
            "add",
            "Uploads retry 503 errors three times",
            "--kind",
            "decision",
            "--tag",
            "net",
        ],
    ); // #1
    let url = serve_always(
        r#"{"answers": {"related_1": {"type": "noul", "noul": 0.97},
            "kind": {"choice": "bug", "probabilities": {"bug": 0.9}},
            "topic": {"choice": "net", "probabilities": {"net": 0.88}}}}"#
            .into(),
    );
    let out = common::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_RELEVANCE", "off")
        .env("NOMD_KIND_JUDGE", "jev")
        .env("NOMD_KIND_JUDGE_URL", &url)
        .env("TYPESAFE_API_KEY", "test-key")
        .env("NOMD_DB", &db)
        .current_dir(d)
        .args(["add", "Upload retry on 503 errors loops", "--kind", "bug"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.starts_with(
            "created #2\nnote: Jev suggests #2 may bear on #1 (0.97) decision: Uploads retry 503 \
             errors three times. A suggestion: you decide."
        ),
        "{out}"
    );
    // The commands of the CLI, not the MCP calls (#378).
    assert!(out.contains(": nomd link 2 related 1 (blocks"), "{out}");
    assert!(
        out.contains("note: #2 has no topic, and work on its subject finds items by topic; Jev reads it as about net (0.88)"),
        "{out}"
    );
    assert!(
        out.contains("Tag it: nomd tag 2 --add net, or with the topic that fits (nomd topic ls)."),
        "{out}"
    );
    assert!(!out.contains('{'), "{out}");
}

/// A text that cites `#N` with no link gets the link suggested (#239).
#[test]
fn a_citation_without_a_link_is_suggested() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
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
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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
    let mut s = nomd_core::Store::open(&db, nomd_core::Actor::default()).unwrap();
    s.start_session(Some("cc-493")).unwrap();
    drop(s);
    // Where the session notes its databases (#449): not the user's own.
    let state = d.join("nomd-state");
    let in_session = |args: &[&str]| {
        let out = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env("CLAUDE_CODE_SESSION_ID", "cc-493")
            .env("NOMD_STATE_DIR", &state)
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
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
    let mut s = nomd_core::Store::open(&db, nomd_core::Actor::default()).unwrap();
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &[
            "topic",
            "add",
            "net",
            "Networking: uploads, retries, HTTP errors and timeouts.",
            "--seen",
            "1",
        ],
    );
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
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    // UTF-16 with its byte order mark: the `>` of Windows PowerShell 5.1.
    let file = d.join("found.md");
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "Ação \"rápida\"\r\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    std::fs::write(&file, utf16).unwrap();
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
    assert!(ok(d, &db, &["review"]).contains("review: off"));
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
        ok(d, &db, &["start", id]);
        let submit = [
            "status",
            id,
            "review",
            "--summary",
            "written",
            "--no-notes",
            "x",
        ];
        ok(d, &db, &submit);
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
        ok(d, &db, &["start", id]);
        let submit = [
            "status",
            id,
            "review",
            "--summary",
            "written",
            "--no-notes",
            "x",
        ];
        ok(d, &db, &submit);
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
        ok(d, &db, &["start", id]);
        let submit = [
            "status",
            id,
            "review",
            "--summary",
            "written",
            "--no-notes",
            "x",
        ];
        ok(d, &db, &submit);
    }
    let with_jev = |url: &str, args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let said = |out: Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let url = serve_once(
        r#"{"answers": {"priority": {"type": "choice", "choice": "P3",
            "probabilities": {"P0": 0.01, "P1": 0.05, "P2": 0.2, "P3": 0.72, "P4": 0.02}}}}"#
            .into(),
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
    let gone = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/v1/systemone", l.local_addr().unwrap())
    };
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
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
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
    let url = serve_once(r#"{"answers": {"priority": {"type": "choice", "choice": "P4"}}}"#.into());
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

/// `nomd watch` running (#497): its output line by line, killed at the end
/// of the test.
struct Watch {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Watch {
    /// Started and waiting: it says so on stderr.
    fn start(dir: &Path, db: &Path, args: &[&str]) -> Self {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .arg("watch")
            .args(args)
            .current_dir(dir)
            .env("NOMD_DB", db)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut waiting = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut waiting)
            .unwrap();
        assert!(waiting.starts_with("nomd: waiting for"), "{waiting}");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    fn line(&self) -> String {
        self.lines
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("a line of nomd watch")
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn watch_waits_for_an_item_to_close() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Write the parser"]);
    ok(d, &db, &["add", "Drop the lexer"]);

    let mut watch = Watch::start(d, &db, &["--item", "1"]);
    // Started is not closed: the first line is the conclusion.
    ok(d, &db, &["start", "1"]);
    let done = ["status", "1", "done", "--summary", "grammar written"];
    ok(d, &db, &[&done[..], &["--no-notes", "none"]].concat());
    assert_eq!(watch.line(), "#1 done: Write the parser");
    assert_eq!(watch.line(), "Done: grammar written");
    assert!(watch.child.wait().unwrap().success());

    // Already closed: at once. Discarded counts, with why.
    ok(
        d,
        &db,
        &["status", "2", "discarded", "--reason", "not needed"],
    );
    let out = ok(d, &db, &["watch", "--item", "2"]);
    assert!(
        out.starts_with("#2 discarded: Drop the lexer\nwhy discarded: not needed\n"),
        "{out}"
    );
    assert!(!nomd(d, &db, &["watch", "--item", "9"]).status.success());
    // One target, and --since only with a topic.
    for args in [
        &["watch"][..],
        &["watch", "--item", "2", "--topic", "x"],
        &["watch", "--item", "2", "--since", "1"],
        &["watch", "--topic", "nothing-like-it"],
    ] {
        assert!(!nomd(d, &db, args).status.success(), "{args:?}");
    }
}

#[test]
fn watch_prints_what_enters_a_topic() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let d = dir.path();
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &[
            "topic",
            "add",
            "upload",
            "Sending files to the server and retries",
            "--seen",
            "1",
        ],
    );
    ok(d, &db, &["add", "Before the watch", "--tag", "upload"]);

    let watch = Watch::start(d, &db, &["--topic", "upload"]);
    ok(d, &db, &["add", "Retry on 503", "--tag", "upload"]);
    let line = watch.line();
    assert!(
        line.starts_with("#2 ") && line.contains("Retry on 503"),
        "{line}"
    );
    let since = line
        .rsplit_once("(--since ")
        .unwrap()
        .1
        .trim_end_matches(')');
    drop(watch);

    // What entered while no one watched comes first in the next one.
    ok(d, &db, &["add", "Tagged later"]);
    ok(d, &db, &["tag", "3", "--add", "upload"]);
    let watch = Watch::start(d, &db, &["--topic", "upload", "--since", since]);
    let line = watch.line();
    assert!(line.starts_with("#3 "), "{line}");
}

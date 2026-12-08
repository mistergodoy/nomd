use std::path::Path;
use std::process::{Command, Output};

fn nomd(dir: &Path, db: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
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
    ok(d, &db, &["status", "1", "done"]);
    assert!(ok(d, &db, &["todo"]).contains("Ship it"));

    let show = ok(d, &db, &["show", "1"]);
    assert!(show.contains("file: src/parser.rs"), "{show}");
    assert!(show.contains("this blocks #3"), "{show}");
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

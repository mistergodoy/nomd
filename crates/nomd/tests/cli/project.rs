//! The project's database, where `nomd init` makes it and which nomd migrates
//! it, and the markdown files the project leaves for it.

use super::*;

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
            .env_remove("NOMD_DB")
            .env_remove("NOMD_ALLOW_MIGRATE");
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

/// #194: `git init` in a project that used `.nomd/state.db`: `nomd init`
/// does not make a second database in the git directory; `--hooks` and
/// `--harness` install over the one there is (#824).
#[test]
fn init_after_git_init_keeps_the_one_database() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("NOMD_DB")
            .env_remove("CLAUDE_CODE_SESSION_ID")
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
    assert!(err.contains("nomd init --hooks"), "{err}");
    assert!(!d.join(".git").join("nomd").exists());
    // #824: a harness's setup goes over the database in use.
    for (args, file) in [
        (&["init", "--hooks"][..], ".claude/settings.local.json"),
        (&["init", "--harness", "codex"], ".codex/hooks.json"),
    ] {
        let out = run(args);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(said.contains("already initialized"), "{said}");
        assert!(said.contains("state.db"), "{said}");
        assert!(d.join(file).is_file(), "{file}");
    }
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

/// #906: `nomd workflow`, for the agents with no MCP prompts.
#[test]
fn a_workflow_is_saved_shown_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let brought = ok(d, &db, &["workflow", "show", "queue"]);
    assert!(brought.contains("awaiting_owner"), "{brought}");
    std::fs::write(d.join("queue.md"), "Mine.\r\nGo.\r\n").unwrap();
    let set = ["workflow", "set", "queue", "--file", "queue.md"];
    assert_eq!(ok(d, &db, &set), "workflow queue saved\n");
    assert_eq!(ok(d, &db, &set), "workflow queue unchanged\n");
    assert_eq!(ok(d, &db, &["workflow", "show", "queue"]), "Mine.\nGo.\n");
    ok(
        d,
        &db,
        &["workflow", "set", "triage", "--text", "Read the bugs"],
    );
    let list = ok(d, &db, &["workflow", "ls"]);
    assert!(
        list.starts_with("queue (built in, changed here): Mine.\nreview (built in): "),
        "{list}"
    );
    assert!(list.ends_with("triage: Read the bugs\n"), "{list}");
    let export = ok(d, &db, &["export"]);
    assert!(
        export.contains("## Workflow queue\n\nMine.\nGo.\n"),
        "{export}"
    );
    assert!(!export.contains("Workflow review"), "{export}");
    let back = ok(d, &db, &["workflow", "rm", "queue"]);
    assert_eq!(back, "workflow queue is back to the one nomd brings\n");
    assert_eq!(ok(d, &db, &["workflow", "show", "queue"]), brought);
    let gone = ok(d, &db, &["workflow", "rm", "triage"]);
    assert_eq!(gone, "workflow triage removed\n");
}

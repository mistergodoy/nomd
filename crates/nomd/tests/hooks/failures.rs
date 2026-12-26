//! A hook that cannot do its work: no database, one that is broken or newer
//! than nomd, an input it cannot read, a command line it refuses. The message
//! goes through wherever it can.

use super::*;

#[test]
fn broken_database_blocks_the_prompt_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let bad = d.join("state.db");
    std::fs::write(&bad, "this is not a database, just some bytes........").unwrap();
    let input = json!({"session_id": "s", "cwd": d, "prompt": "hi"}).to_string();

    let out = nomd(d, &bad, &["hook", "prompt"], &input);
    assert_eq!(out.status.code(), Some(2), "UserPromptSubmit blocks");
    assert!(String::from_utf8_lossy(&out.stderr).contains("nomd:"));

    for event in ["session-start", "stop", "session-end"] {
        let out = nomd(d, &bad, &["hook", event], &input);
        assert_eq!(out.status.code(), Some(1), "{event} only reports");
    }

    let missing = d.join("nope.db");
    let out = nomd(d, &missing, &["hook", "prompt"], &input);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nomd init"));
}

/// #334: input serde_json refused failed the message's hook with 2, which
/// barred the message each time it was sent. Half of an emoji's UTF-16
/// pair, escaped alone, is U+FFFD, and a field in another shape is absent;
/// input that cannot be read at all fails without blocking (1).
#[test]
fn input_the_hook_cannot_read_never_bars_the_message() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    // `U+` for a backslash and `u`: the escape `JSON.stringify` writes.
    let cut = |v: Value| v.to_string().replace("U+", "\\u");
    // `nomd hook prompt`, and `nomd` alone (#519), each in its session: an
    // item goes once per conversation.
    for (args, session) in [(&["hook", "prompt"][..], "cc-1"), (&[][..], "cc-2")] {
        let input = cut(
            json!({"hook_event_name": "UserPromptSubmit", "session_id": session,
                               "cwd": cwd, "prompt": "look at #1 U+d83d"}),
        );
        let from_hook = [("CLAUDE_PROJECT_DIR", cwd)];
        let out = nomd_env(d, &db, args, &input, None, &from_hook);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(context(&v).contains("Parser drops BOM"), "{args:?}: {v}");
    }
    let store = open(&db);
    let prompt: String = store
        .connection()
        .query_row(
            "SELECT last_prompt FROM sessions WHERE external_id = 'cc-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(prompt, "look at #1 \u{fffd}");
    drop(store);

    let stop = json!({"session_id": "cc-1", "cwd": cwd, "stop_hook_active": null});
    hook(d, &db, "stop", stop);
    for bad in [
        "",
        "not json",
        r#"{"session_id": "cc-1""#,
        r#"{"cwd": "."}"#,
    ] {
        let out = nomd(d, &db, &["hook", "prompt"], bad);
        assert_eq!(out.status.code(), Some(1), "{bad:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("nomd: reading the hook input"),
            "{bad:?}: {err}"
        );
    }
}

/// #165: a database migrated by a newer nomd. The message hook warns and
/// lets the message through instead of blocking the conversation; the
/// start says the same; the others stay quiet.
#[test]
fn a_database_newer_than_the_hooks_warns_without_blocking() {
    let (dir, db) = new_project();
    let d = dir.path();
    {
        let s = open(&db);
        s.connection()
            .pragma_update(None, "user_version", nomd_core::db::schema_version() + 1)
            .unwrap();
    }
    let input = json!({"session_id": "cc-1", "cwd": d, "prompt": "fix the parser"});
    let prompt = hook(d, &db, "prompt", input.clone());
    assert!(context(&prompt).contains("newer nomd"), "{prompt}");
    let start = hook(d, &db, "session-start", input.clone());
    assert!(context(&start).contains("newer nomd"), "{start}");
    assert_eq!(hook(d, &db, "stop", input), Value::Null);
}

/// A temporary folder that is a repository: a nomd given no database looks
/// for one there and never above it (#290, #419).
fn repo_of_its_own() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    dir
}

/// #194: hooks with no database (a fresh clone of a project whose
/// versioned settings install them) warn and let the message through.
/// Given none (`NOMD_DB`), the hook looks for one with git: its nomd comes
/// out of the git environment of whoever runs the tests (`nomd_cmd`), whose
/// `GIT_DIR` would lead it to another repository's database, to write in
/// it (#420, from its third review). In a repository, which takes no
/// database of a folder above it: a developer's `~/.nomd` is one, where
/// the temporary folder is inside the home (#419).
#[test]
fn hooks_without_a_database_do_not_block() {
    let dir = repo_of_its_own();
    let d = dir.path();
    let run = |event: &str| hook_without_database(d, event, &[]);
    let out = run("prompt");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(context(&v).contains("no nomd database yet"), "{v}");
    let out = run("stop");
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
}

/// #289: a command line clap refuses fails as its hook does (2 for the
/// message, 1 for the others), not with clap's 2, which in Stop and
/// PreToolUse blocks.
#[test]
fn a_refused_command_line_fails_as_its_hook_does() {
    let (dir, db) = new_project();
    let d = dir.path();
    let input = json!({"session_id": "cc-1", "cwd": d, "prompt": "hi"}).to_string();
    let code = |args: &[&str]| nomd(d, &db, args, &input).status.code();

    // An event from the hooks of a newer nomd.
    let out = nomd(d, &db, &["hook", "new-event"], &input);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("'new-event'") && err.contains("newer nomd"),
        "{err}"
    );
    let path = db.to_str().unwrap();
    assert_eq!(code(&["--db", path, "hook", "new-event"]), Some(1));
    assert_eq!(code(&["hook"]), Some(1));
    // An option the hook does not take.
    for (event, want) in [
        ("prompt", 2),
        ("stop", 1),
        ("subagent-stop", 1),
        ("pre-tool-use", 1),
        ("session-start", 1),
    ] {
        assert_eq!(code(&["hook", event, "--bogus"]), Some(want), "{event}");
    }
    // Help is no failure, and other commands keep clap's code.
    assert_eq!(code(&["hook", "--help"]), Some(0));
    assert_eq!(code(&["no-such-command"]), Some(2));
    assert_eq!(code(&["--db", "", "ls"]), Some(2));
}

/// #289: `NOMD_DB` set but empty is not set: the database found from the
/// folder, for the hooks and every command, not an empty `--db` refused.
/// In a repository, as [`hooks_without_a_database_do_not_block`]: outside
/// git it would take a developer's `~/.nomd` (#419).
#[test]
fn an_empty_nomd_db_is_the_default_database() {
    let dir = repo_of_its_own();
    let d = dir.path();
    let empty = [("NOMD_DB", "")];
    let run = |args: &[&str], stdin: &str| nomd_env(d, Path::new(""), args, stdin, None, &empty);
    let ok = |args: &[&str]| {
        let out = run(args, "");
        assert!(
            out.status.success(),
            "nomd {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    ok(&["init"]);
    assert!(d.join(".git").join("nomd").join("state.db").is_file());
    ok(&["add", "Found from the folder"]);
    assert!(ok(&["ls"]).contains("Found from the folder"));

    let input = json!({"session_id": "cc-1", "cwd": d, "prompt": "hi"}).to_string();
    for event in [
        "session-start",
        "prompt",
        "pre-tool-use",
        "stop",
        "session-end",
    ] {
        let out = run(&["hook", event], &input);
        assert!(
            out.status.success(),
            "{event}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if event == "session-start" {
            let v: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert!(context(&v).contains("Found from the folder"), "{v}");
        }
    }
}

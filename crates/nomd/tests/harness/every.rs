//! What holds for every harness: the rules of its own shell tools, a hook that
//! never blocks it, the session its variable names to the agent's commands,
//! and `nomd init --harness`.

use super::*;

/// #648: the rules a shell command triggers (#202) come before each
/// harness's own shell tools, and before no other tool.
#[test]
fn each_harness_brings_the_rules_of_its_own_shell_tools() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    ok(
        d,
        &db,
        &[
            "rule",
            "add",
            "Tag only from main",
            "--when-cmd",
            "git tag*",
        ],
        &[],
    );
    for (n, (harness, tool, brings)) in [
        (None, "Bash", true),
        (None, "PowerShell", true),
        (None, "Monitor", true),
        (None, "shell", false),
        (Some("codex"), "Bash", true),
        (Some("codex"), "PowerShell", false),
        (Some("kimi"), "Bash", true),
        (Some("kimi"), "Shell", false),
        (Some("zcode"), "Bash", true),
        (Some("opencode"), "shell", true),
        (Some("opencode"), "Bash", false),
        (Some("dsh"), "bash", true),
        (Some("dsh"), "Bash", false),
    ]
    .into_iter()
    .enumerate()
    {
        // A conversation each: the rule comes once in one.
        let input = json!({"session_id": format!("s-{n}"), "cwd": d.to_str().unwrap()});
        hook(d, &db, harness, "session-start", &input);
        let mut call = input.clone();
        call["tool_name"] = json!(tool);
        call["tool_input"] = json!({"command": "git tag v1.2"});
        let out = hook(d, &db, harness, "pre-tool-use", &call);
        assert_eq!(
            context(&out).contains("Tag only from main"),
            brings,
            "{harness:?} {tool}: {out}"
        );
    }
}

/// #648: a hook for a harness this nomd does not know, or with no harness
/// after `--harness`, fails without blocking, the message's included:
/// hooks a newer nomd installed must not bar the message or the stop. So
/// does one with the harness after the event (the review of e0625a2).
#[test]
fn a_hook_for_a_harness_this_nomd_does_not_know_never_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let input = json!({"session_id": "s", "cwd": d.to_str().unwrap(), "prompt": "hi"}).to_string();
    for args in [
        &["hook", "--harness", "cursor", "prompt"][..],
        &["hook", "prompt", "--harness", "cursor"],
        &["hook", "--harness=cursor", "stop"],
        &["hook", "prompt", "--harness"],
    ] {
        let out = run(d, &db, args, &input, &[]);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        if args.iter().any(|a| a.contains("cursor")) {
            assert!(err.contains("has no harness `cursor`"), "{args:?}: {err}");
        }
    }
    // A harness it knows after the event, which clap takes: refused
    // without blocking, the message's hook included, with nothing run. A
    // nomd from before `--harness` would block the message on it.
    for args in [
        &["hook", "prompt", "--harness", "kimi"][..],
        &["hook", "prompt", "--harness=opencode"],
        &["hook", "session-start", "--harness", "codex"],
        &["hook", "--harness", "kimi", "prompt", "--harness", "codex"],
    ] {
        let out = run(d, &db, args, &input, &[]);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("write --harness before the event"),
            "{args:?}: {err}"
        );
    }
    let sessions: i64 = open(&db)
        .connection()
        .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 0, "no hook ran");
    // A harness it knows, with an event it does not: as without one.
    let out = run(d, &db, &["hook", "--harness", "kimi", "later"], &input, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("has no hook event `later`"));
    // A harness it knows, with an event it knows: the hook runs.
    let out = run(
        d,
        &db,
        &["hook", "--harness", "kimi", "prompt"],
        &input,
        &[],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #801: a refused line exits without reading its stdin, and the input
/// these tests write to it may come after: here it always does.
#[test]
fn input_written_to_a_nomd_already_gone_fails_no_test() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let mut child = nomd_cmd(d, &db)
        .args(["hook", "--harness", "cursor", "prompt"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Not `wait`, which closes the stdin first.
    while child.try_wait().unwrap().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    common::feed(&mut child, "{}");
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("has no harness `cursor`"), "{err}");
}

/// #648 (review of 9fab4ef): a hook's command line that clap refuses and
/// that names a harness fails without blocking, the message's included,
/// with nothing run: `--harness x` and `--harness=x`, before the event and
/// after it, with a `--db` with no value just before the harness or at the
/// end, and with none. The `--harness` is read as one wherever it comes,
/// not as the `--db`'s file. With 9fab4ef, `nomd hook prompt --db
/// --harness=codex` read no harness and failed as the message's hook (2),
/// blocking the message, and so did a harness this nomd knows before the
/// event in a line clap refused (`nomd hook --db --harness codex prompt`).
#[test]
fn a_refused_hook_line_that_names_a_harness_never_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let input = json!({"session_id": "s", "cwd": d.to_str().unwrap(), "prompt": "hi"}).to_string();
    let sessions = || -> i64 {
        open(&db)
            .connection()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    for name in ["codex", "cursor"] {
        let joined = format!("--harness={name}");
        let forms: [Vec<&str>; 2] = [vec![joined.as_str()], vec!["--harness", name]];
        for form in &forms {
            for after_event in [false, true] {
                for db_at in ["none", "before the harness", "at the end"] {
                    let mut harness = form.clone();
                    if db_at == "before the harness" {
                        harness.insert(0, "--db");
                    }
                    let mut args = vec!["hook"];
                    if after_event {
                        args.push("prompt");
                        args.extend(&harness);
                    } else {
                        args.extend(&harness);
                        args.push("prompt");
                    }
                    if db_at == "at the end" {
                        args.push("--db");
                    }
                    let before = sessions();
                    let out = run(d, &db, &args, &input, &[]);
                    let err = String::from_utf8_lossy(&out.stderr);
                    if name == "codex" && !after_event && db_at == "none" {
                        // The one line clap takes: the hook runs.
                        assert!(out.status.success(), "{args:?}: {err}");
                        continue;
                    }
                    assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
                    assert!(out.stdout.is_empty(), "{args:?}");
                    assert_eq!(sessions(), before, "{args:?}: no hook ran");
                    if name == "cursor" {
                        assert!(err.contains("has no harness `cursor`"), "{args:?}: {err}");
                    } else if after_event {
                        assert!(
                            err.contains("write --harness before the event"),
                            "{args:?}: {err}"
                        );
                    }
                    if name == "codex" && db_at != "none" {
                        assert!(err.contains("--db"), "{args:?}: clap's refusal: {err}");
                    }
                }
            }
        }
    }
}

/// #648 (review of 83e0bb5): a hook given a database that is not there,
/// with `--db` (before the command, or at the end of the line, after the
/// event: `nomd hook --harness codex prompt --db <missing>`, a line clap
/// takes) or `NOMD_DB`, fails as Claude Code's does, whatever the harness
/// (decision #200: a `--db` that does not exist is an error someone fixes
/// on the spot): the message's hook blocks (2), the others fail without
/// blocking (1), the path named on stderr and nothing on stdout. It is not
/// a line clap refused, which names a harness and never blocks
/// (`hook::refused`). Nothing is created at the path, and the database
/// found otherwise is left alone.
#[test]
fn a_hook_given_a_database_that_is_not_there_fails_as_claude_codes_does() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let missing = d.join("elsewhere").join("state.db");
    let path = missing.to_str().unwrap();
    let cwd = d.to_str().unwrap();
    let inputs = [
        (
            "prompt",
            json!({"session_id": "s", "cwd": cwd, "prompt": [{"type": "text", "text": "hi"}]}),
        ),
        (
            "session-start",
            json!({"session_id": "s", "cwd": cwd, "source": "startup"}),
        ),
        ("stop", json!({"session_id": "s", "cwd": cwd})),
        (
            "pre-tool-use",
            json!({"session_id": "s", "cwd": cwd, "tool_name": "mcp__nomd__todo",
                   "tool_use_id": "tu_1", "tool_call_id": "tc_1"}),
        ),
    ];
    for harness in [
        None,
        Some("codex"),
        Some("kimi"),
        Some("opencode"),
        Some("zcode"),
    ] {
        for given in ["--db before", "--db at the end", "NOMD_DB"] {
            for (event, input) in &inputs {
                let mut args = Vec::new();
                if given == "--db before" {
                    args.extend(["--db", path]);
                }
                args.push("hook");
                if let Some(h) = harness {
                    args.extend(["--harness", h]);
                }
                args.push(event);
                if given == "--db at the end" {
                    args.extend(["--db", path]);
                }
                let env: &[(&str, &str)] = if given == "NOMD_DB" {
                    &[("NOMD_DB", path)]
                } else {
                    &[]
                };
                let out = run(d, &db, &args, &input.to_string(), env);
                let err = String::from_utf8_lossy(&out.stderr);
                let code = if *event == "prompt" { 2 } else { 1 };
                assert_eq!(out.status.code(), Some(code), "{args:?} ({given}): {err}");
                assert!(
                    err.contains(path) && err.contains("does not exist; run `nomd init`"),
                    "{args:?} ({given}): {err}"
                );
                assert!(out.stdout.is_empty(), "{args:?} ({given})");
            }
        }
    }
    assert!(!missing.exists(), "nothing made at the path given");
    assert!(!missing.parent().unwrap().exists());
    let sessions: i64 = open(&db)
        .connection()
        .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        sessions, 0,
        "no hook worked in the database found otherwise"
    );
}

/// #648: the agent's commands work in the session its harness names in the
/// environment (`harness::SESSION_ENV`): nomd's own variable first, then
/// Claude Code's, Kimi Code's, OpenCode's and Codex's (#649:
/// `CODEX_SESSION_ID`, its hooks' `session_id`, not a subagent's
/// `CODEX_THREAD_ID`); one set but blank is passed over. Of several
/// harnesses', the session opened last (#655).
#[test]
fn the_agents_commands_join_the_session_their_harness_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D", "E", "F", "G", "H"]);
    for (harness, session) in [
        (None, "cc-a"),
        (Some("kimi"), "kimi-b"),
        (Some("opencode"), "oc-c"),
        (Some("opencode"), "nd-d"),
        (Some("codex"), "019b-cx-e"),
    ] {
        let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
        hook(d, &db, harness, "session-start", &input);
    }
    for (item, env, holder) in [
        (1, &[("KIMI_CODE_SESSION_ID", "kimi-b")][..], "session-2"),
        (2, &[("OPENCODE_SESSION_ID", "oc-c")], "session-3"),
        (
            3,
            &[
                ("OPENCODE_SESSION_ID", "oc-c"),
                ("KIMI_CODE_SESSION_ID", "kimi-b"),
                ("CLAUDE_CODE_SESSION_ID", "cc-a"),
            ],
            "session-3",
        ),
        (
            4,
            &[
                ("CLAUDE_CODE_SESSION_ID", "cc-a"),
                ("NOMD_SESSION_ID", "nd-d"),
            ],
            "session-4",
        ),
        (
            5,
            &[
                ("OPENCODE_SESSION_ID", "oc-c"),
                ("KIMI_CODE_SESSION_ID", "kimi-b"),
            ],
            "session-3",
        ),
        (
            6,
            &[("NOMD_SESSION_ID", "  "), ("OPENCODE_SESSION_ID", "oc-c")],
            "session-3",
        ),
        (
            7,
            &[
                ("CODEX_THREAD_ID", "019b-sub"),
                ("CODEX_SESSION_ID", "019b-cx-e"),
            ],
            "session-5",
        ),
        (
            8,
            &[
                ("CODEX_SESSION_ID", "019b-cx-e"),
                ("OPENCODE_SESSION_ID", "oc-c"),
            ],
            "session-5",
        ),
    ] {
        let out = ok(d, &db, &["start", &item.to_string()], env);
        assert!(
            out.starts_with(&format!("#{item} -> in_progress, claimed by {holder}\n")),
            "{env:?}: {out}"
        );
    }
}

/// #655: a Kimi Code started from the shell of Claude Code's agent has both
/// variables: its agent's commands, the handoff too, work in Kimi Code's
/// session, opened last. Once that one ended, or when it is not open here,
/// the one still open; with none open, the first variable is the one named.
#[test]
fn a_harness_started_from_anothers_shell_works_in_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let input = |s: &str| json!({"session_id": s, "cwd": d.to_str().unwrap(), "source": "startup"});
    hook(d, &db, None, "session-start", &input("cc-out"));
    hook(d, &db, Some("kimi"), "session-start", &input("k-in"));
    let both = [
        ("CLAUDE_CODE_SESSION_ID", "cc-out"),
        ("KIMI_CODE_SESSION_ID", "k-in"),
    ];
    let start = |item: &str, env: &[(&str, &str)], holder: &str| {
        let out = ok(d, &db, &["start", item], env);
        let claimed = format!("#{item} -> in_progress, claimed by {holder}\n");
        assert!(out.starts_with(&claimed), "{out}");
    };
    start("1", &both, "session-2");
    let handoff = ["handoff", "--summary", "done", "--next", "more"];
    let out = ok(d, &db, &handoff, &both);
    assert!(out.starts_with("session 2 recorded"), "{out}");

    hook(d, &db, Some("kimi"), "session-end", &input("k-in"));
    start("2", &both, "session-1");
    hook(d, &db, None, "session-end", &input("cc-out"));
    let out = run(d, &db, &handoff, "", &both);
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(said.contains("a session of its own"), "{said}");
}

/// #648: the server's instructions point to the guide only where the start
/// hook of the harness that runs it brings the guide: Claude Code's hooks
/// in the worktree do not bring it to Codex.
#[test]
fn the_guide_goes_whole_to_a_harness_whose_start_hook_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init", "--hooks"], &[]);
    for (args, pointer) in [
        (&[][..], true),
        (&["--harness", "claude"], true),
        (&["--harness", "codex"], false),
        (&["--harness", "opencode"], false),
    ] {
        let (server, info) = Client::start(d, &db, args, &[]);
        let text = info["instructions"].as_str().unwrap();
        assert_eq!(
            text.contains("opens every session"),
            pointer,
            "{args:?}: {text}"
        );
        assert_eq!(
            text.contains("record_session"),
            !pointer,
            "{args:?}: {text}"
        );
        server.close();
    }
}

/// #648: only a transcript in Claude Code's format is noted, the one the
/// summarizer reads; another harness's session keeps its draft.
#[test]
fn only_claude_codes_transcript_is_noted() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    for (harness, session) in [
        (None, "cc-t"),
        (Some("codex"), "cx-t"),
        (Some("kimi"), "k-t"),
    ] {
        let input = json!({"session_id": session, "cwd": d.to_str().unwrap(),
                           "transcript_path": d.join(format!("{session}.jsonl")),
                           "prompt": "write the parser"});
        hook(d, &db, harness, "session-start", &input);
        hook(d, &db, harness, "prompt", &input);
    }
    let store = open(&db);
    let transcript = |ext: &str| -> Option<String> {
        store
            .connection()
            .query_row(
                "SELECT transcript FROM sessions WHERE external_id = ?1",
                [ext],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert!(transcript("cc-t").unwrap().ends_with("cc-t.jsonl"));
    assert_eq!(transcript("cx-t"), None);
    assert_eq!(transcript("k-t"), None);
}

/// #648: `init --harness` is repeatable; `claude` installs what `--hooks`
/// does, `codex` Codex's hooks and server (#649), `kimi` Kimi Code's server
/// and a plugin with its hooks (#650), `opencode` OpenCode's plugin (#651),
/// and a harness whose hooks
/// this nomd does not install gets the database and what is left to do,
/// with nothing of Claude Code's written. `--keep-auto-memory` is Claude
/// Code's.
#[test]
fn init_sets_up_each_harness_given() {
    let fresh = || tempfile::tempdir().unwrap();

    let dir = fresh();
    let d = dir.path();
    let db = d.join("state.db");
    let out = ok(
        d,
        &db,
        &[
            "init",
            "--harness",
            "codex",
            "--harness",
            "kimi",
            "--harness",
            "codex",
        ],
        &[],
    );
    assert!(out.starts_with("initialized: "), "{out}");
    assert_eq!(out.matches("Codex hooks installed").count(), 1, "{out}");
    assert!(!out.contains("Codex: this nomd does not install"), "{out}");
    assert!(d.join(".codex").join("hooks.json").is_file(), "{out}");
    assert!(out.contains("Kimi Code MCP server registered"), "{out}");
    assert!(out.contains("/plugins install "), "{out}");
    let mcp = std::fs::read_to_string(d.join(".kimi-code").join("mcp.json")).unwrap();
    assert!(mcp.contains("\"kimi\""), "{mcp}");
    let plugin = common::state_dir()
        .join("kimi-plugin")
        .join("kimi.plugin.json");
    assert!(plugin.is_file(), "{out}");
    assert!(!d.join(".claude").exists(), "{out}");
    assert!(db.is_file());

    let dir = fresh();
    let d = dir.path();
    let db = d.join("state.db");
    let out = ok(
        d,
        &db,
        &[
            "init",
            "--hooks",
            "--harness",
            "claude",
            "--harness",
            "opencode",
        ],
        &[],
    );
    assert_eq!(out.matches("hooks installed").count(), 1, "{out}");
    assert!(out.contains("OpenCode plugin installed"), "{out}");
    let settings = d.join(".claude").join("settings.local.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(
        v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["args"],
        json!(["hook", "prompt"])
    );
    assert_eq!(v["autoMemoryEnabled"], false);

    let dir = fresh();
    let d = dir.path();
    let db = d.join("state.db");
    ok(
        d,
        &db,
        &["init", "--harness", "claude", "--keep-auto-memory"],
        &[],
    );
    let v: Value = serde_json::from_str(
        &std::fs::read_to_string(d.join(".claude").join("settings.local.json")).unwrap(),
    )
    .unwrap();
    assert!(v["hooks"]["SessionStart"].is_array() && v.get("autoMemoryEnabled").is_none());

    let dir = fresh();
    let d = dir.path();
    let db = d.join("state.db");
    let out = run(
        d,
        &db,
        &["init", "--harness", "codex", "--keep-auto-memory"],
        "",
        &[],
    );
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--keep-auto-memory is about Claude Code")
    );
    let out = run(d, &db, &["init", "--keep-auto-memory"], "", &[]);
    assert_eq!(out.status.code(), Some(2), "clap's refusal, as before");
    let out = run(d, &db, &["init", "--harness", "cursor"], "", &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!db.exists(), "nothing made");
}

/// Every nomd of these tests comes from [`nomd_cmd`], out of the caller's
/// git environment and sessions, as in the other tests: any call of a
/// `command` (`common::command`, or `process::command`, the one way to
/// make one, #657) counts.
#[test]
fn every_nomd_of_these_tests_comes_from_nomd_cmd() {
    let source = common::source_of("harness");
    let count = |s: &str| source.matches(s).count();
    assert_eq!(count(concat!("command", "(")), 1);
    assert_eq!(count(concat!("common::comm", "and(env!(")), 1);
    assert_eq!(count(concat!("CARGO_BIN_", "EXE_")), 1);
    for other in [
        concat!("Command", "::new"),
        concat!("command", " as "),
        concat!("process", " as "),
    ] {
        assert_eq!(count(other), 0, "{other}");
    }
}

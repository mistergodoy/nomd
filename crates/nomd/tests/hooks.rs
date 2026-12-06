//! `nomd hook <event>` the way Claude Code runs it: event JSON on stdin,
//! JSON on stdout, exit code as the verdict.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use nomd_core::{Actor, Kind, NewItem, Store, session_holder};
use serde_json::{Value, json};

fn nomd(dir: &Path, db: &Path, args: &[&str], stdin: &str) -> Output {
    nomd_as(dir, db, args, stdin, None)
}

/// Runs nomd as Claude Code runs the agent's commands: with its session id
/// in the environment.
fn nomd_as(dir: &Path, db: &Path, args: &[&str], stdin: &str, session: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nomd"));
    cmd.env_remove("CLAUDE_CODE_SESSION_ID");
    if let Some(s) = session {
        cmd.env("CLAUDE_CODE_SESSION_ID", s);
    }
    let mut child = cmd
        .args(args)
        .current_dir(dir)
        .env("NOMD_DB", db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn ok(dir: &Path, db: &Path, args: &[&str]) -> String {
    let out = nomd(dir, db, args, "");
    assert!(
        out.status.success(),
        "nomd {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn ok_as(dir: &Path, db: &Path, args: &[&str], session: &str) -> String {
    let out = nomd_as(dir, db, args, "", Some(session));
    assert!(
        out.status.success(),
        "nomd {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Runs a hook; returns its stdout parsed (Null when empty).
fn hook(dir: &Path, db: &Path, event: &str, input: Value) -> Value {
    let out = nomd(dir, db, &["hook", event], &input.to_string());
    assert!(
        out.status.success(),
        "hook {event}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("hook {event} stdout ({e}): {text}"))
    }
}

fn context(v: &Value) -> &str {
    v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or("")
}

#[test]
fn install_merges_into_existing_settings() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        r#"{"permissions":{"allow":["Bash(ls)"]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo bye"}]}]}}"#,
    )
    .unwrap();

    assert!(ok(d, &db, &["init", "--hooks"]).contains("hooks installed"));
    assert!(ok(d, &db, &["init", "--hooks"]).contains("hooks already installed"));

    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["permissions"]["allow"][0], "Bash(ls)");
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["permissions", "hooks", "autoMemoryEnabled"],
        "key order kept"
    );
    assert_eq!(v["autoMemoryEnabled"], false);
    let stop = v["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2, "existing hook kept: {stop:?}");
    assert_eq!(stop[0]["hooks"][0]["command"], "echo bye");
    for (event, arg) in [
        ("SessionStart", "session-start"),
        ("UserPromptSubmit", "prompt"),
        ("Stop", "stop"),
        ("SessionEnd", "session-end"),
    ] {
        let groups = v["hooks"][event].as_array().unwrap();
        let cmd = &groups.last().unwrap()["hooks"][0]["command"];
        assert_eq!(cmd, &json!(format!("nomd hook {arg}")), "{event}");
    }
}

#[test]
fn session_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    ok(
        d,
        &db,
        &["add", "Parser drops BOM", "--body", "seen on Windows files"],
    );
    let cwd = d.to_str().unwrap();
    let input = |extra: Value| {
        let mut v = json!({"session_id": "claude-1", "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };

    let start = hook(d, &db, "session-start", input(json!({"source": "startup"})));
    assert_eq!(start["hookSpecificOutput"]["hookEventName"], "SessionStart");
    assert!(context(&start).contains("Answer in Portuguese"), "{start}");

    let p = hook(d, &db, "prompt", input(json!({"prompt": "look at #1"})));
    assert_eq!(p["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    assert!(context(&p).contains("seen on Windows files"), "{p}");
    assert!(
        !context(&p).contains("Answer in Portuguese"),
        "already given: {p}"
    );
    assert_eq!(
        hook(d, &db, "prompt", input(json!({"prompt": "look at #1"}))),
        Value::Null,
        "nothing new"
    );

    // Nothing written yet: Stop lets the agent stop.
    assert_eq!(hook(d, &db, "stop", input(json!({}))), Value::Null);

    // The MCP server of the same worktree joins the hook's session; its
    // writes make Stop ask for a handoff.
    let mut mcp = Store::open(&db, Actor::default()).unwrap();
    let sid = mcp.ensure_session().unwrap();
    let id = mcp.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    mcp.claim(id, &session_holder(sid)).unwrap();
    let stop = hook(d, &db, "stop", input(json!({})));
    assert_eq!(stop["decision"], "block", "{stop}");
    assert!(stop["reason"].as_str().unwrap().contains("record_session"));
    assert_eq!(
        hook(d, &db, "stop", input(json!({"stop_hook_active": true}))),
        Value::Null,
        "no loop"
    );
    mcp.record_session("did x", "do y").unwrap();
    assert_eq!(hook(d, &db, "stop", input(json!({}))), Value::Null);

    // After a compaction the start context comes back in full.
    let again = hook(d, &db, "session-start", input(json!({"source": "compact"})));
    assert!(context(&again).contains("Answer in Portuguese"), "{again}");

    hook(
        d,
        &db,
        "session-end",
        input(json!({"reason": "prompt_input_exit"})),
    );
    let s = mcp.get_session(sid).unwrap().unwrap();
    assert!(s.ended_at.is_some());
    assert_eq!(mcp.get_item(id).unwrap().claimed_by, None, "claim released");
}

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

#[test]
fn auto_memory_choice_is_respected() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");

    ok(d, &db, &["init", "--hooks", "--keep-auto-memory"]);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert!(v.get("autoMemoryEnabled").is_none(), "{v}");

    // An explicit value is never overwritten.
    std::fs::write(&settings, r#"{"autoMemoryEnabled": true}"#).unwrap();
    ok(d, &db, &["init", "--hooks"]);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["autoMemoryEnabled"], true);
}

#[test]
fn cli_run_by_the_agent_belongs_to_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let input = json!({"session_id": "cc-1", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());

    ok(d, &db, &["add", "typed by a person"]);
    ok_as(d, &db, &["add", "added by the agent"], "cc-1");
    ok_as(d, &db, &["add", "unknown session"], "cc-404");
    // `context` only previews: it joins nothing and records nothing.
    ok_as(d, &db, &["context", "--prompt", "#1"], "cc-1");
    ok_as(d, &db, &["show", "1"], "cc-1");

    let store = Store::open(&db, Actor::default()).unwrap();
    let conn = store.connection();
    let sid: i64 = conn
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let creator = |item: i64| -> Option<i64> {
        conn.query_row(
            "SELECT session_id FROM events
              WHERE target_type = 'item' AND target_id = ?1 AND action = 'create'",
            [item.to_string()],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        (creator(1), creator(2), creator(3)),
        (None, Some(sid), None)
    );
    let recorded: Vec<(String, i64)> = conn
        .prepare("SELECT origin, target_id FROM injections WHERE session_id = ?1")
        .unwrap()
        .query_map([sid], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(recorded, [("pulled".to_owned(), 1)], "show is a pull");

    // The agent wrote through the CLI: Stop asks for the handoff.
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    assert!(stop["reason"].as_str().unwrap().contains("nomd handoff"));
    // Without the MCP tools, the handoff goes through the CLI too.
    assert!(
        ok_as(
            d,
            &db,
            &[
                "handoff",
                "--summary",
                "added an item",
                "--next",
                "review it"
            ],
            "cc-1"
        )
        .contains(&format!("session {sid} recorded"))
    );
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);
    assert!(ok(d, &db, &["handoff"]).contains("review it"));

    // An ended session is not joined again.
    hook(d, &db, "session-end", input);
    ok_as(d, &db, &["add", "after the end"], "cc-1");
    assert_eq!(creator(4), None);
}

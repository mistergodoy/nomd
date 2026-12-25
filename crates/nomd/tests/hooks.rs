//! `nomd hook <event>` the way Claude Code runs it: event JSON on stdin,
//! JSON on stdout, exit code as the verdict.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::{NO_GIT_CONFIG, without_callers_git_env};
use nomd_core::{Actor, Kind, NewItem, Store, process, session_holder};
use serde_json::{Value, json};

fn nomd(dir: &Path, db: &Path, args: &[&str], stdin: &str) -> Output {
    nomd_as(dir, db, args, stdin, None)
}

/// The nomd binary, out of the git environment of whoever runs the tests
/// (`without_callers_git_env`). Every nomd of these tests comes from here
/// (#420, from its third review), as
/// `every_nomd_and_git_of_these_tests_is_made_out_of_the_callers_git_environment`
/// requires: a `GIT_DIR` that reached one would send its git reads to
/// another repository, and a hook given no database (`NOMD_DB`) would find
/// the one of that repository and write in it.
fn nomd_cmd() -> Command {
    let mut cmd = process::command(env!("CARGO_BIN_EXE_nomd"));
    without_callers_git_env(&mut cmd);
    let own = state_dir();
    cmd.env("NOMD_STATE_DIR", &own);
    // The user's `~/.claude/settings.json`, where the hooks are looked for
    // too (#202), is not the developer's (#419).
    cmd.env("USERPROFILE", &own).env("HOME", &own);
    // The start's slow checks run in it, not in a process left running
    // (#706), but where a test is about that.
    cmd.env("NOMD_UPKEEP", "wait");
    cmd
}

/// nomd's folder of the user (`NOMD_STATE_DIR`, #449), one per test (its
/// thread, gone with it): the databases each session works in are noted
/// there, and tests running at the same time with the same session ids
/// would mark each other's databases at a compaction. Nor do the tests
/// write in the user's own.
fn state_dir() -> std::path::PathBuf {
    thread_local! {
        static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
    }
    DIR.with(|d| d.path().to_owned())
}

/// Runs nomd as Claude Code runs the agent's commands: with its session id
/// in the environment.
fn nomd_as(dir: &Path, db: &Path, args: &[&str], stdin: &str, session: Option<&str>) -> Output {
    nomd_env(dir, db, args, stdin, session, &[])
}

/// Like `nomd_as`, with more environment, which wins over `db`. The
/// automatic handoff's model is off unless `env` turns it on.
fn nomd_env(
    dir: &Path,
    db: &Path,
    args: &[&str],
    stdin: &str,
    session: Option<&str>,
    env: &[(&str, &str)],
) -> Output {
    let mut cmd = nomd_cmd();
    cmd.env_remove("CLAUDE_CODE_SESSION_ID");
    // Only Claude Code's hooks have it (#519, `nomd` alone).
    cmd.env_remove("CLAUDE_PROJECT_DIR");
    cmd.env("NOMD_SUMMARY", "off");
    cmd.env("NOMD_RELEVANCE", "off");
    cmd.env("NOMD_KIND_JUDGE", "off");
    cmd.env("NOMD_DB", db);
    for (k, v) in env {
        cmd.env(k, v);
    }
    if let Some(s) = session {
        cmd.env("CLAUDE_CODE_SESSION_ID", s);
    }
    let mut child = cmd
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(&mut child, stdin);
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
    for (event, arg) in EVENTS {
        let groups = v["hooks"][event].as_array().unwrap();
        // Exec form (#519): Claude Code starts nomd with no shell.
        assert_eq!(
            groups.last().unwrap()["hooks"][0],
            json!({"type": "command", "command": "nomd", "args": ["hook", arg], "timeout": 30}),
            "{event}"
        );
    }
    // Only nomd's own tools: the hook records which subagent called (#146).
    assert_eq!(
        v["hooks"]["PreToolUse"][0]["matcher"],
        json!("mcp__nomd__.*")
    );
    assert!(v["hooks"]["Stop"][1].get("matcher").is_none());
}

/// #375: a settings file with a byte order mark (what `Set-Content
/// -Encoding UTF8` writes in PowerShell 5.1), empty or only whitespace
/// takes the hooks, read as Claude Code reads it, and keeps its mark. One
/// the hooks cannot go into stops `init --hooks` before anything is made:
/// no database, the file as it was, and the message says so.
#[test]
fn init_hooks_reads_the_settings_as_claude_code_does() {
    let permissions = r#"{"permissions":{"allow":["Bash(ls)"]}}"#;
    for (raw, bom) in [
        (format!("\u{feff}{permissions}"), true),
        (format!("\u{feff}\r\n{permissions}\r\n"), true),
        (String::new(), false),
        ("\u{feff}".to_owned(), true),
        (" \r\n\t".to_owned(), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        let settings = d.join(".claude").join("settings.local.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, &raw).unwrap();
        let out = ok(d, &db, &["init", "--hooks"]);
        assert!(out.contains("hooks installed"), "{raw:?}: {out}");
        let text = std::fs::read_to_string(&settings).unwrap();
        assert_eq!(text.starts_with('\u{feff}'), bom, "{raw:?}: {text}");
        let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
        assert!(v["hooks"]["SessionStart"].is_array(), "{raw:?}: {v}");
        if raw.contains("permissions") {
            assert_eq!(v["permissions"]["allow"][0], "Bash(ls)", "{raw:?}");
        }
        let again = ok(d, &db, &["init", "--hooks"]);
        assert!(
            again.contains("hooks already installed"),
            "{raw:?}: {again}"
        );
    }

    for (raw, why) in [
        (r#"{"permissions":"#, "is not valid JSON"),
        ("\u{feff}[]", "the settings file is not a JSON object"),
        (
            r#"{"hooks":[]}"#,
            "\"hooks\" in the settings file is not a JSON object",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        let settings = d.join(".claude").join("settings.local.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, raw).unwrap();
        let out = nomd(d, &db, &["init", "--hooks"], "");
        assert!(!out.status.success(), "{raw:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("the hooks were not installed, and nothing was changed"),
            "{raw:?}: {err}"
        );
        assert!(err.contains(why), "{raw:?}: {err}");
        assert!(out.stdout.is_empty(), "{raw:?}");
        assert!(!db.exists(), "no database made: {raw:?}");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), raw);
    }
}

/// The events `init --hooks` installs: Claude Code's name, nomd's word.
const EVENTS: [(&str, &str); 8] = [
    ("SessionStart", "session-start"),
    ("UserPromptSubmit", "prompt"),
    ("Stop", "stop"),
    ("PreCompact", "pre-compact"),
    ("PreToolUse", "pre-tool-use"),
    ("SubagentStart", "subagent-start"),
    ("SubagentStop", "subagent-stop"),
    ("SessionEnd", "session-end"),
];

/// #519: an install in shell form (`"command": "nomd hook <event>"`, what
/// `init --hooks` wrote before) moves to exec form in place, not beside it:
/// the two forms are two commands, and Claude Code would run both. Its
/// other fields and the user's own hooks stay where they were; the groups of
/// the shell tools move too.
#[test]
fn an_install_in_shell_form_moves_to_exec_form() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let shell = |arg: &str| json!({"type": "command", "command": format!("nomd hook {arg}"), "timeout": 30});
    let exec = |arg: &str| json!({"type": "command", "command": "nomd", "args": ["hook", arg], "timeout": 30});
    let mut hooks = serde_json::Map::new();
    for (event, arg) in EVENTS {
        hooks.insert(event.to_owned(), json!([{"hooks": [shell(arg)]}]));
    }
    hooks["PreToolUse"] = json!([
        {"matcher": "mcp__nomd__.*", "hooks": [shell("pre-tool-use")]},
        {"matcher": "Bash", "hooks": [shell("pre-tool-use")]},
        {"matcher": "PowerShell", "hooks": [shell("pre-tool-use")]},
        {"matcher": "Monitor", "hooks": [shell("pre-tool-use")]},
    ]);
    let echo = json!({"type": "command", "command": "echo bye"});
    hooks["Stop"] = json!([{"hooks": [echo, shell("stop")]}]);
    std::fs::write(
        &settings,
        json!({"hooks": hooks, "autoMemoryEnabled": false}).to_string(),
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("11 nomd hook(s) moved to exec form"), "{out}");
    assert!(!out.contains("hooks installed"), "nothing added: {out}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    for (event, arg) in EVENTS {
        let want = match event {
            "Stop" => json!([{"hooks": [echo, exec(arg)]}]),
            "PreToolUse" => json!([
                {"matcher": "mcp__nomd__.*", "hooks": [exec(arg)]},
                {"matcher": "Bash", "hooks": [exec(arg)]},
                {"matcher": "PowerShell", "hooks": [exec(arg)]},
                {"matcher": "Monitor", "hooks": [exec(arg)]},
            ]),
            _ => json!([{"hooks": [exec(arg)]}]),
        };
        assert_eq!(v["hooks"][event], want, "{event}");
    }
    // `args` right after `command`, where a reader looks for it.
    let keys: Vec<&String> = v["hooks"]["SessionStart"][0]["hooks"][0]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["type", "command", "args", "timeout"]);
    assert!(ok(d, &db, &["init", "--hooks"]).contains("hooks already installed"));
}

/// #519: a Claude Code older than 2.1.139 does not know `args`, and would
/// run an exec-form hook's `command` alone, `nomd`, through the shell.
/// From a hook (`CLAUDE_PROJECT_DIR`, the event's JSON on stdin) that is
/// the hook of the event the input names, not clap's 2, which would bar
/// the message and keep the agent from stopping. Elsewhere, clap's help
/// as before.
#[test]
fn nomd_alone_from_a_hook_is_the_hook_its_input_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    let from_hook = [("CLAUDE_PROJECT_DIR", cwd)];
    let alone = |input: &Value| nomd_env(d, &db, &[], &input.to_string(), None, &from_hook);
    let succeeds = |input: Value| {
        let out = alone(&input);
        assert!(
            out.status.success(),
            "{input}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{input} ({e}): {text}"))
        }
    };
    let input = |event: &str, more: Value| {
        let mut v = json!({"hook_event_name": event, "session_id": "cc-1", "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };

    let p = succeeds(input("UserPromptSubmit", json!({"prompt": "look at #1"})));
    assert_eq!(p["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    assert!(context(&p).contains("Parser drops BOM"), "{p}");
    succeeds(input(
        "PreToolUse",
        json!({"tool_name": "mcp__nomd__show", "tool_input": {"id": 1}, "tool_use_id": "toolu_1"}),
    ));
    let query = |sql: &str| -> i64 {
        let store = Store::open(&db, Actor::default()).unwrap();
        store.connection().query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let calls = "SELECT count(*) FROM tool_calls WHERE tool_use_id = 'toolu_1'";
    assert_eq!(query(calls), 1, "the PreToolUse hook recorded the call");
    succeeds(input("Stop", json!({"stop_hook_active": false})));
    succeeds(input("SessionEnd", json!({"reason": "other"})));
    let ended = "SELECT count(*) FROM sessions WHERE external_id = 'cc-1' AND ended_at IS NOT NULL";
    assert_eq!(query(ended), 1, "the SessionEnd hook ran");

    // Input that names no event of nomd's: clap's message, and 1, which
    // blocks nothing.
    for bad in [
        json!({"session_id": "cc-1"}),
        input("Notification", json!({})),
    ] {
        let out = alone(&bad);
        assert_eq!(out.status.code(), Some(1), "{bad}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Usage"),
            "{bad}"
        );
    }
    // Not from a hook: clap's help and its 2, as before.
    let out = nomd(d, &db, &[], &input("Stop", json!({})).to_string());
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage"));
}

/// A message Claude Code writes itself (a subagent's report, a task's
/// notification) reaches UserPromptSubmit like the user's, but picks no
/// context and is not the session's last request (#147).
#[test]
fn an_automatic_message_gets_no_context() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &["add", "Parser drops BOM", "--body", "seen on Windows"],
    );
    let cwd = d.to_str().unwrap();
    let prompt = |text: &str| {
        hook(
            d,
            &db,
            "prompt",
            json!({"session_id": "claude-1", "cwd": cwd, "prompt": text}),
        )
    };
    let p = prompt("look at #1");
    assert!(context(&p).contains("Parser drops BOM"), "{p}");
    ok(
        d,
        &db,
        &["add", "Lexer is slow", "--body", "seen on big files"],
    );
    for text in [
        "<agent-message from=\"a1\">\n[Subagent hand-back] created #2, see #1</agent-message>",
        "  <task-notification>\n<task-id>a1</task-id> #2 done</task-notification>",
        "[SYSTEM NOTIFICATION - NOT USER INPUT] #2",
    ] {
        assert_eq!(prompt(text), Value::Null, "{text}");
    }
    let s = Store::open(&db, nomd_core::Actor::default()).unwrap();
    let last: String = s
        .connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(last, "look at #1");
    // The user's own message still gets it.
    assert!(context(&prompt("and #2?")).contains("seen on big files"));
}

/// A subagent's conversation starts with the subagent guide, recorded as
/// its own; when it stops, its claims go (#150).
#[test]
fn a_subagent_gets_its_guide_and_its_claims_end_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let sub = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-1",
                     "agent_type": "general-purpose"});
    let out = hook(d, &db, "subagent-start", sub.clone());
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "SubagentStart");
    assert!(context(&out).contains("You are a subagent"), "{out}");
    // No review round open: no word of rounds (#431).
    assert!(!context(&out).contains("round"), "{out}");
    // With one open, where its findings go; closed, nothing again.
    ok(d, &db, &["round", "open", "--for", "1"]);
    let other = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-2",
                       "agent_type": "general-purpose"});
    let out = hook(d, &db, "subagent-start", other.clone());
    assert!(
        context(&out).contains(
            "- Review round 1 (for #1) is open: if you review for it, each finding goes to \
             `nomd round add 1`"
        ),
        "{out}"
    );
    ok(d, &db, &["round", "close", "1"]);
    assert!(!context(&hook(d, &db, "subagent-start", other)).contains("round"));
    // Without an agent id (never sent so): nothing.
    assert_eq!(
        hook(
            d,
            &db,
            "subagent-start",
            json!({"session_id": "claude-1", "cwd": cwd})
        ),
        Value::Null
    );

    let mut s = Store::open(&db, Actor::default()).unwrap();
    let (sid, agent): (i64, Option<String>) = s
        .connection()
        .query_row(
            "SELECT session_id, agent FROM injections WHERE via = 'SubagentStart'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(agent.as_deref(), Some("agent-1"));
    s.claim(1, &nomd_core::conversation_holder(sid, Some("agent-1")))
        .unwrap();
    drop(s);

    assert_eq!(hook(d, &db, "subagent-stop", sub), Value::Null);
    let s = Store::open(&db, Actor::default()).unwrap();
    assert_eq!(s.get_item(1).unwrap().claimed_by, None);
}

/// #285: the start of a session ends a dead one and releases its claims,
/// and the end of a session releases its own. Neither is the work of the
/// session whose hook did it: one that only answered a question is not
/// asked for a handoff and leaves none, and one resumed with nothing new
/// is not asked again and keeps the handoff that names what it held.
#[test]
fn what_nomd_writes_in_a_sessions_name_is_not_its_work() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    let input = |session: &str, extra: Value| {
        let mut v = json!({"session_id": session, "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let startup = json!({"source": "startup"});
    let end = json!({"reason": "prompt_input_exit"});
    let handoff = |session: &str| -> (Option<String>, Option<String>) {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.query_row(
            "SELECT summary, next_step FROM sessions WHERE external_id = ?1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };

    // A session takes #1 and dies; two days go by.
    hook(
        d,
        &db,
        "session-start",
        input("claude-dead", startup.clone()),
    );
    let mut s = Store::open(&db, Actor::default()).unwrap();
    let dead = s.attach_session("claude-dead").unwrap().unwrap();
    s.claim(1, &session_holder(dead)).unwrap();
    s.connection()
        .execute_batch(&format!(
            "UPDATE sessions SET activity_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days')
              WHERE id = {dead};
             UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days')
              WHERE session_id = {dead};"
        ))
        .unwrap();
    drop(s);

    // The next one only asks a question; its start ends the dead one.
    hook(d, &db, "session-start", input("claude-new", startup));
    let q = json!({"prompt": "what does verify check?"});
    hook(d, &db, "prompt", input("claude-new", q));
    assert_eq!(
        hook(d, &db, "stop", input("claude-new", json!({}))),
        Value::Null
    );
    hook(d, &db, "session-end", input("claude-new", end.clone()));
    assert_eq!(handoff("claude-new"), (None, None));
    let (_, next) = handoff("claude-dead");
    let next = next.unwrap();
    assert!(next.contains("continue #1"), "{next}");

    // The dead one is resumed and only answers a question.
    let resume = json!({"source": "resume"});
    hook(d, &db, "session-start", input("claude-dead", resume));
    let q = json!({"prompt": "where were we?"});
    hook(d, &db, "prompt", input("claude-dead", q));
    assert_eq!(
        hook(d, &db, "stop", input("claude-dead", json!({}))),
        Value::Null
    );
    hook(d, &db, "session-end", input("claude-dead", end));
    assert_eq!(handoff("claude-dead").1.as_deref(), Some(next.as_str()));
}

/// The PreToolUse hook on nomd's tools records which conversation makes
/// each call, the main one's too (#146, #254); the end of a subagent, or
/// of the session, deletes the record of its calls (#336).
#[test]
fn every_nomd_call_is_recorded_until_its_conversation_ends() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let call = |session: &str, id: Option<&str>, agent: Option<&str>| {
        let mut input = json!({"session_id": session, "cwd": cwd,
                               "tool_name": "mcp__nomd__show", "tool_input": {"id": 1}});
        if let Some(id) = id {
            input["tool_use_id"] = json!(id);
        }
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
            input["agent_type"] = json!("general-purpose");
        }
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    call("claude-1", Some("tu-main"), None);
    call("claude-1", Some("tu-sub"), Some("agent-1"));
    // A session the hooks did not open, or a call without an id: nothing.
    call("unknown", Some("tu-other"), None);
    call("claude-1", None, None);
    let calls = || -> Vec<(String, Option<String>)> {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.prepare(
            "SELECT t.tool_use_id || ' ' || s.external_id, t.agent_id
               FROM tool_calls t JOIN sessions s ON s.id = t.session_id
              ORDER BY t.tool_use_id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(
        calls(),
        [
            ("tu-main claude-1".to_owned(), None),
            ("tu-sub claude-1".to_owned(), Some("agent-1".to_owned())),
        ]
    );
    let sub = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-1"});
    assert_eq!(hook(d, &db, "subagent-stop", sub), Value::Null);
    assert_eq!(calls(), [("tu-main claude-1".to_owned(), None)]);
    hook(
        d,
        &db,
        "session-end",
        json!({"session_id": "claude-1", "cwd": cwd, "reason": "clear"}),
    );
    assert_eq!(calls(), []);
}

/// #525: the nomd a subagent runs in the shell is that subagent's. The
/// hook before the command records whose each run of nomd in it is, and
/// the nomd takes it by its command line: what it gives goes to the
/// subagent's conversation (the main one still gets the item whole), and
/// its line in the session's log names the subagent. Without a record (no
/// hook on shell commands), the main conversation's, as before; a record
/// whose nomd never ran goes with its subagent.
#[test]
fn the_nomd_a_subagent_runs_in_the_shell_is_its_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let before = |agent: Option<&str>, tool: &str, command: &str| {
        let mut input = json!({"session_id": "claude-1", "cwd": cwd, "tool_name": tool,
                               "tool_input": {"command": command}, "tool_use_id": "toolu_1"});
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
            input["agent_type"] = json!("general-purpose");
        }
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    let show = || ok_as(d, &db, &["show", "1"], "claude-1");
    let rows = || -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT count(*) FROM shell_calls", [], |r| r.get(0))
            .unwrap()
    };

    before(
        Some("agent-1"),
        "Bash",
        "cd /x && nomd show 1 2>&1 | head -40",
    );
    assert_eq!(rows(), 1);
    let whole = show();
    assert!(whole.contains("Parser drops BOM"), "{whole}");
    assert_eq!(rows(), 0, "taken by the nomd it started");
    // The subagent has it now: only what changed.
    before(Some("agent-1"), "Bash", "nomd show 1");
    let again = show();
    assert!(again.len() < whole.len(), "{again}");
    // The main conversation never got it (no record: its own command).
    assert_eq!(show(), whole);
    // Another subagent, in PowerShell.
    before(
        Some("agent-2"),
        "PowerShell",
        "& nomd show 1 | Select-Object -First 5",
    );
    assert_eq!(show(), whole);

    let c = rusqlite::Connection::open(&db).unwrap();
    let agents: Vec<Option<String>> = c
        .prepare("SELECT agent FROM calls WHERE via = 'cli' ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let (one, two) = (Some("agent-1".to_owned()), Some("agent-2".to_owned()));
    assert_eq!(agents, [one.clone(), one, None, two]);

    // A run of nomd that never ran goes with its subagent.
    before(Some("agent-3"), "Bash", "false && nomd ls");
    assert_eq!(rows(), 1);
    let sub = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-3"});
    assert_eq!(hook(d, &db, "subagent-stop", sub), Value::Null);
    assert_eq!(rows(), 0);
}

/// #720: two conversations wait to run the same line, one that has the
/// item and one that never got it. Whichever nomd runs first, both give the
/// item whole; the next line, of one alone, only what changed.
#[test]
fn two_conversations_with_the_same_line_get_the_item_whole() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let before = |agent: &str, command: &str| {
        let input = json!({"session_id": "claude-1", "cwd": cwd, "tool_name": "Bash",
                           "tool_input": {"command": command}, "tool_use_id": "toolu_1",
                           "agent_id": agent, "agent_type": "general-purpose"});
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    let run = |args: &[&str]| ok_as(d, &db, args, "claude-1");
    let show = || run(&["show", "1"]);

    before("agent-1", "nomd show 1");
    let whole = show();
    before("agent-1", "nomd show 1");
    assert!(show().len() < whole.len(), "agent-1 has it");

    // The row left for the second nomd is agent-1's, which has the item.
    before("agent-1", "nomd show 1");
    before("agent-2", "nomd show 1");
    assert_eq!(show(), whole);
    assert_eq!(show(), whole, "the second sees one row, marked");
    // The first nomd takes the row of the one that has it.
    before("agent-3", "nomd show 1");
    before("agent-1", "nomd show 1");
    assert_eq!(show(), whole);
    assert_eq!(show(), whole);
    // One alone again.
    before("agent-1", "nomd show 1");
    assert!(show().len() < whole.len());

    // `start` too: the item whole, with its body.
    ok(d, &db, &["add", "Lexer", "--body", "loses the last token"]);
    before("agent-1", "nomd show 2");
    run(&["show", "2"]);
    before("agent-2", "nomd start 2");
    before("agent-1", "nomd start 2");
    let started = run(&["start", "2"]);
    assert!(started.contains("loses the last token"), "{started}");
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
    ok(d, &db, &["brief", "--set", "A parser for config files."]);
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
    assert!(
        context(&start).contains("A parser for config files"),
        "{start}"
    );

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

    // A resume keeps the conversation (#83): the guide, the brief and what
    // was given are not sent again; a rule added since is.
    assert_eq!(
        hook(d, &db, "session-start", input(json!({"source": "resume"}))),
        Value::Null,
        "resume: nothing new"
    );
    ok(d, &db, &["rule", "add", "Keep commits small", "--always"]);
    let resumed = hook(d, &db, "session-start", input(json!({"source": "resume"})));
    let r = context(&resumed);
    assert!(r.contains("Keep commits small"), "{resumed}");
    assert!(
        !r.contains("Answer in Portuguese")
            && !r.contains("A parser for config files")
            && !r.contains("memory lives in the nomd database"),
        "{resumed}"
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
    let reason = stop["reason"].as_str().unwrap();
    assert!(reason.contains("record_session"));
    assert!(!reason.contains("  "), "runs of spaces in {reason:?}");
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
    assert!(
        context(&again).contains("A parser for config files"),
        "{again}"
    );

    hook(
        d,
        &db,
        "session-end",
        input(json!({"reason": "prompt_input_exit"})),
    );
    let s = mcp.get_session(sid).unwrap().unwrap();
    assert!(s.ended_at.is_some());
    assert_eq!(mcp.get_item(id).unwrap().claimed_by, None, "claim released");

    // Each entry says what brought it: the hook with its source, and the
    // message a prompt entry answered.
    let via: Vec<(String, Option<String>)> = mcp
        .connection()
        .prepare("SELECT via, message FROM injections WHERE session_id = ?1 ORDER BY id")
        .unwrap()
        .query_map([sid], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let first = |v: &str| via.iter().find(|(w, _)| w == v).cloned();
    assert_eq!(
        first("SessionStart startup"),
        Some(("SessionStart startup".into(), None)),
        "{via:?}"
    );
    assert_eq!(
        first("UserPromptSubmit"),
        Some(("UserPromptSubmit".into(), Some("look at #1".into()))),
        "{via:?}"
    );
    assert!(first("SessionStart resume").is_some(), "{via:?}");
    assert!(first("SessionStart compact").is_some(), "{via:?}");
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

/// #334: input serde_json refused failed the message's hook with 2, which
/// barred the message each time it was sent. Half of an emoji's UTF-16
/// pair, escaped alone, is U+FFFD, and a field in another shape is absent;
/// input that cannot be read at all fails without blocking (1).
#[test]
fn input_the_hook_cannot_read_never_bars_the_message() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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
    let store = Store::open(&db, Actor::default()).unwrap();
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

/// A git command for a test's own use, its fixture and its checks: out of
/// the git environment of whoever runs the tests and of the machine's git
/// configuration.
fn git_cmd() -> Command {
    let mut cmd = process::command("git");
    without_callers_git_env(&mut cmd);
    cmd
}

fn git(dir: &Path, args: &[&str]) {
    let ok = git_cmd()
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

/// 2001: a time no file of a repository made by a test has.
fn in_2001() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)
}

/// Takes the modification time of the directory `dir` back to 2001, and
/// gives it as the filesystem keeps it. A file created or removed in it
/// moves it again: `.git/index.lock` taken and let go moves the one of
/// `.git` even when git writes nothing (#420).
fn dir_back_to_2001(dir: &Path) -> std::time::SystemTime {
    #[cfg(windows)]
    let handle = {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_WRITE_ATTRIBUTES, to set its times; FILE_FLAG_BACKUP_SEMANTICS,
        // without which Windows opens no directory.
        std::fs::File::options()
            .access_mode(0x100)
            .custom_flags(0x0200_0000)
            .open(dir)
    };
    #[cfg(not(windows))]
    let handle = std::fs::File::open(dir);
    handle.unwrap().set_modified(in_2001()).unwrap();
    modified(dir)
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// Puts the modification time of the index `index` a day ahead, and gives
/// it as the filesystem keeps it. No file is then as new as the index, so
/// none of its entries is "racy", which makes `git status` with the locks
/// write it again with the same bytes (2.43, 2.52 and 2.55 do, with the
/// index no newer than a file); and an index written again, `index.lock`
/// renamed over it, has the time of the write.
fn index_ahead(index: &Path) -> std::time::SystemTime {
    let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(index)
        .unwrap()
        .set_modified(ahead)
        .unwrap();
    modified(index)
}

/// A repository with work of a branch that is gone, unmerged, which only
/// the slow checks find (#706); and its database.
fn repo_with_a_gone_branch(d: &Path) -> std::path::PathBuf {
    let db = d.join("state.db");
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(d, &db, &["init"]);
    git(d, &["switch", "-q", "-c", "gone"]);
    ok(d, &db, &["add", "Work of the branch"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "on gone"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "gone"]);
    db
}

/// Writes when the slow checks after a start were last asked for: `ago`
/// seconds before now, with no process running them.
fn upkeep_asked_for(db: &Path, ago: i64) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO meta(key, value)
             VALUES ('upkeep_since', CAST(strftime('%s', 'now') - ?1 AS TEXT))",
            [ago],
        )
        .unwrap();
}

/// #706: a session's start is to take under the 5 s Claude Code's desktop
/// app waits for it, and the Stop hook about 1 s. Not measured by the
/// clock, which tells more of what else the machine runs: git's processes,
/// most of the time of both, are counted (5 each, three of them side by
/// side; the start ran 12, and more for each branch), and the slow checks
/// are not among them. The checks are taken as still running, so that the
/// start leaves none whose git would be counted.
#[test]
fn the_start_and_the_stop_run_few_gits_and_no_slow_check() {
    let dir = tempfile::tempdir().unwrap();
    let d = &dir.path().join("repo");
    std::fs::create_dir_all(d).unwrap();
    let db = repo_with_a_gone_branch(d);
    upkeep_asked_for(&db, 0);
    let input = json!({"session_id": "cc-few", "cwd": d.to_str().unwrap(), "source": "startup"});
    for event in ["session-start", "stop"] {
        let trace = dir.path().join(format!("{event}.trace"));
        let env = [("GIT_TRACE", trace.to_str().unwrap()), ("NOMD_UPKEEP", "")];
        let args = ["hook", event];
        let out = nomd_env(d, &db, &args, &input.to_string(), None, &env);
        assert!(out.status.success(), "{event}: {out:?}");
        let trace = std::fs::read_to_string(&trace).unwrap();
        let gits: Vec<&str> = trace
            .lines()
            .filter_map(|l| l.split_once("trace: built-in: git ").map(|(_, c)| c))
            .collect();
        assert!((1..=5).contains(&gits.len()), "{event}: {gits:#?}");
        assert!(
            !gits.iter().any(|c| c.starts_with("worktree")),
            "{event}: {gits:#?}"
        );
    }
    // Nor the backup.
    assert!(!d.join("backups").exists());
}

/// #706: the start leaves the daily backup and the slow checks running
/// after it, and the next one gives what they found, until it is settled.
/// A run that never ended is said too, not lost.
#[test]
fn the_next_start_gives_what_the_slow_checks_found() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = repo_with_a_gone_branch(d);
    let start = |session: &str| -> String {
        let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
        let env = [("NOMD_UPKEEP", "")];
        let args = ["hook", "session-start"];
        let out = nomd_env(d, &db, &args, &input.to_string(), None, &env);
        assert!(out.status.success(), "{out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        context(&v).to_owned()
    };
    let gone = "gone is gone and not contained in the base";
    let first = start("cc-1");
    assert!(!first.contains("needs attention"), "{first}");

    // The process it left ends, and says so.
    let ended = || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'upkeep_notes')
                    AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'upkeep_since')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    };
    let wait = || {
        let from = std::time::Instant::now();
        while !ended() {
            assert!(
                from.elapsed().as_secs() < 120,
                "the slow checks never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    wait();
    assert_eq!(std::fs::read_dir(d.join("backups")).unwrap().count(), 1);

    // From here on taken as running: no start leaves a process.
    upkeep_asked_for(&db, 0);
    let second = start("cc-2");
    assert!(second.contains(gone), "{second}");
    ok(d, &db, &["branch", "discard", "gone", "--yes"]);
    let third = start("cc-3");
    assert!(!third.contains("needs attention"), "{third}");

    upkeep_asked_for(&db, 3600);
    let input = json!({"session_id": "cc-4", "cwd": d.to_str().unwrap()});
    let out = hook(d, &db, "session-start", input);
    assert!(
        !context(&out).contains("did not finish"),
        "waited for: {out}"
    );
    upkeep_asked_for(&db, 3600);
    let last = start("cc-5");
    assert!(last.contains("did not finish"), "{last}");
    // Tried again, and nothing outlives the test.
    wait();
}

/// A start of session `session` in `d` that leaves the slow checks running
/// after it, with more environment; its context.
fn start_not_waiting(d: &Path, db: &Path, session: &str, env: &[(&str, &str)]) -> String {
    let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
    let env = [&[("NOMD_UPKEEP", "")], env].concat();
    let args = ["hook", "session-start"];
    let out = nomd_env(d, db, &args, &input.to_string(), None, &env);
    assert!(out.status.success(), "{out:?}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    context(&v).to_owned()
}

/// The value of `key` in the `meta` of `db`.
fn meta_of(db: &Path, key: &str) -> Option<String> {
    use rusqlite::OptionalExtension as _;
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .unwrap()
}

/// Waits for the slow checks a start left running to end.
fn upkeep_ends(db: &Path) {
    let from = std::time::Instant::now();
    while meta_of(db, "upkeep_since").is_some() {
        assert!(
            from.elapsed().as_secs() < 120,
            "the slow checks never ended"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// #706, from its review: the start's hook ends, its output read to the
/// end, with the slow checks still running; and while they run, however
/// long ago they were asked for, another start neither runs them beside
/// nor says they did not finish. A process that comes too late, the checks
/// done, does nothing.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_start_ends_before_the_slow_checks_and_no_other_runs_beside_them() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = repo_with_a_gone_branch(d);
    // Stops at the slow checks, not where a start meets its message.
    let stop_there = || {
        let gates = Gates::new();
        gates.open("start-decides");
        gates.open("start-ends");
        gates
    };
    let gates = stop_there();
    start_not_waiting(d, &db, "cc-1", &[gates.env()]);
    gates.reached("upkeep-runs");
    assert!(meta_of(&db, "upkeep_since").is_some());
    assert_eq!(meta_of(&db, "upkeep_notes"), None);

    // Past the time a process has to start: it holds the lock.
    upkeep_asked_for(&db, 3600);
    let asked = meta_of(&db, "upkeep_since");
    let other = stop_there();
    let second = start_not_waiting(d, &db, "cc-2", &[other.env()]);
    assert!(!second.contains("did not finish"), "{second}");
    assert_eq!(meta_of(&db, "upkeep_since"), asked, "asked for again");
    // Nor one that was asked for all the same.
    let repo = d.to_str().unwrap();
    let args = ["upkeep", "--repo", repo];
    assert!(
        nomd_env(d, &db, &args, "", None, &[other.env()])
            .status
            .success()
    );
    assert!(!other.was_reached("upkeep-runs"));
    assert_eq!(meta_of(&db, "upkeep_since"), asked);

    gates.open("upkeep-runs");
    upkeep_ends(&db);
    let notes = meta_of(&db, "upkeep_notes").unwrap();
    assert!(notes.contains("gone is gone"), "{notes}");
    assert!(
        nomd_env(d, &db, &args, "", None, &[other.env()])
            .status
            .success()
    );
    assert!(!other.was_reached("upkeep-runs"));
}

/// #706, from its review: a database given by a relative path is the same
/// one for the process the start leaves, which runs in another folder.
#[test]
fn the_slow_checks_find_a_database_given_by_a_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q", "-b", "main"]);
    std::fs::create_dir(d.join("data")).unwrap();
    let db = d.join("data").join("state.db");
    ok(d, &db, &["init"]);
    start_not_waiting(d, Path::new("data/state.db"), "cc-1", &[]);
    upkeep_ends(&db);
    assert!(d.join("data").join("backups").exists());
    assert!(!d.join("data").join("data").exists());
}

/// #706, from its review: a base renamed since the last session is
/// followed by the start itself, not by the checks after it: the first
/// turn's writes are the base's, not pending. A base gone with no rename
/// is said by that same start.
#[test]
fn the_start_follows_a_renamed_base_before_the_first_turn() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = repo_with_a_gone_branch(d);
    ok(d, &db, &["branch", "discard", "gone", "--yes"]);
    git(d, &["branch", "-m", "main", "trunk"]);
    // Taken as running: the start leaves no process.
    upkeep_asked_for(&db, 0);
    start_not_waiting(d, &db, "cc-1", &[]);
    assert_eq!(meta_of(&db, "base_branch").as_deref(), Some("trunk"));
    // The backup came before the repair.
    let backup = std::fs::read_dir(d.join("backups")).unwrap();
    let backup = backup.last().unwrap().unwrap().path();
    assert_eq!(meta_of(&backup, "base_branch").as_deref(), Some("main"));

    git(d, &["switch", "-q", "--orphan", "other"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "other"]);
    git(d, &["branch", "-q", "-D", "trunk"]);
    let text = start_not_waiting(d, &db, "cc-2", &[]);
    assert!(
        text.contains("the base branch trunk is not in the repository"),
        "{text}"
    );
}

/// #706, from its review: a run outside git, which looks at no branch,
/// keeps what the last one found about them; and a branch back in the
/// repository is no longer said to be gone.
#[test]
fn what_the_slow_checks_found_is_neither_lost_nor_said_once_settled() {
    let dir = tempfile::tempdir().unwrap();
    let d = &dir.path().join("repo");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(d).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let db = repo_with_a_gone_branch(d);
    let gone = "gone is gone and not contained in the base";
    let start = |at: &Path, session: &str| {
        let input = json!({"session_id": session, "cwd": at.to_str().unwrap()});
        context(&hook(at, &db, "session-start", input)).to_owned()
    };
    assert!(start(d, "cc-1").contains(gone));
    start(&outside, "cc-2");
    upkeep_asked_for(&db, 0);
    let kept = start_not_waiting(d, &db, "cc-3", &[]);
    assert!(kept.contains(gone), "{kept}");
    git(d, &["branch", "gone"]);
    let back = start_not_waiting(d, &db, "cc-4", &[]);
    assert!(!back.contains(gone), "{back}");
}

/// #420: no hook takes `.git/index.lock`, so a `git add` or a `git commit`
/// beside one never finds it taken; and a message's hook runs `git status`
/// once, its context taking the files the session's draft got. A file
/// whose stat no longer matches the index makes `git status` write it
/// back unless optional locks are off; a lock taken and let go with
/// nothing written moves the modification time of `.git`, where git
/// creates and removes it. `GIT_TRACE` lists the git commands each hook
/// runs. nomd runs here without the machine's git configuration too
/// (`NO_GIT_CONFIG`), and, as every nomd and git of these tests, without
/// the git environment they were run with (`nomd_cmd`, `git_cmd`,
/// `the_callers_git_environment_reaches_no_git_of_these_tests`). The two
/// `git status` at the end, with the locks,
/// show the test sees both: the first writes the index; the second, with
/// nothing left to refresh and the index newer than every file
/// (`index_ahead`), only takes the lock, as the modification time of the
/// index, which does not move, shows.
#[test]
fn hooks_read_git_without_taking_the_index_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = &dir.path().join("repo");
    std::fs::create_dir_all(d.join("src/parser")).unwrap();
    let db = d.join("state.db");
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
    git(d, &["config", "core.autocrlf", "false"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    std::fs::write(d.join("src/parser/lex.rs"), "fn lex() {}\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "first"]);
    for args in [
        &["init"][..],
        &["rule", "add", "Parsers never panic", "-s", "src/parser/**"],
    ] {
        let out = nomd_env(d, &db, args, "", None, &NO_GIT_CONFIG);
        assert!(
            out.status.success(),
            "nomd {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::write(d.join("src/parser/lex.rs"), "fn lex() { todo!() }\n").unwrap();
    // Its content as committed, its stat not.
    std::fs::File::options()
        .write(true)
        .open(d.join("a.txt"))
        .unwrap()
        .set_modified(in_2001())
        .unwrap();
    let index = || std::fs::read(d.join(".git/index")).unwrap();
    let before = index();
    let git_dir = d.join(".git");
    let at = dir_back_to_2001(&git_dir);

    let input = json!({"session_id": "cc-locks", "cwd": d.to_str().unwrap()});
    // The git commands a hook ran, by GIT_TRACE's lines.
    let traced = |event: &str, input: Value| -> Vec<String> {
        let trace = dir.path().join(format!("{event}.trace"));
        let [nosystem, global] = NO_GIT_CONFIG;
        let out = nomd_env(
            d,
            &db,
            &["hook", event],
            &input.to_string(),
            None,
            &[("GIT_TRACE", trace.to_str().unwrap()), nosystem, global],
        );
        assert!(
            out.status.success(),
            "hook {event}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        if event == "prompt" {
            let v: Value = serde_json::from_str(&stdout).unwrap();
            assert!(context(&v).contains("Parsers never panic"), "{v}");
        }
        assert!(index() == before, "hook {event} wrote the index");
        assert!(
            modified(&git_dir) == at,
            "hook {event} created or removed a file in .git: took .git/index.lock"
        );
        std::fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .filter_map(|l| {
                l.split_once("trace: built-in: git ")
                    .map(|(_, c)| c.to_owned())
            })
            .collect()
    };
    traced("session-start", input.clone());
    let mut prompt = input.clone();
    prompt["prompt"] = json!("go on with the lexer");
    let ran = traced("prompt", prompt);
    let status: Vec<&String> = ran.iter().filter(|c| c.starts_with("status")).collect();
    assert_eq!(status.len(), 1, "{ran:#?}");
    traced("stop", input);

    let locked_status = || {
        let status = git_cmd()
            .args(["status", "--porcelain"])
            .env_remove("GIT_OPTIONAL_LOCKS")
            .current_dir(d)
            .output()
            .unwrap();
        assert!(status.status.success());
    };
    locked_status();
    assert!(
        index() != before,
        "git status with its locks did not write the index: nothing above was tested"
    );
    let index_at = index_ahead(&git_dir.join("index"));
    let at = dir_back_to_2001(&git_dir);
    locked_status();
    assert!(
        modified(&git_dir.join("index")) == index_at,
        "the second git status wrote the index: .git moved by that write, not only the lock"
    );
    assert!(
        modified(&git_dir) != at,
        "a lock taken and let go did not move .git: nothing above was tested"
    );
}

/// What `callers_git_environments` points at, made before the tests run
/// (#420, from its second and third reviews): `index`, a file that is no
/// index; `fsmonitor-count.sh` and `fsmonitor-parameters.sh`, hooks for
/// `core.fsmonitor` that, run, write `fsmonitor-count-ran` and
/// `fsmonitor-parameters-ran`; and `project`, a repository with a nomd
/// database (in `.git/nomd`, where a hook given no database looks for it).
fn make_outside(outside: &Path) {
    std::fs::write(outside.join("index"), "no index\n").unwrap();
    for by in ["count", "parameters"] {
        let hook = outside.join(format!("fsmonitor-{by}.sh"));
        let ran = sq(&to_slashes(&outside.join(format!("fsmonitor-{by}-ran"))));
        std::fs::write(&hook, format!("#!/bin/sh\necho \"$@\" >> {ran}\nexit 1\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let project = outside.join("project");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    let db = project.join(".git/nomd/state.db");
    let out = nomd(&project, &db, &["init"], "");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(db.is_file(), "no database in {}", project.display());
}

/// `path` with `/` for `\`: git runs a `core.fsmonitor` hook through the
/// shell, which takes a `\` as an escape.
fn to_slashes(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

/// `s` in single quotes, each `'` in it as `'\''`: one word for the shell
/// that runs a `core.fsmonitor` hook (the path of the hook as it is, or a
/// space in it splits it, and git, the hook failed, reads as if there were
/// none: #420, from its fourth review), and the quoting
/// `GIT_CONFIG_PARAMETERS` reads.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Where a git environment of whoever runs the tests shows when a git
/// command, or a nomd, runs with it (`callers_git_environments`).
enum Seen {
    /// The git command fails.
    Fails,
    /// Something is written in `outside`, under that name.
    Writes(&'static str),
}

/// A git environment of whoever runs the tests
/// (`callers_git_environments`).
struct CallersGitEnvironment {
    env: Vec<(&'static str, String)>,
    /// The tests that run in it.
    tests: &'static [&'static str],
    seen: Seen,
}

/// The git environments `cargo test` can come with that would reach a
/// test (#420, from its second and third reviews), each pointing out of
/// the test's repository, into `outside` (`make_outside`), and each seen
/// by `outside` or by the test as soon as one git command runs with it:
/// `GIT_DIR` at a repository not there (`git init` would make it, any
/// other command fails) and at `project`, a repository with a nomd
/// database (a hook given none would find that one, and write in it);
/// `GIT_INDEX_FILE` at `index`, a file that is no index (every command
/// that reads it fails); `core.ignoreStat` (which `git add` and `git
/// commit` would follow) with `core.fsmonitor` at a hook that writes in
/// `outside` (which `git status` and `git diff-index` would run), by
/// `GIT_CONFIG_COUNT` and by `GIT_CONFIG_PARAMETERS`, each its own hook,
/// its path quoted (`sq`); and `GIT_TRACE`, which every git command
/// writes to (`trace`), whatever it reads. Each comes with the tests it
/// would be seen in (`EVERY_GIT_COMMAND`, `READS_THE_WORKTREE`).
fn callers_git_environments(outside: &Path) -> [CallersGitEnvironment; 6] {
    let at = |name: &str| to_slashes(&outside.join(name));
    let fsmonitor = |by: &str| sq(&at(&format!("fsmonitor-{by}.sh")));
    let probe = |env, tests, seen| CallersGitEnvironment { env, tests, seen };
    let worktree = &READS_THE_WORKTREE[..];
    let every = &EVERY_GIT_COMMAND[..];
    [
        probe(vec![("GIT_DIR", at("repo.git"))], worktree, Seen::Fails),
        probe(
            vec![("GIT_DIR", at("project/.git"))],
            every,
            Seen::Writes("project/.git/nomd/"),
        ),
        probe(vec![("GIT_INDEX_FILE", at("index"))], worktree, Seen::Fails),
        probe(
            vec![
                ("GIT_CONFIG_COUNT", "2".to_owned()),
                ("GIT_CONFIG_KEY_0", "core.ignoreStat".to_owned()),
                ("GIT_CONFIG_VALUE_0", "true".to_owned()),
                ("GIT_CONFIG_KEY_1", "core.fsmonitor".to_owned()),
                ("GIT_CONFIG_VALUE_1", fsmonitor("count")),
            ],
            worktree,
            Seen::Writes("fsmonitor-count-ran"),
        ),
        probe(
            vec![(
                "GIT_CONFIG_PARAMETERS",
                format!(
                    "{} {}",
                    sq("core.ignoreStat=true"),
                    sq(&format!("core.fsmonitor={}", fsmonitor("parameters")))
                ),
            )],
            worktree,
            Seen::Writes("fsmonitor-parameters-ran"),
        ),
        probe(
            vec![("GIT_TRACE", at("trace"))],
            every,
            Seen::Writes("trace"),
        ),
    ]
}

/// Every file and folder under `dir`, each file with its bytes.
fn everything_under(dir: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let name = to_slashes(path.strip_prefix(dir).unwrap());
            if path.is_dir() {
                found.insert(name, None);
                folders.push(path);
            } else {
                found.insert(name, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    found
}

/// What changed in a folder from `before` to `after` (`everything_under`).
fn changes(
    before: &std::collections::BTreeMap<String, Option<Vec<u8>>>,
    after: &std::collections::BTreeMap<String, Option<Vec<u8>>>,
) -> std::collections::BTreeSet<String> {
    after
        .keys()
        .chain(before.keys())
        .filter(|name| after.get(*name) != before.get(*name))
        .cloned()
        .collect()
}

/// The positive control of
/// `the_callers_git_environment_reaches_no_git_of_these_tests` (#420, from
/// its fourth review): without the isolation, the probe fires. `probe`'s
/// environment given back to the `git status` nomd's hooks run
/// (`git_cmd`, which takes it off, then the environment), in `repo`, a
/// repository with a commit and a file changed since, and to a hook given
/// no database (`hook_without_database`) there, shows where it says
/// (`Seen`): with a hook of `core.fsmonitor`, its file written, which a
/// path the shell splits (a space in `outside`) would not write, the
/// status passing all the same.
fn shows_where_it_says(outside: &Path, repo: &Path, probe: &CallersGitEnvironment) {
    let before = everything_under(outside);
    let status = git_cmd()
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .envs(probe.env.iter().map(|(k, v)| (k, v)))
        .current_dir(repo)
        .output()
        .unwrap();
    hook_without_database(repo, "prompt", &probe.env);
    let changed = changes(&before, &everything_under(outside));
    let shown = match probe.seen {
        Seen::Fails => !status.status.success(),
        Seen::Writes(name) => changed.iter().any(|c| c.starts_with(name)),
    };
    assert!(
        shown,
        "{:?}, given to a git status and a hook, did not show (changed: {changed:?}): \
         the probe sees nothing\n{}",
        probe.env,
        String::from_utf8_lossy(&status.stderr)
    );
}

/// The tests the git environment of whoever runs them must not reach, in
/// `the_callers_git_environment_reaches_no_git_of_these_tests` (#420, from
/// its third review): the one whose fixture writes and whose hooks read the
/// worktree and the index, and every one that gives its nomd an
/// environment of its own instead of `nomd_env`'s, the one with no
/// database first. `GIT_TRACE` would be seen in any of them, and a
/// `GIT_DIR` at a repository with a database in the one with none; the
/// other environments would go unseen where nomd reads only HEAD and the
/// branch with git (the judges' tests), and run only in the first
/// (`READS_THE_WORKTREE`).
const EVERY_GIT_COMMAND: [&str; 6] = [
    "hooks_read_git_without_taking_the_index_lock",
    "hooks_without_a_database_do_not_block",
    "a_failing_relevance_judge_is_said_once_and_recorded",
    "context_runs_the_judge_it_is_asked_for_or_says_why_not",
    "a_key_in_the_message_never_reaches_the_relevance_judge",
    "the_topic_judge_is_jev_by_default_and_claude_without_the_key",
];

/// The test of `EVERY_GIT_COMMAND` whose git commands write and read the
/// worktree and the index.
const READS_THE_WORKTREE: [&str; 1] = ["hooks_read_git_without_taking_the_index_lock"];

/// #420, from its second, third and fourth reviews: the git environment
/// `cargo test` comes with reaches no git command of the tests in
/// `EVERY_GIT_COMMAND`, neither their fixtures' (`git_cmd`) nor the ones
/// of the nomd they run (`nomd_cmd`). Each of `callers_git_environments`
/// is set in a child of this binary that runs its tests, one at a time
/// (`the_summary_left_running_does_not_hold_the_hooks_output` times a
/// hook beside them), the six children at once: they pass, and nothing in
/// `outside` changed, nothing made there (`repo.git`, `trace`,
/// `fsmonitor-count-ran`, `fsmonitor-parameters-ran`) and the database of
/// `project` as it was. Then each environment, given to a git status and a
/// hook, shows where it says (`shows_where_it_says`): nothing seen above
/// is nothing there. `outside` has a space and a `'` in its name, which
/// every path to it in a configuration the shell reads has to survive
/// (`sq`).
#[test]
fn the_callers_git_environment_reaches_no_git_of_these_tests() {
    let outside = tempfile::Builder::new()
        .prefix("nomd's outside ")
        .tempdir()
        .unwrap();
    let o = outside.path();
    make_outside(o);
    let before = everything_under(o);
    let children: Vec<_> = callers_git_environments(o)
        .into_iter()
        .map(|probe| {
            let child = process::command(std::env::current_exe().unwrap())
                .args(probe.tests)
                .args(["--exact", "--test-threads=1", "--nocapture"])
                .envs(probe.env.iter().map(|(k, v)| (k, v)))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            (probe, child)
        })
        .collect();
    let mut failed = String::new();
    for (probe, child) in children {
        let child = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        let passed = format!("test result: ok. {} passed", probe.tests.len());
        if !(child.status.success() && stdout.contains(&passed)) {
            let stderr = String::from_utf8_lossy(&child.stderr);
            failed += &format!("\n== with {:?}:\n{stdout}\n{stderr}", probe.env);
        }
    }
    let changed = changes(&before, &everything_under(o));
    assert!(
        failed.is_empty() && changed.is_empty(),
        "changed out of the tests: {changed:?}{failed}"
    );

    let repo = tempfile::tempdir().unwrap();
    let r = repo.path();
    git(r, &["init", "-q", "-b", "main"]);
    git(r, &["config", "user.name", "t"]);
    git(r, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(r.join("a.txt"), "a\n").unwrap();
    git(r, &["add", "-A"]);
    git(r, &["commit", "-qm", "first"]);
    std::fs::write(r.join("a.txt"), "b\n").unwrap();
    for probe in callers_git_environments(o) {
        shows_where_it_says(o, r, &probe);
    }
}

/// #420, from its third and fourth reviews: this file makes its nomd only
/// in `nomd_cmd` and its git only in `git_cmd`, both out of the git
/// environment of whoever runs the tests, and runs nothing else but this
/// binary, in the children of
/// `the_callers_git_environment_reaches_no_git_of_these_tests`, whose
/// tests make theirs in those two. A command made elsewhere, as the test
/// with no database and the judges' tests made theirs, would get it, and
/// so would one made from a name or a path kept elsewhere, or by the
/// whole path of the type or another name: every command made (by
/// `process::command`, the one way, #657: any call of a `command` counts,
/// and std's `Command` made directly is refused) and every binary of the
/// package named counts, not only the two literals. The strings sought
/// are split, so their own do not count.
#[test]
fn every_nomd_and_git_of_these_tests_is_made_out_of_the_callers_git_environment() {
    let source = include_str!("hooks.rs");
    let count = |s: &str| source.matches(s).count();
    let made = [
        concat!("process::comm", "and(env!(\"CARGO_BIN_", "EXE_nomd\"))"),
        concat!("process::comm", "and(\"git\")"),
        concat!("process::comm", "and(std::env::current_exe().unwrap())"),
    ];
    for one in made {
        assert_eq!(count(one), 1, "{one}");
    }
    let new = concat!("command", "(");
    assert_eq!(
        count(new),
        made.len(),
        "a {new} out of nomd_cmd, git_cmd and the children of the proof"
    );
    let binary = concat!("CARGO_BIN_", "EXE_");
    assert_eq!(count(binary), 1, "a {binary} out of nomd_cmd");
    for other in [
        concat!("Command", "::new"),
        concat!("Command", " as "),
        concat!("Command", ">::"),
        concat!("command", " as "),
        concat!("process", " as "),
    ] {
        assert_eq!(count(other), 0, "{other}: a command made another way");
    }
}

/// A /clear gives the agent no turn: the handoff must already be current,
/// so a commit after it is asked for at the end of the turn, like a write.
#[test]
fn stop_asks_for_a_handoff_after_a_commit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(d, &db, &["init"]);
    let input = json!({"session_id": "cc-commit", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());

    // Files changed, nothing committed: no handoff asked for.
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);

    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "second"]);
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    assert!(stop["reason"].as_str().unwrap().contains("committed"));

    // The agent records it (here through the CLI): HEAD is covered.
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "did a", "--next", "do b"],
        "cc-commit",
    );
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);

    // Another commit asks again.
    git(d, &["commit", "-q", "--allow-empty", "-m", "third"]);
    assert_eq!(hook(d, &db, "stop", input.clone())["decision"], "block");
}

/// What a subagent still running writes asks for no handoff (#703): the
/// turns that end meanwhile are not held for it, and the one after it
/// stops is, once. The main conversation's own writes ask at once, and a
/// subagent whose process died is not running once the session is resumed.
#[test]
fn a_running_subagents_writes_ask_for_the_handoff_when_it_stops() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let input = |extra: Value| {
        let mut v = json!({"session_id": "cc-sub", "cwd": d.to_str().unwrap()});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let agent = |event: &str, id: &str| {
        hook(
            d,
            &db,
            event,
            input(json!({"agent_id": id, "agent_type": "general-purpose"})),
        );
    };
    let write = |agent: Option<&str>, title: &str| {
        let mut s = Store::open(&db, Actor::default()).unwrap();
        s.attach_session("cc-sub").unwrap().unwrap();
        s.set_agent(agent.map(str::to_owned));
        s.create_item(NewItem::new(Kind::Task, title)).unwrap();
    };
    let handoff = || {
        ok_as(
            d,
            &db,
            &["handoff", "--summary", "started them", "--next", "wait"],
            "cc-sub",
        );
    };
    let asked = || hook(d, &db, "stop", input(json!({})))["decision"] == "block";

    hook(d, &db, "session-start", input(json!({"source": "startup"})));
    agent("subagent-start", "a1");
    agent("subagent-start", "a2");
    write(None, "main's");
    write(Some("a1"), "a1's first");
    assert!(asked(), "the main conversation wrote");
    handoff();
    write(Some("a1"), "a1's second");
    write(Some("a2"), "a2's");
    assert!(!asked(), "only running subagents wrote");

    // One stops, the other goes on.
    agent("subagent-stop", "a1");
    assert!(asked(), "a1 is done");
    handoff();
    assert!(!asked());

    // Resumed, it runs again.
    agent("subagent-start", "a1");
    write(Some("a1"), "a1's third");
    assert!(!asked());
    // A compaction ends no subagent.
    hook(d, &db, "session-start", input(json!({"source": "compact"})));
    assert!(!asked());
    agent("subagent-stop", "a1");
    assert!(asked());
    handoff();

    // The process dies with a2 running: resumed, what it wrote is due.
    write(Some("a2"), "a2's last");
    assert!(!asked());
    hook(d, &db, "session-start", input(json!({"source": "resume"})));
    assert!(asked());
}

/// The turn that leaves an item waiting on the owner ends with it shown
/// to them (#554, decision #591): a `systemMessage` with the question and
/// its alternatives, beside the handoff request when there is one, once:
/// the next Stop does not show it again, and an answered item is not shown.
#[test]
fn stop_shows_the_owner_what_the_turn_left_waiting_on_them() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let input = json!({"session_id": "cc-ask", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());
    ok(d, &db, &["add", "Pick a storage"]);
    ok(d, &db, &["add", "Pick a name"]);
    let ask = |id: &str, q: &str| {
        ok_as(d, &db, &["start", id], "cc-ask");
        ok_as(
            d,
            &db,
            &[
                "status",
                id,
                "awaiting_owner",
                "--reason",
                q,
                "--choice",
                "SQLite: one file",
                "--choice",
                "Postgres",
            ],
            "cc-ask",
        );
    };
    ask("1", "Which storage?");

    // With the handoff request: both, the request to the agent.
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    let shown = stop["systemMessage"].as_str().unwrap();
    assert!(
        shown.starts_with(
            "nomd: waiting on you:\n#1 Pick a storage: Which storage? (a) SQLite; b) Postgres)\n"
        ),
        "{shown}"
    );
    assert!(shown.contains("nomd answer"), "{shown}");
    assert!(!stop["reason"].as_str().unwrap().contains("waiting on you"));
    // The agent's next stop: shown already.
    let mut again = input.clone();
    again["stop_hook_active"] = json!(true);
    assert_eq!(hook(d, &db, "stop", again), Value::Null);

    // Without the handoff request: the notice alone, for this turn's
    // question; an answered one is not shown.
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "asked", "--next", "wait"],
        "cc-ask",
    );
    ask("2", "Which name?");
    ok(d, &db, &["answer", "1", "b"]);
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "asked again", "--next", "wait"],
        "cc-ask",
    );
    let stop = hook(d, &db, "stop", input.clone());
    assert!(stop.get("decision").is_none(), "{stop}");
    let shown = stop["systemMessage"].as_str().unwrap();
    assert!(shown.contains("#2 Pick a name: Which name?"), "{shown}");
    assert!(!shown.contains("#1"), "{shown}");
    assert_eq!(hook(d, &db, "stop", input), Value::Null);
}

/// The handoff skill's file, as every nomd before #521 wrote it.
const OLD_SKILL: &str = r#"---
name: handoff
description: Record this session's nomd handoff now, before a /clear or a break.
disable-model-invocation: true
---

Record this session's handoff in nomd now: the user is about to clear the
conversation (/clear) or stop, and what is not recorded is lost.

1. Call the nomd tool `record_session`: `summary` is what this session did,
   decided and left unfinished; `next_step` is the concrete next step for
   whoever continues. Include what is still open from the handoffs this
   session received: recording takes them over. Without the tool, run
   `nomd handoff --summary "..." --next "..."`.
2. Next steps that are real work also go in as tasks (`search` first: no
   duplicates).
3. Do not write a handoff file. Then tell the user, in one line, that the
   handoff is recorded and they can run /clear.
"#;

/// #521: the MCP server serves the skill; `init --hooks` writes no file, and
/// takes out the one an earlier nomd wrote, unless it was changed.
#[test]
fn init_hooks_takes_out_the_handoff_skill_file_it_used_to_write() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".claude/skills/handoff");
    let skill = folder.join("SKILL.md");

    assert!(!ok(d, &db, &["init", "--hooks"]).contains("skill"));
    assert!(!d.join(".claude/skills").exists());

    for text in [OLD_SKILL.to_owned(), OLD_SKILL.replace('\n', "\r\n")] {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&skill, text).unwrap();
        let out = ok(d, &db, &["init", "--hooks"]);
        assert!(out.contains("skill file removed"), "{out}");
        assert!(out.contains("/nomd:handoff"), "{out}");
        assert!(!folder.exists());
    }

    // What else is in the folder stays.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&skill, OLD_SKILL).unwrap();
    std::fs::write(folder.join("more.md"), "mine").unwrap();
    ok(d, &db, &["init", "--hooks"]);
    assert!(!skill.exists() && folder.join("more.md").exists());

    // So does the user's own version.
    std::fs::write(&skill, "mine").unwrap();
    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("skill file kept"), "{out}");
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), "mine");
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
    let recorded: Vec<(String, i64, String)> = conn
        .prepare(
            "SELECT origin, target_id, via FROM injections
              WHERE session_id = ?1 AND target_type <> 'text'",
        )
        .unwrap()
        .query_map([sid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        recorded,
        [("pulled".to_owned(), 1, "nomd show".to_owned())],
        "show is a pull"
    );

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

/// #260: `nomd handoff --summary` from a plain terminal, with an agent's
/// session open in the same worktree, goes into a session of its own,
/// ended at once: the agent's handoff is not replaced and its Stop still
/// asks for one. Run by Claude Code with a session not open here, it goes
/// to the newest open one and says so; with none open, apart too.
#[test]
fn a_handoff_from_a_terminal_is_not_the_open_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let input = json!({"session_id": "cc-1", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());
    ok_as(d, &db, &["add", "The agent's task"], "cc-1");

    fn handoff(summary: &str) -> [&str; 5] {
        ["handoff", "--summary", summary, "--next", "a step"]
    }
    let out = ok(d, &db, &handoff("the owner's text"));
    let store = Store::open(&db, Actor::default()).unwrap();
    let conn = store.connection();
    let session = |external: &str| -> i64 {
        conn.query_row(
            "SELECT id FROM sessions WHERE external_id = ?1",
            [external],
            |r| r.get(0),
        )
        .unwrap()
    };
    let agent = session("cc-1");
    let by_summary = |summary: &str| -> (i64, Option<String>, bool) {
        conn.query_row(
            "SELECT id, external_id, ended_at IS NOT NULL FROM sessions WHERE summary = ?1",
            [summary],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let (own, external, ended) = by_summary("the owner's text");
    assert!(out.starts_with(&format!("session {own} recorded, a session of its own")));
    assert!(own != agent && external.is_none() && ended, "{out}");
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(
        stop["decision"], "block",
        "the agent's is still due: {stop}"
    );

    // The agent's own: the owner's stays pending, it never got it.
    let out = ok_as(d, &db, &handoff("the agent's text"), "cc-1");
    assert_eq!(out, format!("session {agent} recorded\n"));
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);
    let pending = ok(d, &db, &["handoff"]);
    assert!(
        pending.contains("the owner's text") && pending.contains("the agent's text"),
        "{pending}"
    );

    // Claude Code's, but a session not open here: a guess, said as one.
    let out = nomd_as(d, &db, &handoff("a guess"), "", Some("cc-404"));
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("session {agent} recorded\n")
    );
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("session cc-404 is not open in this database"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Nothing open to guess: apart.
    hook(d, &db, "session-end", input);
    let out = ok_as(d, &db, &handoff("no session"), "cc-404");
    let (apart, external, ended) = by_summary("no session");
    assert!(out.starts_with(&format!("session {apart} recorded, a session of its own")));
    assert!(apart != agent && external.is_none() && ended, "{out}");
}

/// How long the model of [`fake_claude`], `held`, waits to be let go.
const HELD_SECS: u32 = 120;

/// A stand-in for the `claude` CLI: saves the prompt it reads next to
/// itself and answers like `claude -p --output-format json`. `held`, only
/// once the file `go` is next to it; after [`HELD_SECS`] without it, it
/// writes `gave-up` there and answers all the same. On Windows a `.cmd`,
/// as npm installs it: the answer comes from a process under `cmd.exe`.
fn fake_claude(dir: &Path, held: bool) -> std::path::PathBuf {
    let answer = r#"{"is_error":false,"result":"{\"done\": \"Fixed the parser (from the transcript)\", \"next\": \"Ship it\"}"}"#;
    if cfg!(windows) {
        let p = dir.join("fake-claude.cmd");
        let wait = if held {
            format!(
                "set n=0\r\n:wait\r\nif exist \"%~dp0go\" goto answer\r\nset /a n+=1\r\n\
                 if %n% gtr {HELD_SECS} goto late\r\nping -n 2 127.0.0.1 > nul\r\ngoto wait\r\n\
                 :late\r\necho late > \"%~dp0gave-up\"\r\n:answer\r\n"
            )
        } else {
            String::new()
        };
        std::fs::write(
            &p,
            format!("@echo off\r\nfindstr \"^\" > \"%~dp0prompt.txt\"\r\n{wait}echo {answer}\r\n"),
        )
        .unwrap();
        p
    } else {
        let p = dir.join("fake-claude");
        let wait = if held {
            format!(
                "n=0\nwhile [ ! -e \"$d/go\" ]; do\n  n=$((n+1))\n  \
                 if [ $n -gt {HELD_SECS} ]; then echo late > \"$d/gave-up\"; break; fi\n  \
                 sleep 1\ndone\n"
            )
        } else {
            String::new()
        };
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nd=$(dirname \"$0\")\ncat > \"$d/prompt.txt\"\n{wait}echo '{answer}'\n"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }
}

#[test]
fn a_session_that_ends_without_a_handoff_gets_one_from_its_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let transcript = d.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        [
            r#"{"type":"user","message":{"role":"user","content":"fix the parser BOM bug"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Fixed in src/parse.rs."}]}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let fake = fake_claude(d, false);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let input = |extra: Value| {
        let mut v = json!({
            "session_id": "cc-auto",
            "cwd": d.to_str().unwrap(),
            "transcript_path": transcript.to_str().unwrap(),
        });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v.to_string()
    };
    let run = |event: &str, extra: Value| {
        let out = nomd_env(d, &db, &["hook", event], &input(extra), None, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    run("session-start", json!({"source": "startup"}));
    run("prompt", json!({"prompt": "fix the parser BOM bug"}));
    ok_as(d, &db, &["add", "Parser drops BOM", "-k", "bug"], "cc-auto");

    // Another session sees it as open, with what it did so far.
    let other = nomd_env(
        d,
        &db,
        &["hook", "session-start"],
        &json!({"session_id": "cc-other", "cwd": d.to_str().unwrap()}).to_string(),
        None,
        &[],
    );
    let other: Value = serde_json::from_slice(&other.stdout).unwrap();
    let ctx = context(&other);
    assert!(ctx.contains("## other open sessions"), "{ctx}");
    assert!(
        ctx.contains("#1") && ctx.contains("fix the parser BOM bug"),
        "{ctx}"
    );

    // It ends without record_session (the agent forgot, or the user quit).
    run("session-end", json!({"reason": "prompt_input_exit"}));
    let store = Store::open(&db, Actor::default()).unwrap();
    let sid: i64 = store
        .connection()
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-auto'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // The draft handoff is there at once; the model's replaces it in the
    // background.
    let mut s = store.get_session(sid).unwrap().unwrap();
    assert!(s.summary.is_some());
    for _ in 0..200 {
        if s.handoff_source.as_deref() == Some("model") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        s = store.get_session(sid).unwrap().unwrap();
    }
    assert_eq!(s.handoff_source.as_deref(), Some("model"), "{s:?}");
    assert_eq!(
        s.summary.as_deref(),
        Some("Fixed the parser (from the transcript)")
    );
    assert_eq!(s.next_step.as_deref(), Some("Ship it"));
    assert!(s.taken_over_at.is_none(), "pending");

    let prompt = std::fs::read_to_string(d.join("prompt.txt")).unwrap();
    assert!(prompt.contains("user: fix the parser BOM bug"), "{prompt}");
    assert!(
        prompt.contains("assistant: Fixed in src/parse.rs."),
        "{prompt}"
    );
    assert!(
        prompt.contains("created #1"),
        "the draft goes along: {prompt}"
    );
    summary_logged(d, &format!("session {sid}: summarized"));

    // The next session gets it, marked automatic.
    let next = hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "cc-next", "cwd": d.to_str().unwrap()}),
    );
    let ctx = context(&next);
    assert!(ctx.contains("summarized from the transcript"), "{ctx}");
    assert!(ctx.contains("next: Ship it"), "{ctx}");
}

/// Waits for the line `line` in the `summary.log` of the folder `dir`, the
/// last thing a summary writes.
fn summary_logged(dir: &Path, line: &str) {
    let from = std::time::Instant::now();
    loop {
        let log = std::fs::read_to_string(dir.join("summary.log")).unwrap_or_default();
        if log.contains(line) {
            return;
        }
        assert!(
            from.elapsed() < std::time::Duration::from_secs(120),
            "no {line:?} in summary.log: {log:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Session `session` of Claude Code, with its transcript at `transcript`,
/// that recorded an item and was left open, with no model to summarize it.
fn session_with_a_transcript(d: &Path, db: &Path, session: &str, transcript: &Path) {
    let input = json!({
        "session_id": session, "cwd": d, "transcript_path": transcript,
        "source": "startup", "prompt": "fix the parser",
    });
    hook(d, db, "session-start", input.clone());
    hook(d, db, "prompt", input);
    ok_as(d, db, &["add", &format!("Work of {session}")], session);
}

/// The id, the handoff and where it came from of session `session`.
fn handoff_of(db: &Path, session: &str) -> (i64, Option<String>, Option<String>) {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT id, summary, handoff_source FROM sessions WHERE external_id = ?1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

/// #419: a summary that fails (no transcript, a model that fails or says
/// it did, an answer with no JSON) says why in `summary.log` and leaves
/// the draft handoff, and is not tried again.
#[test]
fn a_summary_that_fails_keeps_the_draft_and_says_why() {
    const LOGIN: &str = "Invalid API key: run /login";
    let limited = json!({"is_error": true, "result": "rate limited"}).to_string();
    type Fake<'a> = &'a dyn Fn(&Path) -> std::path::PathBuf;
    let cases: [(&str, bool, Fake<'_>, &str); 4] = [
        (
            "no transcript",
            false,
            &|d| fake_claude(d, false),
            "reading the transcript",
        ),
        (
            "claude fails",
            true,
            &|d| fake_claude_failing(d, LOGIN.as_bytes()),
            LOGIN,
        ),
        (
            "claude says it failed",
            true,
            &|d| fake_claude_printing(d, limited.as_bytes()),
            "claude reported an error: rate limited",
        ),
        (
            "no JSON",
            true,
            &|d| fake_claude_answering(d, "I fixed the parser."),
            "the answer had no JSON",
        ),
    ];
    for (case, transcript, fake, why) in cases {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        ok(d, &db, &["init"]);
        let path = d.join("transcript.jsonl");
        if transcript {
            let line = json!({"type": "user", "message": {"content": "fix the parser"}});
            std::fs::write(&path, line.to_string()).unwrap();
        }
        session_with_a_transcript(d, &db, "cc-fail", &path);
        hook(
            d,
            &db,
            "session-end",
            json!({"session_id": "cc-fail", "cwd": d}),
        );
        let (id, draft, source) = handoff_of(&db, "cc-fail");
        assert!(draft.is_some(), "{case}");
        assert_eq!(source.as_deref(), Some("draft"), "{case}");

        let fake = fake(d);
        let env = [
            ("NOMD_SUMMARY", "claude"),
            ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
        ];
        let args = ["summarize-session", &id.to_string()];
        let out = nomd_env(d, &db, &args, "", None, &env);
        assert!(!out.status.success(), "{case}");
        let log = std::fs::read_to_string(d.join("summary.log")).unwrap();
        assert!(
            log.contains(&format!("session {id}: failed: ")) && log.contains(why),
            "{case}: {log}"
        );
        assert_eq!(handoff_of(&db, "cc-fail"), (id, draft, source), "{case}");

        let again = nomd_env(d, &db, &args, "", None, &env);
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(said.contains("nothing to do"), "{case}: {said}");
    }
}

/// #419: a session whose process died, with no SessionEnd, is ended by the
/// next start, which starts its summary.
#[test]
fn a_start_summarizes_the_dead_session_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let path = d.join("transcript.jsonl");
    let line = json!({"type": "user", "message": {"content": "fix the parser"}});
    std::fs::write(&path, line.to_string()).unwrap();
    session_with_a_transcript(d, &db, "cc-dead", &path);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "UPDATE sessions SET activity_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days');
             UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days');",
        )
        .unwrap();
    let fake = fake_claude(d, false);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let input = json!({"session_id": "cc-next", "cwd": d, "source": "startup"}).to_string();
    let out = nomd_env(d, &db, &["hook", "session-start"], &input, None, &env);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (id, ..) = handoff_of(&db, "cc-dead");
    summary_logged(d, &format!("session {id}: summarized"));
    let (_, summary, source) = handoff_of(&db, "cc-dead");
    assert_eq!(source.as_deref(), Some("model"));
    assert_eq!(
        summary.as_deref(),
        Some("Fixed the parser (from the transcript)")
    );
}

/// #335: the summary the hook leaves running does not hold the hook's
/// stdout and stderr. Claude Code reads them to the end: they close when
/// the hook exits, not when the model answers. Told by the order, not by a
/// limit on the hook's time, which a loaded machine went past (#632): the
/// model answers only once the test, with the hook's output closed, lets
/// it.
#[test]
fn the_summary_left_running_does_not_hold_the_hooks_output() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let transcript = d.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        r#"{"type":"user","message":{"role":"user","content":"fix the parser"}}"#,
    )
    .unwrap();
    let fake = fake_claude(d, true);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let run = |event: &str, prompt: Option<&str>| {
        let input = json!({
            "session_id": "cc-slow",
            "cwd": d.to_str().unwrap(),
            "transcript_path": transcript.to_str().unwrap(),
            "prompt": prompt,
        });
        let out = nomd_env(d, &db, &["hook", event], &input.to_string(), None, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run("session-start", None);
    run("prompt", Some("fix the parser"));
    ok_as(d, &db, &["add", "Parser drops BOM", "-k", "bug"], "cc-slow");

    // `nomd_env` reads stdout and stderr to the end, as Claude Code does:
    // held by the model, they would close only once it gave up.
    run("session-end", None);
    let gave_up = d.join("gave-up").exists();
    let (id, _, source) = handoff_of(&db, "cc-slow");
    std::fs::write(d.join("go"), "").unwrap();

    // The summary still ends, and before the directory goes.
    summary_logged(d, &format!("session {id}: summarized"));
    assert_eq!(handoff_of(&db, "cc-slow").2.as_deref(), Some("model"));
    assert!(!gave_up, "the hook's output waited for the model");
    assert_eq!(source.as_deref(), Some("draft"));
}

/// The text recorded in `injections` after row `after`, in order, and the
/// last row id.
fn recorded_since(db: &Path, after: i64) -> (String, i64) {
    let store = Store::open(db, Actor::default()).unwrap();
    store
        .connection()
        .query_row(
            "SELECT coalesce(group_concat(text, ''), ''), coalesce(max(id), ?1)
               FROM (SELECT id, text FROM injections WHERE id > ?1 ORDER BY id)",
            [after],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn everything_a_hook_sends_is_recorded() {
    // #103: what reaches the agent and what the session page shows are
    // the same text, piece by piece.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    ok(d, &db, &["brief", "--set", "A parser for config files."]);
    ok(
        d,
        &db,
        &["add", "Parser drops BOM", "--body", "seen on Windows files"],
    );
    ok(d, &db, &["add", "Write the docs", "--priority", "1"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "old", "cwd": cwd}),
    );
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "did a", "--next", "do b"],
        "old",
    );

    let input = json!({"session_id": "new", "cwd": cwd});
    let (_, mut last) = recorded_since(&db, 0);
    let start = hook(d, &db, "session-start", input.clone());
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&start).contains("do b"), "{start}");
    assert_eq!(text, context(&start), "SessionStart");

    let mut prompt = input.clone();
    prompt["prompt"] = json!("look at #1, the parser drops the BOM");
    let p = hook(d, &db, "prompt", prompt);
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&p).contains("seen on Windows files"), "{p}");
    assert_eq!(text, context(&p), "UserPromptSubmit");

    ok_as(d, &db, &["add", "Found on the way"], "new");
    let (_, id) = recorded_since(&db, last);
    last = id;
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert_eq!(text, stop["reason"].as_str().unwrap(), "Stop");

    // The rule a command triggers (#202).
    ok(
        d,
        &db,
        &["rule", "add", "Tag by hand", "--when-cmd", "git tag*"],
    );
    let (_, id) = recorded_since(&db, last);
    last = id;
    let mut command = input.clone();
    command["tool_name"] = json!("Bash");
    command["tool_input"] = json!({"command": "git tag v1"});
    let pre = hook(d, &db, "pre-tool-use", command);
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&pre).contains("Tag by hand"), "{pre}");
    assert_eq!(text, context(&pre), "PreToolUse");

    // A subagent's guide (#150).
    let mut sub = input.clone();
    sub["agent_id"] = json!("agent-1");
    sub["agent_type"] = json!("general-purpose");
    let guide = hook(d, &db, "subagent-start", sub);
    let (text, id) = recorded_since(&db, last);
    last = id;
    assert!(context(&guide).contains("You are a subagent"), "{guide}");
    assert_eq!(text, context(&guide), "SubagentStart");

    // PreCompact (#129): plain stdout, the summary's instructions, with
    // the items the conversation has: given (#1) or written by it (#3).
    let out = nomd(d, &db, &["hook", "pre-compact"], &input.to_string());
    assert!(out.status.success());
    let compact = String::from_utf8(out.stdout).unwrap();
    assert!(compact.contains("Current state:"), "{compact}");
    assert!(compact.contains("Parser drops BOM"), "{compact}");
    assert!(compact.contains("Found on the way"), "{compact}");
    assert!(
        !compact.contains("seen on Windows files"),
        "no bodies: {compact}"
    );
    let (text, _) = recorded_since(&db, last);
    assert_eq!(text, compact, "PreCompact");
    // After the compaction the conversation has none of them: nothing.
    let mut after = input.clone();
    after["source"] = json!("compact");
    hook(d, &db, "session-start", after);
    let out = nomd(d, &db, &["hook", "pre-compact"], &input.to_string());
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// #244: Claude Code passes a hook's text on whole up to 10,000
/// characters. The start stays under it, and what it left out is named
/// and not recorded.
#[test]
fn the_start_stays_under_claude_codes_limit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let long = "Words of a standing instruction that the owner wants in every session. ".repeat(20);
    for n in 0..10 {
        ok(
            d,
            &db,
            &["rule", "add", &format!("Rule {n}: {long}"), "--always"],
        );
    }
    let cwd = d.to_str().unwrap();
    let (_, last) = recorded_since(&db, 0);
    let start = hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "big", "cwd": cwd}),
    );
    let text = context(&start);
    assert!(
        text.encode_utf16().count() <= nomd_core::context::START_CHARS,
        "{} characters",
        text.encode_utf16().count()
    );
    assert!(text.contains("Rule 0: "), "{text}");
    assert!(!text.contains("Rule 9: "), "{text}");
    assert!(text.contains("list_rules has them"), "{text}");
    let (recorded, _) = recorded_since(&db, last);
    assert_eq!(recorded, text);
}

/// #257: the start never reached the conversation (nomd's SessionStart
/// hook failed or timed out) and the message hook opened the session. The
/// message says so, once per context epoch, before its context, and points
/// to `todo`; the `always` rules come with that context. Without nomd's
/// start hook installed, or after a start that came, no such line.
#[test]
fn a_message_says_when_the_start_never_came() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    ok(d, &db, &["brief", "--set", "A parser for config files."]);
    let cwd = d.to_str().unwrap();
    // The user's own ~/.claude settings stay out of the test.
    let home = [("USERPROFILE", cwd), ("HOME", cwd)];
    let run = |event: &str, input: Value| -> String {
        let out = nomd_env(d, &db, &["hook", event], &input.to_string(), None, &home);
        assert!(
            out.status.success(),
            "hook {event}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        if text.trim().is_empty() {
            return String::new();
        }
        let v: Value = serde_json::from_str(&text).unwrap();
        context(&v).to_owned()
    };
    let prompt = |session: &str, text: &str| {
        run(
            "prompt",
            json!({"session_id": session, "cwd": cwd, "prompt": text}),
        )
    };
    let missed = "did not reach this conversation";

    // No start hook: nothing was meant to start the conversation.
    let plain = prompt("plain", "hello");
    assert!(plain.contains("Answer in Portuguese"), "{plain}");
    assert!(!plain.contains(missed), "{plain}");

    ok(d, &db, &["init", "--hooks"]);
    let (_, last) = recorded_since(&db, 0);
    let first = prompt("failed", "hello");
    assert!(
        first.starts_with("nomd: the start of this session's nomd context did not reach"),
        "{first}"
    );
    assert!(first.contains("Call the nomd tool todo"), "{first}");
    assert!(first.contains("Answer in Portuguese"), "{first}");
    let (recorded, _) = recorded_since(&db, last);
    assert_eq!(recorded, first, "recorded as sent (#103)");
    assert!(!prompt("failed", "and now?").contains(missed), "once");

    // A start that came gave the guide: nothing to say.
    let start = run(
        "session-start",
        json!({"session_id": "fine", "cwd": cwd, "source": "startup"}),
    );
    assert!(start.contains("A parser for config files."), "{start}");
    assert!(!prompt("fine", "hello").contains(missed));
}

/// A project for the compaction tests (#449): hooks installed, an
/// `always` rule and a brief, in `state.db`, whose compactions wait in
/// `compactions/state.db/` beside it.
struct Compacting {
    dir: tempfile::TempDir,
    db: std::path::PathBuf,
}

/// The `always` rule of [`Compacting`]: it comes again in a new window.
const ALWAYS: &str = "Answer in Portuguese";
/// The brief of [`Compacting`]: it comes with a whole start.
const BRIEF: &str = "A parser for config files.";
/// What the message says when the start did not reach the conversation.
const MISSED: &str = "did not reach this conversation";

impl Compacting {
    fn new() -> Compacting {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        ok(dir.path(), &db, &["init", "--hooks"]);
        ok(dir.path(), &db, &["rule", "add", ALWAYS, "--always"]);
        ok(dir.path(), &db, &["brief", "--set", BRIEF]);
        Compacting { dir, db }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Hook `event` of Claude Code session `session` on the database `db`,
    /// with `extra` in its input.
    fn run_on(&self, db: &Path, session: &str, event: &str, extra: &Value) -> Output {
        self.run_on_env(db, session, event, extra, &[])
    }

    /// [`Compacting::run_on`] with more environment: nomd's folder of the
    /// user (`NOMD_STATE_DIR`) of the test's thread, for a hook run from
    /// another thread, whose [`state_dir`] is another.
    fn run_on_env(
        &self,
        db: &Path,
        session: &str,
        event: &str,
        extra: &Value,
        env: &[(&str, &str)],
    ) -> Output {
        let cwd = self.path().to_str().unwrap();
        let mut input = json!({"session_id": session, "cwd": cwd});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        // The user's own ~/.claude settings stay out of the test.
        let mut all = vec![("USERPROFILE", cwd), ("HOME", cwd)];
        all.extend_from_slice(env);
        nomd_env(
            self.path(),
            db,
            &["hook", event],
            &input.to_string(),
            None,
            &all,
        )
    }

    /// Hook `event` of session "s" ("73" in hex) on `state.db`.
    fn run(&self, event: &str, extra: Value) -> Output {
        self.run_on(&self.db, "s", event, &extra)
    }

    /// The context epoch of session "s".
    fn epoch(&self) -> i64 {
        epoch_on(&self.db, "s")
    }

    /// Where the compactions of `state.db` wait.
    fn marks_dir(&self) -> std::path::PathBuf {
        self.path().join("compactions").join("state.db")
    }

    /// The names in [`Compacting::marks_dir`], in order.
    fn marks(&self) -> Vec<String> {
        let mut names: Vec<String> = match std::fs::read_dir(self.marks_dir()) {
            Ok(dir) => dir
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    /// A compaction of session "s" whose start fails before it gets to the
    /// database: another connection holds the write lock the whole run,
    /// past the hook's busy timeout. Its mark waits.
    fn failed_compaction(&self) {
        let before = self.marks().len();
        let lock = rusqlite::Connection::open(&self.db).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        let failed = self.run("session-start", json!({"source": "compact"}));
        lock.execute_batch("ROLLBACK").unwrap();
        drop(lock);
        assert!(!failed.status.success(), "the start failed");
        let err = String::from_utf8_lossy(&failed.stderr);
        assert!(err.contains("locked") || err.contains("busy"), "{err}");
        assert_eq!(self.marks().len(), before + 1, "the compaction waits");
    }
}

/// The context a hook that went well gave ("" for none).
fn context_of(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    if text.trim().is_empty() {
        return String::new();
    }
    let v: Value = serde_json::from_str(&text).unwrap();
    context(&v).to_owned()
}

/// The context epoch of Claude Code session `session` in the database
/// `db`.
fn epoch_on(db: &Path, session: &str) -> i64 {
    let mut store = Store::open(db, Actor::default()).unwrap();
    store.attach_session(session).unwrap().unwrap();
    store.context_epoch().unwrap()
}

/// #449: the conversation was compacted and nomd's SessionStart hook
/// failed before it advanced the context epoch (here the database is busy
/// past the hook's busy timeout: another connection holds the write lock
/// the whole run). The compaction still opens a new context window: the
/// next message says the start did not come and brings the `always` rules
/// again, as after a start that never came (#257). A compaction whose start
/// came opens one window, not two; a mark whose compaction was taken, left
/// behind by a hook that died before removing it, opens none.
#[test]
fn a_compaction_whose_start_failed_still_opens_a_new_context_window() {
    let p = Compacting::new();
    let start = context_of(&p.run("session-start", json!({"source": "startup"})));
    assert!(start.contains(ALWAYS), "{start}");
    let first = context_of(&p.run("prompt", json!({"prompt": "hello"})));
    assert!(!first.contains(ALWAYS), "given by the start: {first}");
    assert!(!first.contains(MISSED), "{first}");
    // PreCompact prints plain text, the summary's instructions.
    assert!(
        p.run("pre-compact", json!({"trigger": "auto"}))
            .status
            .success()
    );
    assert_eq!(p.epoch(), 0);

    // The compaction, with the database busy the whole time.
    p.failed_compaction();
    assert_eq!(p.epoch(), 0);

    // The next message is in the compacted conversation: a new window.
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(next.contains(MISSED), "{next}");
    assert!(next.contains(ALWAYS), "{next}");
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
    let again = context_of(&p.run("prompt", json!({"prompt": "and now?"})));
    assert!(
        !again.contains(MISSED) && !again.contains(ALWAYS),
        "{again}"
    );
    assert_eq!(p.epoch(), 1, "once");

    // A compaction whose start came: one window more, not two.
    let start = context_of(&p.run("session-start", json!({"source": "compact"})));
    assert!(start.contains(BRIEF), "{start}");
    assert_eq!(p.epoch(), 2);
    assert!(p.marks().is_empty());
    let after = context_of(&p.run("prompt", json!({"prompt": "next"})));
    assert!(
        !after.contains(MISSED) && !after.contains(ALWAYS),
        "{after}"
    );
    assert_eq!(p.epoch(), 2);

    // A resume of the conversation in the same window: what is new only.
    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(!resumed.contains(BRIEF), "{resumed}");
    assert_eq!(p.epoch(), 2);
    // One whose compaction never got its window (the mark left, made here
    // by hand): a new window, and its start comes whole.
    std::fs::write(p.marks_dir().join("73.0123456789abcdef"), "").unwrap();
    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(resumed.contains(BRIEF), "{resumed}");
    assert_eq!(p.epoch(), 3);
    assert!(p.marks().is_empty());

    // A mark whose compaction was taken: the hook that took it died before
    // removing it. It opens nothing again, and goes.
    let conn = rusqlite::Connection::open(&p.db).unwrap();
    conn.execute(
        "INSERT INTO compactions(session_id, token)
         SELECT id, 'feed' FROM sessions WHERE external_id = 's'",
        [],
    )
    .unwrap();
    drop(conn);
    std::fs::write(p.marks_dir().join("73.feed"), "").unwrap();
    let still = context_of(&p.run("prompt", json!({"prompt": "still here?"})));
    assert!(
        !still.contains(MISSED) && !still.contains(ALWAYS),
        "{still}"
    );
    assert_eq!(p.epoch(), 3);
    assert!(p.marks().is_empty());
}

/// #449: hooks of the session running at the same time take a
/// compaction's mark, all of them waiting for the database together: its
/// window opens once, and none of them goes by the window the
/// conversation lost, because the mark goes only after the epoch
/// advanced. Each one shows it: what it brings (an item the message
/// cites, a rule the command triggers) was given in the lost window, and
/// comes again. Also with the compaction's own start among them, which
/// opens its window once whoever takes its mark.
#[test]
fn hooks_at_the_same_time_open_a_compactions_window_once() {
    let p = Compacting::new();
    let rules = [
        ("Write the release notes by hand", "git tag*", "git tag v1"),
        (
            "Publish only after CI",
            "gh release*",
            "gh release create v1",
        ),
    ];
    for (text, trigger, _) in rules {
        ok(
            p.path(),
            &p.db,
            &["rule", "add", text, "--when-cmd", trigger],
        );
    }
    let items: Vec<String> = (0..6).map(|n| format!("Write part {n}")).collect();
    for title in &items {
        ok(p.path(), &p.db, &["add", title]);
    }
    let prompt = |n: usize| json!({"prompt": format!("look at #{}", n + 1)});
    let shell = |command: &str| json!({"tool_name": "Bash", "tool_input": {"command": command}});
    context_of(&p.run("session-start", json!({"source": "startup"})));
    // All of it given in the window the compaction loses.
    for (n, title) in items.iter().enumerate() {
        let given = context_of(&p.run("prompt", prompt(n)));
        assert!(given.contains(title.as_str()), "{given}");
        let again = context_of(&p.run("prompt", prompt(n)));
        assert!(!again.contains(title.as_str()), "once a window: {again}");
    }
    for (text, _, command) in rules {
        let given = context_of(&p.run("pre-tool-use", shell(command)));
        assert!(given.contains(text), "{given}");
        let again = context_of(&p.run("pre-tool-use", shell(command)));
        assert!(!again.contains(text), "once a window: {again}");
    }
    p.failed_compaction();
    let given_before = |epoch: i64| -> i64 {
        rusqlite::Connection::open(&p.db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM injections i JOIN sessions s ON s.id = i.session_id
                  WHERE s.external_id = 's' AND i.epoch < ?1",
                [epoch],
                |r| r.get(0),
            )
            .unwrap()
    };
    let lost = given_before(1);
    // They all start with the database busy, so that they find the mark
    // and wait for the lock together; it is let go well within their busy
    // timeout. What each one gave. All in this thread's folder of the
    // user, as a session's hooks share the user's: a message finds there
    // the start still running among them, and waits for it (#700).
    // Under the gates, with the start's open, no message gives up waiting
    // for it by the clock, which would silence it, and none gives up on
    // the database before the hooks' own time limit (#728).
    let state = state_dir();
    let gates = Gates::new();
    gates.open("start-decides");
    gates.open("start-ends");
    let state_env = [("NOMD_STATE_DIR", state.to_str().unwrap()), gates.env()];
    let all = |events: &[(&str, Value)]| -> Vec<String> {
        let p = &p;
        let state_env = &state_env;
        let lock = rusqlite::Connection::open(&p.db).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::scope(|s| {
            let runs: Vec<_> = events
                .iter()
                .map(|(event, extra)| {
                    let run = s.spawn(move || p.run_on_env(&p.db, "s", event, extra, state_env));
                    // The others run once the start has marked that it runs
                    // and its compaction: a message that looked before
                    // would find no start to wait for, and could tell the
                    // new window, opened meanwhile, that it did not come
                    // (#728).
                    let from = std::time::Instant::now();
                    while *event == "session-start" && p.marks().is_empty() {
                        assert!(from.elapsed().as_secs() < 60, "the start made no mark");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    run
                })
                .collect();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            lock.execute_batch("ROLLBACK").unwrap();
            runs.into_iter()
                .zip(events)
                .map(|(run, (event, _))| {
                    let out = run.join().unwrap();
                    assert!(
                        out.status.success(),
                        "{event}: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    context_of(&out)
                })
                .collect()
        })
    };

    let mut events: Vec<(&str, Value)> = rules
        .iter()
        .map(|(_, _, command)| ("pre-tool-use", shell(command)))
        .collect();
    events.extend((0..items.len()).map(|n| ("prompt", prompt(n))));
    let gave = all(&events);
    assert_eq!(p.epoch(), 1, "once");
    assert!(p.marks().is_empty());
    assert_eq!(given_before(1), lost, "nothing given in the lost window");
    // Each one went by the new window: what it brings came again.
    let wanted: Vec<&str> = rules
        .iter()
        .map(|(text, ..)| *text)
        .chain(items.iter().map(String::as_str))
        .collect();
    for ((gave, wanted), (event, extra)) in gave.iter().zip(&wanted).zip(&events) {
        assert!(gave.contains(wanted), "{event} {extra}: {gave}");
    }

    // The compaction's start among the hooks: one window more.
    let mut events = vec![("session-start", json!({"source": "compact"}))];
    for n in 0..5 {
        events.push(("prompt", json!({"prompt": format!("next {n}")})));
    }
    let gave = all(&events);
    assert!(gave[0].contains(BRIEF), "{}", gave[0]);
    assert_eq!(p.epoch(), 2, "once");
    assert!(p.marks().is_empty());
    // None says the start did not come: each waited for it (#700).
    for message in &gave[1..] {
        assert!(!message.contains(MISSED), "{message}");
    }
}

/// What keeps a file from being removed until it is dropped: on Windows
/// the file open without sharing its deletion, on Unix its folder
/// read-only.
struct Held {
    #[cfg(windows)]
    _file: std::fs::File,
    #[cfg(unix)]
    dir: std::path::PathBuf,
}

#[cfg(unix)]
impl Drop for Held {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Keeps `file` from being removed ([`Held`]). `None` where that does not
/// stop this user (root, on Unix).
fn hold(file: &Path) -> Option<Held> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(file)
            .unwrap();
        Some(Held { _file: file })
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = file.parent().unwrap().to_owned();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let held = Held { dir };
        let probe = held.dir.join("probe");
        if std::fs::write(&probe, "").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return None;
        }
        Some(held)
    }
}

/// #449: a hook that cannot take a compaction (the database busy) fails
/// and leaves its mark to the next one. One that takes it and cannot
/// remove its mark (said on stderr) leaves it behind: the mark opens
/// nothing again, and goes once it can.
#[test]
fn a_compaction_mark_left_behind_opens_its_window_once() {
    let p = Compacting::new();
    context_of(&p.run("session-start", json!({"source": "startup"})));
    p.failed_compaction();

    // The next hook cannot take it either: the database is still busy.
    let lock = rusqlite::Connection::open(&p.db).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let busy = p.run("prompt", json!({"prompt": "go on"}));
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    assert!(!busy.status.success());
    assert_eq!(p.epoch(), 0);
    assert_eq!(p.marks().len(), 1, "the compaction still waits");

    // The one after takes it, and cannot remove the mark.
    let mark = p.marks_dir().join(&p.marks()[0]);
    let Some(held) = hold(&mark) else {
        return;
    };
    let out = p.run("prompt", json!({"prompt": "go on"}));
    let next = context_of(&out);
    assert!(next.contains(MISSED) && next.contains(ALWAYS), "{next}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could not remove the mark"), "{err}");
    assert_eq!(p.epoch(), 1);
    assert_eq!(p.marks().len(), 1, "left behind");
    let again = context_of(&p.run("prompt", json!({"prompt": "and now?"})));
    assert!(
        !again.contains(MISSED) && !again.contains(ALWAYS),
        "{again}"
    );
    assert_eq!(p.epoch(), 1, "once");

    drop(held);
    context_of(&p.run("prompt", json!({"prompt": "and then?"})));
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
}

/// #449: compactions that cannot be read hold the conversation instead of
/// letting it go by a context window it may have lost. The folder where
/// they wait cannot be listed (no read permission; it still takes the new
/// mark): the compaction's start fails, the next message is blocked
/// (exit 2) saying why, and the nomd the agent runs fails too (as the MCP
/// server's call does); the hook before a tool call fails without
/// blocking it. Once the folder can be read, the message opens the
/// window. Unix only, and not as root, whom no permission stops.
#[cfg(unix)]
#[test]
fn compactions_that_cannot_be_read_hold_the_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let p = Compacting::new();
    ok(p.path(), &p.db, &["add", "Write the parser"]);
    context_of(&p.run("session-start", json!({"source": "startup"})));
    let dir = p.marks_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    // Search and write, no read.
    mode(0o333);
    if std::fs::read_dir(&dir).is_ok() {
        mode(0o755);
        return;
    }
    let start = p.run("session-start", json!({"source": "compact"}));
    let err = String::from_utf8_lossy(&start.stderr);
    assert_eq!(start.status.code(), Some(1), "{err}");
    assert!(
        err.contains("could not read the compactions waiting"),
        "{err}"
    );
    let message = p.run("prompt", json!({"prompt": "go on"}));
    let err = String::from_utf8_lossy(&message.stderr);
    assert_eq!(message.status.code(), Some(2), "blocked: {err}");
    assert!(err.contains("make the folder readable"), "{err}");
    let show = nomd_as(p.path(), &p.db, &["show", "1"], "", Some("s"));
    let err = String::from_utf8_lossy(&show.stderr);
    assert!(!show.status.success(), "{err}");
    assert!(
        err.contains("could not read the compactions waiting"),
        "{err}"
    );
    let call = json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1"});
    assert_eq!(p.run("pre-tool-use", call).status.code(), Some(1));
    assert_eq!(p.epoch(), 0);

    mode(0o755);
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(next.contains(MISSED) && next.contains(ALWAYS), "{next}");
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
}

/// #449: a compaction waits for its own database: the session's hooks on
/// another one in the same folder, which does not know the session or
/// does, neither take its mark nor remove it.
#[test]
fn a_compaction_waits_for_its_own_database() {
    let p = Compacting::new();
    let other = p.path().join("other.db");
    ok(p.path(), &other, &["init"]);
    context_of(&p.run("session-start", json!({"source": "startup"})));
    p.failed_compaction();

    // The first does not know the session (and opens it), the second does.
    for n in 0..2 {
        let prompt = json!({"prompt": format!("elsewhere {n}")});
        context_of(&p.run_on(&other, "s", "prompt", &prompt));
        assert_eq!(p.marks().len(), 1, "it still waits");
        assert_eq!(epoch_on(&other, "s"), 0);
    }
    let next = context_of(&p.run("prompt", json!({"prompt": "back"})));
    assert!(next.contains(MISSED), "{next}");
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
    assert_eq!(epoch_on(&other, "s"), 0);
}

/// #449: a compaction whose mark cannot be made (said on stderr) opens
/// its window when its start gets to the database, once.
#[test]
fn a_compaction_whose_mark_cannot_be_made_opens_its_window_at_its_start() {
    let p = Compacting::new();
    context_of(&p.run("session-start", json!({"source": "startup"})));
    // A file where the marks' folder goes.
    std::fs::write(p.path().join("compactions"), "").unwrap();
    let out = p.run("session-start", json!({"source": "compact"}));
    let start = context_of(&out);
    assert!(start.contains(BRIEF), "{start}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could not mark the compaction"), "{err}");
    assert_eq!(p.epoch(), 1);
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(!next.contains(MISSED) && !next.contains(ALWAYS), "{next}");
    assert_eq!(p.epoch(), 1);
}

/// #700: the folder where a start and its message hook stop for the test
/// (`NOMD_TEST_GATES`), at the points where they meet: the file `name` says
/// one got to point `name`; `name.go` lets it on. Which one gets where
/// first is then the test's to say, not the clock's.
struct Gates(tempfile::TempDir);

impl Gates {
    fn new() -> Self {
        Gates(tempfile::tempdir().unwrap())
    }

    /// The environment that makes a hook stop at them.
    fn env(&self) -> (&'static str, &str) {
        ("NOMD_TEST_GATES", self.0.path().to_str().unwrap())
    }

    /// Whether a hook got to point `name`.
    fn was_reached(&self, name: &str) -> bool {
        self.0.path().join(name).exists()
    }

    /// Waits until a hook gets to point `name`.
    fn reached(&self, name: &str) {
        let from = std::time::Instant::now();
        while !self.was_reached(name) {
            assert!(
                from.elapsed() < std::time::Duration::from_secs(60),
                "no hook got to {name}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Lets on the hook at point `name`, or that will get there.
    fn open(&self, name: &str) {
        std::fs::write(self.0.path().join(format!("{name}.go")), "").unwrap();
    }
}

impl Compacting {
    /// Hook `event` of Claude Code session `session` on `state.db`, started
    /// and left running, its input written, with more environment.
    fn spawn(
        &self,
        session: &str,
        event: &str,
        extra: &Value,
        env: &[(&str, &str)],
    ) -> std::process::Child {
        self.spawn_read(session, event, extra, env, true)
    }

    /// [`Compacting::spawn`]; without `read`, its stdout is closed before
    /// the hook has its input: it cannot write its output.
    fn spawn_read(
        &self,
        session: &str,
        event: &str,
        extra: &Value,
        env: &[(&str, &str)],
        read: bool,
    ) -> std::process::Child {
        let cwd = self.path().to_str().unwrap();
        let mut input = json!({"session_id": session, "cwd": cwd});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        let mut cmd = nomd_cmd();
        cmd.env_remove("CLAUDE_CODE_SESSION_ID");
        cmd.env_remove("CLAUDE_PROJECT_DIR");
        cmd.env("NOMD_SUMMARY", "off");
        cmd.env("NOMD_RELEVANCE", "off");
        cmd.env("NOMD_KIND_JUDGE", "off");
        cmd.env("NOMD_DB", &self.db);
        cmd.env("USERPROFILE", cwd);
        cmd.env("HOME", cwd);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .args(["hook", event])
            .current_dir(self.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !read {
            drop(child.stdout.take());
        }
        common::feed(&mut child, &input.to_string());
        child
    }

    /// Whether a turn of session `session` is open.
    fn turn_open(&self, session: &str) -> bool {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT turn_open FROM sessions WHERE external_id = ?1",
                [session],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// How many times session `session`'s conversation was given the guide.
    fn guides(&self, session: &str) -> i64 {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM injections i JOIN sessions s ON s.id = i.session_id
                  WHERE s.external_id = ?1 AND i.piece = 'guide'",
                [session],
                |r| r.get(0),
            )
            .unwrap()
    }
}

/// The marks of the starts of the session whose id is `hex` in hex, in
/// this thread's folder of the user (#700): `start.<id>` and
/// `decided.<id>`, sorted. The notes of its databases are not among them.
fn start_marks(hex: &str) -> Vec<String> {
    let dir = state_dir().join("sessions").join(hex);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains('.'))
        .collect();
    names.sort();
    names
}

/// #700: Claude Code's desktop app sends a session's first message on
/// after waiting about 5 s for its start, which may still be running, and
/// a start that ends after the message's hook is held back to the next
/// turn. The message waits for it (its mark in nomd's folder of the user)
/// until the start has written its output: here the start is held after
/// it wrote it, and the message is still waiting; it ends after the start,
/// and nothing says the start did not come. The message's turn stays open:
/// the start closed the turn before. A mark older than the hooks' time
/// limit, left by a start Claude Code killed, is not waited for, and goes.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_message_waits_until_its_sessions_start_has_given_its_context() {
    use std::io::BufRead as _;
    let p = Compacting::new();
    let gates = Gates::new();
    let env = [gates.env()];
    let mut start = p.spawn("s", "session-start", &json!({"source": "startup"}), &env);
    gates.reached("start-decides");
    let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
    gates.reached("message-waits");
    gates.open("start-decides");
    gates.reached("start-ends");
    // The start's output is out, its mark still there, and its decision.
    let mut line = String::new();
    std::io::BufReader::new(start.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let given: Value = serde_json::from_str(&line).unwrap();
    assert!(context(&given).contains(BRIEF), "{line}");
    let marks = start_marks("73");
    assert!(
        marks.len() == 2 && marks[0].starts_with("decided.") && marks[1].starts_with("start."),
        "{marks:?}"
    );
    let dir = state_dir().join("sessions").join("73");
    assert_eq!(
        std::fs::read_to_string(dir.join(&marks[0])).unwrap(),
        "give"
    );
    let mut message = message;
    assert!(
        message.try_wait().unwrap().is_none(),
        "the message waits for the start's end"
    );
    gates.open("start-ends");
    let start = start.wait_with_output().unwrap();
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    let message = context_of(&message.wait_with_output().unwrap());
    assert!(!message.contains(MISSED), "{message}");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));
    assert!(p.turn_open("s"));

    // Session "k" ("6b"): a mark left by a start killed a minute ago.
    let dir = state_dir().join("sessions").join("6b");
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(dir.join("start.999999")).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    let gates = Gates::new();
    let killed = p.spawn("k", "prompt", &json!({"prompt": "hello"}), &[gates.env()]);
    let killed = context_of(&killed.wait_with_output().unwrap());
    assert!(!gates.was_reached("message-waits"));
    assert!(killed.contains(MISSED), "{killed}");
    assert!(start_marks("6b").is_empty(), "{:?}", start_marks("6b"));
}

/// #700: a start the message waited for no more (here the message stops
/// waiting while the start is held before it decides whether it gives its
/// context) gives nothing: the message said it did not come, and the start,
/// held back by Claude Code to the next turn, would say what was so before
/// that turn. It records nothing as given, so `todo`, where the message
/// sent the agent, brings it as it is then; nor does it give what its
/// maintenance found (review of 0ec07c7: it went out alone, a turn late);
/// and it leaves open the turn the message opened. A start right after (a
/// resume), in the same second as the notice, is whole: it decides by its
/// own mark, not by the clock.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_start_the_message_waited_for_no_more_gives_nothing_and_leaves_the_turn() {
    let p = Compacting::new();
    // Work gone quiet: each start's verify notes it.
    ok(p.path(), &p.db, &["add", "Quiet work"]);
    ok(p.path(), &p.db, &["status", "1", "in_progress"]);
    rusqlite::Connection::open(&p.db)
        .unwrap()
        .execute_batch("UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = 1")
        .unwrap();
    let gates = Gates::new();
    let env = [gates.env()];
    let start = p.spawn("s", "session-start", &json!({"source": "startup"}), &env);
    gates.reached("start-decides");
    let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
    gates.reached("message-waits");
    gates.open("message-gives-up");
    let message = context_of(&message.wait_with_output().unwrap());
    assert!(message.contains(MISSED), "{message}");
    assert!(p.turn_open("s"));

    gates.open("start-ends");
    gates.open("start-decides");
    let late = start.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&late.stderr);
    assert!(err.contains("[stale work]"), "said on stderr: {err}");
    assert_eq!(context_of(&late), "", "nothing at all");
    assert_eq!(p.guides("s"), 0, "not given: todo brings it");
    let logged: String = rusqlite::Connection::open(&p.db)
        .unwrap()
        .query_row(
            "SELECT c.args FROM calls c JOIN sessions s ON s.id = c.session_id
              WHERE s.external_id = 's' AND c.name LIKE 'SessionStart%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(logged.starts_with("late:"), "{logged}");
    assert!(p.turn_open("s"), "the message's turn stays open");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));

    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(resumed.contains(BRIEF), "{resumed}");
    assert!(resumed.contains("[stale work]"), "{resumed}");
    assert_eq!(p.guides("s"), 1);
}

/// #716: the turn of the message that waited for the start no more may end
/// (the Stop hook) before that start gets to decide: the start, late, does
/// not open it again, in a new session or a resumed one. Nor does one that
/// finds the notice given (#707). A turn an earlier process left open is
/// still ended by a resume's start.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_late_start_does_not_open_again_a_turn_that_ended() {
    let p = Compacting::new();
    let stop = || {
        let out = p.run("stop", json!({"stop_hook_active": true}));
        assert!(out.status.success());
        assert!(!p.turn_open("s"), "the Stop hook ended it");
    };
    for source in ["startup", "resume"] {
        let gates = Gates::new();
        let env = [gates.env()];
        let start = p.spawn("s", "session-start", &json!({"source": source}), &env);
        gates.reached("start-decides");
        let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
        gates.reached("message-waits");
        gates.open("message-gives-up");
        context_of(&message.wait_with_output().unwrap());
        assert!(p.turn_open("s"), "{source}");
        stop();
        gates.open("start-ends");
        gates.open("start-decides");
        assert_eq!(context_of(&start.wait_with_output().unwrap()), "");
        assert!(!p.turn_open("s"), "{source}: the turn stays ended");
    }

    // The start that finds the notice given, not waited for.
    let late = p.run("session-start", json!({"source": "startup"}));
    assert_eq!(context_of(&late), "");
    assert!(!p.turn_open("s"));

    // Interrupted: no Stop hook. The next process's start ends the turn.
    context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(p.turn_open("s"));
    context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(!p.turn_open("s"), "left open by an earlier process");
}

/// #700: starts of a session that overlap each have their mark: one that
/// ends does not take the other's, and the message waits for the one still
/// running.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_message_waits_for_each_start_of_its_session_still_running() {
    let p = Compacting::new();
    let gates = Gates::new();
    let env = [gates.env()];
    let first = p.spawn("s", "session-start", &json!({"source": "startup"}), &env);
    gates.reached("start-decides");
    let second = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(second.contains(BRIEF), "{second}");
    let marks = start_marks("73");
    assert!(
        marks.len() == 1 && marks[0].starts_with("start."),
        "the first's stays: {marks:?}"
    );
    let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
    gates.reached("message-waits");
    gates.open("start-ends");
    gates.open("start-decides");
    context_of(&first.wait_with_output().unwrap());
    let message = context_of(&message.wait_with_output().unwrap());
    assert!(!message.contains(MISSED), "{message}");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));
}

/// #740: of two starts of a session that overlap, the one that records its
/// context last does not give the guide and the brief again: it sees what
/// the other gave since it opened the session, and gives what is new. A
/// compaction's start is whole all the same.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn of_two_starts_at_once_one_gives_the_guide_and_the_brief() {
    let p = Compacting::new();
    for (source, whole) in [("resume", false), ("compact", true)] {
        let given = p.guides("s");
        let gates = Gates::new();
        let env = [gates.env()];
        let first = p.spawn("s", "session-start", &json!({"source": source}), &env);
        gates.reached("start-decides");
        if !whole {
            let second = context_of(&p.run("session-start", json!({"source": "resume"})));
            assert!(second.contains(BRIEF), "{second}");
        }
        gates.open("start-ends");
        gates.open("start-decides");
        let first = context_of(&first.wait_with_output().unwrap());
        assert_eq!(first.contains(BRIEF), whole, "{source}: {first}");
        assert_eq!(first.contains(ALWAYS), whole, "{source}: {first}");
        assert_eq!(p.guides("s"), given + 1, "{source}");
    }
}

/// #707: a start the message hook did not find running (it had not made
/// its mark yet when the message looked, or makes none: no folder of the
/// user) gets to record its context after the message told the
/// conversation it did not come. Claude Code would hold it back to a later
/// turn: it gives nothing and records nothing as given, so `todo`, where
/// the notice sent the agent, brings the start as it is then; nor does it
/// give its notes, and it leaves the message's turn open. A resume after
/// the notice, which the notice is not about, gives its start whole, and
/// no message tells again.
#[test]
fn a_start_that_finds_the_notice_given_gives_nothing() {
    let p = Compacting::new();
    // Work gone quiet: each start's verify notes it.
    ok(p.path(), &p.db, &["add", "Quiet work"]);
    ok(p.path(), &p.db, &["status", "1", "in_progress"]);
    rusqlite::Connection::open(&p.db)
        .unwrap()
        .execute_batch("UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = 1")
        .unwrap();
    // The message first: no start is running yet.
    let message = context_of(&p.run("prompt", json!({"prompt": "hello"})));
    assert!(
        message.contains(MISSED) && message.contains(ALWAYS),
        "{message}"
    );

    let late = p.run("session-start", json!({"source": "startup"}));
    let err = String::from_utf8_lossy(&late.stderr);
    assert!(err.contains("[stale work]"), "said on stderr: {err}");
    assert_eq!(context_of(&late), "", "nothing at all");
    assert_eq!(p.guides("s"), 0, "not given: todo brings it");
    let logged: String = rusqlite::Connection::open(&p.db)
        .unwrap()
        .query_row(
            "SELECT c.args FROM calls c JOIN sessions s ON s.id = c.session_id
              WHERE s.external_id = 's' AND c.name LIKE 'SessionStart%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        logged.starts_with("late:") && logged.contains("told"),
        "{logged}"
    );
    assert!(p.turn_open("s"), "the message's turn stays open");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));

    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(
        resumed.contains(BRIEF) && resumed.contains("[stale work]"),
        "{resumed}"
    );
    assert_eq!(p.guides("s"), 1);
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(!next.contains(MISSED), "{next}");
}

/// #707: a message that recorded its notice that the start did not come
/// and ended before writing it (here, nothing reads its output) told the
/// conversation nothing, and the start that found the notice gave nothing:
/// the next message tells it, and only that one.
#[test]
fn a_notice_never_written_is_told_by_the_next_message() {
    let p = Compacting::new();
    let cut = p.spawn_read("s", "prompt", &json!({"prompt": "hello"}), &[], false);
    let cut = cut.wait_with_output().unwrap();
    assert!(!cut.status.success(), "it could not write its output");
    let late = p.run("session-start", json!({"source": "startup"}));
    assert_eq!(context_of(&late), "", "it found the notice");
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(next.contains(MISSED), "{next}");
    let after = context_of(&p.run("prompt", json!({"prompt": "and now?"})));
    assert!(!after.contains(MISSED), "once: {after}");
}

/// #449: the nomd the agent runs (`CLAUDE_CODE_SESSION_ID`) takes its
/// conversation's compactions too: after one no hook took, an item the
/// conversation got before comes whole again, not as unchanged.
#[test]
fn the_nomd_the_agent_runs_takes_its_conversations_compactions() {
    let p = Compacting::new();
    ok(p.path(), &p.db, &["add", "Write the parser"]);
    context_of(&p.run("session-start", json!({"source": "startup"})));
    let show = || ok_as(p.path(), &p.db, &["show", "1"], "s");
    let unchanged = "unchanged since you got it";
    assert!(!show().contains(unchanged));
    assert!(show().contains(unchanged));
    p.failed_compaction();
    let after = show();
    assert!(
        after.contains("Write the parser") && !after.contains(unchanged),
        "{after}"
    );
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
}

/// #449: the start of a session takes the compactions other sessions left
/// waiting (one whose hooks never reached the database again); one of a
/// session the database does not know goes with nothing to open, and what
/// is not a mark stays. A resume after such a compaction gets its start
/// whole: what the conversation has is what its window has, whichever
/// hook opened the window.
#[test]
fn a_start_takes_the_compactions_other_sessions_left() {
    let p = Compacting::new();
    let startup = json!({"source": "startup"});
    context_of(&p.run_on(&p.db, "s", "session-start", &startup));
    context_of(&p.run_on(&p.db, "t", "session-start", &startup));
    let dir = p.marks_dir();
    std::fs::create_dir_all(dir.join("73.cc")).unwrap();
    for name in ["74.aa", "75.bb", "junk"] {
        std::fs::write(dir.join(name), "").unwrap();
    }

    context_of(&p.run_on(&p.db, "n", "session-start", &startup));
    // "t" ("74"): its compaction opened its window; "u" ("75") is no
    // session; a folder is no mark.
    assert_eq!(epoch_on(&p.db, "t"), 1);
    assert_eq!(p.epoch(), 0);
    assert_eq!(p.marks(), ["73.cc", "junk"]);
    let mut store = Store::open(&p.db, Actor::default()).unwrap();
    assert_eq!(store.attach_session("u").unwrap(), None);
    drop(store);

    let resume = json!({"source": "resume"});
    let t = context_of(&p.run_on(&p.db, "t", "session-start", &resume));
    assert!(t.contains(BRIEF), "compacted, its start comes whole: {t}");
    let s = context_of(&p.run_on(&p.db, "s", "session-start", &resume));
    assert!(!s.contains(BRIEF), "in its window, what is new only: {s}");
}

/// A Jev on a local port that answers every request with 503, as a
/// TypeSafe that is down does.
fn jev_down() -> String {
    jev_down_recording().0
}

/// [`jev_down`], with the body of every request it got, kept before the
/// answer goes.
fn jev_down_recording() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
    let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = std::sync::Arc::clone(&got);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut req = vec![0; length];
            let _ = reader.read_exact(&mut req);
            kept.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&req).into_owned());
            let body = "down for maintenance";
            let _ = write!(
                stream,
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, got)
}

/// #291: the relevance judge fails (here Jev answers 503). The mechanical
/// selection goes in, and the message says so once per context epoch,
/// after its context, with the reason; every failure goes to stderr and
/// marks the entries it let through, and `nomd stats` counts it.
#[test]
fn a_failing_relevance_judge_is_said_once_and_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &[
            "add",
            "Sessões compartilhadas entre worktrees",
            "--kind",
            "note",
        ],
    );
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let cwd = d.to_str().unwrap();
    let url = jev_down();
    let run = |event: &str, input: Value| -> (String, String) {
        let mut cmd = nomd_cmd();
        // The fake Jev is local: no proxy in the way (#393), and the
        // user's own ~/.claude settings stay out.
        for proxy in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            cmd.env_remove(proxy);
        }
        let mut child = cmd
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "jev")
            .env("NOMD_RELEVANCE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .env("USERPROFILE", cwd)
            .env("HOME", cwd)
            .args(["hook", event])
            .current_dir(d)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, &input.to_string());
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "hook {event}: {err}");
        let text = String::from_utf8(out.stdout).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        (context(&v).to_owned(), err)
    };
    let prompt = |text: &str| {
        run(
            "prompt",
            json!({"session_id": "cc-1", "cwd": cwd, "prompt": text}),
        )
    };
    let signals = |title: &str| -> String {
        let s = Store::open(&db, Actor::default()).unwrap();
        s.connection()
            .query_row(
                "SELECT j.signals FROM injections j JOIN items i ON i.id = j.target_id
                  WHERE j.target_type = 'item' AND i.title = ?1",
                [title],
                |r| r.get(0),
            )
            .unwrap()
    };
    let notice = "the relevance judge failed on this message";
    run(
        "session-start",
        json!({"session_id": "cc-1", "cwd": cwd, "source": "startup"}),
    );

    let (_, last) = recorded_since(&db, 0);
    let (first, err) = prompt("sessões em worktrees");
    assert!(first.contains("Sessões compartilhadas"), "{first}");
    let tail = first.lines().last().unwrap();
    assert!(tail.starts_with(&format!("nomd: {notice}")), "{first}");
    assert!(
        tail.contains("Jev answered 503: down for maintenance"),
        "{first}"
    );
    assert!(tail.contains("NOMD_RELEVANCE=off"), "{first}");
    assert!(err.contains("relevance judge failed"), "{err}");
    let (recorded, _) = recorded_since(&db, last);
    assert_eq!(recorded, first, "recorded as sent (#103)");
    assert_eq!(
        signals("Sessões compartilhadas entre worktrees"),
        "text,judge_failed"
    );

    // It fails again: said once, still marked and on stderr.
    let (second, err) = prompt("parser de configuração");
    assert!(second.contains("Parser de configuração"), "{second}");
    assert!(!second.contains(notice), "once: {second}");
    assert!(err.contains("relevance judge failed"), "{err}");
    assert_eq!(signals("Parser de configuração"), "text,judge_failed");

    let stats = ok(d, &db, &["stats"]);
    assert!(stats.contains("relevance judge: failed on "), "{stats}");
    // By the messages' calls (#503).
    assert!(
        stats.contains(
            "relevance judge by message (2 recorded): answered 0 (kept 0 of 0 entries), failed \
             2, no time left 0, nothing to ask 0, no judge 0; waited for it: median "
        ),
        "{stats}"
    );
    assert!(stats.contains("judge_failed"), "{stats}");
}

/// A stand-in for the `claude` CLI as the relevance judge: saves its
/// arguments next to itself and keeps no entry.
fn fake_relevance_claude(dir: &Path) -> std::path::PathBuf {
    fake_claude_answering(dir, r#"{"needed": []}"#)
}

/// A stand-in for the `claude` CLI whose model answers `result`, wrapped as
/// `claude -p --output-format json` wraps it; saves its arguments next to
/// itself.
fn fake_claude_answering(dir: &Path, result: &str) -> std::path::PathBuf {
    let answer = json!({"is_error": false, "result": result}).to_string();
    fake_claude_printing(dir, format!("{answer}\n").as_bytes())
}

/// A stand-in for the `claude` CLI that reads its stdin and prints
/// `stdout` byte for byte (from a file, through `type` or `cat`: any byte
/// goes, whatever the console's code page); saves its arguments and the
/// prompt it read next to itself (`args.txt`, `prompt.txt`).
fn fake_claude_printing(dir: &Path, stdout: &[u8]) -> std::path::PathBuf {
    std::fs::write(dir.join("stdout.bin"), stdout).unwrap();
    if cfg!(windows) {
        let p = dir.join("fake-claude.cmd");
        std::fs::write(
            &p,
            "@echo off\r\necho %* > \"%~dp0args.txt\"\r\nfindstr \"^\" > \"%~dp0prompt.txt\"\r\ntype \"%~dp0stdout.bin\"\r\n",
        )
        .unwrap();
        p
    } else {
        let p = dir.join("fake-claude");
        std::fs::write(
            &p,
            "#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/args.txt\"\ncat > \"$(dirname \"$0\")/prompt.txt\"\ncat \"$(dirname \"$0\")/stdout.bin\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }
}

/// #377: `nomd context --judge jev|claude` runs that judge or fails, with
/// the model NOMD_RELEVANCE_MODEL gives the judge NOMD_RELEVANCE picks, as
/// the hook does; `compare` names the judge it could not run and why, and
/// works with --prompt only; --judge needs --prompt or --claim.
#[test]
fn context_runs_the_judge_it_is_asked_for_or_says_why_not() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let fake = fake_relevance_claude(d);
    let fake = fake.to_str().unwrap();
    let args = d.join("args.txt");
    // No key and no judge from the user's environment: nothing here
    // reaches a real judge.
    let run = |cmd: &[&str], env: &[(&str, &str)]| -> (bool, String, String) {
        let _ = std::fs::remove_file(&args);
        let mut c = nomd_cmd();
        for var in [
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PROJECT_DIR",
            "TYPESAFE_API_KEY",
            "NOMD_JUDGE_CMD",
            "NOMD_RELEVANCE",
            "NOMD_RELEVANCE_MODEL",
        ] {
            c.env_remove(var);
        }
        c.env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_DB", &db);
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.args(cmd).current_dir(d).output().unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let model = || std::fs::read_to_string(&args).unwrap();
    let prompt = ["context", "--prompt", "parser de configuração"];
    let with = |judge: &'static str| [&prompt[..], &["--judge", judge]].concat();

    // Asked for by name and not available: an error, not the mechanical
    // selection as if the judge had kept everything.
    let (ok_, out, err) = run(&with("jev"), &[]);
    assert!(!ok_ && out.is_empty(), "{out}");
    assert!(
        err.contains("--judge jev: TYPESAFE_API_KEY is not set"),
        "{err}"
    );
    let (ok_, _, err) = run(&with("claude"), &[("PATH", d.to_str().unwrap())]);
    assert!(!ok_, "{err}");
    assert!(
        err.contains("--judge claude: the claude command was not found"),
        "{err}"
    );
    let (ok_, _, err) = run(&["context", "--claim", "1", "--judge", "jev"], &[]);
    assert!(!ok_ && err.contains("TYPESAFE_API_KEY"), "{err}");

    // The model the hook would use: NOMD_RELEVANCE's judge gets
    // NOMD_RELEVANCE_MODEL, the other its default.
    let claude = [
        ("NOMD_JUDGE_CMD", fake),
        ("NOMD_RELEVANCE", "claude"),
        ("NOMD_RELEVANCE_MODEL", "sonnet-test"),
    ];
    let (ok_, out, err) = run(&with("claude"), &claude);
    assert!(ok_, "{err}");
    assert!(model().contains("--model sonnet-test"), "{}", model());
    // The fake keeps nothing: the judge ran.
    assert!(out.contains("(nothing to inject)"), "{out}");
    assert!(err.contains("left out by the relevance judge: #1"), "{err}");
    let jev = [
        ("NOMD_JUDGE_CMD", fake),
        ("NOMD_RELEVANCE", "jev"),
        ("NOMD_RELEVANCE_MODEL", "jev-test"),
    ];
    let (ok_, _, err) = run(&with("claude"), &jev);
    assert!(ok_, "{err}");
    assert!(model().contains("--model haiku"), "{}", model());

    // compare: Jev unavailable, and why; Haiku with the hook's model, and
    // the entries judged listed before it.
    let (ok_, out, err) = run(&with("compare"), &claude);
    assert!(ok_, "{err}");
    assert!(
        out.contains("jev    unavailable: TYPESAFE_API_KEY is not set"),
        "{out}"
    );
    assert!(out.contains("judged: #1"), "{out}");
    assert!(out.contains("keeps: -"), "{out}");
    assert!(model().contains("--model sonnet-test"), "{}", model());

    // compare is for --prompt; --judge needs --prompt or --claim.
    let (ok_, _, err) = run(&["context", "--claim", "1", "--judge", "compare"], &claude);
    assert!(!ok_ && err.contains("--prompt only"), "{err}");
    let (ok_, _, err) = run(&["context", "--judge", "off"], &[]);
    assert!(!ok_ && err.contains("--prompt"), "{err}");
}

/// #389: the message goes to the relevance judge masked whoever gives it:
/// `nomd context --prompt` with `--judge claude`, `jev` and `compare`, as
/// the message hook does. What the fake `claude` read and what the fake
/// Jev got hold `[secret: …]` where the password and the token were.
#[test]
fn a_key_in_the_message_never_reaches_the_relevance_judge() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let fake = fake_relevance_claude(d);
    let (url, got) = jev_down_recording();
    let read = d.join("prompt.txt");
    let message = "parser de configuração: postgres://app:Hunter22db@db/app e \
                   ghp_1234567890abcdefghijABCDEFGHIJ123456";
    // Only the fakes: no proxy in the way (#393), no model from the user's
    // environment, and the user's own ~/.claude settings stay out.
    let run = |args: &[&str], stdin: &str, relevance: &str| -> String {
        let _ = std::fs::remove_file(&read);
        let mut cmd = nomd_cmd();
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PROJECT_DIR",
            "NOMD_RELEVANCE_MODEL",
        ] {
            cmd.env_remove(var);
        }
        let mut child = cmd
            .env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", relevance)
            .env("NOMD_JUDGE_CMD", &fake)
            .env("NOMD_RELEVANCE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .env("USERPROFILE", cwd)
            .env("HOME", cwd)
            .args(args)
            .current_dir(d)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, stdin);
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let masked = |sent: &str| {
        assert!(
            !sent.contains("Hunter22db") && !sent.contains("ghp_"),
            "{sent}"
        );
        assert!(
            sent.contains("postgres://app:[secret: a password in a URL]@db/app"),
            "{sent}"
        );
        assert!(sent.contains("[secret: a GitHub token]"), "{sent}");
    };
    let claude_read = || {
        let sent = std::fs::read(&read).expect("the fake claude ran");
        masked(&String::from_utf8_lossy(&sent));
    };
    let jev_got = || {
        let sent = std::mem::take(&mut *got.lock().unwrap());
        assert!(!sent.is_empty(), "the fake Jev was called");
        for s in &sent {
            masked(s);
        }
    };

    let prompt = ["context", "--prompt", message, "--judge"];
    let out = run(&[&prompt[..], &["claude"]].concat(), "", "off");
    assert!(out.contains("(nothing to inject)"), "the judge ran: {out}");
    claude_read();
    run(&[&prompt[..], &["jev"]].concat(), "", "off");
    jev_got();
    let out = run(&[&prompt[..], &["compare"]].concat(), "", "off");
    assert!(out.contains("judged: #1"), "{out}");
    claude_read();
    jev_got();

    // The message hook, one conversation per judge: one that was given
    // the item already would not ask about it again.
    let message_hook = |session: &str, judge: &str| {
        let input = json!({"session_id": session, "cwd": cwd, "prompt": message});
        run(&["hook", "prompt"], &input.to_string(), judge);
    };
    message_hook("cc-1", "claude");
    claude_read();
    message_hook("cc-2", "jev");
    jev_got();
}

/// #390: a judge asked for that cannot run is said, not taken for `off`: an
/// unknown value of NOMD_KIND_JUDGE or NOMD_RELEVANCE, and `claude` without
/// the command. The item is created, and the message gets the mechanical
/// selection.
#[test]
fn a_judge_asked_for_that_cannot_run_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    // The PATH without the folders that have a claude.
    let dirs: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .filter(|p| {
            !["claude", "claude.exe", "claude.cmd"]
                .iter()
                .any(|n| p.join(n).is_file())
        })
        .collect();
    let path = std::env::join_paths(dirs).unwrap();
    let base = [
        ("PATH", path.to_str().unwrap()),
        ("USERPROFILE", cwd),
        ("HOME", cwd),
        ("TYPESAFE_API_KEY", ""),
    ];
    let run = |args: &[&str], stdin: &str, env: (&str, &str)| -> String {
        let out = nomd_env(d, &db, args, stdin, None, &[&base[..], &[env]].concat());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "nomd {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    };
    let missing = "the claude command was not found in the PATH";
    let kind = "the second opinion on the kind did not run: ";
    let same = "the check for the same item already recorded did not run: ";
    let unknown = "unknown NOMD_KIND_JUDGE=\"on\" (use jev, claude or off)";

    let add = |title: &str, judge: &str| {
        let out = run(&["add", title], "", ("NOMD_KIND_JUDGE", judge));
        assert!(out.contains("created #"), "{out}");
        out
    };
    let out = add("Lexer drops the BOM", "on");
    assert!(out.contains(&format!("{kind}{unknown}")), "{out}");
    assert!(out.contains(&format!("{same}{unknown}")), "{out}");
    let out = add("Upload retries forever", "claude");
    assert!(out.contains(&format!("{kind}{missing}")), "{out}");
    // Off, and the default without its key, stay silent.
    for judge in ["off", "", "jev"] {
        let out = add(&format!("Quiet one {judge}"), judge);
        assert!(!out.contains("did not run"), "{judge:?}: {out}");
    }

    let message = |session: &str, judge: &str| {
        let input = json!({"session_id": session, "cwd": cwd, "prompt": "parser de configuração"});
        let out = run(
            &["hook", "prompt"],
            &input.to_string(),
            ("NOMD_RELEVANCE", judge),
        );
        let v: Value = serde_json::from_str(&out).unwrap();
        let text = context(&v).to_owned();
        assert!(text.contains("Parser de configuração"), "{judge:?}: {text}");
        text
    };
    let failed = "the relevance judge failed on this message";
    let out = message("cc-1", "on");
    assert!(
        out.contains(&format!("{failed} (unknown NOMD_RELEVANCE=\"on\"")),
        "{out}"
    );
    let out = message("cc-2", "claude");
    assert!(out.contains(&format!("{failed} ({missing}")), "{out}");
    for (session, judge) in [("cc-3", "off"), ("cc-4", "")] {
        let out = message(session, judge);
        assert!(!out.contains(failed), "{judge:?}: {out}");
    }
}

/// #384: a model's answer with a `}` before its first `{` and none after
/// it is a judge that failed, not a panic: the item and the topic are
/// created with the note that says why, and the message gets the
/// mechanical selection.
#[test]
fn an_answer_with_braces_out_of_order_fails_the_judge_without_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração", "--kind", "note"]);
    let fake = fake_claude_answering(d, "} see {");
    let fake = fake.to_str().unwrap();
    // The user's own ~/.claude settings stay out.
    let base = [
        ("NOMD_JUDGE_CMD", fake),
        ("USERPROFILE", cwd),
        ("HOME", cwd),
    ];
    let run = |args: &[&str], stdin: &str, env: &[(&str, &str)]| -> (String, String) {
        let out = nomd_env(d, &db, args, stdin, None, &[&base[..], env].concat());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "nomd {args:?}: {err}");
        (String::from_utf8(out.stdout).unwrap(), err)
    };
    let no_json = "the answer had no JSON";

    // The kind judge (`nomd add`, like create_item).
    let (out, err) = run(
        &["add", "Lexer drops the BOM", "--kind", "bug"],
        "",
        &[("NOMD_KIND_JUDGE", "claude")],
    );
    assert!(out.contains("created #2"), "{out}{err}");
    assert!(
        out.contains(&format!(
            "the second opinion on the kind did not run: {no_json}"
        )),
        "{out}{err}"
    );

    // The topic judge (`nomd topic add`, like create_topic).
    let topic = |name: &str, desc: &str, seen: &str, judge: &str| {
        run(
            &["topic", "add", name, desc, "--seen", seen],
            "",
            &[("NOMD_JUDGE", judge)],
        )
    };
    topic(
        "rede",
        "Networking: uploads, retries, HTTP errors and timeouts.",
        "1",
        "off",
    );
    let (out, err) = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        "claude",
    );
    assert!(out.contains("lexer"), "{out}{err}");
    assert!(
        format!("{out}{err}").contains(&format!("the semantic check did not run ({no_json})")),
        "{out}{err}"
    );

    // The relevance judge (the message hook): the mechanical selection.
    let relevance = [("NOMD_RELEVANCE", "claude")];
    let start = json!({"session_id": "cc-1", "cwd": cwd, "source": "startup"});
    run(&["hook", "session-start"], &start.to_string(), &relevance);
    let prompt = json!({"session_id": "cc-1", "cwd": cwd, "prompt": "parser de configuração"});
    let (out, err) = run(&["hook", "prompt"], &prompt.to_string(), &relevance);
    let v: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    let ctx = context(&v);
    assert!(ctx.contains("Parser de configuração"), "{out}{err}");
    assert!(
        ctx.contains("the relevance judge failed on this message") && ctx.contains(no_json),
        "{ctx}"
    );
}

/// A stand-in for the `claude` CLI that fails at once without reading its
/// stdin, as one whose login expired does: `reason` on stderr, byte for
/// byte (as in [`fake_claude_printing`]), and exit code 1.
fn fake_claude_failing(dir: &Path, reason: &[u8]) -> std::path::PathBuf {
    std::fs::write(dir.join("stderr.bin"), [reason, b"\n"].concat()).unwrap();
    if cfg!(windows) {
        let p = dir.join("fake-claude.cmd");
        std::fs::write(
            &p,
            "@echo off\r\ntype \"%~dp0stderr.bin\" 1>&2\r\nexit /b 1\r\n",
        )
        .unwrap();
        p
    } else {
        let p = dir.join("fake-claude");
        std::fs::write(
            &p,
            "#!/bin/sh\ncat \"$(dirname \"$0\")/stderr.bin\" >&2\nexit 1\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }
}

/// #385: the kind judge's claude fails without reading a prompt longer
/// than the pipe's buffer (a long body): the note says the real reason,
/// not `writing the prompt: ...`, and the item is created.
#[test]
fn a_claude_that_fails_before_reading_a_long_prompt_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let fake = fake_claude_failing(d, b"Invalid API key. Please run /login");
    let body = d.join("body.md");
    std::fs::write(&body, "A line of the body of a long item.\n".repeat(8_000)).unwrap();
    let out = nomd_env(
        d,
        &db,
        &[
            "add",
            "Lexer drops the BOM",
            "--kind",
            "bug",
            "--body-file",
            body.to_str().unwrap(),
        ],
        "",
        None,
        &[
            ("NOMD_KIND_JUDGE", "claude"),
            ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
            // The user's own ~/.claude settings stay out.
            ("USERPROFILE", cwd),
            ("HOME", cwd),
        ],
    );
    let (stdout, stderr) = (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    );
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains("created #1"), "{stdout}{stderr}");
    assert!(
        stdout.contains("the second opinion on the kind did not run: claude exited with ")
            && stdout.contains(": Invalid API key. Please run /login\n"),
        "{stdout}{stderr}"
    );
    assert!(!stdout.contains("writing the prompt"), "{stdout}");
}

/// #387: with NOMD_KIND_JUDGE=claude the notes of `nomd add` name the
/// model that read the item (Haiku, or the one NOMD_KIND_JUDGE_MODEL
/// gives) and show no probability, instead of `Jev reads #1 as a bug
/// (1.00)`: Jev did not read it, and Claude gives no probability.
#[test]
fn the_kind_judge_notes_name_the_claude_model_that_read() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let answer = json!({
        "kind": "bug", "also_task": false, "also_debt": false,
        "also_decision": true, "topic": "rede",
    });
    let fake = fake_claude_answering(d, &answer.to_string());
    let fake = fake.to_str().unwrap();
    let run = |args: &[&str], env: &[(&str, &str)]| -> String {
        let base = [
            ("NOMD_JUDGE_CMD", fake),
            // The user's own ~/.claude settings stay out.
            ("USERPROFILE", cwd),
            ("HOME", cwd),
        ];
        let out = nomd_env(d, &db, args, "", None, &[&base[..], env].concat());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "nomd {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    };
    run(
        &[
            "topic",
            "add",
            "rede",
            "Networking: uploads, retries, HTTP errors and timeouts.",
            "--seen",
            "1",
        ],
        &[("NOMD_JUDGE", "off")],
    );

    let claude = [("NOMD_KIND_JUDGE", "claude")];
    let out = run(&["add", "Upload fails on 503", "--kind", "note"], &claude);
    assert!(
        out.starts_with(
            "created #1\nnote: Haiku reads #1 as a bug, not a note: a defect: something that \
             exists and behaves wrongly or breaks, to be fixed. If you agree, change it: nomd \
             update 1 --kind bug.\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("note: Haiku reads #1 as also holding a decision: a choice"),
        "{out}"
    );
    assert!(
        out.contains("finds items by topic; Haiku reads it as about rede. Tag it: nomd tag 1"),
        "{out}"
    );
    assert!(!out.contains("Jev") && !out.contains("1.00"), "{out}");

    // Another model, named as given.
    let out = run(
        &["add", "Retry the upload on 503", "--kind", "task"],
        &[
            ("NOMD_KIND_JUDGE", "haiku"),
            ("NOMD_KIND_JUDGE_MODEL", "claude-sonnet-4-5"),
        ],
    );
    assert!(
        out.starts_with("created #2\nnote: claude-sonnet-4-5 reads #2 as a bug, not a task"),
        "{out}"
    );
    let args = std::fs::read_to_string(d.join("args.txt")).unwrap();
    assert!(args.contains("--model claude-sonnet-4-5"), "{args}");
}

/// #386: on Windows a broken `claude.cmd` says why in the OEM code page
/// (`ã` is 0xC6 in CP850). The topic judge's note carries that reason, read
/// with losses, instead of `claude exited with exit code: 1: ` and
/// nothing; and an answer with such a byte is still read (the synonym is
/// refused), instead of `unexpected output: EOF while parsing a value`.
#[test]
fn claude_output_that_is_not_utf8_is_read_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let topic = |name: &str, desc: &str, seen: &str, judge: &str, fake: &Path| {
        let out = nomd_env(
            d,
            &db,
            &["topic", "add", name, desc, "--seen", seen],
            "",
            None,
            &[
                ("NOMD_JUDGE", judge),
                ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
                // The user's own ~/.claude settings stay out.
                ("USERPROFILE", cwd),
                ("HOME", cwd),
            ],
        );
        let text = format!(
            "{}{}",
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap()
        );
        (out.status.success(), text)
    };
    let rede = "Networking: uploads, retries, HTTP errors and timeouts.";
    let (created, out) = topic("rede", rede, "1", "off", d);
    assert!(created, "{out}");

    // The failure says why.
    let fake = fake_claude_failing(
        d,
        b"O sistema n\xc6o pode encontrar o caminho especificado.",
    );
    let (created, out) = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        "claude",
        &fake,
    );
    assert!(created, "{out}");
    assert!(
        out.contains("the semantic check did not run (claude exited with ")
            && out.contains(": O sistema n\u{FFFD}o pode encontrar o caminho especificado.)"),
        "{out}"
    );

    // The answer is read.
    let answer = [
        &br#"{"is_error": false, "result": "Mesmo assunto, n"#[..],
        b"\xc6",
        br#"o outro: {\"same_as\": \"rede\", \"close\": []}"}"#,
        b"\n",
    ]
    .concat();
    let fake = fake_claude_printing(d, &answer);
    let (created, out) = topic(
        "conexoes",
        "Connections to remote servers: sockets, proxies and handshakes.",
        "3",
        "claude",
        &fake,
    );
    assert!(!created, "{out}");
    assert!(
        out.contains("judged 'conexoes' the same subject as the topic 'rede'"),
        "{out}"
    );
    assert!(!out.contains("did not run"), "{out}");
}

/// #391: the topic judge's prompt is filled in one pass. A `{name}` or a
/// `{desc}` written in an existing topic's description reaches the model as
/// written, not as the proposed topic's name and description.
#[test]
fn keys_written_in_a_topic_reach_the_topic_judge_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let fake = fake_claude_answering(d, r#"{"same_as": null, "close": []}"#);
    let topic = |name: &str, desc: &str, seen: &str, judge: &str| {
        let out = nomd_env(
            d,
            &db,
            &["topic", "add", name, desc, "--seen", seen],
            "",
            None,
            &[
                ("NOMD_JUDGE", judge),
                ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
                // The user's own ~/.claude settings stay out.
                ("USERPROFILE", cwd),
                ("HOME", cwd),
            ],
        );
        let text = format!(
            "{}{}",
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap()
        );
        assert!(out.status.success(), "{text}");
        text
    };
    topic(
        "modelos",
        "Prompt templates: {name}, {desc} and {pool} are filled in one pass.",
        "1",
        "off",
    );
    let out = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        "claude",
    );
    assert!(!out.contains("did not run"), "{out}");
    let prompt = std::fs::read_to_string(d.join("prompt.txt")).unwrap();
    assert!(
        prompt.contains(
            "- modelos: Prompt templates: {name}, {desc} and {pool} are filled in one pass."
        ),
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "Proposed new topic: lexer: Tokenizer of the configuration language: BOM, escapes."
        ),
        "{prompt}"
    );
    assert_eq!(prompt.matches("lexer").count(), 1, "{prompt}");
}

/// #596: with `NOMD_JUDGE` unset the topic judge is Jev when
/// `TYPESAFE_API_KEY` is set (here one on a local port, down), and the
/// Claude Code CLI without the key, as before; a value given is that judge
/// whatever the key.
#[test]
fn the_topic_judge_is_jev_by_default_and_claude_without_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    let fake = fake_claude_answering(d, r#"{"same_as": null, "close": []}"#);
    let (url, got) = jev_down_recording();
    let read = d.join("prompt.txt");
    // Only the fakes: no judge, model or key from the user's environment,
    // no proxy in the way (#393), and the user's own ~/.claude settings
    // stay out.
    let topic = |name: &str, desc: &str, seen: &str, env: &[(&str, &str)]| -> String {
        let _ = std::fs::remove_file(&read);
        let mut cmd = nomd_cmd();
        for var in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_PROJECT_DIR",
            "NOMD_JUDGE",
            "NOMD_JUDGE_MODEL",
            "TYPESAFE_API_KEY",
        ] {
            cmd.env_remove(var);
        }
        let out = cmd
            .env("NOMD_SUMMARY", "off")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_JUDGE_CMD", &fake)
            .env("NOMD_JUDGE_URL", &url)
            .env("NOMD_DB", &db)
            .env("USERPROFILE", cwd)
            .env("HOME", cwd)
            .envs(env.iter().copied())
            .args(["topic", "add", name, desc, "--seen", seen])
            .current_dir(d)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{text}");
        text
    };
    let claude_ran = || read.exists();
    let jev_got = || std::mem::take(&mut *got.lock().unwrap()).len();
    let key = ("TYPESAFE_API_KEY", "test-key");

    // The first topic has none to be compared with: no judge is asked.
    topic(
        "rede",
        "Networking: uploads, retries, HTTP errors and timeouts.",
        "1",
        &[key],
    );
    assert!(!claude_ran());
    assert_eq!(jev_got(), 0);

    // Unset, with the key: Jev (down, so the topic comes with the note).
    let out = topic(
        "lexer",
        "Tokenizer of the configuration language: BOM, escapes.",
        "2",
        &[key],
    );
    assert_eq!(jev_got(), 1, "{out}");
    assert!(!claude_ran(), "{out}");
    assert!(
        out.contains("the semantic check did not run (Jev answered 503"),
        "{out}"
    );

    // Unset, without the key: the CLI, the default until #596.
    let out = topic("banco", "SQLite schema, migrations and queries.", "3", &[]);
    assert!(claude_ran(), "{out}");
    assert_eq!(jev_got(), 0, "{out}");
    assert!(!out.contains("did not run"), "{out}");

    // A value given is that judge, whatever the key.
    let out = topic(
        "cli",
        "Terminal commands, flags and their help text.",
        "4",
        &[key, ("NOMD_JUDGE", "claude")],
    );
    assert!(claude_ran(), "{out}");
    assert_eq!(jev_got(), 0, "{out}");
    let out = topic(
        "pagina",
        "The local HTML page: tabs, forms and styles.",
        "5",
        &[("NOMD_JUDGE", "jev")],
    );
    assert!(!claude_ran(), "{out}");
    assert_eq!(jev_got(), 0, "{out}");
    assert!(
        out.contains(
            "the semantic check did not run (NOMD_JUDGE=jev, but TYPESAFE_API_KEY is not set)"
        ),
        "{out}"
    );
}

/// #391: the summary's prompt is filled in one pass. A `{conversation}` in
/// the draft (the user's last message) stays as written, instead of
/// becoming a second copy of the transcript.
#[test]
fn keys_written_in_the_draft_reach_the_summary_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let message = "fill {conversation} and {draft} in one pass";
    let transcript = d.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        [
            json!({"type": "user", "message": {"role": "user", "content": message}}),
            json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "Filled in src/prompt.rs."}]}}),
        ]
        .map(|v| v.to_string())
        .join("\n"),
    )
    .unwrap();
    let fake = fake_claude(d, false);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let run = |event: &str, extra: Value| {
        let mut input = json!({
            "session_id": "cc-auto",
            "cwd": d.to_str().unwrap(),
            "transcript_path": transcript.to_str().unwrap(),
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let out = nomd_env(d, &db, &["hook", event], &input.to_string(), None, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run("session-start", json!({"source": "startup"}));
    run("prompt", json!({"prompt": message}));
    ok_as(
        d,
        &db,
        &["add", "Fill prompts in one pass", "-k", "bug"],
        "cc-auto",
    );
    run("session-end", json!({"reason": "prompt_input_exit"}));

    // The summary runs in the background; its line in summary.log ends it.
    let log = || std::fs::read_to_string(d.join("summary.log")).unwrap_or_default();
    for _ in 0..200 {
        if log().ends_with('\n') {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let logged = log();
    assert!(logged.contains(": summarized by "), "{logged}");
    let prompt = std::fs::read_to_string(d.join("prompt.txt")).unwrap();
    assert!(
        prompt.contains(&format!("last request: \"{message}\"")),
        "{prompt}"
    );
    assert_eq!(
        prompt
            .matches("assistant: Filled in src/prompt.rs.")
            .count(),
        1,
        "{prompt}"
    );
}

/// #165: a database migrated by a newer nomd. The message hook warns and
/// lets the message through instead of blocking the conversation; the
/// start says the same; the others stay quiet.
#[test]
fn a_database_newer_than_the_hooks_warns_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    {
        let s = Store::open(&db, Actor::default()).unwrap();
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

/// #169: a key in the user's message is masked before it is stored (and
/// before the relevance judge would see it); a key in `nomd add` is
/// refused.
#[test]
fn a_secret_in_the_message_is_masked_and_in_an_item_refused() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    hook(
        d,
        &db,
        "prompt",
        json!({"session_id": "cc-1", "cwd": d, "prompt": format!("deploy with {token}")}),
    );
    let s = Store::open(&db, Actor::default()).unwrap();
    let stored: i64 = s
        .connection()
        .query_row(
            "SELECT (SELECT count(*) FROM sessions WHERE last_prompt LIKE '%ghp_%')
                  + (SELECT count(*) FROM injections WHERE message LIKE '%ghp_%')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, 0);
    let last: String = s
        .connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert!(last.contains("[secret: a GitHub token]"), "{last}");
    drop(s);

    let out = nomd(
        d,
        &db,
        &["add", "Deploy", "--body", &format!("key {token}")],
        "",
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("secret") && !err.contains("ghp_"), "{err}");
}

/// #483: an Anthropic key in its documented shape whose hyphens leave only
/// runs shorter than 16, and a Helicone key of its older shape whose groups
/// are all words (both built at run time), in a URL, are masked in the
/// user's message and refused in `nomd add`; the slug of scikit-learn in
/// the same message is kept.
#[test]
fn an_sk_key_with_short_runs_is_masked_and_a_slug_kept() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    let body = "Fake_0nly-".repeat(10);
    let key = format!("sk-ant-api03-{}AA", &body[..93]);
    let tail = &key[key.len() - 20..];
    let url = format!("https://console.example.com/keys/{key}/edit");
    let slug = "https://example.com/blog/sk-learn-tutorial-2024-intro";
    let groups = ["fake", "only", "body", "keys"]
        .map(|w| format!("{w}042"))
        .join("-");
    let helicone = format!("sk-{groups}");
    let gateway = format!("https://gateway.example.com/{helicone}/v1");
    hook(
        d,
        &db,
        "prompt",
        json!({"session_id": "cc-1", "cwd": d, "prompt": format!("{url} and {slug} via {gateway}")}),
    );
    let s = Store::open(&db, Actor::default()).unwrap();
    let last: String = s
        .connection()
        .query_row("SELECT last_prompt FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        last,
        format!(
            "https://console.example.com/keys/[secret: an Anthropic API key]/edit and {slug} \
             via https://gateway.example.com/[secret: an API key (sk-)]/v1"
        )
    );
    for secret in [tail, groups.as_str()] {
        let stored: i64 = s
            .connection()
            .query_row(
                "SELECT count(*) FROM injections WHERE instr(message, ?1) > 0",
                [secret],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0, "{secret}");
    }
    drop(s);

    let out = nomd(d, &db, &["add", "Key", "--body", &url], "");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("an Anthropic API key") && !err.contains(tail),
        "{err}"
    );
    let out = nomd(d, &db, &["add", "Gateway", "--body", &gateway], "");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("an API key (sk-)") && !err.contains(&groups),
        "{err}"
    );
    let out = nomd(d, &db, &["add", "Article", "--body", slug], "");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A temporary folder that is a repository: a nomd given no database looks
/// for one there and never above it (#290, #419).
fn repo_of_its_own() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    dir
}

/// The hook `event` of a nomd given no database (no `NOMD_DB`), in `dir`,
/// with `env` on top of `nomd_cmd`'s: given none, it looks for one with
/// git, from `dir`.
fn hook_without_database(dir: &Path, event: &str, env: &[(&str, String)]) -> Output {
    let mut child = nomd_cmd()
        .env_remove("NOMD_DB")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .envs(env.iter().map(|(k, v)| (k, v)))
        .args(["hook", event])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(
        &mut child,
        &json!({"session_id": "cc-1", "cwd": dir, "prompt": "hi"}).to_string(),
    );
    child.wait_with_output().unwrap()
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
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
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

/// #202: a rule with a command trigger comes before the agent runs the
/// command (PreToolUse on shell commands), once per conversation. #688:
/// `init --hooks` installs the hook on shell commands with no such rule,
/// for the nomd a subagent runs there (#525), and adds it to an install
/// from before; there, a rule made first adds it itself (#708).
/// #264: for every tool that runs one (Bash, PowerShell, Monitor), and an
/// install with only `Bash` gets the others. #458: each tool's command
/// read as its shell writes it.
#[test]
fn a_command_brings_its_rule_before_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let settings = d.join(".claude").join("settings.local.json");
    ok(d, &db, &["init", "--hooks"]);
    let read =
        || -> Value { serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap() };
    let shell_groups = || -> Vec<Value> {
        let groups = read()["hooks"]["PreToolUse"].as_array().unwrap().clone();
        for g in &groups {
            assert_eq!(g["hooks"][0]["command"], json!("nomd"));
            assert_eq!(g["hooks"][0]["args"], json!(["hook", "pre-tool-use"]));
        }
        groups
            .into_iter()
            .skip(1)
            .map(|g| g["matcher"].clone())
            .collect()
    };
    let all = vec![json!("Bash"), json!("PowerShell"), json!("Monitor")];
    assert_eq!(shell_groups(), all, "with no rule");
    // An install from before #688, with no hook on shell commands: `init
    // --hooks` adds it, and so does a rule made first (below).
    let mut before = read();
    before["hooks"]["PreToolUse"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    std::fs::write(&settings, before.to_string()).unwrap();
    let out = ok(d, &db, &["init", "--hooks"]);
    assert!(out.contains("hooks installed"), "{out}");
    assert_eq!(shell_groups(), all);
    std::fs::write(&settings, before.to_string()).unwrap();

    // #332: a pattern with a separator would be listed and never match.
    let out = nomd(
        d,
        &db,
        &[
            "rule",
            "add",
            "Never pipe into sh",
            "--when-cmd",
            "curl * | sh",
        ],
        "",
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("trigger `curl * | sh` never matches"), "{err}");
    assert!(err.contains("one pattern per command"), "{err}");
    assert_eq!(ok(d, &db, &["rule", "ls", "--all"]), "(no rules)\n");

    let out = ok(
        d,
        &db,
        &[
            "rule",
            "add",
            "Write the release notes by hand, never only the commits",
            "--when",
            "release",
            "--when-cmd",
            "git tag*",
        ],
    );
    assert!(
        out.contains("nomd added it: Claude Code (PreToolUse on Bash, PowerShell, Monitor)"),
        "{out}"
    );
    assert!(ok(d, &db, &["rule", "ls"]).contains("comes with: \"release\", `git tag*`"));
    // The rule added the hook itself (#708).
    assert_eq!(shell_groups(), all);
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), all);
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), all);
    // Installed: a new command trigger needs nothing more.
    let when = |more: &[&str]| {
        let args = [
            "rule", "when", "1", "--word", "release", "--cmd", "git tag*",
        ];
        ok(d, &db, &[&args[..], more].concat())
    };
    let out = when(&["--cmd", "gh release*"]);
    assert!(!out.contains("nomd init --hooks"), "{out}");

    // An install from before #264: only Bash. A new command trigger adds
    // the other tools.
    let mut old = read();
    old["hooks"]["PreToolUse"]
        .as_array_mut()
        .unwrap()
        .truncate(2);
    std::fs::write(&settings, old.to_string()).unwrap();
    assert_eq!(shell_groups(), vec![json!("Bash")]);
    // Not for a rule that is off, until it is on again.
    ok(d, &db, &["rule", "off", "1"]);
    let out = when(&[]);
    assert!(!out.contains("note:"), "{out}");
    assert_eq!(shell_groups(), vec![json!("Bash")]);
    let out = ok(d, &db, &["rule", "on", "1"]);
    assert!(out.contains("nomd added it"), "{out}");
    assert_eq!(shell_groups(), all);
    // One group of the user's for the three tools is the hook too.
    let split = read();
    let mut joined = split.clone();
    let groups = joined["hooks"]["PreToolUse"].as_array_mut().unwrap();
    groups.truncate(2);
    groups[1]["matcher"] = json!("Bash|PowerShell|Monitor");
    std::fs::write(&settings, joined.to_string()).unwrap();
    let out = when(&["--cmd", "gh release*"]);
    assert!(!out.contains("note:"), "{out}");
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), vec![json!("Bash|PowerShell|Monitor")]);
    std::fs::write(&settings, split.to_string()).unwrap();
    ok(d, &db, &["init", "--hooks"]);
    assert_eq!(shell_groups(), all);

    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let run = |session: &str, tool: &str, command: &str| {
        hook(
            d,
            &db,
            "pre-tool-use",
            json!({"session_id": session, "cwd": cwd, "tool_name": tool,
                   "tool_input": {"command": command}, "tool_use_id": "toolu_1"}),
        )
    };
    assert_eq!(run("claude-1", "Bash", "git status"), Value::Null);
    // PowerShell, the main shell on Windows (#264).
    let v = run("claude-1", "PowerShell", "git tag v1");
    assert_eq!(
        v["hookSpecificOutput"]["hookEventName"],
        json!("PreToolUse")
    );
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );
    assert_eq!(
        run("claude-1", "Bash", "git tag v2"),
        Value::Null,
        "the conversation has it"
    );
    // Another tool with a `command` is not a shell.
    assert_eq!(run("claude-1", "Task", "git tag v2"), Value::Null);
    // Recorded as what reached the agent, via the hook, with the command
    // where a message would be and the signal that brought it.
    let c = rusqlite::Connection::open(&db).unwrap();
    let (message, signals): (String, String) = c
        .query_row(
            "SELECT message, signals FROM injections
              WHERE target_type = 'rule' AND via = 'PreToolUse'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (message.as_str(), signals.as_str()),
        ("$ git tag v1", "trigger")
    );
    // A session the hooks did not open gets nothing.
    let other = hook(
        d,
        &db,
        "pre-tool-use",
        json!({"session_id": "unknown", "cwd": cwd, "tool_name": "Bash",
               "tool_input": {"command": "git tag v3"}}),
    );
    assert_eq!(other, Value::Null);
    // Monitor runs a command too; one on a WebSocket has none.
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-2", "cwd": cwd, "source": "startup"}),
    );
    let ws = hook(
        d,
        &db,
        "pre-tool-use",
        json!({"session_id": "claude-2", "cwd": cwd, "tool_name": "Monitor",
               "tool_input": {"ws": {"url": "wss://example.test"}}}),
    );
    assert_eq!(ws, Value::Null);
    let v = run("claude-2", "Monitor", "cd x && git tag v4");
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );

    // #458: each tool's command is read as its shell writes it. In
    // PowerShell `` `" `` is an escaped quote, and its 5.1 chain is
    // `A; if ($?) { B }`; in Bash the backtick escapes nothing, and a
    // here-document is text.
    let start = |session: &str| {
        hook(
            d,
            &db,
            "session-start",
            json!({"session_id": session, "cwd": cwd, "source": "startup"}),
        );
    };
    let quoted = "git commit -m \"not yet`\"; git tag v5\"";
    start("claude-3");
    assert_eq!(run("claude-3", "PowerShell", quoted), Value::Null);
    let v = run(
        "claude-3",
        "PowerShell",
        "cargo test; if ($?) { git tag v1.2.0 }",
    );
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );
    start("claude-4");
    let heredoc = "python - <<'EOF'\nprint(\"cd x && git tag v4\")\nEOF";
    assert_eq!(run("claude-4", "Bash", heredoc), Value::Null);
    let v = run("claude-4", "Bash", quoted);
    assert!(
        context(&v).contains("R1 (project): Write the release notes"),
        "{v}"
    );
}

/// #305: the messages with context are the user's messages, told apart by
/// the message hook's call in the session's log: the rules two commands
/// bring before they run are no message, and two messages recorded in one
/// second are two.
#[test]
fn the_messages_with_context_are_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    for title in ["Write the parser", "Write the lexer", "Write the printer"] {
        ok(d, &db, &["add", title]);
    }
    for (text, command) in [
        ("Write the release notes by hand", "git tag*"),
        ("Publish a release only after CI", "gh release*"),
    ] {
        ok(d, &db, &["rule", "add", text, "--when-cmd", command]);
    }
    let cwd = d.to_str().unwrap();
    let with = |more: Value| {
        let mut v = json!({"session_id": "cc-305", "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };
    hook(d, &db, "session-start", with(json!({"source": "startup"})));
    let prompt = |text: &str| hook(d, &db, "prompt", with(json!({ "prompt": text })));
    assert!(context(&prompt("look at #1")).contains("Write the parser"));
    for (n, command) in ["git tag v1", "gh release create v1"].iter().enumerate() {
        let v = hook(
            d,
            &db,
            "pre-tool-use",
            with(
                json!({"tool_name": "Bash", "tool_use_id": format!("tu-{n}"),
                        "tool_input": {"command": command}}),
            ),
        );
        assert!(
            context(&v).contains(&format!("R{} (project)", n + 1)),
            "{v}"
        );
    }
    let store = Store::open(&db, Actor::default()).unwrap();
    let sid: i64 = store
        .connection()
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-305'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let st = store.session_stat(sid).unwrap().unwrap();
    assert_eq!((st.prompts_with_context, st.rules), (1, 2), "{st:?}");

    // Two more messages, and every entry in one second.
    assert!(context(&prompt("and #2")).contains("Write the lexer"));
    assert!(context(&prompt("and #3")).contains("Write the printer"));
    store
        .connection()
        .execute(
            "UPDATE injections SET at = '2026-12-13T10:00:00Z' WHERE session_id = ?1",
            [sid],
        )
        .unwrap();
    let st = store.session_stat(sid).unwrap().unwrap();
    assert_eq!(st.prompts_with_context, 3, "{st:?}");
}

/// The session's log (#499): each hook but the one before every tool
/// call, with the message, the subagent and the commits it saw; each
/// command the session's agent ran, with what it failed with; nothing of a
/// person's command at a terminal.
#[test]
fn hooks_and_commands_go_into_the_sessions_log() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(d, &db, &["init"]);
    let cwd = d.to_str().unwrap();
    let input = json!({"session_id": "cc-log", "cwd": cwd});
    let with = |more: Value| {
        let mut v = input.clone();
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };
    hook(d, &db, "session-start", with(json!({"source": "startup"})));
    hook(
        d,
        &db,
        "prompt",
        with(json!({"prompt": "write the parser"})),
    );
    ok_as(d, &db, &["add", "Write the parser"], "cc-log");
    assert!(
        !nomd_as(d, &db, &["show", "99"], "", Some("cc-log"))
            .status
            .success()
    );
    ok(d, &db, &["ls"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "second"]);
    hook(d, &db, "stop", input.clone());
    let sub = json!({"agent_id": "agent-1", "agent_type": "Explore"});
    hook(d, &db, "subagent-start", with(sub.clone()));
    let pre = json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1",
                     "tool_input": {"id": 1}});
    assert_eq!(hook(d, &db, "pre-tool-use", with(pre)), Value::Null);
    hook(d, &db, "subagent-stop", with(sub));
    hook(d, &db, "session-end", input);

    let store = Store::open(&db, Actor::default()).unwrap();
    let sid: i64 = store
        .connection()
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-log'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let calls = store.session_calls(sid).unwrap();
    let seen: Vec<String> = calls
        .iter()
        .map(|c| format!("{} {}", c.via.as_str(), c.name))
        .collect();
    assert_eq!(
        seen,
        [
            "hook SessionStart startup",
            "hook UserPromptSubmit",
            "cli add",
            "cli show",
            "hook Stop",
            "hook SubagentStart",
            "hook SubagentStop",
            "hook SessionEnd",
        ]
    );
    assert_eq!(calls[1].args.as_deref(), Some("write the parser"));
    assert_eq!(calls[2].args.as_deref(), Some("add \"Write the parser\""));
    assert_eq!(calls[2].error, None);
    assert!(
        calls[3].error.as_deref().unwrap().contains("99"),
        "{calls:?}"
    );
    // HEAD moved between the message and the end of the turn.
    assert_eq!(calls[0].commits, None);
    let stop = calls[4].commits.as_deref().unwrap();
    assert!(
        stop.ends_with(" second") && !stop.contains("first"),
        "{stop}"
    );
    for c in &calls[5..7] {
        assert_eq!(
            (c.agent.as_deref(), c.args.as_deref()),
            (Some("agent-1"), Some("Explore"))
        );
    }
    // Each comes before what it did: the command before the item it added.
    let log = store.session_log(sid).unwrap();
    let at = |f: &dyn Fn(&nomd_core::session_log::Entry) -> bool| log.iter().position(f).unwrap();
    use nomd_core::session_log::Entry;
    let add = at(&|e| matches!(e, Entry::Call(c) if c.name == "add"));
    let created = at(
        &|e| matches!(e, Entry::Change(c) if c.event.target_type == "item" && c.event.action == "create"),
    );
    assert!(add < created, "{log:#?}");
}

/// #382: each number of `nomd stats` under its name. A session of the
/// hooks is given six items, changes one, reads two, and looks up four it
/// was not given: no two counts are the same, so two fields swapped show.
#[test]
fn stats_puts_each_number_under_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    assert_eq!(ok(d, &db, &["stats"]), "(no sessions with context yet)\n");

    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "cc-1", "cwd": cwd, "source": "startup"}),
    );
    // After the start, so that it lists none of them.
    for title in [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
        "juliett",
    ] {
        ok(d, &db, &["add", title, "--kind", "note"]);
    }
    let v = hook(
        d,
        &db,
        "prompt",
        json!({"session_id": "cc-1", "cwd": cwd, "prompt": "#1 #2 #3 #4 #5 #6"}),
    );
    assert!(context(&v).contains("foxtrot"), "{v}");
    ok_as(d, &db, &["update", "1", "-p", "0"], "cc-1");
    for id in ["2", "3", "7", "8", "9", "10"] {
        ok_as(d, &db, &["show", id], "cc-1");
    }
    // A subagent's share is said apart.
    let mut s = Store::open(&db, Actor::default()).unwrap();
    s.set_session(Some(1));
    s.set_agent(Some("agent-1".into()));
    for id in [4, 5] {
        s.record_pull(id, "MCP show", "the item").unwrap();
    }
    let st = s.session_stat(1).unwrap().unwrap();
    drop(s);
    let tokens = std::collections::BTreeSet::from([
        st.start_tokens,
        st.prompt_tokens,
        st.pulled_tokens,
        st.other_tokens,
    ]);
    assert_eq!(tokens.len(), 4, "all different: {st:?}");

    std::fs::write(d.join("a.md"), "one two three four five six\n").unwrap();
    std::fs::write(d.join("b.md"), "one two three\n").unwrap();
    let args = ["stats", "--baseline", "a.md", "--baseline", "b.md"];
    let out = ok(d, &db, &args);
    let words = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        words(lines[0]),
        "session started start prompt pulled other prompts items hit read noise miss"
    );
    let row = words(lines[1]);
    assert!(row.starts_with("1 "), "{out}");
    let numbers = format!(
        " {} {} {} {} 1 6 1 2 3 4",
        st.start_tokens, st.prompt_tokens, st.pulled_tokens, st.other_tokens
    );
    assert!(row.ends_with(&numbers), "{numbers}\n{out}");
    let summary = format!(
        "1 session(s): ~{} tokens of context per session; of 6 items given, 1 changed (17%), \
         2 read (33%), 3 noise (50%); 4 looked up without being given",
        st.tokens()
    );
    assert!(lines.contains(&summary.as_str()), "{summary}\n{out}");
    let subagents = format!(
        "subagents: 1 (not in the numbers above), ~{} tokens, 2 item(s) pulled",
        st.subagent_tokens
    );
    assert!(lines.contains(&subagents.as_str()), "{subagents}\n{out}");
    // The one message had no judge, which is counted too (#503).
    let judge = "relevance judge by message (1 recorded): answered 0 (kept 0 of 0 entries), \
                 failed 0, no time left 0, nothing to ask 0, no judge 1";
    assert!(lines.contains(&judge), "{out}");

    let at = lines.iter().position(|l| l.starts_with("signal "));
    let at = at.unwrap_or_else(|| panic!("{out}"));
    assert_eq!(words(lines[at]), "signal items hit read noise noise%");
    assert_eq!(words(lines[at + 1]), "cited 6 1 2 3 50%", "{out}");

    let weight = |name: &str| -> usize {
        let start = format!("baseline {name}: ~");
        let line = lines.iter().find_map(|l| l.strip_prefix(&start));
        let n = line.and_then(|l| l.strip_suffix(" tokens"));
        n.unwrap_or_else(|| panic!("{name}: {out}"))
            .parse()
            .unwrap()
    };
    let (a, b) = (weight("a.md"), weight("b.md"));
    assert!(a > b && b > 0, "{out}");
    let total = format!("baseline: ~{} tokens loaded every session", a + b);
    assert!(lines.last().unwrap().starts_with(&total), "{out}");

    let missing = nomd(d, &db, &["stats", "--baseline", "none.md"], "");
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("reading none.md"));
}

/// #382: `nomd context --claim` prints the decisions and notes related to
/// the item, or says there is none; `--judge off` overrides the judge of
/// the environment, there and with `--prompt`; and `compare` with no judge
/// to run says so of both, after the mechanical selection's numbers.
#[test]
fn context_for_a_claim_and_with_the_judge_off() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(d, &db, &["add", "Parser de configuração"]);
    let note = "Parser de configuração em TOML";
    ok(d, &db, &["add", note, "--kind", "note"]);
    ok(d, &db, &["add", "Zebra"]);
    // The judge of the environment would leave everything out.
    let fake = fake_relevance_claude(d);
    let args = d.join("args.txt");
    let env = [
        ("NOMD_RELEVANCE", "claude"),
        ("NOMD_JUDGE_CMD", fake.to_str().unwrap()),
    ];
    let run = |cmd: &[&str]| -> (String, bool) {
        let _ = std::fs::remove_file(&args);
        let out = nomd_env(d, &db, cmd, "", None, &env);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{cmd:?}: {err}");
        (String::from_utf8(out.stdout).unwrap(), args.exists())
    };
    let none = "(no related decision or note)\n";

    let (out, judged) = run(&["context", "--claim", "1"]);
    assert!(judged && out == none, "{judged} {out}");
    let (out, judged) = run(&["context", "--claim", "1", "--judge", "off"]);
    assert!(!judged && out.contains(note), "{judged} {out}");
    let (out, _) = run(&["context", "--claim", "3", "--judge", "off"]);
    assert_eq!(out, none);
    let shown = ok(d, &db, &["show", "1"]);
    assert!(!shown.contains("claimed by:"), "not claimed: {shown}");

    let prompt = ["context", "--prompt", "parser de configuração", "--judge"];
    let (out, judged) = run(&[&prompt[..], &["off"]].concat());
    assert!(!judged && out.contains(note), "{judged} {out}");
    assert!(out.lines().last().unwrap().starts_with("-- ~"), "{out}");

    let mut cmd = nomd_cmd();
    for var in [
        "CLAUDE_CODE_SESSION_ID",
        "TYPESAFE_API_KEY",
        "NOMD_JUDGE_CMD",
    ] {
        cmd.env_remove(var);
    }
    let out = cmd
        .env("NOMD_DB", &db)
        .env("PATH", d)
        .args([&prompt[..], &["compare"]].concat())
        .current_dir(d)
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with("off "), "{out}");
    assert!(lines[0].contains(" tokens injected, "), "{out}");
    assert!(lines[1].starts_with("jev    unavailable: "), "{out}");
    assert!(lines[2].starts_with("haiku  unavailable: "), "{out}");
}

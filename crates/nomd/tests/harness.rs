//! The harnesses besides Claude Code (#647, #648, #649): `nomd hook
//! --harness <h> <event>` with each harness's input, the session of the
//! agent's commands from each harness's variable, the session of an MCP
//! call from its `_meta`, the MCP server's instructions by harness, and
//! `nomd init --harness` (Codex's files; their exclude from git is in
//! `git_ops.rs`, where git runs).

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

use nomd_core::{Actor, Kind, NewItem, Store, process};
use serde_json::{Value, json};

/// Every variable a harness puts its session in, the ones nomd reads
/// (`harness::SESSION_ENV`). None reaches a nomd of these tests from
/// whoever runs them: a test gives the ones it means.
const SESSION_VARS: [&str; 6] = [
    "NOMD_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
    "KIMI_CODE_SESSION_ID",
    "OPENCODE_SESSION_ID",
    "CODEX_SESSION_ID",
    "DSH_SESSION_ID",
];

/// nomd's folder of the user (`NOMD_STATE_DIR`, #449), one per test (its
/// thread, gone with it), as in the other tests.
fn state_dir() -> std::path::PathBuf {
    thread_local! {
        static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
    }
    DIR.with(|d| d.path().to_owned())
}

/// The nomd binary in `dir` on the database `db`: out of the git
/// environment and the sessions of whoever runs the tests, of their
/// `~/.claude` settings and Codex's home (the home is `dir`), and with no
/// judge or summary. Every nomd of these tests comes from here.
fn nomd_cmd(dir: &Path, db: &Path) -> Command {
    let mut cmd = process::command(env!("CARGO_BIN_EXE_nomd"));
    common::without_callers_git_env(&mut cmd);
    for var in SESSION_VARS {
        cmd.env_remove(var);
    }
    cmd.env_remove("CLAUDE_PROJECT_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("KIMI_CODE_HOME")
        .env_remove("CODEX_THREAD_ID")
        .env("NOMD_STATE_DIR", state_dir())
        .env("NOMD_UPKEEP", "wait")
        .env("NOMD_SUMMARY", "off")
        .env("NOMD_RELEVANCE", "off")
        .env("NOMD_KIND_JUDGE", "off")
        .env("NOMD_JUDGE", "off")
        .env("NOMD_DB", db)
        .env("USERPROFILE", dir)
        .env("HOME", dir)
        .current_dir(dir);
    cmd
}

/// `nomd <args>` with `stdin`, and `env` on top.
fn run(dir: &Path, db: &Path, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Output {
    let mut child = nomd_cmd(dir, db)
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(&mut child, stdin);
    child.wait_with_output().unwrap()
}

fn ok(dir: &Path, db: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let out = run(dir, db, args, "", env);
    assert!(
        out.status.success(),
        "nomd {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Runs the hook of `event` as `harness` runs it (`None`: Claude Code, with
/// no `--harness`); its stdout parsed, Null when empty.
fn hook(dir: &Path, db: &Path, harness: Option<&str>, event: &str, input: &Value) -> Value {
    let mut args = vec!["hook"];
    if let Some(h) = harness {
        args.extend(["--harness", h]);
    }
    args.push(event);
    let out = run(dir, db, &args, &input.to_string(), &[]);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{args:?} stdout ({e}): {text}"))
    }
}

fn context(v: &Value) -> &str {
    v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or("")
}

/// A database in `dir`, with an item for each title: #1, #2...
fn project(dir: &Path, titles: &[&str]) -> std::path::PathBuf {
    let db = dir.join("state.db");
    let mut store = Store::open(&db, Actor::default()).unwrap();
    for t in titles {
        store.create_item(NewItem::new(Kind::Task, *t)).unwrap();
    }
    db
}

/// The base of every Kimi Code hook's input, as its documentation shows it,
/// with `more`.
fn kimi(event: &str, session: &str, dir: &Path, more: Value) -> Value {
    let mut v = json!({
        "hook_event_name": event,
        "session_id": session,
        "session_title": "Fix the login page",
        "client_type": "kimi_code_cli",
        "cwd": dir.to_str().unwrap(),
        "agent_id": "main",
    });
    v.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    v
}

/// The base of every Codex hook's input, as its schemas give it
/// (`codex-rs/hooks/schema/generated`, rust-v0.178.0), with `more`: no
/// transcript (Codex's own format, and none while it is off).
fn codex(event: &str, session: &str, dir: &Path, more: Value) -> Value {
    let mut v = json!({
        "hook_event_name": event,
        "session_id": session,
        "transcript_path": null,
        "cwd": dir.to_str().unwrap(),
        "model": "gpt-5.2-codex",
        "permission_mode": "default",
    });
    v.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    v
}

/// #649: Codex's hooks with Codex's input. The start opens the context
/// window and a resume does not; `compact` opens a new one, as Claude
/// Code's does. A message brings its context; a subagent's, with its
/// `agent_id`, too, but it is not the session's last request. The MCP call
/// finds the record of the PreToolUse hook by Codex's `callId` in
/// `_meta`, and otherwise works in the session its `sessionId` names; and
/// SessionEnd ends the session.
#[test]
fn codexs_hooks_and_server_work_with_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(
        d,
        &[
            "Retry the upload on 503",
            "Split the parser module",
            "Rename the config loader",
            "Drop the old cache",
        ],
    );
    let session = "019b2f3c-5d6e-7f80-cx01";
    let cx = |event: &str, name: &str, more: Value| {
        hook(d, &db, Some("codex"), event, &codex(name, session, d, more))
    };
    let guide = "memory lives in the nomd database";
    let start = cx(
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    assert!(context(&start).contains(guide), "{start}");
    let resume = cx("session-start", "SessionStart", json!({"source": "resume"}));
    assert!(!context(&resume).contains(guide), "{resume}");
    let compact = cx(
        "session-start",
        "SessionStart",
        json!({"source": "compact"}),
    );
    assert!(context(&compact).contains(guide), "{compact}");

    let prompt = cx(
        "prompt",
        "UserPromptSubmit",
        json!({"turn_id": "t1", "prompt": "what is left in #1?"}),
    );
    assert!(
        context(&prompt).contains("Retry the upload on 503"),
        "{prompt}"
    );
    let sub = json!({"agent_id": "019b2f3c-sub1", "agent_type": "worker"});
    let started = cx("subagent-start", "SubagentStart", sub.clone());
    assert!(context(&started).contains("nomd"), "{started}");
    let mut asked = sub.clone();
    asked["turn_id"] = json!("t2");
    asked["prompt"] = json!("look at #2 only");
    let sub_prompt = cx("prompt", "UserPromptSubmit", asked);
    assert!(
        context(&sub_prompt).contains("Split the parser module"),
        "{sub_prompt}"
    );
    let store = Store::open(&db, Actor::default()).unwrap();
    assert_eq!(
        store.draft(1).unwrap().last_prompt.as_deref(),
        Some("what is left in #1?")
    );
    drop(store);

    let pre = json!({"turn_id": "t3", "tool_name": "mcp__nomd__claim",
                     "tool_input": {"id": 3}, "tool_use_id": "call_Zx81"});
    assert_eq!(cx("pre-tool-use", "PreToolUse", pre), Value::Null);
    let mut by_sub = sub.clone();
    by_sub["tool_name"] = json!("mcp__nomd__claim");
    by_sub["tool_input"] = json!({"id": 4});
    by_sub["tool_use_id"] = json!("call_Sub4");
    cx("pre-tool-use", "PreToolUse", by_sub);

    let (mut server, _) = Server::start(d, &db, &["--harness", "codex"], &[]);
    let turn = json!({"session_id": session, "turn_id": "t3", "sandbox": "workspace-write"});
    for (item, meta, holder) in [
        // The hook's record, by Codex's call id.
        (
            3,
            json!({"callId": "call_Zx81", "threadId": session, "x-codex-turn-metadata": turn}),
            "session-1",
        ),
        (
            4,
            json!({"callId": "call_Sub4", "sessionId": session, "threadId": "019b2f3c-sub1"}),
            "session-1/019b2f3c-sub1",
        ),
        // No record: the session `sessionId` names.
        (
            1,
            json!({"callId": "call_none", "sessionId": session}),
            "session-1",
        ),
        // Claude Code's key is not where Codex puts the call's id; the
        // conversation `sessionId` names, which no hook opened, is opened.
        (
            2,
            json!({"claudecode/toolUseId": "call_Zx81", "sessionId": "019b-other"}),
            "session-2",
        ),
    ] {
        let text = server.call("claim", json!({"id": item}), meta.clone());
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{meta}: {text}"
        );
    }
    server.close();

    let stop = cx(
        "stop",
        "Stop",
        json!({"turn_id": "t3", "stop_hook_active": false, "last_assistant_message": "done"}),
    );
    assert_eq!(stop["decision"], "block", "{stop}");
    cx("session-end", "SessionEnd", json!({"reason": "other"}));
    let rows = session_rows(&db);
    assert_eq!(rows[0].1.as_deref(), Some(session));
    assert!(rows[0].2, "ended: {rows:?}");
    assert_eq!(rows[0].3.as_deref(), Some("codex"));
}

/// Review of f1a6e3e (#649): Codex kills its SessionEnd hook at 3 s, a
/// limit for all its work. With another connection holding the database's
/// write lock the whole time, the hook gives up within it, saying why, and
/// leaves the session open for the next start's `verify`: once open, its
/// first write waited SQLite's busy timeout (5 s), and Codex would have
/// killed it with nothing said. Once the lock is let go, the hook ends the
/// session. What a loaded machine takes to run a hook that waits for
/// nothing is not the hook's to give up on (#632, #731): it is measured,
/// with the lock let go, and left out; the fastest of a few tries counts.
#[test]
fn codexs_session_end_gives_up_before_codex_kills_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503"]);
    let session = "019b2f3c-end";
    let start = codex("SessionStart", session, d, json!({"source": "startup"}));
    hook(d, &db, Some("codex"), "session-start", &start);
    let end = codex("SessionEnd", session, d, json!({"reason": "other"}));
    let holder = rusqlite::Connection::open(&db).unwrap();
    // Codex's limit (`codex::SESSION_END_TIMEOUT`).
    let limit = std::time::Duration::from_secs(3);
    let mut tries = Vec::new();
    for _ in 0..3 {
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = std::time::Instant::now();
        let out = run(
            d,
            &db,
            &["hook", "--harness", "codex", "session-end"],
            &end.to_string(),
            &[],
        );
        let took = started.elapsed();
        holder.execute_batch("ROLLBACK").unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(err.contains("database is locked"), "{err}");
        assert!(!session_rows(&db)[0].2, "left open");
        if took < limit {
            tries.clear();
            break;
        }
        // The same hook, of a session with nothing to end.
        let other = codex("SessionEnd", "019b2f3c-none", d, json!({"reason": "other"}));
        let started = std::time::Instant::now();
        hook(d, &db, Some("codex"), "session-end", &other);
        let machine = started.elapsed();
        if took < limit + machine {
            tries.clear();
            break;
        }
        tries.push((took, machine));
    }
    assert!(tries.is_empty(), "past {limit:?}: {tries:?}");
    hook(d, &db, Some("codex"), "session-end", &end);
    assert!(session_rows(&db)[0].2, "ended");
}

/// #649: Codex's PreToolUse of `apply_patch`, its tool that edits files,
/// with Codex's input (`turn_id`, `model`, `transcript_path` null) and the
/// patch in `tool_input.command`, as Codex gives it: no shell command, so
/// it brings no rule, even one whose trigger a line of the patch names
/// (a context line, which begins with a space: read as a script, the
/// command itself), and it neither blocks nor fails. nomd's hooks do not
/// ask for it (their matchers are nomd's tools and `Bash`); a hook of the
/// user's for every tool would send it. The same line run by Codex's
/// `Bash` brings the rule.
#[test]
fn codexs_apply_patch_runs_no_rule_of_the_shell() {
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
    let session = "019b2f3c-patch";
    let cx = |event: &str, name: &str, more: Value| {
        hook(d, &db, Some("codex"), event, &codex(name, session, d, more))
    };
    cx(
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    let patch = "*** Begin Patch\n*** Update File: release.ps1\n@@\n git tag v1.2\n+git push \
                 --tags\n*** End Patch\n";
    let edit = cx(
        "pre-tool-use",
        "PreToolUse",
        json!({"turn_id": "t1", "tool_name": "apply_patch",
               "tool_input": {"command": patch}, "tool_use_id": "call_patch1"}),
    );
    assert_eq!(edit, Value::Null);
    let shell = cx(
        "pre-tool-use",
        "PreToolUse",
        json!({"turn_id": "t1", "tool_name": "Bash",
               "tool_input": {"command": "git tag v1.2"}, "tool_use_id": "call_bash1"}),
    );
    assert!(context(&shell).contains("Tag only from main"), "{shell}");
}

/// #649: Codex's start stays under what Codex passes on whole, in its
/// measure: bytes of UTF-8 (a quarter of them its tokens). Rules in
/// accented Portuguese and Chinese fill Claude Code's start in characters
/// past Codex's 10,000 bytes; Codex's start leaves out more of them, and
/// says so with Codex's limit.
#[test]
fn codexs_start_is_cut_to_codexs_limit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let mut store = Store::open(&db, Actor::default()).unwrap();
    let long = "Regra em português: ação, atenção, código, não, você. 規則的文字很長。".repeat(12);
    for n in 0..16 {
        store
            .create_rule("project", &format!("Rule {n}: {long}"), true)
            .unwrap();
    }
    drop(store);
    let start = |harness, session| {
        let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
        context(&hook(d, &db, harness, "session-start", &input)).to_owned()
    };
    let claude = start(None, "cc-big");
    let codex = start(Some("codex"), "cx-big");
    let limit = nomd_core::context::START_CHARS;
    assert!(claude.encode_utf16().count() <= limit);
    assert!(claude.len() > 10_000, "{} bytes", claude.len());
    assert!(codex.len() <= limit, "{} bytes", codex.len());
    assert!(
        codex.contains("under the 2,500 tokens Codex passes on in full"),
        "{codex}"
    );
    assert!(codex.contains("list_rules has them"), "{codex}");
    assert!(
        codex.matches("Rule ").count() < claude.matches("Rule ").count(),
        "{codex}"
    );
}

/// #650: in Kimi Code no SessionStart follows a compaction: PostCompact
/// opens the new context window, and the next message brings the start,
/// once. A fork is a new session opened as a resume (#787): it gets the
/// start whole, from SessionStart or, without it, from the message. A subagent's message brings the subagent's
/// guide, and its Stop and PostCompact are not the session's. The Stop hook
/// keeps the turn going the way Kimi Code reads. A project with no database
/// is none of nomd's: nothing is said there.
#[test]
fn kimi_codes_compaction_fork_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503"]);
    let guide = "memory lives in the nomd database";
    let k = |session: &str, event: &str, name: &str, more: Value| {
        hook(d, &db, Some("kimi"), event, &kimi(name, session, d, more))
    };
    let say = |session: &str, more: Value| {
        let mut input = json!({"prompt": [{"type": "text", "text": "what is left in #1?"}],
                               "is_steer": false});
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        k(session, "prompt", "UserPromptSubmit", input)
    };
    let start = k(
        "k-1",
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    assert!(context(&start).contains(guide), "{start}");
    let first = say("k-1", json!({}));
    assert!(!context(&first).contains(guide), "{first}");
    assert!(context(&first).contains("Retry the upload"), "{first}");

    // A subagent's compaction leaves the session's window as it is.
    let sub = json!({"agent_id": "sub-1", "trigger": "auto"});
    assert_eq!(k("k-1", "post-compact", "PostCompact", sub), Value::Null);
    assert!(!context(&say("k-1", json!({}))).contains(guide));

    let compact = json!({"trigger": "auto", "estimated_token_count": 9});
    assert_eq!(
        k("k-1", "post-compact", "PostCompact", compact),
        Value::Null
    );
    let after = say("k-1", json!({}));
    assert!(context(&after).contains(guide), "{after}");
    assert!(context(&after).contains("Retry the upload"), "{after}");
    assert!(!context(&say("k-1", json!({}))).contains(guide));

    let by_sub = say("k-1", json!({"agent_id": "sub-1"}));
    assert!(context(&by_sub).contains("You are a subagent"), "{by_sub}");
    let again = say("k-1", json!({"agent_id": "sub-1"}));
    assert!(!context(&again).contains("You are a subagent"), "{again}");

    // Work of the session's, with no handoff yet.
    ok(
        d,
        &db,
        &["add", "Log each retry"],
        &[("KIMI_CODE_SESSION_ID", "k-1")],
    );
    let stop = |more: Value| k("k-1", "stop", "Stop", more);
    assert_eq!(
        stop(json!({"agent_id": "sub-1", "stop_hook_active": false})),
        Value::Null
    );
    let asked = stop(json!({"stop_hook_active": false}));
    let out = &asked["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{asked}");
    assert!(
        out["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("record_session"),
        "{asked}"
    );
    assert!(asked.get("decision").is_none(), "{asked}");

    // A fork: a new session, opened as a resume.
    let fork = k(
        "k-fork",
        "session-start",
        "SessionStart",
        json!({"source": "resume"}),
    );
    assert!(context(&fork).contains(guide), "{fork}");
    assert!(!context(&say("k-fork", json!({}))).contains(guide));

    // A session whose start did not run.
    let unstarted = say("k-unstarted", json!({}));
    assert!(context(&unstarted).contains(guide), "{unstarted}");

    let elsewhere = tempfile::tempdir().unwrap();
    let e = elsewhere.path();
    for (harness, silent) in [("kimi", true), ("codex", false)] {
        let input = kimi("UserPromptSubmit", "k-2", e, json!({"prompt": "hi"}));
        let mut cmd = nomd_cmd(e, &db);
        let mut child = cmd
            .env_remove("NOMD_DB")
            .args(["hook", "--harness", harness, "prompt"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::feed(&mut child, &input.to_string());
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            silent,
            "{harness}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// #652: `init --harness zcode` writes ZCode's file, kept as it is by a
/// second run, and says of an `.agents/mcp.json` ZCode then ignores; its
/// server points to the guide the start brings. ZCode's hooks work with its
/// input, and a call in the session `_meta` names; a subagent, a session of
/// its own to ZCode, gets its guide and the rules its shell commands
/// trigger (#795), opens none of nomd's, and its call is
/// its parent session's, as its agent.
#[test]
fn zcodes_files_hooks_and_server() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503", "Split the parser module"]);
    std::fs::create_dir(d.join(".agents")).unwrap();
    std::fs::write(
        d.join(".agents").join("mcp.json"),
        r#"{"mcpServers": {"mine": {"command": "x"}}}"#,
    )
    .unwrap();
    let init = || ok(d, &db, &["init", "--harness", "zcode"], &[]);
    let out = init();
    assert!(out.contains("ZCode hooks installed"), "{out}");
    assert!(out.contains("ZCode MCP server registered"), "{out}");
    assert!(out.contains("note: ZCode ignores"), "{out}");
    let config = d.join(".zcode").join("config.json");
    let written = std::fs::read_to_string(&config).unwrap();
    let out = init();
    assert!(out.contains("ZCode hooks already installed"), "{out}");
    assert!(!out.contains("note: ZCode ignores"), "{out}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), written);
    let added = ok(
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
    assert!(added.contains("nomd added it: ZCode"), "{added}");
    let out = init();
    assert!(out.contains("ZCode hooks already installed"), "{out}");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(v["hooks"]["events"]["PreToolUse"][0]["matcher"], "Bash");

    // The user turns that hook off: a new rule, and `init`, leave it so.
    let mut off = v.clone();
    off["hooks"]["events"]["PreToolUse"][0]["hooks"][0]["enabled"] = json!(false);
    std::fs::write(&config, off.to_string()).unwrap();
    let rule = ["rule", "add", "Push by hand", "--when-cmd", "git push*"];
    let said = ok(d, &db, &rule, &[]);
    assert!(
        said.contains("is turned off in") && !said.contains("nomd added it"),
        "{said}"
    );
    let out = init();
    assert!(
        out.contains("nomd's hook of PreToolUse is turned off"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), off.to_string());
    // So does `init` when it is off in the user's own file (#796).
    let users = d.join(".zcode").join("cli").join("config.json");
    std::fs::create_dir_all(users.parent().unwrap()).unwrap();
    std::fs::write(&users, off.to_string()).unwrap();
    let mut without = v.clone();
    without["hooks"]["events"]["PreToolUse"] = json!([]);
    std::fs::write(&config, without.to_string()).unwrap();
    let out = init();
    assert!(
        out.contains(&format!(
            "nomd's hook of PreToolUse is turned off in {}",
            users.display()
        )),
        "{out}"
    );
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        without.to_string()
    );
    std::fs::remove_file(&users).unwrap();
    std::fs::write(&config, v.to_string()).unwrap();

    let guide = "memory lives in the nomd database";
    let z = |session: &str, event: &str, name: &str, more: Value| {
        let mut input = json!({"hook_event_name": name, "hookEventName": name,
                               "session_id": session, "sessionId": session,
                               "cwd": d.to_str().unwrap(), "permission_mode": "default",
                               "agent_type": "main"});
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        hook(d, &db, Some("zcode"), event, &input)
    };
    for source in ["startup", "compact"] {
        let start = z(
            "sess_a",
            "session-start",
            "SessionStart",
            json!({"source": source}),
        );
        assert!(context(&start).contains(guide), "{source}: {start}");
    }
    let prompt = z(
        "sess_a",
        "prompt",
        "UserPromptSubmit",
        json!({"prompt": "what is left in #1?"}),
    );
    assert!(context(&prompt).contains("Retry the upload"), "{prompt}");

    let child = "sess_subagent_agent_7";
    let start = z(
        child,
        "session-start",
        "SessionStart",
        json!({"source": "startup"}),
    );
    assert!(context(&start).contains("You are a subagent"), "{start}");
    assert_eq!(
        z(child, "prompt", "UserPromptSubmit", json!({"prompt": "#2"})),
        Value::Null
    );
    assert_eq!(z(child, "stop", "Stop", json!({})), Value::Null);
    // The rules of its shell commands (#795): each time, since no session
    // records them given; the main conversation gets them once.
    let run = |session: &str, command: &str| {
        let call = json!({"tool_name": "Bash", "tool_use_id": "call_1",
                          "tool_input": {"command": command}});
        z(session, "pre-tool-use", "PreToolUse", call)
    };
    for session in [child, child, "sess_workflow_w1", "sess_a"] {
        let rules = run(session, "git tag v1.2");
        assert!(
            context(&rules).contains("Tag only from main"),
            "{session}: {rules}"
        );
    }
    assert_eq!(run("sess_a", "git tag v1.3"), Value::Null);
    assert_eq!(run(child, "git status"), Value::Null);
    assert_eq!(run("sess_unknown", "git tag v1.2"), Value::Null);

    let (mut server, init) = Server::start(d, &db, &["--harness", "zcode"], &[]);
    let instructions = init["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("Its usage guide opens"),
        "{instructions}"
    );
    server.call("claim", json!({"id": 1}), json!({"session_id": "sess_a"}));
    server.call(
        "claim",
        json!({"id": 2}),
        json!({"session_id": child, "root_session_id": "sess_a"}),
    );
    let holder = |id: i64| ok(d, &db, &["show", &id.to_string()], &[]);
    assert!(holder(1).contains("session-1"), "{}", holder(1));
    assert!(
        holder(2).contains(&format!("session-1/{child}")),
        "{}",
        holder(2)
    );
    server.close();
    assert_eq!(session_rows(&db).len(), 1, "the subagent opened none");

    let asked = z("sess_a", "stop", "Stop", json!({"stop_hook_active": false}));
    assert_eq!(asked["decision"], "block", "{asked}");
}

/// #649: on Windows Codex runs its `Bash` tool's commands with PowerShell,
/// and the rules read them so: a here-document is Bash's, and in
/// PowerShell the line in it is a command. Claude Code's Bash is Bash.
#[test]
fn codexs_bash_is_read_as_the_shell_that_runs_it() {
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
    let command = "cat <<EOF\ngit tag v1.2\nEOF";
    for (n, (harness, tool, brings)) in [
        (None, "Bash", false),
        (None, "PowerShell", true),
        (Some("codex"), "Bash", cfg!(windows)),
        (Some("kimi"), "Bash", false),
    ]
    .into_iter()
    .enumerate()
    {
        let input = json!({"session_id": format!("sh-{n}"), "cwd": d.to_str().unwrap()});
        hook(d, &db, harness, "session-start", &input);
        let mut call = input.clone();
        call["tool_name"] = json!(tool);
        call["tool_input"] = json!({"command": command});
        let out = hook(d, &db, harness, "pre-tool-use", &call);
        assert_eq!(
            context(&out).contains("Tag only from main"),
            brings,
            "{harness:?} {tool}: {out}"
        );
    }
}

/// #648: Kimi Code's input, the message as a list of parts, brings what
/// the message points at; a message of Kimi Code's that begins as one
/// Claude Code writes itself is the user's there.
#[test]
fn kimi_codes_input_brings_the_context_of_its_message() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["Retry the upload on 503", "Split the parser module"]);
    let kimi_hook = |event: &str, name: &str, more: Value| {
        hook(d, &db, Some("kimi"), event, &kimi(name, "kimi-1", d, more))
    };
    let start = kimi_hook(
        "session-start",
        "SessionStart",
        json!({"source": "startup", "model": "kimi-k3", "profile": "default"}),
    );
    assert!(context(&start).contains("nomd"), "{start}");
    let parts = json!({"prompt": [
        {"type": "text", "text": "what is left in"},
        {"type": "image", "url": "file:///shot.png"},
        {"type": "text", "text": "#1?"},
    ]});
    let prompt = kimi_hook("prompt", "UserPromptSubmit", parts);
    assert!(
        context(&prompt).contains("Retry the upload on 503"),
        "{prompt}"
    );

    // Claude Code's own notification gets nothing in Claude Code; the
    // same text is the user's in Kimi Code.
    let note = "<task-notification> the build of #2 passed";
    let cc = json!({"session_id": "cc-1", "cwd": d.to_str().unwrap()});
    hook(d, &db, None, "session-start", &cc);
    let mut auto = cc.clone();
    auto["prompt"] = json!(note);
    assert_eq!(hook(d, &db, None, "prompt", &auto), Value::Null);
    let user = kimi_hook("prompt", "UserPromptSubmit", json!({"prompt": note}));
    assert!(context(&user).contains("Split the parser module"), "{user}");
}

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

/// #648: Kimi Code's PreToolUse has the call's id in `tool_call_id`: the
/// call is recorded by it there, and by `tool_use_id` everywhere else.
#[test]
fn kimi_code_records_a_call_by_its_tool_call_id() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["One"]);
    let start = kimi("SessionStart", "kimi-2", d, json!({"source": "startup"}));
    hook(d, &db, Some("kimi"), "session-start", &start);
    let cc = json!({"session_id": "cc-2", "cwd": d.to_str().unwrap()});
    hook(d, &db, None, "session-start", &cc);
    let call = |id: Value| {
        let mut v = kimi(
            "PreToolUse",
            "kimi-2",
            d,
            json!({"tool_name": "mcp__nomd__show"}),
        );
        v.as_object_mut()
            .unwrap()
            .extend(id.as_object().unwrap().clone());
        v
    };
    for (harness, input) in [
        (Some("kimi"), call(json!({"tool_call_id": "call_k"}))),
        (Some("kimi"), call(json!({"tool_use_id": "tu_k"}))),
        (None, {
            let mut v = cc.clone();
            v["tool_name"] = json!("mcp__nomd__show");
            v["tool_call_id"] = json!("call_c");
            v["tool_use_id"] = json!("tu_c");
            v
        }),
    ] {
        assert_eq!(hook(d, &db, harness, "pre-tool-use", &input), Value::Null);
    }
    let store = Store::open(&db, Actor::default()).unwrap();
    let session = |ext: &str| -> i64 {
        store
            .connection()
            .query_row(
                "SELECT id FROM sessions WHERE external_id = ?1",
                [ext],
                |r| r.get(0),
            )
            .unwrap()
    };
    let origin = |call: &str| store.call_origin(call).unwrap().map(|o| o.session);
    assert_eq!(origin("call_k"), Some(session("kimi-2")));
    assert_eq!(origin("tu_k"), None);
    assert_eq!(origin("tu_c"), Some(session("cc-2")));
    assert_eq!(origin("call_c"), None);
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
    let sessions: i64 = Store::open(&db, Actor::default())
        .unwrap()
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
        Store::open(&db, Actor::default())
            .unwrap()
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
    let sessions: i64 = Store::open(&db, Actor::default())
        .unwrap()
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

/// #651: an OpenCode subagent is a session of its own there, whose id is
/// all its MCP calls (`_meta`) and its shell (`OPENCODE_SESSION_ID`) have.
/// Once SubagentStart has run, both work in its parent's session, as its
/// subagent; when it stops, what it held is released, and no session of
/// nomd's was opened for it.
#[test]
fn an_opencode_subagent_works_in_its_parents_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let start = json!({"session_id": "ses_p", "cwd": d.to_str().unwrap(), "source": "startup"});
    hook(d, &db, Some("opencode"), "session-start", &start);
    let sub = json!({"session_id": "ses_p", "cwd": d.to_str().unwrap(),
                     "agent_id": "ses_kid", "agent_type": "explore"});
    let out = hook(d, &db, Some("opencode"), "subagent-start", &sub);
    assert!(context(&out).contains("You are a subagent"), "{out}");

    let (mut server, _) = Server::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut server, 1, "ses_kid", "session-1/ses_kid");
    claim_in(&mut server, 2, "ses_p", "session-1\n");
    let out = ok(
        d,
        &db,
        &["start", "3"],
        &[("OPENCODE_SESSION_ID", "ses_kid")],
    );
    assert!(
        out.starts_with("#3 -> in_progress, claimed by session-1/ses_kid\n"),
        "{out}"
    );
    hook(d, &db, Some("opencode"), "subagent-stop", &sub);
    assert_eq!(
        holders(&db),
        [(1, None), (2, Some("session-1".to_owned())), (3, None)]
    );
    server.close();
    assert_eq!(session_rows(&db).len(), 1);
}

/// #651: the rules read OpenCode's command the way the shell its plugin
/// names writes it: a here-document is Bash's, and in PowerShell the line in it is
/// a command.
#[test]
fn opencodes_command_is_read_as_the_shell_its_plugin_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &[]);
    let rule = [
        "rule",
        "add",
        "Tag only from main",
        "--when-cmd",
        "git tag*",
    ];
    ok(d, &db, &rule, &[]);
    for (shell, brings) in [("bash", false), ("pwsh", true), ("powershell", true)] {
        let input = json!({"session_id": shell, "cwd": d.to_str().unwrap()});
        hook(d, &db, Some("opencode"), "session-start", &input);
        let mut call = input.clone();
        call["tool_name"] = json!("shell");
        call["tool_input"] = json!({"command": "cat <<EOF\ngit tag v1.2\nEOF", "shell": shell});
        let out = hook(d, &db, Some("opencode"), "pre-tool-use", &call);
        assert_eq!(
            context(&out).contains("Tag only from main"),
            brings,
            "{shell}: {out}"
        );
    }
}

/// #651: `init --harness opencode` is refused, with no database made, when
/// a file of the user's is where the plugin goes; with the plugin, the MCP
/// server points to the start's guide.
#[test]
fn init_installs_opencodes_plugin_but_not_over_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let plugin = d.join(".opencode/plugins/nomd/index.ts");
    let init = ["init", "--harness", "opencode"];
    std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    let users = "export default {}\n";
    std::fs::write(&plugin, users).unwrap();
    let out = run(d, &db, &init, "", &[]);
    assert!(!out.status.success() && !db.exists());
    assert_eq!(std::fs::read_to_string(&plugin).unwrap(), users);
    std::fs::remove_file(&plugin).unwrap();

    ok(d, &db, &init, &[]);
    assert!(plugin.is_file());
    let (server, info) = Server::start(d, &db, &["--harness", "opencode"], &[]);
    let guide = info["instructions"].as_str().unwrap();
    assert!(guide.contains("opens every session"), "{guide}");
    server.close();
}

/// #656: DeepSeek Harness has nomd's MCP server alone: `init` says the row
/// for its YAML and writes nothing of it, and a handoff from its agent's
/// shell never goes into the session of another harness.
#[test]
fn deepseek_harness_has_the_server_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let out = ok(d, &db, &["init", "--harness", "dsh"], &[]);
    assert!(out.contains("args: ['mcp', '--harness', 'dsh']"), "{out}");
    assert!(!d.join(".dsh").exists());

    let input = json!({"session_id": "cc", "cwd": d.to_str().unwrap(), "source": "startup"});
    hook(d, &db, None, "session-start", &input);
    let handoff = ["handoff", "--summary", "done", "--next", "more"];
    let out = ok(d, &db, &handoff, &[("DSH_SESSION_ID", "dsh-1")]);
    assert!(out.starts_with("session 2 recorded"), "{out}");
}

/// #793: the server as the MCP client of DeepSeek Harness 0.4.0-alpha.1
/// starts it, by its source: in the folder dsh runs in, one process asked
/// only `server/discover` and closed, then another that gets its first
/// request with no `initialize`. The first brings the guide, within what dsh
/// takes, and opens no session; the second finds the project's database, and
/// its calls, which name no conversation, share one session.
#[test]
fn deepseek_harness_probes_the_server_then_calls_it_without_initialize() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    // What git takes for a repository, with no git run here.
    for folder in ["objects", "refs"] {
        std::fs::create_dir_all(d.join(".git").join(folder)).unwrap();
    }
    std::fs::write(d.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let db = d.join(".git").join("nomd").join("state.db");
    ok(d, &db, &["init", "--harness", "dsh"], &[]);

    let spawn = || {
        let mut cmd = nomd_cmd(d, &db);
        cmd.env_remove("NOMD_DB").args(["mcp", "--harness", "dsh"]);
        Server::spawn(cmd)
    };
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "dsh-mcp-client", "version": "0.0.1"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });

    let mut probe = spawn();
    let found = probe.request("server/discover", json!({"_meta": meta}));
    let guide = found["result"]["instructions"].as_str().unwrap();
    assert!(guide.contains("record_session"), "{guide}");
    // dsh refuses the whole connection over 32,768 bytes, its heading in.
    let given = format!("### MCP server: nomd\n\n{}", guide.trim_end());
    assert!(given.len() <= 32_768, "{} bytes", given.len());
    probe.close();
    assert_eq!(session_rows(&db).len(), 0);

    let mut server = spawn();
    let listed = server.request("tools/list", json!({"_meta": meta}));
    assert!(listed["result"]["tools"].is_array(), "{listed}");
    for title in ["from one conversation", "from another"] {
        server.call("create_item", json!({"title": title}), meta.clone());
    }
    assert_eq!(session_rows(&db).len(), 1);
    server.close();
}

/// An MCP client talking to `nomd mcp` over stdio.
struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    /// `nomd mcp <args>` in `dir`, with `env`, past the handshake; with the
    /// `initialize` result.
    fn start(dir: &Path, db: &Path, args: &[&str], env: &[(&str, &str)]) -> (Self, Value) {
        let mut cmd = nomd_cmd(dir, db);
        cmd.arg("mcp").args(args).envs(env.iter().copied());
        let mut server = Self::spawn(cmd);
        let init = server.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "nomd-test", "version": "0"}
            }),
        );
        server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        (server, init["result"].clone())
    }

    /// The server `cmd` runs, with nothing sent to it yet.
    fn spawn(mut cmd: Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    fn send(&mut self, msg: &Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "stdout closed"
            );
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == json!(id) {
                return msg;
            }
        }
    }

    /// Calls `tool` with `meta` as the call's `_meta`; its text (it must
    /// succeed).
    fn call(&mut self, tool: &str, args: Value, meta: Value) -> String {
        self.answer(tool, args, meta)
            .unwrap_or_else(|e| panic!("{tool}: {e}"))
    }

    /// Calls `tool` with `meta` as the call's `_meta`: its text, or the
    /// error's.
    fn answer(&mut self, tool: &str, args: Value, meta: Value) -> Result<String, String> {
        let resp = self.request(
            "tools/call",
            json!({"name": tool, "arguments": args, "_meta": meta}),
        );
        let result = &resp["result"];
        assert!(result.is_object(), "{tool}: {resp}");
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if result["isError"].as_bool().unwrap_or(false) {
            Err(text)
        } else {
            Ok(text)
        }
    }

    fn close(self) {
        let mut child = self.hang_up();
        assert!(child.wait().unwrap().success());
    }

    /// Its client goes (stdin closed), and the server stops on its own:
    /// the process, to wait for.
    fn hang_up(self) -> Child {
        drop(self.stdin);
        self.child
    }

    /// The server dies without its client going: killed, as by a crash.
    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

/// Every session of `db`: its id, external id, whether it ended, and its
/// harness and what opened it (#644).
type SessionRow = (i64, Option<String>, bool, Option<String>, Option<String>);

fn session_rows(db: &Path) -> Vec<SessionRow> {
    let s = Store::open(db, Actor::default()).unwrap();
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT id, external_id, ended_at IS NOT NULL, harness, opened_by
               FROM sessions ORDER BY id",
        )
        .unwrap();
    stmt.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// Whether each session of `db` ended, by id.
fn ended(db: &Path) -> Vec<(i64, bool)> {
    session_rows(db).iter().map(|r| (r.0, r.2)).collect()
}

/// Whether each session of `db` ended, and what ended it (`ended_by`), by
/// id.
fn ended_by(db: &Path) -> Vec<(i64, bool, Option<String>)> {
    let s = Store::open(db, Actor::default()).unwrap();
    let mut stmt = s
        .connection()
        .prepare("SELECT id, ended_at IS NOT NULL, ended_by FROM sessions ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Who holds each item of `db`, by id.
fn holders(db: &Path) -> Vec<(i64, Option<String>)> {
    let s = Store::open(db, Actor::default()).unwrap();
    let mut stmt = s
        .connection()
        .prepare("SELECT id, claimed_by FROM items ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Claims item `item` through `server` in OpenCode's conversation
/// `session` (named in `_meta`); it must be claimed by `holder`.
fn claim_in(server: &mut Server, item: i64, session: &str, holder: &str) {
    let meta = json!({"ai.opencode/sessionID": session});
    let text = server.call("claim", json!({"id": item}), meta);
    assert!(
        text.starts_with(&format!("#{item} claimed by {holder}")),
        "{session}: {text}"
    );
}

/// #648: one server serves every conversation of its folder in OpenCode,
/// each call naming its session in `_meta` (`ai.opencode/sessionID`; also
/// ChatGPT's `openai/session`): it works in that session, before the
/// session of its environment; one no hook opened is opened under its id
/// (#644). The record of its hooks still comes first (#254, #454): in
/// OpenCode a subagent's, by its own session's id (#651); a call's id under
/// Claude Code's name is not read there.
#[test]
fn an_mcp_call_works_in_the_session_its_meta_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D", "E", "F"]);
    let cwd = d.to_str().unwrap();
    for (harness, session) in [
        (Some("opencode"), "ses_a"),
        (Some("opencode"), "ses_b"),
        (None, "cc-x"),
    ] {
        let input = json!({"session_id": session, "cwd": cwd, "source": "startup"});
        hook(d, &db, harness, "session-start", &input);
    }
    let pre = json!({"session_id": "cc-x", "cwd": cwd, "tool_name": "mcp__nomd__claim",
                     "tool_use_id": "toolu_x"});
    hook(d, &db, None, "pre-tool-use", &pre);

    let (mut server, _) = Server::start(
        d,
        &db,
        &["--harness", "opencode"],
        &[("CLAUDE_CODE_SESSION_ID", "cc-x")],
    );
    for (item, meta, holder) in [
        (1, json!({"ai.opencode/sessionID": "ses_b"}), "session-2"),
        (2, json!({"ai.opencode/sessionID": "ses_a"}), "session-1"),
        (3, json!({"openai/session": "ses_b"}), "session-2"),
        // Without one in `_meta`, the newest its harness's hooks opened: the
        // environment's is Claude Code's, inherited from its shell (#655).
        (4, json!({}), "session-2"),
        // One no hook opened is opened under its id (#644), not left for
        // the environment's.
        (5, json!({"ai.opencode/sessionID": "ses_none"}), "session-4"),
        (
            6,
            json!({"claudecode/toolUseId": "toolu_x", "ai.opencode/sessionID": "ses_a"}),
            "session-1",
        ),
    ] {
        let text = server.call("claim", json!({"id": item}), meta.clone());
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{meta}: {text}"
        );
    }
    server.close();
}

/// #655: a harness started from another's shell inherits its variable,
/// which names that one's conversation: the server of `--harness` goes by
/// its own harness's, or nomd's, and passes over the other's.
#[test]
fn a_server_passes_over_the_session_of_another_harness() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D"]);
    let cwd = d.to_str().unwrap();
    for (harness, session) in [(None, "cc-x"), (Some("kimi"), "k-a"), (Some("kimi"), "k-b")] {
        let input = json!({"session_id": session, "cwd": cwd, "source": "startup"});
        hook(d, &db, harness, "session-start", &input);
    }
    let cc = ("CLAUDE_CODE_SESSION_ID", "cc-x");
    let kimi = ("KIMI_CODE_SESSION_ID", "k-a");
    for (item, args, env, holder) in [
        (1, &["--harness", "kimi"][..], &[cc, kimi][..], "session-2"),
        (2, &["--harness", "codex"], &[cc], "session-4"),
        (3, &["--harness", "zcode"], &[cc], "session-1"),
        (
            4,
            &["--harness", "kimi"],
            &[kimi, ("NOMD_SESSION_ID", "k-b")],
            "session-3",
        ),
    ] {
        let (mut server, _) = Server::start(d, &db, args, env);
        let text = server.call("claim", json!({"id": item}), json!({}));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{args:?} {env:?}: {text}"
        );
        server.close();
    }
}

/// #644 (review of #648): with no hook, each conversation one server
/// serves has its own session, however their calls interleave. A session
/// the call's `_meta` names that is not open is opened under that id, as
/// SessionStart would, before the environment's session (which an OpenCode
/// started from Claude Code's shell inherits, #655), and the server ends it
/// when its client goes (#317): its claims released, its handoff its own.
/// A conversation resumed by another server gets its session back,
/// reopened; one a hook keeps open is joined and left to its hooks.
#[test]
fn each_conversation_of_one_server_has_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D", "E", "F", "G"]);
    let cwd = d.to_str().unwrap();
    // Claude Code's session, open (session-1), whose variable OpenCode
    // inherited.
    let start = json!({"session_id": "cc-x", "cwd": cwd, "source": "startup"});
    hook(d, &db, None, "session-start", &start);
    let env = [("CLAUDE_CODE_SESSION_ID", "cc-x")];
    let oc = |s: &str| json!({"ai.opencode/sessionID": s});
    let claim = |server: &mut Server, item: i64, session: &str, holder: &str| {
        let text = server.call("claim", json!({"id": item}), oc(session));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{session}: {text}"
        );
    };

    let (mut server, _) = Server::start(d, &db, &["--harness", "opencode"], &env);
    claim(&mut server, 1, "ses_a", "session-2");
    claim(&mut server, 2, "ses_b", "session-3");
    claim(&mut server, 3, "ses_a", "session-2");
    claim(&mut server, 4, "ses_b", "session-3");
    claim(&mut server, 5, "cc-x", "session-1");
    for (session, said) in [("ses_b", "B"), ("ses_a", "A")] {
        let args = json!({"summary": format!("{said} did"), "next_step": format!("{said} next")});
        server.call("record_session", args, oc(session));
    }
    server.close();

    let s = Store::open(&db, Actor::default()).unwrap();
    let sessions = || -> Vec<(i64, String, bool, Option<String>)> {
        let mut stmt = s
            .connection()
            .prepare(
                "SELECT id, external_id, ended_at IS NOT NULL, summary FROM sessions ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let held = || -> Vec<(i64, Option<String>)> {
        let mut stmt = s
            .connection()
            .prepare("SELECT id, claimed_by FROM items ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        sessions(),
        [
            (1, "cc-x".into(), false, None),
            (2, "ses_a".into(), true, Some("A did".into())),
            (3, "ses_b".into(), true, Some("B did".into())),
        ]
    );
    let cc = Some("session-1".to_owned());
    assert_eq!(
        held(),
        [
            (1, None),
            (2, None),
            (3, None),
            (4, None),
            (5, cc.clone()),
            (6, None),
            (7, None),
        ]
    );

    // OpenCode again, a new process: the conversation it resumes has its
    // session back; a new one gets one of its own.
    let (mut server, _) = Server::start(d, &db, &["--harness", "opencode"], &env);
    claim(&mut server, 6, "ses_b", "session-3");
    claim(&mut server, 7, "ses_c", "session-4");
    server.close();
    let ended: Vec<(i64, bool)> = sessions().iter().map(|r| (r.0, r.2)).collect();
    assert_eq!(ended, [(1, false), (2, true), (3, true), (4, true)]);
    assert!(
        held()
            .iter()
            .all(|(id, by)| *by == if *id == 5 { cc.clone() } else { None })
    );
}

/// #648 (its review's blocker): the case with nothing to fall back on. No
/// SessionStart of any harness, no session open in the database, no
/// session variable in the environment (`nomd_cmd` takes them all away):
/// two OpenCode conversations whose calls interleave in one server each
/// work in the session their `_meta` names, opened under that id, and the
/// handoff each records is its own, not the other's written over it. With
/// the server of e0625a2, the first call started a session with no id and
/// the second, not finding its own, took that one.
#[test]
fn two_conversations_with_no_hook_and_no_session_keep_their_handoffs_apart() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D"]);
    let oc = |s: &str| json!({"ai.opencode/sessionID": s});
    let (mut server, _) = Server::start(d, &db, &["--harness", "opencode"], &[]);
    for (item, session, holder) in [
        (1, "ses_a", "session-1"),
        (2, "ses_b", "session-2"),
        (3, "ses_a", "session-1"),
    ] {
        let text = server.call("claim", json!({"id": item}), oc(session));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{session}: {text}"
        );
    }
    let handoff = |server: &mut Server, session: &str, said: &str| {
        let args = json!({"summary": format!("{said} did"), "next_step": format!("{said} next")});
        server.call("record_session", args, oc(session));
    };
    handoff(&mut server, "ses_a", "A");
    let text = server.call("claim", json!({"id": 4}), oc("ses_b"));
    assert!(text.starts_with("#4 claimed by session-2"), "{text}");
    handoff(&mut server, "ses_b", "B");
    // A again, after B's handoff: still its own session.
    let text = server.call("claim", json!({"id": 1}), oc("ses_a"));
    assert!(text.contains("session-1"), "{text}");
    server.close();

    let s = Store::open(&db, Actor::default()).unwrap();
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT id, external_id, ended_at IS NOT NULL, summary, next_step
               FROM sessions ORDER BY id",
        )
        .unwrap();
    type Row = (i64, Option<String>, bool, Option<String>, Option<String>);
    let sessions: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let row = |id: i64, ext: &str, said: &str| -> Row {
        (
            id,
            Some(ext.into()),
            true,
            Some(format!("{said} did")),
            Some(format!("{said} next")),
        )
    };
    assert_eq!(sessions, [row(1, "ses_a", "A"), row(2, "ses_b", "B")]);
    let claimed: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM items WHERE claimed_by IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(claimed, 0, "the server ended both, their claims released");
}

/// #644 (review of 3d3fc2a): a conversation resumed in a new server after
/// the one that opened its session died. The session, opened by an MCP
/// server under the id of the call's `_meta`, is still open with its claim
/// (no one ended it); the new server joins it and becomes one of its owners,
/// and ends it when it stops, its claims released, the dead one's included.
/// With 3d3fc2a, the server that joined it did not take it as its own and
/// left it open, the claims held, until `verify --fix` a day later.
#[test]
fn a_session_whose_server_died_is_ended_by_the_server_that_resumed_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let args = ["--harness", "opencode"];

    let (mut a, _) = Server::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    a.kill();
    assert_eq!(ended(&db), [(1, false)]);
    let held = Some("session-1".to_owned());
    assert_eq!(holders(&db), [(1, held.clone()), (2, None), (3, None)]);

    let (mut b, _) = Server::start(d, &db, &args, &[]);
    claim_in(&mut b, 2, "ses_a", "session-1");
    assert_eq!(holders(&db), [(1, held.clone()), (2, held), (3, None)]);
    b.close();
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            true,
            Some("opencode".into()),
            Some("mcp".into())
        )]
    );
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// #644 (review of 3d3fc2a): two servers work in one session at the same
/// time (the conversation resumed in another process while the first
/// runs): server A opens it, server B joins it, and one of them stops
/// (`first`, A or B). The one that stops leaves it open, with every claim,
/// while the other works in it; the last to stop ends it, its claims
/// released.
fn two_servers_in_one_session(first: char) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Server::start(d, &db, &args, &[]);
    let (mut b, _) = Server::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    claim_in(&mut b, 2, "ses_a", "session-1");
    let mut last = if first == 'A' {
        a.close();
        b
    } else {
        b.close();
        a
    };
    assert_eq!(ended(&db), [(1, false)], "{first} stopped first");
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db)[..2], [(1, s1.clone()), (2, s1)]);
    claim_in(&mut last, 3, "ses_a", "session-1");
    last.close();
    assert_eq!(ended(&db), [(1, true)], "{first} stopped first");
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// [`two_servers_in_one_session`], the one that opened the session stopping
/// first. With 3d3fc2a, it ended the session on stopping and released the
/// claims of the other under it.
#[test]
fn a_session_two_servers_work_in_outlives_the_one_that_opened_it() {
    two_servers_in_one_session('A');
}

/// [`two_servers_in_one_session`], the one that opened the session stopping
/// last: the other, which joined it, does not end it under it.
#[test]
fn a_session_two_servers_work_in_outlives_the_one_that_joined_it() {
    two_servers_in_one_session('B');
}

/// #644: a session an MCP server opened under the id of the call's `_meta`
/// and that a hook of the harness then goes on with (its plugin installed
/// meanwhile) is the hooks' from then on: the server keeps working in it,
/// and leaves it open when it stops, for the hooks to end.
#[test]
fn a_session_a_hook_took_over_is_left_to_its_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let (mut server, _) = Server::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut server, 1, "ses_a", "session-1");
    let input = json!({"session_id": "ses_a", "cwd": d.to_str().unwrap(), "prompt": "go on"});
    hook(d, &db, Some("opencode"), "prompt", &input);
    claim_in(&mut server, 2, "ses_a", "session-1");
    server.close();
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db), [(1, s1.clone()), (2, s1)]);
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            false,
            Some("opencode".into()),
            Some("hook".into())
        )]
    );
}

/// #644 (review of 053de1e): a hook of the harness takes the session over
/// in the instant its last server ends it. The server, its client gone,
/// finds no other owner and goes to end the session; the hook's write
/// (played here by the test, in its own transaction, which holds the
/// database's write lock until the server waits on it) makes the hooks who
/// opened it before the server's transaction gets the lock. The server
/// leaves it open, with its claim, to the hooks. With 053de1e, the server
/// read who opened it before waiting, and its update, which looked only at
/// whether it had ended, ended it and released the claim under the hook.
#[test]
fn a_session_a_hook_takes_over_as_its_last_server_ends_it_is_left_to_the_hook() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A"]);
    let (mut server, _) = Server::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut server, 1, "ses_a", "session-1");
    let hook = Store::open(&db, Actor::default()).unwrap();
    let hook = hook.connection();
    hook.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut stopping = server.hang_up();
    // The server gives up its place among the owners, finds none left and
    // waits on the lock to end the session.
    std::thread::sleep(std::time::Duration::from_secs(1));
    hook.execute_batch(
        "UPDATE sessions SET harness = 'opencode', opened_by = 'hook' WHERE external_id = 'ses_a';
         COMMIT",
    )
    .unwrap();
    assert!(stopping.wait().unwrap().success());
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            false,
            Some("opencode".into()),
            Some("hook".into())
        )]
    );
    assert_eq!(holders(&db), [(1, Some("session-1".to_owned()))]);
}

/// #644 (review of 053de1e), the other way round: a hook of the harness
/// goes on with the session its server opened, and the server ends it in
/// the instant between the hook finding it open and taking it over (the
/// server's end played here by the test, in a transaction that holds the
/// database's write lock until the hook waits on it). The hook reads the
/// session again under the lock, finds it ended and reopens it as its own:
/// it is open, the hooks', not ended under a hook that goes on in it.
#[test]
fn a_hook_reopens_the_session_its_last_server_ended_as_the_hook_took_it_over() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A"]);
    let opener = nomd_core::Opener {
        harness: "opencode",
        by: nomd_core::SessionBy::Mcp,
    };
    let mut server = Store::open(&db, Actor::default()).unwrap();
    server.open_session(Some("ses_a"), opener).unwrap();
    server
        .connection()
        .execute_batch("BEGIN IMMEDIATE")
        .unwrap();
    let mut hook = nomd_cmd(d, &db)
        .args(["hook", "--harness", "opencode", "prompt"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"session_id": "ses_a", "cwd": d.to_str().unwrap(), "prompt": "go on"});
    let mut stdin = hook.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    drop(stdin);
    // The hook finds the session open, its server's, and waits on the lock
    // to take it over.
    std::thread::sleep(std::time::Duration::from_secs(1));
    server
        .connection()
        .execute_batch(
            "UPDATE sessions SET ended_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
              WHERE external_id = 'ses_a';
             COMMIT",
        )
        .unwrap();
    let out = hook.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            false,
            Some("opencode".into()),
            Some("hook".into())
        )]
    );
}

/// #644 (review of 053de1e): server A opens session `ses_a` under the id
/// of its call's `_meta`; server B, started with that id in the
/// environment (`NOMD_SESSION_ID`), works in it with calls that name no
/// session, and becomes one of its owners as one that came by `_meta`
/// does. A stops (`dies`: killed): with B working in it, the session stays
/// open, with every claim, and B, the last, ends it when it stops, the
/// claims released, A's too. With 053de1e, B worked in it without being
/// an owner: A stopping ended it under B, releasing B's claims, and A dead
/// left it open when B stopped.
fn a_server_that_came_by_the_environment_is_an_owner(dies: bool) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Server::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    let (mut b, _) = Server::start(d, &db, &args, &[("NOMD_SESSION_ID", "ses_a")]);
    let unnamed = |b: &mut Server, item: i64| {
        let text = b.call("claim", json!({"id": item}), json!({}));
        assert!(
            text.starts_with(&format!("#{item} claimed by session-1")),
            "{text}"
        );
    };
    unnamed(&mut b, 2);
    if dies {
        a.kill();
    } else {
        a.close();
    }
    assert_eq!(ended(&db), [(1, false)], "A stopped (killed: {dies})");
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db)[..2], [(1, s1.clone()), (2, s1)]);
    unnamed(&mut b, 3);
    b.close();
    assert_eq!(ended(&db), [(1, true)], "A stopped (killed: {dies})");
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// [`a_server_that_came_by_the_environment_is_an_owner`], A stopping first.
#[test]
fn a_session_outlives_its_opener_under_a_server_that_came_by_the_environment() {
    a_server_that_came_by_the_environment_is_an_owner(false);
}

/// [`a_server_that_came_by_the_environment_is_an_owner`], A dying first.
#[test]
fn a_server_that_came_by_the_environment_ends_the_session_of_a_dead_opener() {
    a_server_that_came_by_the_environment_is_an_owner(true);
}

/// #644 (review of 650dd97): the harness's SessionEnd hook ends the
/// session its MCP server opened under the id of the call's `_meta`, with
/// the server still running: the claim is released, and the end is kept as
/// the hook's (`ended_by`). The server, stopping, ends nothing, and the
/// hook's end stays. A server that comes to the session by the environment
/// (`NOMD_SESSION_ID`) finds it over and goes to a session of its own,
/// which it ends as the last of its servers.
#[test]
fn a_session_its_hooks_end_is_kept_as_their_end() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Server::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    let end = json!({"session_id": "ses_a", "cwd": d.to_str().unwrap(), "reason": "exit"});
    hook(d, &db, Some("opencode"), "session-end", &end);
    let hooks = (1, true, Some("hook".to_owned()));
    assert_eq!(ended_by(&db), std::slice::from_ref(&hooks));
    assert_eq!(holders(&db)[0], (1, None));
    a.close();
    assert_eq!(ended_by(&db), std::slice::from_ref(&hooks));

    let (mut b, _) = Server::start(d, &db, &args, &[("NOMD_SESSION_ID", "ses_a")]);
    let text = b.call("claim", json!({"id": 2}), json!({}));
    assert!(text.starts_with("#2 claimed by session-2"), "{text}");
    b.close();
    assert_eq!(ended_by(&db), [hooks, (2, true, Some("mcp".to_owned()))]);
}

/// #644 (review of 053de1e): a server that cannot note itself among the
/// owners of the session (here a folder where its file would go) does not
/// work in it: the call is refused, saying why, and nothing is written;
/// the next call, once it can, goes in as an owner. So the server that
/// opened the session, stopping, leaves it open under the other. With
/// 053de1e, the call went on with the server unnoted: the other one,
/// stopping, ended the session under it and released its claims.
#[test]
fn a_server_that_cannot_note_itself_as_an_owner_works_in_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Server::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    let (mut b, _) = Server::start(d, &db, &args, &[]);
    let blocked = d
        .join("owners")
        .join("state.db")
        .join("1")
        .join(b.child.id().to_string());
    std::fs::create_dir_all(&blocked).unwrap();
    let meta = json!({"ai.opencode/sessionID": "ses_a"});
    let refused = b
        .answer("claim", json!({"id": 2}), meta.clone())
        .unwrap_err();
    assert!(
        refused.contains("could not note this MCP server"),
        "{refused}"
    );
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db), [(1, s1.clone()), (2, None)]);
    std::fs::remove_dir(&blocked).unwrap();
    claim_in(&mut b, 2, "ses_a", "session-1");
    a.close();
    assert_eq!(ended(&db), [(1, false)]);
    assert_eq!(holders(&db), [(1, s1.clone()), (2, s1)]);
    b.close();
    assert_eq!(ended(&db), [(1, true)]);
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// #644 (review of 053de1e): two servers given two paths to one database,
/// the database and a link to it (`--db alias.db`), keep one list of the
/// owners of its sessions, by the database's own path: A, by the
/// database, opens the session, B, by the link, works in it, and A stopping
/// leaves it open under B, which ends it. With 053de1e, each kept its own
/// list beside the path it was given, and A ended the session under B,
/// releasing B's claim. Unix only: SQLite on Windows names the database's
/// WAL after the path it was given, without following the link
/// (`winFullPathname`, which reads links only under Cygwin), so two paths
/// there are two databases to it, and the case does not come up; the
/// owners' folder there is tested apart (`owners.rs`).
#[cfg(unix)]
#[test]
fn two_paths_to_one_database_keep_one_list_of_owners() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let alias = d.join("alias.db");
    std::os::unix::fs::symlink(&db, &alias).unwrap();
    let args = ["--harness", "opencode"];
    let (mut a, _) = Server::start(d, &db, &args, &[]);
    let (mut b, _) = Server::start(d, &alias, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    claim_in(&mut b, 2, "ses_a", "session-1");
    a.close();
    assert_eq!(ended(&db), [(1, false)]);
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db)[..2], [(1, s1.clone()), (2, s1)]);
    claim_in(&mut b, 3, "ses_a", "session-1");
    b.close();
    assert_eq!(ended(&db), [(1, true)]);
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// #644 (review of 3d3fc2a), #61, #254: Claude Code's MCP server with no
/// record of the PreToolUse hook and no session in its environment guesses
/// its conversation's session among the ones Claude Code's hooks opened in
/// its worktree, the newest: not a newer one OpenCode's server opened under
/// the id of its conversation, nor one Codex's hooks opened. With none, it
/// opens one of its own. The agent's `nomd handoff` from a Claude Code
/// session that is not open guesses among the sessions some harness's hooks
/// opened, not one an MCP server opened. With 3d3fc2a, both took the newest
/// open session with an id, whoever opened it.
#[test]
fn claude_codes_server_guesses_only_a_session_its_hooks_opened() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D"]);
    let cwd = d.to_str().unwrap();
    let unrecorded = |server: &mut Server, item: i64, holder: &str| {
        let text = server.call("claim", json!({"id": item}), json!({}));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{text}"
        );
    };

    let (mut oc, _) = Server::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut oc, 1, "ses_a", "session-1");
    // No session of Claude Code's hooks: one of its own, ended when it stops.
    let (mut cc, _) = Server::start(d, &db, &[], &[]);
    unrecorded(&mut cc, 2, "session-2");
    cc.close();

    let start = json!({"session_id": "cc-x", "cwd": cwd, "source": "startup"});
    hook(d, &db, None, "session-start", &start);
    claim_in(&mut oc, 3, "ses_b", "session-4");
    let out = run(
        d,
        &db,
        &["handoff", "--summary", "did", "--next", "next"],
        "",
        &[("CLAUDE_CODE_SESSION_ID", "cc-gone")],
    );
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.starts_with("session 3 recorded"), "{said}");

    let start = json!({"session_id": "cx-y", "cwd": cwd, "source": "startup"});
    hook(d, &db, Some("codex"), "session-start", &start);
    let (mut cc, _) = Server::start(d, &db, &[], &[]);
    unrecorded(&mut cc, 4, "session-3");
    cc.close();
    oc.close();

    let row = |id, ext: &str, ended, harness: &str, by: &str| -> SessionRow {
        (
            id,
            Some(ext.into()),
            ended,
            Some(harness.into()),
            Some(by.into()),
        )
    };
    assert_eq!(
        session_rows(&db),
        [
            row(1, "ses_a", true, "opencode", "mcp"),
            (2, None, true, Some("claude".into()), Some("mcp".into())),
            // Joined, a hook's: left to its hooks.
            row(3, "cc-x", false, "claude", "hook"),
            row(4, "ses_b", true, "opencode", "mcp"),
            row(5, "cx-y", false, "codex", "hook"),
        ]
    );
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
        let (server, info) = Server::start(d, &db, args, &[]);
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
    let store = Store::open(&db, Actor::default()).unwrap();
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
    let plugin = state_dir().join("kimi-plugin").join("kimi.plugin.json");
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

/// #649: `init --harness codex` writes Codex's hooks in `.codex/hooks.json`
/// and its MCP server in `.codex/config.toml`, merged into what is there:
/// the other hooks and fields, the TOML's comments, settings and servers
/// kept; a byte order mark, which Codex does not read, dropped. Run again,
/// it changes nothing; once a rule has a command trigger, it adds the hook
/// before `Bash`. With its hook there, Codex's server points to the guide.
/// A file it cannot merge into stops it with nothing made.
#[test]
fn init_writes_codexs_files_keeping_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let config_path = folder.join("config.toml");
    std::fs::write(
        &hooks_path,
        "\u{feff}{\"description\": \"the team's\", \"hooks\": {\"Stop\": [{\"hooks\": \
         [{\"type\": \"command\", \"command\": \"notify-send done\"}]}]}}",
    )
    .unwrap();
    let config = "# my settings\nmodel = \"gpt-5.2-codex\" # the fast one\n\n\
                  [mcp_servers.docs]\ncommand = \"docs-mcp\"\n";
    std::fs::write(&config_path, config).unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(
        out.contains("Codex MCP server registered (nomd mcp --harness codex)"),
        "{out}"
    );
    assert!(out.contains("/hooks"), "{out}");
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    assert!(!raw.starts_with('\u{feff}'), "{raw}");
    let hooks: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(hooks["description"], "the team's");
    let stop = hooks["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2, "{raw}");
    assert_eq!(stop[0]["hooks"][0]["command"], "notify-send done");
    assert_eq!(
        stop[1]["hooks"][0]["command"],
        "nomd hook --harness codex stop"
    );
    assert_eq!(
        hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"],
        "nomd hook --harness codex session-start"
    );
    assert_eq!(
        hooks["hooks"]["SessionStart"][0]["matcher"],
        "startup|resume|clear|compact|fork"
    );
    assert_eq!(hooks["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 3);
    assert_eq!(hooks["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert!(hooks["hooks"].get("PreCompact").is_none(), "{raw}");
    let toml = std::fs::read_to_string(&config_path).unwrap();
    assert!(toml.starts_with(config), "{toml}");
    assert!(
        toml.contains(
            "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n"
        ),
        "{toml}"
    );
    assert!(toml.contains("\"NOMD_DB\""), "{toml}");

    // Again: nothing changes.
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(out.contains("Codex MCP server already registered"), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), toml);

    // A rule with a command trigger adds the hook before Bash (#708).
    let rule = |text: &str| {
        ok(
            d,
            &db,
            &["rule", "add", text, "--when-cmd", "git tag*"],
            &[],
        )
    };
    let note = rule("Tag only from main");
    assert!(
        note.contains("nomd added it: Codex (PreToolUse on Bash)") && note.contains("/hooks"),
        "{note}"
    );
    assert!(!note.contains("--hooks"), "{note}");
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    let hooks: Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let pre = hooks["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[1]["matcher"], "Bash");
    let note = rule("Tag only after the tests");
    assert!(!note.contains("note:"), "{note}");

    // Its start hook there: the guide comes with the start, and Codex's
    // server points to it.
    let (server, info) = Server::start(d, &db, &["--harness", "codex"], &[]);
    let text = info["instructions"].as_str().unwrap();
    assert!(text.contains("opens every session"), "{text}");
    server.close();

    // Nothing made from files it cannot merge into.
    for (file, bad, why) in [
        (
            "config.toml",
            "mcp_servers = 1\n",
            "mcp_servers is not a table",
        ),
        ("config.toml", "model = \n", "is not valid TOML"),
        (
            "config.toml",
            "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n\
             env_vars = \"NOMD_DB\"\n",
            "env_vars is not an array",
        ),
        (
            "hooks.json",
            "{\"hooks\": []}",
            "\"hooks\" is not a JSON object",
        ),
        ("hooks.json", "{\"hooks\":", "is not valid JSON"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let db = d.join("state.db");
        std::fs::create_dir_all(d.join(".codex")).unwrap();
        std::fs::write(d.join(".codex").join(file), bad).unwrap();
        let out = run(d, &db, &["init", "--harness", "codex"], "", &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{file}: {bad}");
        assert!(
            err.contains("nothing was changed") && err.contains(why),
            "{err}"
        );
        assert!(!db.exists(), "{err}");
        let other = if file == "hooks.json" {
            "config.toml"
        } else {
            "hooks.json"
        };
        assert!(!d.join(".codex").join(other).exists(), "{err}");
        assert_eq!(
            std::fs::read_to_string(d.join(".codex").join(file)).unwrap(),
            bad
        );
    }
}

/// Review of f1a6e3e (#649): what is there of nomd's in Codex's files is
/// completed, not taken as installed. Its start hook under `startup` alone
/// (Codex would not run it on resume nor after a compaction) gets a group
/// for the other sources nomd needs, the user's group, with nomd's hook and
/// its own beside it, staying as it was (review of 5ccdc59: nomd's hook
/// with its options); its server, written by hand without `env_vars`, gets
/// nomd's: in a project whose database only `NOMD_DB` names, the hooks find
/// it and the server, without the variable, would not. Then a run changes
/// nothing.
#[test]
fn init_puts_right_what_is_there_of_nomds_in_codexs_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let config_path = folder.join("config.toml");
    let theirs = json!({"matcher": "startup", "hooks": [
        {"type": "command", "command": "echo hi"},
        {"type": "command", "command": "nomd hook --harness codex session-start", "timeout": 9},
    ]});
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SessionStart": [theirs.clone()]}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        &config_path,
        "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n\
         env_vars = [\"MY_TOKEN\"] # mine\n",
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(!out.contains("Codex hooks corrected"), "{out}");
    assert!(out.contains("added to its env_vars (NOMD_DB, "), "{out}");
    let hooks: Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let start = hooks["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(start.len(), 2, "{start:?}");
    assert_eq!(start[0], theirs);
    assert_eq!(start[1]["matcher"], "resume|clear|compact|fork");
    assert_eq!(
        start[1]["hooks"][0]["command"],
        "nomd hook --harness codex session-start"
    );
    let toml = std::fs::read_to_string(&config_path).unwrap();
    assert!(
        toml.contains("env_vars = [\"MY_TOKEN\", \"NOMD_DB\", "),
        "{toml}"
    );
    assert!(toml.contains("# mine"), "{toml}");

    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(
        out.contains("Codex MCP server already registered:"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), toml);

    // Its start hook for every source: Codex's server points to the guide.
    // Under `startup` alone, as before init, it is not installed as init
    // installs it, and the server gives the whole guide.
    let instructions = || {
        let (server, info) = Server::start(d, &db, &["--harness", "codex"], &[]);
        let text = info["instructions"].as_str().unwrap().to_owned();
        server.close();
        text
    };
    assert!(instructions().contains("opens every session"));
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SessionStart": [theirs]}}).to_string(),
    )
    .unwrap();
    assert!(instructions().contains("not in markdown files"));
}

/// Review of 5ccdc59 (#649): nomd's hook before tools under the user's
/// matcher `Bash|mcp__nomd__.*`, with an option of theirs, and no rule with
/// a command trigger: `init` kept only a group of nomd's tools, and a rule
/// made later did not reach Bash until `init` ran again. Now it is kept as
/// it is, with nothing added; a rule with a command trigger finds its hook
/// before Bash installed (no note), and `init` still changes nothing.
#[test]
fn init_keeps_a_codex_hook_the_user_gave_more_than_nomds() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let theirs = json!({"matcher": "Bash|mcp__nomd__.*", "hooks": [
        {"type": "command", "command": "nomd hook --harness codex pre-tool-use", "timeout": 9},
    ]});
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"PreToolUse": [theirs.clone()]}}).to_string(),
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let hooks: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(hooks["hooks"]["PreToolUse"], json!([theirs]), "{raw}");

    let note = ok(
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
    assert!(!note.contains("note:"), "{note}");
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
}

/// Review of 8739e19 (#649): nomd's SubagentStart hook under the user's
/// matchers of a few agent types, each with options of its own (`worker`
/// with timeout 9, `explorer` with 30), and a group of the user's after
/// them. `init` made one hook for every type of them, took out the other
/// and moved the user's group, whose hook Codex then took for a new one
/// (it keys a hook's trust by the indexes of its group and handler). Now
/// every group stays where it is, as it is, and one is added at the end
/// for every other type. Under a regular expression nomd cannot complete
/// (`work.*`), the SubagentStop is left as it is and `init` says so. Then
/// a run changes nothing.
#[test]
fn init_completes_codexs_subagent_hooks_without_moving_one() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let nomds = |event: &str, timeout: u64| {
        json!({"type": "command", "command": format!("nomd hook --harness codex {event}"),
               "timeout": timeout})
    };
    let start = json!([
        {"matcher": "worker", "hooks": [nomds("subagent-start", 9)]},
        {"matcher": "explorer", "hooks": [nomds("subagent-start", 30)]},
        {"matcher": "default", "hooks": [{"type": "command", "command": "echo mine"}]},
    ]);
    let stop = json!([{"matcher": "work.*", "hooks": [nomds("subagent-stop", 9)]}]);
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SubagentStart": start, "SubagentStop": stop}}).to_string(),
    )
    .unwrap();

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(
        out.contains("note: nomd's SubagentStop hook in ")
            && !out.contains("nomd's SubagentStart hook in"),
        "{out}"
    );
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let hooks: Value = serde_json::from_str(&raw).unwrap();
    let groups = hooks["hooks"]["SubagentStart"].as_array().unwrap();
    assert_eq!(groups[..3], start.as_array().unwrap()[..], "{raw}");
    assert_eq!(groups.len(), 4, "{raw}");
    // Codex's reading of a matcher that is not a list of names.
    let others = regex::Regex::new(groups[3]["matcher"].as_str().unwrap()).unwrap();
    for t in ["default", "my-agent", "workers", "explore"] {
        assert!(others.is_match(t), "{t}");
    }
    assert!(!others.is_match("worker") && !others.is_match("explorer"));
    assert_eq!(
        groups[3]["hooks"][0]["command"],
        "nomd hook --harness codex subagent-start"
    );
    assert_eq!(hooks["hooks"]["SubagentStop"], stop, "{raw}");

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(out.contains("note: nomd's SubagentStop hook in "), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
}

/// Review of b6794c0 (#649): nomd's SubagentStart hook under the user's
/// `^(?:default|explorer|worker|my-.*)$`, which matches Codex's types and
/// the user's agents named `my-...`, not a custom agent `reviewer`: `init`
/// took it to run for every subagent, by four names it tried, and said
/// nothing. Now it says so, and leaves the group as it is: a group for the
/// others would run nomd's hook twice for some. The same when the group of
/// `reviewer` is taken out after `init` added the one for every other type.
#[test]
fn init_says_a_codex_subagent_hook_under_an_expression_it_cannot_tell() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let folder = d.join(".codex");
    std::fs::create_dir_all(&folder).unwrap();
    let hooks_path = folder.join("hooks.json");
    let nomds = |event: &str| json!({"type": "command", "command": format!("nomd hook --harness codex {event}")});
    let review = "^(?:default|explorer|worker|my-.*)$";
    let start = json!([{"matcher": review, "hooks": [nomds("subagent-start")]}]);
    let stop = json!([{"matcher": "reviewer", "hooks": [nomds("subagent-stop")]}]);
    std::fs::write(
        &hooks_path,
        json!({"hooks": {"SubagentStart": start, "SubagentStop": stop}}).to_string(),
    )
    .unwrap();
    let said = |out: &str, event: &str| out.contains(&format!("note: nomd's {event} hook in "));

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks installed"), "{out}");
    assert!(said(&out, "SubagentStart"), "{out}");
    assert!(!said(&out, "SubagentStop"), "{out}");
    let raw = std::fs::read_to_string(&hooks_path).unwrap();
    let mut hooks: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(hooks["hooks"]["SubagentStart"], start, "{raw}");
    let groups = hooks["hooks"]["SubagentStop"].as_array().unwrap();
    assert_eq!(groups.len(), 2, "{raw}");
    assert_eq!(groups[0], stop[0]);
    let others = regex::Regex::new(groups[1]["matcher"].as_str().unwrap()).unwrap();
    assert!(!others.is_match("reviewer") && others.is_match("worker"));

    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(
        said(&out, "SubagentStart") && !said(&out, "SubagentStop"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);

    // The group of reviewer taken out: the one for every other type alone.
    hooks["hooks"]["SubagentStop"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let raw = serde_json::to_string_pretty(&hooks).unwrap();
    std::fs::write(&hooks_path, &raw).unwrap();
    let out = ok(d, &db, &["init", "--harness", "codex"], &[]);
    assert!(out.contains("Codex hooks already installed"), "{out}");
    assert!(said(&out, "SubagentStop"), "{out}");
    assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), raw);
}

/// Every nomd of these tests comes from [`nomd_cmd`], out of the caller's
/// git environment and sessions, as in the other tests: any call of a
/// `command` (`process::command`, the one way to make one, #657) counts.
#[test]
fn every_nomd_of_these_tests_comes_from_nomd_cmd() {
    let source = include_str!("harness.rs");
    let count = |s: &str| source.matches(s).count();
    assert_eq!(count(concat!("command", "(")), 1);
    assert_eq!(count(concat!("process::comm", "and(env!(")), 1);
    assert_eq!(count(concat!("CARGO_BIN_", "EXE_")), 1);
    for other in [
        concat!("Command", "::new"),
        concat!("command", " as "),
        concat!("process", " as "),
    ] {
        assert_eq!(count(other), 0, "{other}");
    }
}

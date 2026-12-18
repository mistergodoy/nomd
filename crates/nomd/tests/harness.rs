//! The harnesses besides Claude Code (#647, #648): `nomd hook --harness
//! <h> <event>` with each harness's input, the session of the agent's
//! commands from each harness's variable, the session of an MCP call from
//! its `_meta`, the MCP server's instructions by harness, and `nomd init
//! --harness`.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

use nomd_core::{Actor, Kind, NewItem, Store};
use serde_json::{Value, json};

/// Every variable a harness puts its session in: the ones nomd reads
/// (`harness::SESSION_ENV`) and Codex's, which it does not read yet. None
/// reaches a nomd of these tests from whoever runs them: a test gives the
/// ones it means.
const SESSION_VARS: [&str; 5] = [
    "NOMD_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
    "KIMI_CODE_SESSION_ID",
    "OPENCODE_SESSION_ID",
    "CODEX_SESSION_ID",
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
/// `~/.claude` settings (the home is `dir`), and with no judge or summary.
/// Every nomd of these tests comes from here.
fn nomd_cmd(dir: &Path, db: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nomd"));
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    for var in SESSION_VARS {
        cmd.env_remove(var);
    }
    cmd.env_remove("CLAUDE_PROJECT_DIR")
        .env("NOMD_STATE_DIR", state_dir())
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
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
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

/// #648: the agent's commands work in the session its harness names in the
/// environment, read in the list's order (`harness::SESSION_ENV`): nomd's
/// own variable first, then Claude Code's, Kimi Code's and OpenCode's; one
/// set but blank is passed over; Codex's is not read yet.
#[test]
fn the_agents_commands_join_the_session_their_harness_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D", "E", "F", "G"]);
    for (harness, session) in [
        (None, "cc-a"),
        (Some("kimi"), "kimi-b"),
        (Some("opencode"), "oc-c"),
        (Some("opencode"), "nd-d"),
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
            "session-1",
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
            "session-2",
        ),
        (
            6,
            &[("NOMD_SESSION_ID", "  "), ("OPENCODE_SESSION_ID", "oc-c")],
            "session-3",
        ),
        (7, &[("CODEX_SESSION_ID", "cc-a")], "cli"),
    ] {
        let out = ok(d, &db, &["start", &item.to_string()], env);
        assert!(
            out.starts_with(&format!("#{item} -> in_progress, claimed by {holder}\n")),
            "{env:?}: {out}"
        );
    }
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
        let mut child = nomd_cmd(dir, db)
            .arg("mcp")
            .args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut server = Self {
            child,
            stdin,
            stdout,
            next: 1,
        };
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
        let resp = self.request(
            "tools/call",
            json!({"name": tool, "arguments": args, "_meta": meta}),
        );
        let result = &resp["result"];
        assert!(
            result.is_object() && !result["isError"].as_bool().unwrap_or(false),
            "{tool}: {resp}"
        );
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }

    fn close(mut self) {
        drop(self.stdin);
        assert!(self.child.wait().unwrap().success());
    }
}

/// #648: one server serves every conversation of its folder in OpenCode,
/// each call naming its session in `_meta` (`ai.opencode/sessionID`; also
/// ChatGPT's `openai/session`): it works in that session, before the
/// session of its environment; one no hook opened is opened under its id
/// (#644). The record of nomd's PreToolUse hook still comes first (#254,
/// #454).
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
        // The environment's, without one in `_meta`.
        (4, json!({}), "session-3"),
        // One no hook opened is opened under its id (#644), not left for
        // the environment's.
        (5, json!({"ai.opencode/sessionID": "ses_none"}), "session-4"),
        // The hook's record of the call first.
        (
            6,
            json!({"claudecode/toolUseId": "toolu_x", "ai.opencode/sessionID": "ses_a"}),
            "session-3",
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
/// does, and a harness whose hooks this nomd does not install gets the
/// database and what is left to do, with nothing of Claude Code's written.
/// `--keep-auto-memory` is Claude Code's.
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
    assert_eq!(
        out.matches("Codex: this nomd does not install").count(),
        1,
        "{out}"
    );
    assert!(out.contains("`nomd mcp --harness codex`"), "{out}");
    assert!(
        out.contains("Kimi Code: this nomd does not install"),
        "{out}"
    );
    assert!(out.contains("`nomd mcp --harness kimi`"), "{out}");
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
    assert!(
        out.contains("OpenCode: this nomd does not install"),
        "{out}"
    );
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
/// git environment and sessions, as in the other tests.
#[test]
fn every_nomd_of_these_tests_comes_from_nomd_cmd() {
    let source = include_str!("harness.rs");
    let count = |s: &str| source.matches(s).count();
    assert_eq!(count(concat!("Command", "::new(")), 1);
    assert_eq!(count(concat!("CARGO_BIN_", "EXE_")), 1);
}

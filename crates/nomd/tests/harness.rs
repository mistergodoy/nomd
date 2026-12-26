//! The harnesses besides Claude Code (#647, #648, #649): `nomd hook
//! --harness <h> <event>` with each harness's input, the session of the
//! agent's commands from each harness's variable, the session of an MCP
//! call from its `_meta`, the MCP server's instructions by harness, and
//! `nomd init --harness` (Codex's files; their exclude from git is in
//! `git_ops/harnesses.rs`, where git runs).

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;
#[path = "common/mcp_client.rs"]
mod mcp_client;

#[path = "harness/codex.rs"]
mod codex;
#[path = "harness/every.rs"]
mod every;
#[path = "harness/others.rs"]
mod others;
#[path = "harness/owners.rs"]
mod owners;

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::open;
use mcp_client::{Client, answered};
use nomd_core::{Kind, NewItem};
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

/// The nomd binary in `dir` on the database `db`: out of the git
/// environment and the sessions of whoever runs the tests, of their
/// `~/.claude` settings and Codex's home (the home is `dir`), and with no
/// judge or summary. Every nomd of these tests comes from here.
fn nomd_cmd(dir: &Path, db: &Path) -> Command {
    let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    for var in SESSION_VARS {
        cmd.env_remove(var);
    }
    cmd.env_remove("CLAUDE_PROJECT_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("KIMI_CODE_HOME")
        .env_remove("CODEX_THREAD_ID")
        .env("NOMD_STATE_DIR", common::state_dir())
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
    let mut store = open(&db);
    for t in titles {
        store.create_item(NewItem::new(Kind::Task, *t)).unwrap();
    }
    db
}

/// Adds a rule that comes with the command `git tag`: what nomd said.
fn add_tag_rule(dir: &Path, db: &Path) -> String {
    let rule = [
        "rule",
        "add",
        "Tag only from main",
        "--when-cmd",
        "git tag*",
    ];
    ok(dir, db, &rule, &[])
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

/// What these tests call.
impl Client {
    /// `nomd mcp <args>` in `dir`, with `env`, past the handshake; with the
    /// `initialize` result.
    fn start(dir: &Path, db: &Path, args: &[&str], env: &[(&str, &str)]) -> (Self, Value) {
        let mut cmd = nomd_cmd(dir, db);
        cmd.arg("mcp").args(args).envs(env.iter().copied());
        let mut server = Self::of(&mut cmd);
        let init = server.initialize();
        (server, init["result"].clone())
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
        let (err, text) = answered(&resp);
        if err { Err(text) } else { Ok(text) }
    }
}

/// Every session of `db`: its id, external id, whether it ended, and its
/// harness and what opened it (#644).
type SessionRow = (i64, Option<String>, bool, Option<String>, Option<String>);

fn session_rows(db: &Path) -> Vec<SessionRow> {
    let s = open(db);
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

/// Who holds each item of `db`, by id.
fn holders(db: &Path) -> Vec<(i64, Option<String>)> {
    let s = open(db);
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
fn claim_in(server: &mut Client, item: i64, session: &str, holder: &str) {
    let meta = json!({"ai.opencode/sessionID": session});
    let text = server.call("claim", json!({"id": item}), meta);
    assert!(
        text.starts_with(&format!("#{item} claimed by {holder}")),
        "{session}: {text}"
    );
}

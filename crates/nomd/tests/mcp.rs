//! Talks MCP (JSON-RPC over stdio) to `nomd mcp`, the way an agent host does.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;
#[path = "common/fake_api.rs"]
mod fake_api;
#[path = "common/mcp_client.rs"]
mod mcp_client;

#[path = "mcp/decisions.rs"]
mod decisions;
#[path = "mcp/judges.rs"]
mod judges;
#[path = "mcp/protocol.rs"]
mod protocol;
#[path = "mcp/review.rs"]
mod review;
#[path = "mcp/session.rs"]
mod session;
#[path = "mcp/tools.rs"]
mod tools;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{Receiver, Sender, channel};

use fake_api::{serve, serve_always, serve_once};
use mcp_client::{Client, answered};
use nomd_core::context::GUIDE;
use nomd_core::mdarchive::MdStatus;
use nomd_core::{Actor, Store};
use serde_json::{Value, json};
use tempfile::TempDir;

/// What these tests call.
impl Client {
    /// A server on the database at `db`, ready for its first call.
    fn spawn(db: &Path) -> Self {
        Self::spawn_with(db, None, &[])
    }

    /// Started by Claude Code: its session id in the environment.
    fn spawn_as(db: &Path, session: &str) -> Self {
        Self::spawn_with(db, Some(session), &[])
    }

    /// With `env` on top of the test's own (a judge turned on).
    fn spawn_with(db: &Path, session: Option<&str>, env: &[(&str, &str)]) -> Self {
        let mut client = Self::start(db, session, env);
        client.initialize();
        client
    }

    /// With Jev, played by the server at `url`, as the judge of the items.
    fn spawn_judged(db: &Path, session: Option<&str>, url: &str) -> Self {
        let jev = [
            ("NOMD_KIND_JUDGE", "jev"),
            ("NOMD_KIND_JUDGE_URL", url),
            ("TYPESAFE_API_KEY", "test-key"),
        ];
        Self::spawn_with(db, session, &jev)
    }

    /// A server nothing was said to yet.
    fn start(db: &Path, session: Option<&str>, env: &[(&str, &str)]) -> Self {
        let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
        // The user's own ~/.claude settings stay out of the test.
        let home = db.parent().unwrap();
        cmd.env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
            .env("USERPROFILE", home)
            .env("HOME", home)
            .env("NOMD_STATE_DIR", common::state_dir());
        if let Some(s) = session {
            cmd.env("CLAUDE_CODE_SESSION_ID", s);
        }
        cmd.envs(env.iter().copied())
            .arg("mcp")
            .env("NOMD_DB", db)
            .current_dir(home);
        Self::of(&mut cmd)
    }

    /// Calls a tool; returns (is_error, text).
    fn call(&mut self, tool: &str, args: Value) -> (bool, String) {
        answered(&self.request("tools/call", json!({"name": tool, "arguments": args})))
    }

    /// Calls a tool as request `id` and does not wait: what it says is read
    /// with [`Client::answer`].
    fn send_call(&mut self, id: i64, tool: &str, args: Value) {
        self.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": tool, "arguments": args}
        }));
    }

    /// Cancels request `id`, still to be answered.
    fn cancel(&mut self, id: i64, reason: Option<&str>) {
        let mut params = json!({"requestId": id});
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        self.send(&json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params
        }));
    }

    /// What the call sent as request `id` answered: (is_error, text).
    fn answer(&mut self, id: i64) -> (bool, String) {
        answered(&self.response(id))
    }

    /// Calls a tool as Claude Code does, with the call's id in `_meta`;
    /// returns its text (the call must succeed).
    fn ok_call(&mut self, tool: &str, args: Value, tool_use_id: &str) -> String {
        let resp = self.request(
            "tools/call",
            json!({
                "name": tool,
                "arguments": args,
                "_meta": {"claudecode/toolUseId": tool_use_id, "progressToken": 1}
            }),
        );
        let (err, text) = answered(&resp);
        assert!(!err, "{tool}: {resp}");
        text
    }

    fn ok(&mut self, tool: &str, args: Value) -> String {
        let (err, text) = self.call(tool, args.clone());
        assert!(!err, "{tool}({args}) failed: {text}");
        text
    }

    fn refused(&mut self, tool: &str, args: Value) -> String {
        let (err, text) = self.call(tool, args.clone());
        assert!(err, "{tool}({args}) should have been refused, got: {text}");
        text
    }
}

/// nomd's PreToolUse hook, as Claude Code runs it before the nomd tool call
/// `call` of session `session`, made by subagent `agent` or by the main
/// conversation.
fn pre_tool_use(db: &Path, session: &str, call: &str, agent: Option<&str>) {
    let mut input = json!({
        "session_id": session,
        "hook_event_name": "PreToolUse",
        "tool_name": "mcp__nomd__show",
        "tool_use_id": call,
    });
    if let Some(a) = agent {
        input["agent_id"] = json!(a);
        input["agent_type"] = json!("general-purpose");
    }
    let mut child = common::command(env!("CARGO_BIN_EXE_nomd"))
        .args(["hook", "pre-tool-use"])
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .env("NOMD_DB", db)
        .env("NOMD_STATE_DIR", common::state_dir())
        .current_dir(db.parent().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(&mut child, &input.to_string());
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success() && out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// How long a test waits for what always comes when nomd is right: only a
/// failure takes it whole. Long, since the machine may be busy: at 10 s,
/// a loaded one failed two tests whose judge was still to be asked (#804).
const LOADED: std::time::Duration = std::time::Duration::from_secs(120);

/// A Jev that holds its answer to the first request until the test lets it
/// go, or for [`LOADED`]. nomd's own limit on a judge (10 s for the kind
/// and the priority, 15 s for the relevance, 30 s for a topic) ends before
/// it: a server that read nothing while it waits fails the test instead of
/// hanging it.
struct HeldJev {
    url: String,
    arrivals: Receiver<String>,
    release: Sender<()>,
}

impl HeldJev {
    /// One that answers every request with `body`.
    fn answering(body: &'static str) -> Self {
        let (arrived, arrivals) = channel();
        let (release, released) = channel::<()>();
        let mut first = true;
        let url = serve(move |request| {
            let _ = arrived.send(request.body.clone());
            if std::mem::take(&mut first) {
                let _ = released.recv_timeout(LOADED);
            }
            ("200 OK", body.to_owned())
        });
        Self {
            url,
            arrivals,
            release,
        }
    }

    /// The body of the next request, once it arrives.
    #[track_caller]
    fn asked(&self) -> String {
        self.arrivals
            .recv_timeout(LOADED)
            .expect("the judge was not asked")
    }

    /// The bodies of the requests that arrived since.
    fn asked_since(&self) -> Vec<String> {
        self.arrivals.try_iter().collect()
    }

    /// Answers the first request.
    fn let_go(&self) {
        self.release.send(()).unwrap();
    }
}

/// Creates a task of priority `priority` for each of `titles`, in order.
fn create_tasks(s: &mut Store, priority: u8, titles: &[&str]) {
    for title in titles {
        s.create_item(nomd_core::NewItem {
            priority,
            ..nomd_core::NewItem::new(nomd_core::Kind::Task, *title)
        })
        .unwrap();
    }
}

/// What set_status is called with to submit item `id` for review.
fn submission(id: i64) -> Value {
    json!({"id": id, "status": "review", "summary": "Written (abc1234)", "no_notes": "x"})
}

/// The worktree at `dir` works on the cli, as `nomd focus` run there sets
/// it.
fn focus_on_the_cli(dir: &Path, db: &Path) {
    let out = common::command(env!("CARGO_BIN_EXE_nomd"))
        .args(["focus", "cli"])
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .env("NOMD_RELEVANCE", "off")
        .env("NOMD_DB", db)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

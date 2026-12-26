//! What nomd does under each git operation (#168): the binary in a real,
//! temporary git repository, with its database where `nomd init` puts it
//! (`.git/nomd/state.db`). One test per operation.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;
#[path = "common/mcp_client.rs"]
mod mcp_client;

#[path = "git_ops/branches.rs"]
mod branches;
#[path = "git_ops/databases.rs"]
mod databases;
#[path = "git_ops/git_itself.rs"]
mod git_itself;
#[path = "git_ops/harnesses.rs"]
mod harnesses;
#[path = "git_ops/history.rs"]
mod history;
#[path = "git_ops/sessions.rs"]
mod sessions;
#[path = "git_ops/worktrees.rs"]
mod worktrees;

use std::path::Path;
use std::process::{Command, Output};

use common::{add_worktree, git, git_cmd, new_repo};
use mcp_client::{Client, answered};

/// The nomd binary, out of the git environment of whoever runs the tests
/// ([`common::command`]). Every nomd of these tests comes from here
/// (#420, from its fourth review): given no database (`NOMD_DB`), it finds
/// the one of the repository its git reads lead to, and a `GIT_DIR` that
/// reached it would lead them to another repository, whose database it
/// would write in.
fn nomd_cmd() -> Command {
    let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    cmd.env("NOMD_STATE_DIR", common::state_dir());
    cmd
}

fn run(dir: &Path, args: &[&str]) -> Output {
    run_as(dir, args, None)
}

/// `nomd <args>` run by the agent of Claude Code session `session` (its
/// Bash has `CLAUDE_CODE_SESSION_ID`), or by a person (`None`).
fn run_as(dir: &Path, args: &[&str], session: Option<&str>) -> Output {
    run_env(dir, args, session, &[])
}

/// Variables of git's environment a test gives to one command, never to
/// the process that runs the tests, which every other test would see.
type GitEnv<'a> = &'a [(&'a str, &'a Path)];

/// [`run_as`] with `env` given to that nomd.
fn run_env(dir: &Path, args: &[&str], session: Option<&str>, env: GitEnv<'_>) -> Output {
    let mut cmd = nomd_cmd();
    cmd.env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .env_remove("NOMD_DB")
        .env("NOMD_RELEVANCE", "off")
        .envs(env.iter().copied())
        .args(args)
        .current_dir(dir);
    if let Some(s) = session {
        cmd.env("CLAUDE_CODE_SESSION_ID", s);
    }
    cmd.output().unwrap()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    ok_as(dir, args, None)
}

fn ok_as(dir: &Path, args: &[&str], session: Option<&str>) -> String {
    ok_env(dir, args, session, &[])
}

fn ok_env(dir: &Path, args: &[&str], session: Option<&str>, env: GitEnv<'_>) -> String {
    let out = run_env(dir, args, session, env);
    assert!(
        out.status.success(),
        "nomd {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A repository on `main` with one commit, and nomd initialized in it.
fn repo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    new_repo(d, "main");
    std::fs::write(d.join("a.txt"), "a").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "a"]);
    ok(d, &["init"]);
    tmp
}

/// The branches `show` says the item's changes are pending on, if any.
fn pending(d: &Path, id: &str) -> Option<String> {
    ok(d, &["show", id, "--full"])
        .lines()
        .find_map(|l| l.strip_prefix("pending on branch: "))
        .map(|l| l.split(" (").next().unwrap_or(l).to_owned())
}

/// Runs `nomd hook <event>` for Claude Code session `session`: its output.
fn hook(dir: &Path, event: &str, session: &str) -> String {
    hook_with(dir, event, session, serde_json::json!({}))
}

/// [`hook`] with more fields in the event's input.
fn hook_with(dir: &Path, event: &str, session: &str, more: serde_json::Value) -> String {
    hook_env(dir, event, session, more, &[])
}

/// [`hook_with`] with `env` given to that nomd ([`GitEnv`]).
fn hook_env(
    dir: &Path,
    event: &str,
    session: &str,
    more: serde_json::Value,
    env: GitEnv<'_>,
) -> String {
    let out = hook_run_env(dir, event, session, more, env);
    assert!(
        out.status.success(),
        "hook {event}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// [`hook_run`] with `env` given to that nomd ([`GitEnv`]).
fn hook_run_env(
    dir: &Path,
    event: &str,
    session: &str,
    more: serde_json::Value,
    env: GitEnv<'_>,
) -> Output {
    use std::process::Stdio;
    let mut input = serde_json::json!({
        "session_id": session,
        "cwd": dir.to_str().unwrap(),
        "reason": "other",
    });
    for (k, v) in more.as_object().unwrap() {
        input[k] = v.clone();
    }
    let input = input.to_string();
    let mut child = nomd_cmd()
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .env_remove("NOMD_DB")
        .env("NOMD_RELEVANCE", "off")
        .env("NOMD_SUMMARY", "off")
        .envs(env.iter().copied())
        .args(["hook", event])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(&mut child, &input);
    child.wait_with_output().unwrap()
}

/// Every access to the folder `dir` taken away while it lives, given back
/// when it goes, also when the test fails (#455): its mode on Unix (000,
/// then 755); on Windows, a deny for everyone that what is in it inherits,
/// then taken off. There the system still says a path that is not there
/// is not (bypass traverse checking), and hides only what is: `probe`, a
/// file in `dir` that cannot be read now. `None` when it can: root, on
/// Unix, reads it all the same.
struct Denied(std::path::PathBuf);

impl Denied {
    fn new(dir: &Path, probe: &Path) -> Option<Self> {
        let denied = Self(dir.to_owned());
        assert!(denied.set(false), "denying {dir:?}");
        std::fs::metadata(probe).is_err().then_some(denied)
    }

    /// Whether it took.
    fn set(&self, readable: bool) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if readable { 0o755 } else { 0o000 };
            std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(mode)).is_ok()
        }
        #[cfg(windows)]
        {
            let change: &[&str] = if readable {
                &["/remove:d", "*S-1-1-0"]
            } else {
                &["/deny", "*S-1-1-0:(OI)(CI)(F)"]
            };
            nomd_core::process::command("icacls")
                .arg(&self.0)
                .args(change)
                .output()
                .is_ok_and(|out| out.status.success())
        }
    }
}

impl Drop for Denied {
    fn drop(&mut self) {
        self.set(true);
    }
}

/// A commit on the current branch.
fn commit(d: &Path, file: &str) {
    std::fs::write(d.join(file), file).unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", file]);
}

/// Output of a git command, trimmed.
fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd().args(args).current_dir(dir).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Whether `nomd branch ls` lists `name` as active.
fn active(d: &Path, name: &str) -> bool {
    ok(d, &["branch", "ls"])
        .lines()
        .any(|l| l.split_whitespace().next() == Some(name) && l.contains("active"))
}

/// What these tests call, over stdio as Claude Code does.
impl Client {
    /// `nomd mcp` started by Claude Code in `dir` for session `session`.
    fn start(dir: &Path, session: &str) -> Self {
        let mut mcp = Self::of(
            nomd_cmd()
                .arg("mcp")
                .env("CLAUDE_CODE_SESSION_ID", session)
                .env("NOMD_KIND_JUDGE", "off")
                .env("NOMD_JUDGE", "off")
                .env("NOMD_RELEVANCE", "off")
                .env_remove("NOMD_DB")
                .current_dir(dir),
        );
        mcp.initialize();
        mcp
    }

    /// Calls `tool`, with the call's id in `_meta` when Claude Code's
    /// PreToolUse hook recorded it (`call`); the call must succeed.
    fn call(&mut self, tool: &str, args: serde_json::Value, call: Option<&str>) -> String {
        let mut params = serde_json::json!({"name": tool, "arguments": args});
        if let Some(c) = call {
            params["_meta"] = serde_json::json!({"claudecode/toolUseId": c});
        }
        let resp = self.request("tools/call", params);
        let (err, text) = answered(&resp);
        assert!(!err, "{tool}: {resp}");
        text
    }

    /// Calls `tool` from the folder `dir`, as Claude Code does: its
    /// PreToolUse hook runs there first, with the call's id.
    fn call_from(
        &mut self,
        dir: &Path,
        session: &str,
        call: &str,
        tool: &str,
        args: serde_json::Value,
    ) -> String {
        hook_with(
            dir,
            "pre-tool-use",
            session,
            serde_json::json!({"tool_name": format!("mcp__nomd__{tool}"),
                               "tool_use_id": call, "tool_input": args.clone()}),
        );
        self.call(tool, args, Some(call))
    }
}

//! `nomd hook <event>` the way Claude Code runs it: event JSON on stdin,
//! JSON on stdout, exit code as the verdict.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;
#[path = "common/fake_api.rs"]
mod fake_api;

#[path = "hooks/compaction.rs"]
mod compaction;
#[path = "hooks/failures.rs"]
mod failures;
#[path = "hooks/git_env.rs"]
mod git_env;
#[path = "hooks/given.rs"]
mod given;
#[path = "hooks/handoff.rs"]
mod handoff;
#[path = "hooks/install.rs"]
mod install;
#[path = "hooks/judges.rs"]
mod judges;
#[path = "hooks/session.rs"]
mod session;
#[path = "hooks/start.rs"]
mod start;
#[path = "hooks/upkeep.rs"]
mod upkeep;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::{
    CallersGitEnvironment, IndexWatch, NO_GIT_CONFIG, Seen, callers_git_environments,
    each_shows_where_it_says, git, make_outside, new_repo, open, reaches_no_test, stat_changed,
    to_slashes,
};
use fake_api::{Got, serve_recorded};
use nomd_core::{Kind, NewItem, session_holder};
use serde_json::{Value, json};

fn nomd(dir: &Path, db: &Path, args: &[&str], stdin: &str) -> Output {
    nomd_as(dir, db, args, stdin, None)
}

/// The nomd binary, out of the git environment of whoever runs the tests
/// ([`common::command`]). Every nomd of these tests comes from here
/// (#420, from its third review), as
/// `every_nomd_and_git_of_these_tests_is_made_out_of_the_callers_git_environment`
/// requires: a `GIT_DIR` that reached one would send its git reads to
/// another repository, and a hook given no database (`NOMD_DB`) would find
/// the one of that repository and write in it.
fn nomd_cmd() -> Command {
    let mut cmd = common::command(env!("CARGO_BIN_EXE_nomd"));
    let own = common::state_dir();
    cmd.env("NOMD_STATE_DIR", &own);
    // The user's `~/.claude/settings.json`, where the hooks are looked for
    // too (#202), is not the developer's (#419).
    cmd.env("USERPROFILE", &own).env("HOME", &own);
    cmd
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

/// A folder with a new database in it, made by `nomd init`, and its path.
fn new_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    ok(dir.path(), &db, &["init"]);
    (dir, db)
}

/// The text recorded in `injections` after row `after`, in order, and the
/// last row id.
fn recorded_since(db: &Path, after: i64) -> (String, i64) {
    let store = open(db);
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
    /// another thread, whose [`common::state_dir`] is another.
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
    let mut store = open(db);
    store.attach_session(session).unwrap().unwrap();
    store.context_epoch().unwrap()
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

    /// What the log of session `session` says of its one start.
    fn logged_start(&self, session: &str) -> String {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT c.args FROM calls c JOIN sessions s ON s.id = c.session_id
                  WHERE s.external_id = ?1 AND c.name LIKE 'SessionStart%'",
                [session],
                |r| r.get(0),
            )
            .unwrap()
    }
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

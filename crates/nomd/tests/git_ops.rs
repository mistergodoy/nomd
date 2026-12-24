//! What nomd does under each git operation (#168): the binary in a real,
//! temporary git repository, with its database where `nomd init` puts it
//! (`.git/nomd/state.db`). One test per operation.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::without_callers_git_env;
use nomd_core::process;

/// The nomd binary, out of the git environment of whoever runs the tests
/// (`without_callers_git_env`). Every nomd of these tests comes from here
/// (#420, from its fourth review): given no database (`NOMD_DB`), it finds
/// the one of the repository its git reads lead to, and a `GIT_DIR` that
/// reached it would lead them to another repository, whose database it
/// would write in.
fn nomd_cmd() -> Command {
    let mut cmd = process::command(env!("CARGO_BIN_EXE_nomd"));
    without_callers_git_env(&mut cmd);
    cmd.env("NOMD_STATE_DIR", state_dir());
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

/// A git command for a test's own use, its fixture and its checks, out of
/// the git environment of whoever runs the tests. The machine's git
/// configuration still reaches it (#340).
fn git_cmd() -> Command {
    let mut cmd = process::command("git");
    without_callers_git_env(&mut cmd);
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

fn git(dir: &Path, args: &[&str]) {
    let out = git_cmd().args(args).current_dir(dir).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository on `main` with one commit, and nomd initialized in it.
fn repo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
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

/// #181: creating a branch and switching back and forth in one place. Each
/// write takes the branch of that moment; a branch just created from the
/// base is contained in it but not merged.
#[test]
fn switching_branches_mid_session() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "On main"]); // #1
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #2
    ok(d, &["status", "1", "in_progress"]);

    // Contained in main (no commit yet), and still not merged.
    ok(d, &["verify", "--fix"]);
    let ls = ok(d, &["branch", "ls"]);
    assert!(
        ls.lines()
            .any(|l| l.contains("feat") && l.contains("active")),
        "{ls}"
    );

    git(d, &["switch", "-q", "main"]);
    ok(d, &["add", "Back on main"]); // #3
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    assert_eq!(pending(d, "2").as_deref(), Some("feat"));
    assert_eq!(pending(d, "3"), None);
    let history = ok(d, &["show", "3", "--history"]);
    assert!(history.contains("main"), "{history}");
    let history = ok(d, &["show", "2", "--history"]);
    assert!(history.contains("feat"), "{history}");

    // checkout -b does the same.
    git(d, &["checkout", "-q", "-b", "fix"]);
    ok(d, &["status", "3", "in_progress"]);
    git(d, &["checkout", "-q", "main"]);
    assert_eq!(pending(d, "3").as_deref(), Some("fix"));
    ok(d, &["verify", "--fix"]);
    let ls = ok(d, &["branch", "ls"]);
    assert!(
        ls.lines()
            .any(|l| l.contains("fix") && l.contains("active")),
        "{ls}"
    );

    // A commit on the branch, merged into main: verify says so, and
    // verify --fix (what the start of a session runs) makes its writes
    // definitive.
    git(d, &["switch", "-q", "feat"]);
    std::fs::write(d.join("b.txt"), "b").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "b"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "feat"]);
    let report = ok(d, &["verify"]);
    assert!(report.contains("feat is merged into the base"), "{report}");
    assert_eq!(
        pending(d, "2").as_deref(),
        Some("feat"),
        "verify only says it"
    );
    ok(d, &["verify", "--fix"]);
    assert_eq!(pending(d, "2"), None);
    assert_eq!(pending(d, "1"), None);
    assert_eq!(pending(d, "3").as_deref(), Some("fix"));
}

/// #182: `git branch -m` with pending writes. The old name is gone, but
/// the new branch's reflog says it was renamed: verify follows it instead
/// of asking to discard live work, and the new name starts tracking where
/// the old one did.
#[test]
fn renaming_a_branch_with_pending_writes() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #1
    std::fs::write(d.join("b.txt"), "b").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "b"]);
    git(d, &["branch", "-m", "feat", "feat2"]);

    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("feat was renamed to feat2") && !report.contains("is gone"),
        "{report}"
    );
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    let ls = ok(d, &["branch", "ls"]);
    assert!(ls.contains("renamed to feat2"), "{ls}");

    // Written under the new name, after the commit: tracking starts where
    // feat started, so a merge with no new commit still counts.
    ok(d, &["add", "On feat2"]); // #2
    assert_eq!(pending(d, "2").as_deref(), Some("feat2"));
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "feat2"]);
    ok(d, &["verify", "--fix"]);
    assert_eq!(pending(d, "1"), None);
    assert_eq!(pending(d, "2"), None);

    // -M over an existing name, then deleted unmerged: verify asks.
    git(d, &["switch", "-q", "-c", "spike"]);
    ok(d, &["status", "1", "in_progress"]);
    std::fs::write(d.join("c.txt"), "c").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "c"]);
    git(d, &["branch", "-M", "spike", "spike2"]);
    git(d, &["switch", "-q", "main"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike was renamed to spike2"), "{report}");
    git(d, &["branch", "-q", "-D", "spike2"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert!(
        ok(d, &["show", "1"]).contains("in_progress"),
        "nothing discarded"
    );
}

/// A repository on `master`, `nomd init` run in it (the base is master),
/// with `commits` commits made before the init.
fn repo_on_master(commits: usize) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    git(d, &["init", "-q", "-b", "master"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
    for n in 0..commits {
        commit(d, &format!("{n}.txt"));
    }
    assert!(ok(d, &["init"]).contains("base branch: master"));
    tmp
}

/// #269: the base renamed after the init (`git branch -M main`, the flow
/// GitHub suggests, on a machine whose git starts repositories on
/// master). Until verify sees it, main is taken for a branch: what is
/// written there is pending, and a branch merged into it and deleted is
/// not judged (no question about discarding it). `verify --fix` follows
/// the rename by main's reflog: main is the base, its writes are
/// definitive, and the merge is found. A branch named master afterwards
/// does not take the old base's writes for its own.
#[test]
fn renaming_the_base_after_init() {
    let tmp = repo_on_master(1);
    let d = tmp.path();
    ok(d, &["add", "On master"]); // #1
    git(d, &["branch", "-M", "main"]);
    ok(d, &["add", "On main"]); // #2
    assert_eq!(pending(d, "2").as_deref(), Some("main"));

    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #3
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "merge", "feat"]);
    git(d, &["branch", "-q", "-d", "feat"]);

    let report = ok(d, &["verify"]);
    assert!(
        report.contains("the base branch master was renamed to main")
            && report.contains("nomd verify --fix"),
        "{report}"
    );
    assert!(!report.contains("is gone"), "{report}");
    assert_eq!(
        pending(d, "2").as_deref(),
        Some("main"),
        "verify only says it"
    );

    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("main is the base now"), "{report}");
    assert!(report.contains("feat is merged into the base"), "{report}");
    assert_eq!(pending(d, "2"), None);
    assert_eq!(pending(d, "3"), None);
    assert!(ok(d, &["branch", "base"]).contains("base branch: main"));
    ok(d, &["add", "Later on main"]); // #4
    assert_eq!(pending(d, "4"), None);
    let report = ok(d, &["verify", "--fix"]);
    assert!(!report.contains("base branch"), "{report}");

    // A branch named master: #1, created on master when it was the base,
    // is only touched by it, not created on it.
    git(d, &["switch", "-q", "-c", "master"]);
    ok(d, &["status", "1", "in_progress"]);
    assert_eq!(pending(d, "1").as_deref(), Some("master"));
    let plan = ok(d, &["branch", "discard", "master"]);
    assert!(
        !plan.contains("discarded (created on master)") && plan.contains("#1 status"),
        "{plan}"
    );
}

/// #269: a base gone with no rename to follow (renamed before the first
/// commit, when git keeps no reflog). Verify says so, with the branch to
/// set, and judges no branch; `nomd branch base` sets it, refusing a name
/// that is no branch.
#[test]
fn a_base_gone_with_no_rename_to_follow() {
    let tmp = repo_on_master(0);
    let d = tmp.path();
    git(d, &["branch", "-m", "main"]);
    commit(d, "a.txt");
    ok(d, &["add", "On main"]); // #1
    assert_eq!(pending(d, "1").as_deref(), Some("main"));

    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("the base branch master is not in the repository")
            && report.contains("nomd branch base NAME (the only local branch is main)"),
        "{report}"
    );
    assert_eq!(pending(d, "1").as_deref(), Some("main"), "not followed");

    let typo = run(d, &["branch", "base", "mian"]);
    assert!(!typo.status.success());
    assert!(
        String::from_utf8_lossy(&typo.stderr).contains("mian is not a branch"),
        "{}",
        String::from_utf8_lossy(&typo.stderr)
    );
    let out = ok(d, &["branch", "base", "main"]);
    assert!(
        out.contains("base branch: main (was master)")
            && out.contains("written on main are definitive now"),
        "{out}"
    );
    assert_eq!(pending(d, "1"), None);
    let report = ok(d, &["verify"]);
    assert!(!report.contains("base branch"), "{report}");
    assert!(ok(d, &["branch", "base", "main"]).contains("unchanged"));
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

/// [`hook_with`], whether it succeeds or not.
fn hook_run(dir: &Path, event: &str, session: &str, more: serde_json::Value) -> Output {
    hook_run_env(dir, event, session, more, &[])
}

/// [`hook_run`] with `env` given to that nomd ([`GitEnv`]).
fn hook_run_env(
    dir: &Path,
    event: &str,
    session: &str,
    more: serde_json::Value,
    env: GitEnv<'_>,
) -> Output {
    use std::io::Write;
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
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// Holds the database at `db` whole, as long as the connection it returns
/// lives: no other connection reads it, and one that tries is busy past
/// its timeout.
fn hold_whole(db: &Path) -> rusqlite::Connection {
    let lock = rusqlite::Connection::open(db).unwrap();
    lock.execute_batch(
        "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
         UPDATE sessions SET ended_at = ended_at;",
    )
    .unwrap();
    let reader =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    reader.busy_timeout(std::time::Duration::ZERO).unwrap();
    assert!(
        reader
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .is_err(),
        "held whole"
    );
    lock
}

/// `out` is a failure with exit code `code` (1; 2 for the message's hook,
/// which blocks it) whose message names the database at `db`: the one
/// that could not be read.
fn fails_naming(out: &Output, db: &Path, code: i32) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{err}");
    // Git, on Windows, spells the folders before `nomd` with '/'.
    let slashes = |s: &str| s.replace('\\', "/");
    assert!(
        slashes(&err).contains(&slashes(&db.display().to_string())),
        "{err}"
    );
    assert!(!err.contains("nomd init"), "{err}");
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
            process::command("icacls")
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

/// #183: deleting a branch. Merged and deleted (-d), it is still known as
/// merged: by the commit of the last session that ended on it, or, with
/// no session ended there, by where HEAD was when the worktree left it.
/// Deleted unmerged (-D), verify asks, and a discard reverts the work but
/// keeps the knowledge (#14). Where HEAD left the branch before its work,
/// or what an older branch of the same name reached, does not make it
/// merged (#413).
#[test]
fn deleting_merged_and_unmerged_branches() {
    let tmp = repo();
    let d = tmp.path();

    // 1. A session ended on the branch, then merged and deleted.
    git(d, &["switch", "-q", "-c", "feat"]);
    hook(d, "session-start", "cc-1");
    ok(d, &["add", "On feat"]); // #1
    commit(d, "b.txt");
    hook(d, "session-end", "cc-1");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "feat"]);
    git(d, &["branch", "-q", "-d", "feat"]);
    // Without reflogs, only the session's commit tells.
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is merged"), "{report}");
    assert_eq!(pending(d, "1"), None);

    // 2. No session ended there (the app was closed): HEAD's reflog.
    git(d, &["switch", "-q", "-c", "quick"]);
    ok(d, &["add", "On quick"]); // #2
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "quick"]);
    git(d, &["branch", "-q", "-d", "quick"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("quick is merged"), "{report}");
    assert_eq!(pending(d, "2"), None);

    // 2b. Nothing known past its start (no commit on it): verify asks.
    git(d, &["switch", "-q", "-c", "empty"]);
    ok(d, &["add", "On empty"]); // #3
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-d", "empty"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("empty is gone"), "{report}");
    assert_eq!(pending(d, "3").as_deref(), Some("empty"));
    ok(d, &["branch", "merged", "empty"]);

    // 3. Deleted unmerged: verify asks; a discard reverts the task and
    // keeps the decision.
    git(d, &["switch", "-q", "-c", "spike"]);
    ok(d, &["add", "Try a cache"]); // #4
    ok(d, &["add", "-k", "decision", "Caches are per process"]); // #5
    ok(d, &["status", "2", "in_progress"]);
    commit(d, "d.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "spike"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert!(
        ok(d, &["show", "4"]).contains("status: open"),
        "asked, not done"
    );
    ok(d, &["branch", "discard", "spike", "--yes"]);
    assert!(ok(d, &["show", "4"]).contains("status: discarded"));
    assert!(
        ok(d, &["show", "5"]).contains("status: open"),
        "knowledge kept"
    );
    assert!(ok(d, &["show", "2"]).contains("status: open"), "reverted");

    // 4. There and back before its first commit (#413): HEAD left it on
    // the base's tip, which is no commit of its work. Deleted unmerged,
    // verify asks.
    git(d, &["switch", "-q", "-c", "back"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["switch", "-q", "back"]);
    commit(d, "e.txt");
    ok(d, &["add", "Try a queue"]); // #6
    commit(d, "f.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "back"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("back is gone"), "{report}");
    assert_eq!(pending(d, "6").as_deref(), Some("back"));

    // 5. A name used again (#413): feat, merged in 1 and seen there by a
    // session, now a new branch from the base, deleted unmerged.
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "Try feat again"]); // #7
    commit(d, "g.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is gone"), "{report}");
    assert_eq!(pending(d, "7").as_deref(), Some("feat"));
    assert_eq!(pending(d, "1"), None, "merged before");
}

/// #266: a session that began on a branch and left it for the base. Its
/// hooks go on reading HEAD there, and the base's tip is no commit of the
/// branch: deleted unmerged, the branch is asked about, not merged.
#[test]
fn a_session_that_left_its_branch_does_not_merge_it() {
    let tmp = repo();
    let d = tmp.path();

    // The branch has a commit when the session starts and writes on it:
    // tracking starts there. Dropped in the same session, the base not
    // moving: back to main, the branch deleted.
    git(d, &["switch", "-q", "-c", "feat"]);
    commit(d, "b.txt");
    hook(d, "session-start", "cc-1");
    hook(d, "prompt", "cc-1");
    ok_as(d, &["add", "Try a cache"], Some("cc-1")); // #1
    hook(d, "stop", "cc-1");
    hook(d, "prompt", "cc-1");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    hook(d, "stop", "cc-1");
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is gone"), "{report}");
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(ok(d, &["show", "1"]).contains("status: discarded"));

    // The same with a commit on the base afterwards, and the session
    // ending there.
    git(d, &["switch", "-q", "-c", "spike"]);
    commit(d, "c.txt");
    hook(d, "session-start", "cc-2");
    hook(d, "prompt", "cc-2");
    ok_as(d, &["add", "Try a queue"], Some("cc-2")); // #2
    hook(d, "stop", "cc-2");
    hook(d, "prompt", "cc-2");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "spike"]);
    commit(d, "d.txt");
    hook(d, "stop", "cc-2");
    hook(d, "session-end", "cc-2");
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert_eq!(pending(d, "2").as_deref(), Some("spike"));
}

/// Output of a git command, trimmed.
fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd().args(args).current_dir(dir).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// #184: a detached HEAD. A rebase stopped on a conflict and a bisect
/// write on the branch they come back to; a plain checkout of a commit
/// writes on `detached@<commit>`, pending until someone decides.
#[test]
fn writing_with_a_detached_head() {
    let tmp = repo();
    let d = tmp.path();
    let first = git_out(d, &["rev-parse", "HEAD"]);
    commit(d, "b.txt");
    commit(d, "c.txt");

    // A plain checkout of a commit.
    git(d, &["checkout", "-q", &first]);
    ok(d, &["add", "While detached"]); // #1
    let pseudo = format!("detached@{}", &first[..10]);
    assert_eq!(pending(d, "1").as_deref(), Some(pseudo.as_str()));
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("written with a detached HEAD") && report.contains(&pseudo),
        "{report}"
    );
    git(d, &["switch", "-q", "main"]);
    ok(d, &["branch", "merged", &pseudo]);
    assert_eq!(pending(d, "1"), None);

    // A bisect over three commits: its writes belong to main, where
    // `bisect reset` comes back.
    git(d, &["bisect", "start"]);
    git(d, &["bisect", "bad"]);
    git(d, &["bisect", "good", &first]);
    assert_eq!(git_out(d, &["branch", "--show-current"]), "");
    ok(d, &["add", "Found while bisecting"]); // #2
    assert_eq!(pending(d, "2"), None);
    git(d, &["bisect", "reset"]);

    // A rebase stopped on a conflict: its writes belong to the branch
    // being rewritten.
    git(d, &["switch", "-q", "-c", "feat"]);
    std::fs::write(d.join("a.txt"), "feat").unwrap();
    git(d, &["commit", "-qam", "feat"]);
    git(d, &["switch", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main").unwrap();
    git(d, &["commit", "-qam", "main"]);
    git(d, &["switch", "-q", "feat"]);
    let rebase = git_cmd()
        .args(["rebase", "main"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!rebase.status.success(), "the rebase stops on the conflict");
    assert_eq!(git_out(d, &["branch", "--show-current"]), "");
    ok(d, &["add", "During the rebase"]); // #3
    assert_eq!(pending(d, "3").as_deref(), Some("feat"));
    git(d, &["rebase", "--abort"]);
}

/// Whether `nomd branch ls` lists `name` as active.
fn active(d: &Path, name: &str) -> bool {
    ok(d, &["branch", "ls"])
        .lines()
        .any(|l| l.split_whitespace().next() == Some(name) && l.contains("active"))
}

/// #185: merges. Fast-forward and --no-ff of the branch into the base
/// resolve it; a merge stopped on a conflict, or aborted, changes nothing;
/// the base merged into the branch (bringing it up to date, even as a
/// fast-forward) never makes it merged.
#[test]
fn merging_in_every_way() {
    let tmp = repo();
    let d = tmp.path();

    // The base into a branch with no commit of its own: a fast-forward
    // that leaves the branch inside the base, and not merged.
    git(d, &["switch", "-q", "-c", "behind"]);
    ok(d, &["add", "On behind"]); // #1
    git(d, &["switch", "-q", "main"]);
    commit(d, "b.txt");
    git(d, &["switch", "-q", "behind"]);
    git(d, &["merge", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "behind"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("behind"));
    // The base into a branch with commits: a merge commit on the branch.
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "d.txt");
    git(d, &["switch", "-q", "behind"]);
    git(d, &["merge", "-q", "--no-edit", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "behind"));

    // Fast-forward into the base.
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "behind"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "behind"));
    assert_eq!(pending(d, "1"), None);

    // --no-ff into the base.
    git(d, &["switch", "-q", "-c", "noff"]);
    ok(d, &["add", "On noff"]); // #2
    commit(d, "e.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "noff"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "noff"));
    assert_eq!(pending(d, "2"), None);

    // A merge stopped on a conflict: HEAD stays on main, writes go there,
    // and verify resolves nothing; abort changes nothing either.
    git(d, &["switch", "-q", "-c", "clash"]);
    ok(d, &["add", "On clash"]); // #3
    std::fs::write(d.join("a.txt"), "clash").unwrap();
    git(d, &["commit", "-qam", "clash"]);
    git(d, &["switch", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main").unwrap();
    git(d, &["commit", "-qam", "main"]);
    let merge = git_cmd()
        .args(["merge", "clash"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge stops on the conflict");
    ok(d, &["add", "During the merge"]); // #4
    assert_eq!(pending(d, "4"), None);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "clash"));
    git(d, &["merge", "--abort"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "clash"));
    assert_eq!(pending(d, "3").as_deref(), Some("clash"));
}

/// #186: a squash merge (local or GitHub's) and a rebase merge leave no
/// commit of the branch in the base's history. Its work is found there by
/// content, without the network; what does not match exactly still asks.
/// The commit named is the squash, whatever the user's log configuration
/// (#342), also when the base was merged into the branch first (#347).
#[test]
fn squash_and_rebase_merges() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["config", "log.abbrevCommit", "true"]);
    git(d, &["config", "format.pretty", "format:%h %s"]);

    // Squash, the branch kept: merged by content.
    git(d, &["switch", "-q", "-c", "squashed"]);
    ok(d, &["add", "On squashed"]); // #1
    commit(d, "b.txt");
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "unrelated.txt");
    git(d, &["merge", "-q", "--squash", "squashed"]);
    git(d, &["commit", "-qm", "squashed (#1)"]);
    let squash = git_out(d, &["rev-parse", "HEAD"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains(&format!(
            "squashed's work is in the base by content (squash or rebase merge, at {})",
            &squash[..10]
        )),
        "{report}"
    );
    assert_eq!(pending(d, "1"), None);

    // Squash, then the branch deleted (GitHub's "Squash and merge" and
    // "delete branch"): the last known commit is enough.
    git(d, &["switch", "-q", "-c", "gone"]);
    ok(d, &["add", "On gone"]); // #2
    commit(d, "d.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--squash", "gone"]);
    git(d, &["commit", "-qm", "gone (#2)"]);
    git(d, &["branch", "-q", "-D", "gone"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("gone's work is in the base"), "{report}");
    assert_eq!(pending(d, "2"), None);

    // A rebase merge: each commit again on the base, with new hashes.
    git(d, &["switch", "-q", "-c", "rebased"]);
    ok(d, &["add", "On rebased"]); // #3
    commit(d, "e.txt");
    commit(d, "f.txt");
    let tip = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "main"]);
    commit(d, "g.txt");
    git(d, &["cherry-pick", "main..rebased"]);
    assert!(!git_out(d, &["branch", "--contains", &tip]).contains("main"));
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("rebased's work is in the base"), "{report}");
    assert_eq!(pending(d, "3"), None);

    // A squash whose content differs (a conflict resolved otherwise): no
    // proof, so the deleted branch is a question.
    git(d, &["switch", "-q", "-c", "differs"]);
    ok(d, &["add", "On differs"]); // #4
    commit(d, "h.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--squash", "differs"]);
    std::fs::write(d.join("h.txt"), "changed while merging").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "differs, edited"]);
    git(d, &["branch", "-q", "-D", "differs"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("differs is gone"), "{report}");
    assert_eq!(pending(d, "4").as_deref(), Some("differs"));

    // The base merged into the branch before the squash (GitHub's "Update
    // branch", #347), and the base on ahead of it: the squash holds only
    // the branch's changes, the diff since its start also the base's.
    git(d, &["switch", "-q", "-c", "updated"]);
    ok(d, &["add", "On updated"]); // #5
    commit(d, "i.txt");
    commit(d, "j.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "k.txt");
    git(d, &["switch", "-q", "updated"]);
    git(d, &["merge", "-q", "--no-edit", "main"]);
    git(d, &["switch", "-q", "main"]);
    commit(d, "l.txt");
    git(d, &["merge", "-q", "--squash", "updated"]);
    git(d, &["commit", "-qm", "updated (#5)"]);
    let squash = git_out(d, &["rev-parse", "HEAD"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains(&format!(
            "updated's work is in the base by content (squash or rebase merge, at {})",
            &squash[..10]
        )),
        "{report}"
    );
    assert_eq!(pending(d, "5"), None);

    // The same, the branch deleted after the squash: no question.
    git(d, &["switch", "-q", "-c", "refreshed"]);
    ok(d, &["add", "On refreshed"]); // #6
    commit(d, "m.txt");
    commit(d, "n.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "o.txt");
    git(d, &["switch", "-q", "refreshed"]);
    git(d, &["merge", "-q", "--no-edit", "main"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--squash", "refreshed"]);
    git(d, &["commit", "-qm", "refreshed (#6)"]);
    git(d, &["branch", "-q", "-D", "refreshed"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("refreshed's work is in the base"),
        "{report}"
    );
    assert_eq!(pending(d, "6"), None);
}

/// Runs git with `GIT_SEQUENCE_EDITOR` set to a sed script over the todo
/// list of an interactive rebase.
fn git_interactive(dir: &Path, sed: &str, args: &[&str]) {
    let out = git_cmd()
        .args(args)
        .env("GIT_SEQUENCE_EDITOR", format!("sed -i -e '{sed}'"))
        .env("GIT_EDITOR", "true")
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #187: rebases rewrite the branch's commits; the start of tracking and
/// the sessions' commits are no longer in it. A merge after a simple
/// rebase, an interactive one (squash, fixup, reword, drop) or --onto is
/// still recognized; one that drops every commit does not make it
/// merged; an aborted one changes nothing.
#[test]
fn rebasing_a_branch() {
    let tmp = repo();
    let d = tmp.path();

    // Simple rebase, then a fast-forward merge.
    git(d, &["switch", "-q", "-c", "simple"]);
    ok(d, &["add", "On simple"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "c.txt");
    git(d, &["switch", "-q", "simple"]);
    git(d, &["rebase", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "simple"), "rebased, not merged");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "simple"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "simple"));
    assert_eq!(pending(d, "1"), None);

    // Interactive: squash, fixup, reword, drop, then merged.
    git(d, &["switch", "-q", "-c", "inter"]);
    ok(d, &["add", "On inter"]); // #2
    for f in ["d.txt", "e.txt", "f.txt", "g.txt", "h.txt"] {
        commit(d, f);
    }
    git_interactive(
        d,
        "2s/^pick/squash/;3s/^pick/fixup/;4s/^pick/reword/;5s/^pick/drop/",
        &["rebase", "-q", "-i", "main"],
    );
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "inter"));
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "inter"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "inter"));
    assert_eq!(pending(d, "2"), None);

    // --onto: the branch's own commits moved from one base to another.
    git(d, &["switch", "-q", "-c", "topic"]);
    commit(d, "i.txt");
    git(d, &["switch", "-q", "-c", "onto"]);
    ok(d, &["add", "On onto"]); // #3
    commit(d, "j.txt");
    git(d, &["rebase", "-q", "--onto", "main", "topic", "onto"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "onto"));
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "onto"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "onto"));
    assert_eq!(pending(d, "3"), None);

    // The last session ended before the rebase: its commit is no longer
    // in the branch. Rebased, merged, deleted, with no reflog left: the
    // old commit's patches are in the base (#186).
    git(d, &["switch", "-q", "-c", "old"]);
    hook(d, "session-start", "cc-old");
    ok(d, &["add", "On old"]); // #4
    commit(d, "k.txt");
    hook(d, "session-end", "cc-old");
    git(d, &["switch", "-q", "main"]);
    commit(d, "l.txt");
    git(d, &["switch", "-q", "old"]);
    git(d, &["rebase", "-q", "main"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--ff-only", "old"]);
    git(d, &["branch", "-q", "-d", "old"]);
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("old's work is in the base"), "{report}");
    assert_eq!(pending(d, "4"), None);

    // A rebase that drops every commit of the branch leaves it inside
    // the base, past its start: not merged.
    git(d, &["switch", "-q", "-c", "dropped"]);
    ok(d, &["add", "On dropped"]); // #5
    commit(d, "m.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "n.txt");
    git(d, &["switch", "-q", "dropped"]);
    git_interactive(d, "1s/^pick/drop/", &["rebase", "-q", "-i", "main"]);
    git(d, &["switch", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "dropped"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "5").as_deref(), Some("dropped"));

    // Aborted: nothing changes.
    git(d, &["switch", "-q", "-c", "aborted"]);
    ok(d, &["add", "On aborted"]); // #6
    std::fs::write(d.join("a.txt"), "aborted").unwrap();
    git(d, &["commit", "-qam", "aborted"]);
    git(d, &["switch", "-q", "main"]);
    std::fs::write(d.join("a.txt"), "main again").unwrap();
    git(d, &["commit", "-qam", "main again"]);
    git(d, &["switch", "-q", "aborted"]);
    let rebase = git_cmd()
        .args(["rebase", "main"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!rebase.status.success());
    git(d, &["rebase", "--abort"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "aborted"));
    assert_eq!(pending(d, "6").as_deref(), Some("aborted"));
}

/// #188: commits copied as patches. Cherry-picking only part of a branch
/// leaves it pending; all of it, by `git am` or by `git apply` and one
/// commit, is its work in the base by content (#186). A branch whose only
/// commit was cherry-picked into it from elsewhere has no work of its own
/// in the base. A merge reverted later (`git revert -m 1`) stays merged:
/// nomd does not take back what was recorded (decision in #188).
#[test]
fn cherry_picks_patches_and_reverted_merges() {
    let tmp = repo();
    let d = tmp.path();
    let patches = tempfile::tempdir().unwrap();

    // Part of the branch cherry-picked into the base: still pending.
    git(d, &["switch", "-q", "-c", "part"]);
    ok(d, &["add", "On part"]); // #1
    commit(d, "b.txt");
    let first = git_out(d, &["rev-parse", "HEAD"]);
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["cherry-pick", &first]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "part"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("part"));

    // The whole branch by `git am`: merged by content.
    git(d, &["switch", "-q", "-c", "mailed"]);
    ok(d, &["add", "On mailed"]); // #2
    commit(d, "d.txt");
    commit(d, "e.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "unrelated.txt");
    let out = patches.path().join("mailed");
    git(
        d,
        &[
            "format-patch",
            "-q",
            "-o",
            out.to_str().unwrap(),
            "main..mailed",
        ],
    );
    let mut files: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path().to_str().unwrap().to_owned())
        .collect();
    files.sort();
    let mut am = vec!["am", "-q"];
    am.extend(files.iter().map(String::as_str));
    git(d, &am);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("mailed's work is in the base"), "{report}");
    assert_eq!(pending(d, "2"), None);

    // The whole branch by `git apply` and one commit: a squash by content.
    git(d, &["switch", "-q", "-c", "applied"]);
    ok(d, &["add", "On applied"]); // #3
    commit(d, "f.txt");
    commit(d, "g.txt");
    git(d, &["switch", "-q", "main"]);
    let diff = patches.path().join("applied.diff");
    let out = git_cmd()
        .args(["diff", "--binary", "main...applied"])
        .current_dir(d)
        .output()
        .unwrap();
    std::fs::write(&diff, out.stdout).unwrap();
    git(d, &["apply", diff.to_str().unwrap()]);
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "applied by hand"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("applied's work is in the base"), "{report}");
    assert_eq!(pending(d, "3"), None);

    // A fix from the base cherry-picked into a branch with nothing else:
    // the copy is in the base, but none of the branch's work is.
    git(d, &["switch", "-q", "-c", "port"]);
    ok(d, &["add", "On port"]); // #4
    git(d, &["switch", "-q", "main"]);
    commit(d, "h0.txt");
    commit(d, "h.txt");
    let fix = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "port"]);
    git(d, &["cherry-pick", &fix]);
    git(d, &["switch", "-q", "main"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(active(d, "port"), "{report}");
    assert_eq!(pending(d, "4").as_deref(), Some("port"));
    // With work of its own as well, merged as usual.
    git(d, &["switch", "-q", "port"]);
    commit(d, "i.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "port"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "port"));
    assert_eq!(pending(d, "4"), None);

    // A merge reverted before verify saw it: merged, and what the branch
    // recorded (a task done) stays as it was.
    git(d, &["switch", "-q", "-c", "undone"]);
    ok(d, &["add", "On undone"]); // #5
    ok(d, &["start", "5"]);
    ok(
        d,
        &[
            "status",
            "5",
            "done",
            "--summary",
            "done on undone",
            "--no-notes",
            "a test",
        ],
    );
    commit(d, "j.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "undone"]);
    git(d, &["revert", "--no-edit", "-m", "1", "HEAD"]);
    assert!(!d.join("j.txt").exists(), "the code is gone");
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "undone"));
    assert_eq!(pending(d, "5"), None);
    assert!(ok(d, &["show", "5"]).contains("status: done"));
}

/// #219: a branch already merged that goes on being used. A session that
/// only ends there leaves it merged; a new write makes it active again,
/// pending from that write on, and a discard then reverts only that: what
/// it wrote before the merge stays as the merge left it.
#[test]
fn writing_on_a_branch_after_it_was_merged() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "Before the merge"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "feat"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "feat"));
    assert_eq!(pending(d, "1"), None);

    // A session that starts and ends on it writes no work: still merged.
    git(d, &["switch", "-q", "feat"]);
    hook(d, "session-start", "cc-1");
    hook(d, "session-end", "cc-1");
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));

    // New work on it: active again, and only that is pending.
    ok(d, &["add", "After the merge"]); // #2
    assert!(active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "2").as_deref(), Some("feat"));
    assert_eq!(pending(d, "1"), None, "merged before: definitive");
    let report = ok(d, &["verify", "--fix"]);
    assert!(!report.contains("after it was resolved"), "{report}");
    assert!(active(d, "feat"), "nothing new of it is in the base");

    // Abandoned: the discard reverts what came after the merge only.
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "feat"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("feat is gone"), "{report}");
    ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(ok(d, &["show", "2"]).contains("status: discarded"));
    assert!(ok(d, &["show", "1"]).contains("status: open"));
}

/// #338: a session takes a task on a branch, the branch is merged and the
/// start of another session marks it so, and the first one ends still on
/// it, holding the task. Its claim goes, and the branch stays merged: not
/// pending again from HEAD, nor asked about once deleted.
#[test]
fn a_session_ending_with_a_claim_on_a_merged_branch() {
    let tmp = repo();
    let d = tmp.path();
    git(d, &["switch", "-q", "-c", "feat"]);
    hook(d, "session-start", "cc-1");
    ok_as(d, &["add", "On feat"], Some("cc-1")); // #1
    ok_as(d, &["start", "1"], Some("cc-1"));
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "feat"]);
    hook(d, "session-start", "cc-2");
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));

    git(d, &["switch", "-q", "feat"]);
    hook(d, "session-end", "cc-1");
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    let show = ok(d, &["show", "1", "--full"]);
    assert!(!show.contains("claimed by"), "{show}");
    assert_eq!(pending(d, "1"), None);

    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-d", "feat"]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(!report.contains("feat"), "{report}");
}

/// #189: resets and restore. A branch reset to the base (past where it
/// started) is inside the base with nothing of it merged: still pending. A
/// base reset to before a merge already resolved leaves the branch merged
/// (as a reverted merge does, #217). The draft handoff follows what `git
/// status` shows at each hook: a restored file leaves it, a `reset --soft`
/// brings the commit's files back as changes and the commits go.
#[test]
fn resetting_and_restoring() {
    let tmp = repo();
    let d = tmp.path();

    // The branch reset --hard to the base, which moved on meanwhile.
    git(d, &["switch", "-q", "-c", "redo"]);
    ok(d, &["add", "On redo"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "c.txt");
    git(d, &["switch", "-q", "redo"]);
    git(d, &["reset", "-q", "--hard", "main"]);
    git(d, &["switch", "-q", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "redo"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("redo"));

    // The base reset to before a merge already resolved: still merged.
    git(d, &["switch", "-q", "-c", "kept"]);
    ok(d, &["add", "On kept"]); // #2
    commit(d, "d.txt");
    git(d, &["switch", "-q", "main"]);
    let before = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "kept"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "kept"));
    git(d, &["reset", "-q", "--hard", &before]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "kept"));
    assert_eq!(pending(d, "2"), None);

    // The draft: files changed, then restored; a commit undone by
    // reset --soft.
    // Each in a turn of the session's: what moves between its turns is
    // someone else's (#262).
    hook(d, "session-start", "cc-r");
    hook(d, "prompt", "cc-r");
    std::fs::write(d.join("a.txt"), "changed").unwrap();
    std::fs::write(d.join("scratch.txt"), "x").unwrap();
    hook(d, "stop", "cc-r");
    hook(d, "prompt", "cc-r");
    git(d, &["restore", "a.txt"]);
    std::fs::remove_file(d.join("scratch.txt")).unwrap();
    commit(d, "e.txt");
    hook(d, "stop", "cc-r");
    hook(d, "prompt", "cc-r");
    git(d, &["reset", "-q", "--soft", "HEAD~1"]);
    hook(d, "session-end", "cc-r");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("e.txt"), "{handoff}");
    assert!(
        !handoff.contains("a.txt") && !handoff.contains("scratch.txt"),
        "{handoff}"
    );
    assert!(!handoff.contains("commits:"), "{handoff}");
}

/// #190: `git commit --amend` after the handoff rewrites the commit it
/// names: the Stop hook does not ask for the handoff again for that (a new
/// commit still makes it ask). Commits gone with `git gc` do not break
/// verify.
#[test]
fn amending_the_commit_of_the_handoff() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    commit(d, "b.txt");
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");
    assert!(asks(d), "committed, no handoff yet");
    ok_as(
        d,
        &["handoff", "--summary", "committed b", "--next", "c"],
        Some("cc-a"),
    );
    assert!(!asks(d), "the handoff names the commit");

    git(d, &["commit", "-q", "--amend", "-m", "b, reworded"]);
    assert!(!asks(d), "amended: the same commit, rewritten");
    git(d, &["commit", "-q", "--amend", "--no-edit"]);
    assert!(!asks(d), "amended twice");

    commit(d, "c.txt");
    assert!(asks(d), "a new commit");
    ok_as(
        d,
        &["handoff", "--summary", "committed b and c", "--next", "d"],
        Some("cc-a"),
    );
    hook(d, "session-end", "cc-a");

    // The commits the session saw before the amends are gone after gc.
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    git(d, &["gc", "-q", "--prune=now"]);
    ok(d, &["verify"]);
}

/// #222: two sessions in one folder. A commit made while a session is idle
/// (between its turns) is someone else's: its Stop does not ask for the
/// handoff again for it. A commit during its own turn still makes it ask.
#[test]
fn a_commit_made_while_the_session_is_idle_is_not_its_own() {
    let tmp = repo();
    let d = tmp.path();
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    commit(d, "a2.txt");
    assert!(asks(d), "committed, no handoff yet");
    ok_as(
        d,
        &["handoff", "--summary", "committed a2", "--next", "go on"],
        Some("cc-a"),
    );
    assert!(!asks(d));

    // Another session (or the person) commits between this one's turns.
    commit(d, "b.txt");
    hook(d, "prompt", "cc-a");
    assert!(!asks(d), "not this session's commit");

    // Its own commit, in a turn.
    hook(d, "prompt", "cc-a");
    commit(d, "c.txt");
    assert!(asks(d), "committed during its turn");

    // A session that has not committed yet: an idle-time commit is not
    // its own either.
    hook(d, "session-start", "cc-b");
    let asks_b = |d: &Path| hook(d, "stop", "cc-b").contains("record_session");
    hook(d, "prompt", "cc-b");
    assert!(!asks_b(d), "nothing done");
    commit(d, "e.txt");
    hook(d, "prompt", "cc-b");
    assert!(!asks_b(d), "the commit came while it was idle");
}

/// #262: what moves while the session is closed or idle is someone else's,
/// whichever hook sees it first: a resume, a `/compact`, the end, not only
/// the next message. Neither the Stop hook nor the automatic handoff counts
/// it; the files the session itself left changed still count.
#[test]
fn what_moves_while_the_session_is_closed_is_not_its_own() {
    use serde_json::json;
    let tmp = repo();
    let d = tmp.path();
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");

    // Day 1: a question answered, and the end, with no handoff.
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    assert!(!asks(d));
    hook(d, "session-end", "cc-a");
    // Someone else commits, and leaves a file changed.
    commit(d, "b.txt");
    std::fs::write(d.join("theirs.txt"), "x").unwrap();

    // Day 2: resumed (`claude --continue`), one more question.
    hook_with(d, "session-start", "cc-a", json!({"source": "resume"}));
    hook(d, "prompt", "cc-a");
    assert!(!asks(d), "resumed: the commit is not its own");

    // Between its turns someone commits, and the person runs /compact.
    commit(d, "c.txt");
    hook_with(d, "pre-compact", "cc-a", json!({"trigger": "manual"}));
    hook_with(d, "session-start", "cc-a", json!({"source": "compact"}));
    hook(d, "prompt", "cc-a");
    assert!(!asks(d), "compacted: the commit is not its own");

    // Someone commits once more, and the session ends with no message.
    commit(d, "d.txt");
    hook(d, "session-end", "cc-a");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("(no pending handoff)"), "{handoff}");

    // A session that leaves a file changed, then idles while someone else
    // changes another: its draft names its own only.
    hook(d, "session-start", "cc-b");
    hook(d, "prompt", "cc-b");
    std::fs::write(d.join("mine.txt"), "x").unwrap();
    hook(d, "stop", "cc-b");
    std::fs::write(d.join("later.txt"), "x").unwrap();
    hook(d, "prompt", "cc-b");
    hook(d, "stop", "cc-b");
    hook(d, "session-end", "cc-b");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("mine.txt"), "{handoff}");
    assert!(
        !handoff.contains("later.txt") && !handoff.contains("theirs.txt"),
        "{handoff}"
    );
    assert!(!handoff.contains("commits:"), "{handoff}");
}

/// #263: a turn that ends without the Stop hook (the person pressed Esc)
/// stays open: the commit made in it is the session's at the next message,
/// whose Stop asks for the handoff, and at the end, whose automatic
/// handoff names it. A message that comes in the middle of a turn (a
/// background task's notification) leaves it the session's too.
#[test]
fn a_commit_in_an_interrupted_turn_is_the_sessions() {
    let tmp = repo();
    let d = tmp.path();
    let asks = |d: &Path| hook(d, "stop", "cc-a").contains("record_session");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    commit(d, "b.txt");
    // Esc: no Stop. Then the next message.
    hook(d, "prompt", "cc-a");
    assert!(asks(d), "its commit, in the interrupted turn");
    ok_as(
        d,
        &["handoff", "--summary", "committed b", "--next", "go on"],
        Some("cc-a"),
    );
    assert!(!asks(d));

    // A notification in the middle of a turn, after its commit.
    hook(d, "prompt", "cc-a");
    commit(d, "c.txt");
    hook_with(
        d,
        "prompt",
        "cc-a",
        serde_json::json!({"prompt": "<task-notification> done"}),
    );
    assert!(asks(d), "its commit, before the notification");

    // A session that only commits, in a turn interrupted, then one more
    // message and the end: its automatic handoff names the commit.
    hook(d, "session-start", "cc-b");
    hook(d, "prompt", "cc-b");
    commit(d, "e.txt");
    hook(d, "prompt", "cc-b");
    hook(d, "session-end", "cc-b");
    let handoff = ok(d, &["handoff"]);
    assert!(handoff.contains("commits:"), "{handoff}");
}

/// #261: a session that goes to another worktree of the repository (`cd`,
/// EnterWorktree) and commits there. Its hooks read HEAD there, and a
/// handoff recorded from the folder the session started in (the MCP
/// server's, played by the CLI run in the root) names that worktree's
/// HEAD: the Stop hook asks once for the commit, not at the end of every
/// turn. A new commit there still makes it ask.
#[test]
fn a_session_in_another_worktree_is_asked_once() {
    let tmp = repo();
    let d = tmp.path();
    let wt = d.join(".claude").join("worktrees").join("feat");
    git(
        d,
        &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
    );
    commit(&wt, "f0.txt");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let asks = || hook(&wt, "stop", "cc-a").contains("record_session");

    // Into the worktree, a commit there.
    commit(&wt, "f1.txt");
    assert!(asks(), "committed in the worktree");
    ok_as(
        d,
        &["handoff", "--summary", "committed f1", "--next", "go on"],
        Some("cc-a"),
    );
    for turn in 1..=3 {
        hook(&wt, "prompt", "cc-a");
        assert!(!asks(), "turn {turn}: nothing since the handoff");
    }

    hook(&wt, "prompt", "cc-a");
    commit(&wt, "f2.txt");
    assert!(asks(), "a new commit in the worktree");
    // Recorded from the worktree itself (the CLI in the agent's shell).
    ok_as(
        &wt,
        &["handoff", "--summary", "committed f2", "--next", "go on"],
        Some("cc-a"),
    );
    hook(&wt, "prompt", "cc-a");
    assert!(!asks());

    // Back in the root between turns: HEAD differs there, the session did
    // not commit.
    hook(d, "prompt", "cc-a");
    assert!(!hook(d, "stop", "cc-a").contains("record_session"));
}

/// `nomd mcp` started by Claude Code in `dir` for session `session`,
/// talked to over stdio the way Claude Code does.
struct Mcp {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
    next_id: i64,
}

impl Mcp {
    fn start(dir: &Path, session: &str) -> Self {
        use std::process::Stdio;
        let mut child = nomd_cmd()
            .arg("mcp")
            .env("CLAUDE_CODE_SESSION_ID", session)
            .env("NOMD_KIND_JUDGE", "off")
            .env("NOMD_JUDGE", "off")
            .env("NOMD_RELEVANCE", "off")
            .env_remove("NOMD_DB")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut mcp = Self {
            stdin: child.stdin.take().unwrap(),
            stdout: std::io::BufReader::new(child.stdout.take().unwrap()),
            child,
            next_id: 1,
        };
        mcp.request(
            "initialize",
            serde_json::json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "nomd-test", "version": "0"}
            }),
        );
        mcp.send(serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        mcp
    }

    fn send(&mut self, msg: serde_json::Value) {
        use std::io::Write;
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        use std::io::BufRead;
        let id = self.next_id;
        self.next_id += 1;
        self.send(
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        );
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "server closed"
            );
            let msg: serde_json::Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == serde_json::json!(id) {
                return msg;
            }
        }
    }

    /// Calls `tool`, with the call's id in `_meta` when Claude Code's
    /// PreToolUse hook recorded it (`call`); the call must succeed.
    fn call(&mut self, tool: &str, args: serde_json::Value, call: Option<&str>) -> String {
        let mut params = serde_json::json!({"name": tool, "arguments": args});
        if let Some(c) = call {
            params["_meta"] = serde_json::json!({"claudecode/toolUseId": c});
        }
        let resp = self.request("tools/call", params);
        let result = &resp["result"];
        assert!(
            result.is_object() && !result["isError"].as_bool().unwrap_or(false),
            "{tool}: {resp}"
        );
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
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

    fn close(mut self) {
        drop(self.stdin);
        let status = self.child.wait().unwrap();
        assert!(status.success(), "nomd mcp exited with {status}");
    }
}

/// The id `create_item` answered with (`created #N ...`).
fn created(text: &str) -> String {
    text.split('#')
        .nth(1)
        .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
        .unwrap_or_else(|| panic!("no id in: {text}"))
        .to_owned()
}

/// #454: the MCP server stays in the folder Claude Code started it in
/// (the root, on main), while the session goes into another worktree.
/// What a call writes from there takes that worktree's branch, as the CLI
/// in the agent's shell does: it shows pending on it, and the branch's
/// discard reverts it. `todo` goes by that worktree's focus. Without the
/// hook's record of the call, the worktree the session's hooks last read
/// HEAD in.
#[test]
fn mcp_writes_take_the_branch_of_the_worktree_the_call_comes_from() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let mut mcp = Mcp::start(d, "cc-a");
    let wt = d.join(".claude").join("worktrees").join("feat");
    git(
        d,
        &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
    );

    // Into the worktree in the same turn (EnterWorktree): no hook read
    // HEAD there yet.
    let there = created(&mcp.call_from(
        &wt,
        "cc-a",
        "tu-1",
        "create_item",
        serde_json::json!({"title": "Retry the upload from the worktree"}),
    ));
    assert_eq!(pending(d, &there).as_deref(), Some("feat"));
    // Back at the root: the base's, definitive.
    let root = created(&mcp.call_from(
        d,
        "cc-a",
        "tu-2",
        "create_item",
        serde_json::json!({"title": "Retry the download from the root"}),
    ));
    assert_eq!(pending(d, &root), None);

    // Each worktree's focus.
    assert_eq!(ok(&wt, &["focus", "imported"]), "focus: imported\n");
    let todo = mcp.call_from(&wt, "cc-a", "tu-3", "todo", serde_json::json!({}));
    assert!(todo.contains("focus: imported"), "{todo}");
    let todo = mcp.call_from(d, "cc-a", "tu-4", "todo", serde_json::json!({}));
    assert!(!todo.contains("focus:"), "{todo}");

    // No record of the call (the PreToolUse hook not installed): where
    // the session's hooks last read HEAD.
    hook(&wt, "prompt", "cc-a");
    let guessed = created(&mcp.call(
        "create_item",
        serde_json::json!({"title": "Retry the sync without the hook"}),
        None,
    ));
    assert_eq!(pending(d, &guessed).as_deref(), Some("feat"));
    mcp.close();

    // The branch's discard reverts what was written from its worktree.
    ok(d, &["branch", "discard", "feat", "--yes"]);
    let status = |id: &str| {
        ok(d, &["show", id, "--full"])
            .lines()
            .find_map(|l| l.strip_prefix("kind: task   status: ").map(str::to_owned))
            .unwrap_or_default()
    };
    assert!(
        status(&there).starts_with("discarded"),
        "{}",
        status(&there)
    );
    assert!(status(&root).starts_with("open"), "{}", status(&root));
}

/// #708: a command trigger adds the hook on shell commands to the settings
/// of the worktree the call comes from, not of the one the MCP server
/// started in; and to none when the rule goes into another database
/// (`--db`), which no hook opens.
#[test]
fn a_command_trigger_adds_the_hook_where_the_call_comes_from() {
    let tmp = repo();
    let d = tmp.path();
    let settings = |root: &Path| root.join(".claude").join("settings.local.json");
    let start = serde_json::json!({"hooks": {"SessionStart": [{"hooks": [
        {"type": "command", "command": "nomd", "args": ["hook", "session-start"]}]}]}})
    .to_string();
    let wt = d.join(".claude").join("worktrees").join("feat");
    git(
        d,
        &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
    );
    for root in [d, wt.as_path()] {
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(settings(root), &start).unwrap();
    }

    let other = tempfile::tempdir().unwrap();
    let db = other.path().join("other.db");
    let db = db.to_str().unwrap();
    ok(d, &["--db", db, "init"]);
    let rule = [
        "--db",
        db,
        "rule",
        "add",
        "By hand",
        "--when-cmd",
        "git tag*",
    ];
    let said = ok(d, &rule);
    assert!(
        said.contains("will not fire") && said.contains("no hook was added"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(settings(d)).unwrap(), start);

    hook(d, "session-start", "cc-a");
    let mut mcp = Mcp::start(d, "cc-a");
    let said = mcp.call_from(
        &wt,
        "cc-a",
        "tu-1",
        "create_rule",
        serde_json::json!({"text": "Tag by hand", "when_command": ["git tag*"]}),
    );
    mcp.close();
    assert!(said.contains("nomd added it: Claude Code"), "{said}");
    assert_eq!(std::fs::read_to_string(settings(d)).unwrap(), start);
    let there = std::fs::read_to_string(settings(&wt)).unwrap();
    assert!(there.contains("PowerShell"), "{there}");

    // Named by NOMD_DB (#796), which the harness may have too: added, with
    // a note that names the database the hooks open without it. The
    // project's own, named so, needs none.
    let by_env = |db: &Path| {
        let rule = ["rule", "add", "Push by hand", "--when-cmd", "git push*"];
        ok_env(d, &rule, None, &[("NOMD_DB", db)])
    };
    let said = by_env(Path::new(db));
    assert!(
        said.contains("nomd added it: Claude Code") && said.contains("which NOMD_DB names"),
        "{said}"
    );
    let own = d.join(".git").join("nomd").join("state.db");
    assert!(own.is_file());
    let said = by_env(&own);
    assert!(!said.contains("which NOMD_DB names"), "{said}");
}

/// #261: a session that goes into a repository nested in its project (a
/// clone in vendor/, with no database of its own) keeps its database: no
/// warning at every message, the project's commits make its Stop ask,
/// its nomd calls are recorded and its end ends it. Git is read in the
/// project, whose HEAD its handoff names. A session that starts inside
/// the nested repository has none (#196); once that one has a database,
/// a session that starts there uses it, and the project's session still
/// does not.
#[test]
fn a_session_inside_a_nested_repository_keeps_its_database() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    // Not the project's: its commits leave it out.
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    git(&lib, &["config", "user.name", "t"]);
    git(&lib, &["config", "user.email", "t@example.invalid"]);
    commit(&lib, "l.txt");
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");

    // cd vendor/lib
    let out = hook(&lib, "prompt", "cc-a");
    assert!(!out.contains("nomd init"), "{out}");
    let asks = || hook(&lib, "stop", "cc-a").contains("record_session");
    assert!(!asks(), "nothing done");
    commit(d, "p.txt");
    assert!(asks(), "a commit of the project");
    ok_as(
        d,
        &["handoff", "--summary", "committed p", "--next", "go on"],
        Some("cc-a"),
    );
    for turn in 1..=3 {
        hook(&lib, "prompt", "cc-a");
        assert!(!asks(), "turn {turn}: nothing since the handoff");
    }

    // Its calls to nomd's tools are recorded in its database.
    hook_with(
        &lib,
        "pre-tool-use",
        "cc-a",
        serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1",
                           "tool_input": {"id": 1}}),
    );
    let db = d.join(".git").join("nomd").join("state.db");
    let query = |db: &Path, sql: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        query(
            &db,
            "SELECT count(*) FROM tool_calls WHERE tool_use_id = 'tu-1'"
        ),
        1
    );
    // Made from the project's worktree (#454): what it writes takes the
    // project's branch, not the nested repository's.
    let call_dir: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT dir FROM tool_calls WHERE tool_use_id = 'tu-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(Path::new(&call_dir), d);

    // A session that starts inside the nested repository: no database.
    let out = hook(&lib, "session-start", "cc-in");
    assert!(out.contains("no nomd database yet"), "{out}");
    // With one of its own, a session that starts there uses it; the
    // project's session stays in the project's.
    ok(&lib, &["init"]);
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    hook(&lib, "session-start", "cc-in");
    hook(&lib, "prompt", "cc-a");
    let in_lib = "SELECT count(*) FROM sessions WHERE external_id = 'cc-in'";
    assert_eq!(query(&lib_db, in_lib), 1);
    assert_eq!(query(&db, in_lib), 0);
    let a = "SELECT count(*) FROM sessions WHERE external_id = 'cc-a'";
    assert_eq!(query(&lib_db, a), 0);

    // Its end, still in the nested repository, ends it.
    hook(&lib, "session-end", "cc-a");
    assert_eq!(
        query(
            &db,
            "SELECT count(*) FROM sessions WHERE external_id = 'cc-a' AND ended_at IS NOT NULL"
        ),
        1
    );
}

/// #449: the start after a compaction marks it in every database it may
/// work in before it opens any. Here a session of the project that went
/// into a repository nested in it (a clone in vendor/) is compacted while
/// another process holds the project's database whole, past the busy
/// timeout, so that its start cannot even ask it whether it knows the
/// session: it fails, naming it, rather than finding no database or
/// working in the nested one's own (#455). The project's database has the
/// mark all the same, and the session's next hook there opens its
/// window, once. A session that starts there meanwhile is new: it works
/// in the nested one's database without asking the project's.
#[test]
fn a_compaction_is_marked_in_every_database_before_any_is_read() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    let db = d.join(".git").join("nomd").join("state.db");
    let epoch = || -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT context_epoch FROM sessions WHERE external_id = 'cc-a'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let marks = || -> usize {
        let dir = db.parent().unwrap().join("compactions").join("state.db");
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    };
    let compact = serde_json::json!({"source": "compact"});
    hook(d, "session-start", "cc-a");

    // vendor/lib has no database: the start fails on the project's.
    let lock = hold_whole(&db);
    let out = hook_run(&lib, "session-start", "cc-a", compact.clone());
    drop(lock);
    fails_naming(&out, &db, 1);
    assert_eq!((epoch(), marks()), (0, 1));
    hook(&lib, "prompt", "cc-a");
    assert_eq!((epoch(), marks()), (1, 0));

    // With a database of its own, the start does not work in that one.
    ok(&lib, &["init"]);
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    let knows = |session: &str| -> bool {
        rusqlite::Connection::open(&lib_db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sessions WHERE external_id = ?1",
                [session],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            > 0
    };
    let lock = hold_whole(&db);
    let out = hook_run(&lib, "session-start", "cc-a", compact);
    fails_naming(&out, &db, 1);
    assert!(!knows("cc-a"));
    // A new session, and its next message: the nested one's, the
    // project's never read.
    let startup = serde_json::json!({"source": "startup"});
    hook_with(&lib, "session-start", "cc-new", startup);
    hook(&lib, "prompt", "cc-new");
    assert!(knows("cc-new"));
    drop(lock);
    assert_eq!((epoch(), marks()), (1, 1), "the project's waits");
    hook(d, "prompt", "cc-a");
    assert_eq!((epoch(), marks()), (2, 0));
}

/// #449: a session that started in a repository nested in the project,
/// with a database of its own (a clone in vendor/lib), went up to the
/// project (`cd ../..`) and was compacted there. From there its start
/// finds the project's database and those above, not the nested one's,
/// where the MCP server Claude Code started for it goes on working, and
/// its hooks if it goes back. The nested one's database was noted for the
/// session when its processes opened it, so the start marks it too: the
/// server's next call, which its PreToolUse hook recorded in the project's
/// database and not in the server's, opens the window there, and `todo`
/// brings the brief again instead of saying the conversation has it.
/// Once: the hooks back in vendor/lib open no other. After the next
/// compaction, the hooks back there are the first to get to it.
#[test]
fn a_compaction_after_leaving_a_nested_repository_reaches_its_database() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    ok(&lib, &["init"]);
    ok(
        &lib,
        &["brief", "--set", "A vendored parser for config files."],
    );
    let db = d.join(".git").join("nomd").join("state.db");
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    let epoch = |db: &Path| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(
                "SELECT context_epoch FROM sessions WHERE external_id = 'cc-v'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let marks = |db: &Path| -> usize {
        let dir = db.parent().unwrap().join("compactions").join("state.db");
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    };
    let brief = "A vendored parser";
    let has = "project: the brief, already in this conversation";
    let compact = serde_json::json!({"source": "compact"});

    // It starts in vendor/lib, and so does its MCP server.
    hook_with(
        &lib,
        "session-start",
        "cc-v",
        serde_json::json!({"source": "startup"}),
    );
    let mut mcp = Mcp::start(&lib, "cc-v");
    let todo = mcp.call_from(&lib, "cc-v", "tu-1", "todo", serde_json::json!({}));
    assert!(todo.contains(has), "given by the start: {todo}");

    // cd ../..: its hooks work in the project's database now.
    hook(d, "prompt", "cc-v");
    hook_with(d, "session-start", "cc-v", compact.clone());
    assert_eq!((epoch(&db), marks(&db)), (1, 0));
    assert_eq!((epoch(&lib_db), marks(&lib_db)), (0, 1), "marked there too");
    let todo = mcp.call_from(d, "cc-v", "tu-2", "todo", serde_json::json!({}));
    assert!(todo.contains(brief) && !todo.contains(has), "{todo}");
    assert_eq!((epoch(&lib_db), marks(&lib_db)), (1, 0));
    let todo = mcp.call_from(d, "cc-v", "tu-3", "todo", serde_json::json!({}));
    assert!(todo.contains(has), "once: {todo}");
    // cd vendor/lib: the window is open already.
    hook(&lib, "prompt", "cc-v");
    assert_eq!(epoch(&lib_db), 1);

    // Up again and compacted: back in vendor/lib, its hooks take it
    // first, and the server's call finds the window open.
    hook(d, "prompt", "cc-v");
    hook_with(d, "session-start", "cc-v", compact);
    assert_eq!((epoch(&db), epoch(&lib_db), marks(&lib_db)), (2, 1, 1));
    hook(&lib, "prompt", "cc-v");
    assert_eq!((epoch(&lib_db), marks(&lib_db)), (2, 0));
    let todo = mcp.call_from(&lib, "cc-v", "tu-4", "todo", serde_json::json!({}));
    assert!(todo.contains(brief) && !todo.contains(has), "{todo}");
    assert_eq!(epoch(&lib_db), 2);
    mcp.close();
}

/// #455: the nomd the agent of a session runs (`CLAUDE_CODE_SESSION_ID`)
/// inside a repository nested in the project, a clone in vendor/ or a
/// submodule, finds the database that knows its session, as its hooks do
/// (#261): with no database there it does not ask for `nomd init`, with
/// one of its own it does not write in it; what it writes takes the
/// project's branch, and its handoff is its session's. A person (no
/// variable), and a session no database above knows (one that started
/// inside), get the nested repository's database or are asked for `nomd
/// init` (#196). `--db` wins over the session. A path it gives is read
/// from where it runs; a project's database it cannot read fails it.
#[test]
fn the_agents_nomd_inside_a_nested_repository_finds_its_sessions_database() {
    let tmp = repo();
    let d = tmp.path();
    // On a branch of its own: a write that took it would show.
    let nested_repo = |dir: &Path| {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "trunk"]);
        git(dir, &["config", "user.name", "t"]);
        git(dir, &["config", "user.email", "t@example.invalid"]);
        commit(dir, "l.txt");
    };
    // A clone in vendor/, out of the project's commits.
    let clone = d.join("vendor").join("lib");
    nested_repo(&clone);
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    // A submodule.
    let side = tempfile::tempdir().unwrap();
    let origin = side.path().join("lib");
    nested_repo(&origin);
    git(
        d,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            origin.to_str().unwrap(),
            "sub",
        ],
    );
    git(d, &["commit", "-qm", "add sub"]);
    let sub = d.join("sub");

    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let db = d.join(".git").join("nomd").join("state.db");
    let titles = |dir: &Path| ok(dir, &["ls"]);
    let asks_init = |out: Output| {
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains("nomd init"), "{err}");
    };
    for (name, nested, own) in [
        (
            "clone",
            &clone,
            clone.join(".git").join("nomd").join("state.db"),
        ),
        ("submodule", &sub, d.join(".git/modules/sub/nomd/state.db")),
    ] {
        // No database of its own.
        asks_init(run(nested, &["ls"]));
        asks_init(run_as(
            nested,
            &["ls"],
            Some(format!("cc-new-{name}").as_str()),
        ));
        let title = format!("cc-a in the {name}, no database there");
        ok_as(nested, &["add", &title], Some("cc-a"));
        assert!(titles(d).contains(&title), "{name}");

        // With one of its own.
        ok(nested, &["init"]);
        assert!(own.is_file(), "{name}");
        let title = format!("cc-a in the {name}, with a database of its own");
        ok_as(nested, &["add", &title], Some("cc-a"));
        assert!(titles(d).contains(&title), "{name}");
        assert!(!titles(nested).contains(&title), "{name}");
        let person = format!("A person in the {name}");
        ok(nested, &["add", &person]);
        assert!(titles(nested).contains(&person), "{name}");
        assert!(!titles(d).contains(&person), "{name}");
        // A session that started inside it: its database knows it.
        let inside = format!("cc-in-{name}");
        hook(nested, "session-start", &inside);
        let title = format!("{inside} in the {name}");
        ok_as(nested, &["add", &title], Some(&inside));
        assert!(titles(nested).contains(&title), "{name}");
        assert!(!titles(d).contains(&title), "{name}");
        // --db over the session.
        let given = format!("cc-a in the {name}, given --db");
        let own_arg = own.to_str().unwrap();
        ok_as(nested, &["--db", own_arg, "add", &given], Some("cc-a"));
        assert!(titles(nested).contains(&given), "{name}");
        assert!(!titles(d).contains(&given), "{name}");
    }

    // Its handoff, from inside, is its session's.
    ok_as(
        &clone,
        &["handoff", "--summary", "from vendor/lib", "--next", "go on"],
        Some("cc-a"),
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let query = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        query("SELECT summary FROM sessions WHERE external_id = 'cc-a'"),
        "from vendor/lib"
    );
    // Its writes are its session's, on the project's branch.
    assert_eq!(
        query(
            "SELECT group_concat(DISTINCT coalesce(e.branch, '-')) FROM events e
               JOIN sessions s ON s.id = e.session_id
              WHERE s.external_id = 'cc-a' AND e.target_type = 'item'"
        ),
        "main"
    );
    assert_eq!(
        query(
            "SELECT CAST(count(*) AS TEXT) FROM events e
               JOIN sessions s ON s.id = e.session_id
              WHERE s.external_id = 'cc-a' AND e.target_type = 'item'
                AND e.action = 'create'"
        ),
        "4"
    );
    drop(conn);

    // A file it imports by a path given from inside: read from there,
    // recorded by its path from the project's root, in the project's
    // database.
    std::fs::write(clone.join("TODO.md"), "- [ ] Imported from inside\n").unwrap();
    let applied = ok_as(&clone, &["import-md", "TODO.md", "--apply"], Some("cc-a"));
    assert!(
        applied.contains("vendor/lib/TODO.md (List(Task))") && applied.contains("1 item(s)"),
        "{applied}"
    );
    assert!(!titles(&clone).contains("Imported from inside"));
    let imported = titles(d)
        .lines()
        .find(|l| l.contains("Imported from inside"))
        .and_then(|l| l.split_whitespace().next())
        .map(|id| id.trim_start_matches('#').to_owned())
        .unwrap();
    let show = ok(d, &["show", &imported]);
    assert!(show.contains("file: vendor/lib/TODO.md"), "{show}");

    // The project's database cannot be read (#455): busy past its
    // timeout, then not a database at all. It may be the session's, so
    // the agent's nomd fails, naming it, instead of writing in the nested
    // repository's database or asking for `nomd init` where there is
    // none. A person, and a session that started inside, read nothing
    // above.
    let fresh = d.join("vendor").join("fresh");
    nested_repo(&fresh);
    let lock = hold_whole(&db);
    fails_naming(
        &run_as(&clone, &["add", "while held"], Some("cc-a")),
        &db,
        1,
    );
    drop(lock);
    std::fs::rename(&db, db.with_extension("saved")).unwrap();
    std::fs::write(&db, vec![b'x'; 4096]).unwrap();
    for dir in [&clone, &sub, &fresh] {
        fails_naming(&run_as(dir, &["add", "unreadable"], Some("cc-a")), &db, 1);
    }
    // Its hooks too: the message is blocked, the call to a tool is not.
    let message = serde_json::json!({"prompt": "go on"});
    fails_naming(&hook_run(&clone, "prompt", "cc-a", message), &db, 2);
    let call = serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-9"});
    fails_naming(&hook_run(&clone, "pre-tool-use", "cc-a", call), &db, 1);
    for dir in [&clone, &sub] {
        let titles = titles(dir);
        assert!(!titles.contains("while held") && !titles.contains("unreadable"));
    }
    asks_init(run(&fresh, &["ls"]));
    ok_as(&clone, &["ls"], Some("cc-in-clone"));
}

/// #455: the folder of the project's database cannot be read, so nothing
/// can tell whether the database is there: it may be the session's. The
/// nomd the agent runs inside a repository nested in the project fails,
/// naming it, instead of asking for `nomd init` (no database in the nested
/// one) or writing in the nested one's own; so do the hooks (the message
/// blocked with 2, the call to a tool not, 1). A person there, and a
/// session that started inside, which the nested one's database knows,
/// never get that far. Readable again, the session is back in the
/// project's database. Not as root, whom no permission stops (`Denied`).
#[test]
fn a_folder_on_the_way_that_cannot_be_read_stops_the_search() {
    let tmp = repo();
    let d = tmp.path();
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    git(&lib, &["init", "-q", "-b", "trunk"]);
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let folder = d.join(".git").join("nomd");
    let db = folder.join("state.db");
    let Some(denied) = Denied::new(&folder, &db) else {
        return;
    };
    let asks_init = |out: Output| {
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains("nomd init"), "{err}");
    };
    let message = serde_json::json!({"prompt": "go on"});
    let call = serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1"});
    let all_fail = || {
        fails_naming(&run_as(&lib, &["add", "hidden"], Some("cc-a")), &db, 1);
        fails_naming(&hook_run(&lib, "prompt", "cc-a", message.clone()), &db, 2);
        fails_naming(
            &hook_run(&lib, "pre-tool-use", "cc-a", call.clone()),
            &db,
            1,
        );
    };

    // No database in the nested repository.
    all_fail();
    asks_init(run(&lib, &["ls"]));

    // One of its own.
    ok(&lib, &["init"]);
    all_fail();
    assert!(!ok(&lib, &["ls"]).contains("hidden"));
    let startup = serde_json::json!({"source": "startup"});
    hook_with(&lib, "session-start", "cc-in", startup);
    ok_as(&lib, &["add", "Started inside"], Some("cc-in"));
    assert!(ok(&lib, &["ls"]).contains("Started inside"));

    drop(denied);
    ok_as(&lib, &["add", "Back in the project"], Some("cc-a"));
    assert!(ok(d, &["ls"]).contains("Back in the project"));
}

/// #455: a `.nomd` below the root of the project (a subfolder with a
/// database of its own, made before the project was a repository or
/// copied into it) that cannot be read comes after the project's database
/// in git (#299), read with git or from the `.git` entries: the nomd the
/// agent runs there, the message's hook and the one before a call to a
/// tool, which reads the entries instead of asking git (#202), all work
/// in the project's database, which knows the session, and so does a
/// person there, whose `nomd init` finds it initialized. Without the
/// project's database the `.nomd` may be the one, and they fail naming
/// it, `nomd init` too. The same with a `.git` in the subfolder that git
/// goes past, to the project (an empty one, a copy with its `HEAD` and
/// nothing else): a plain folder, with git and from the `.git` entries.
/// Not as root (`Denied`).
#[test]
fn a_nomd_that_cannot_be_read_below_the_database_in_git_does_not_hide_it() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let tools = d.join("tools");
    let folder = tools.join(".nomd");
    let below = folder.join("state.db");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&below, "").unwrap();
    let Some(denied) = Denied::new(&folder, &below) else {
        return;
    };
    let call = |id: &str| serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": id});
    let db = d.join(".git").join("nomd").join("state.db");
    let dot_git = tools.join(".git");

    for (case, git_entry) in [
        ("no .git", None),
        ("empty", Some(None)),
        ("HEAD", Some(Some("ref: refs/heads/main\n"))),
    ] {
        if let Some(head) = git_entry {
            std::fs::create_dir(&dot_git).unwrap();
            if let Some(head) = head {
                std::fs::write(dot_git.join("HEAD"), head).unwrap();
            }
        }
        let session = format!("The session in tools, {case}");
        let person = format!("A person in tools, {case}");
        ok_as(&tools, &["add", &session], Some("cc-a"));
        hook(&tools, "prompt", "cc-a");
        hook_with(&tools, "pre-tool-use", "cc-a", call(&format!("tu-{case}")));
        ok(&tools, &["add", &person]);
        let init = ok(&tools, &["init"]);
        assert!(init.contains("already initialized"), "{case}: {init}");
        let titles = ok(d, &["ls"]);
        assert!(titles.contains(&session), "{case}: {titles}");
        assert!(titles.contains(&person), "{case}: {titles}");

        std::fs::rename(&db, db.with_extension("saved")).unwrap();
        fails_naming(&run_as(&tools, &["ls"], Some("cc-a")), &below, 1);
        fails_naming(&run(&tools, &["ls"]), &below, 1);
        fails_naming(
            &hook_run(
                &tools,
                "pre-tool-use",
                "cc-a",
                call(&format!("tu-{case}, none")),
            ),
            &below,
            1,
        );
        fails_naming(&run(&tools, &["init"]), &below, 1);
        std::fs::rename(db.with_extension("saved"), &db).unwrap();
        let _ = std::fs::remove_dir_all(&dot_git);
    }
    drop(denied);
}

/// #455: a `.git` entry on the way up that cannot be read may be a
/// repository's, whose database comes before every one above it. Here a
/// repository nested in the project (a clone in vendor/) has a database
/// of its own, and its `.git` folder cannot be read: git goes past it, to
/// the project, or to no repository when the project is a folder outside
/// git, where it used to give the `.nomd` above. The database above, which
/// knows the session, is not taken for the nested one's: the nomd the
/// agent runs there and its hooks fail naming the nested one's `.git`
/// (the message blocked with 2, the call to a tool not, 1), and so does a
/// person there, who would get the project's, and so does `nomd init`
/// there, which would open the project's (where git says the folder is)
/// and call it initialized. Readable again, the session is back in the
/// project's database and the person in the nested one's, which `nomd
/// init` finds initialized. Not as root (`Denied`).
#[test]
fn a_git_entry_that_cannot_be_read_comes_before_the_databases_above() {
    let in_git = repo();
    let outside = tempfile::tempdir().unwrap();
    ok(outside.path(), &["init"]);
    for (d, session) in [(in_git.path(), "cc-a"), (outside.path(), "cc-o")] {
        hook(d, "session-start", session);
        hook(d, "prompt", session);
        let lib = d.join("vendor").join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        if d == in_git.path() {
            std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
        }
        git(&lib, &["init", "-q", "-b", "trunk"]);
        ok(&lib, &["init"]);
        let dot_git = lib.join(".git");
        let lib_db = dot_git.join("nomd").join("state.db");
        let Some(denied) = Denied::new(&dot_git, &lib_db) else {
            return;
        };
        let message = serde_json::json!({"prompt": "go on"});
        let call = serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1"});
        fails_naming(
            &run_as(&lib, &["add", "hidden"], Some(session)),
            &dot_git,
            1,
        );
        fails_naming(&hook_run(&lib, "prompt", session, message), &dot_git, 2);
        fails_naming(&hook_run(&lib, "pre-tool-use", session, call), &dot_git, 1);
        fails_naming(&run(&lib, &["add", "A person, hidden"]), &dot_git, 1);
        fails_naming(&run(&lib, &["init"]), &dot_git, 1);
        drop(denied);
        let init = ok(&lib, &["init"]);
        assert!(init.contains("already initialized"), "{init}");

        ok_as(&lib, &["add", "Back in the project"], Some(session));
        ok(&lib, &["add", "A person in vendor/lib"]);
        let project = ok(d, &["ls"]);
        let nested = ok(&lib, &["ls"]);
        assert!(project.contains("Back in the project"), "{project}");
        assert!(!project.contains("A person") && !project.contains("hidden"));
        assert!(nested.contains("A person in vendor/lib"), "{nested}");
        assert!(!nested.contains("Back in the project") && !nested.contains("hidden"));
    }
}

/// #455: a repository nested in the project whose objects git keeps
/// elsewhere (made by `git init` with `GIT_OBJECT_DIRECTORY` set, which
/// leaves its `.git` with no `objects` folder) is one for git while the
/// variable is set and names a folder that is there: git looks at that
/// one in the place of `objects` (`is_git_directory` in its `setup.c`).
/// With the variable, the nomd run there and the hook before a call to a
/// tool, which reads the `.git` entries instead of asking git (#202), take
/// it for one alike: a session that started there, which its database
/// knows, works in that database, its calls recorded there, and so does a
/// person there; the project's session stays in the project's. Without
/// it, git goes past that `.git`, to the project, and so do they. With
/// `GIT_DIR` at it, from the project's root, git looks for no repository,
/// and that hook asks git (`location::git_set_by_env`): it is the
/// folder's for both. The variables go to each command of the test, never
/// to the process that runs them.
#[test]
fn a_repository_with_its_objects_elsewhere_is_one_for_the_cli_and_the_hooks() {
    let tmp = repo();
    let d = tmp.path();
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let objects = tempfile::tempdir().unwrap();
    let env: GitEnv = &[("GIT_OBJECT_DIRECTORY", objects.path())];
    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(d.join(".git").join("info").join("exclude"), "vendor/\n").unwrap();
    let git_in = |dir: &Path, env: GitEnv<'_>, args: &[&str]| {
        let out = git_cmd()
            .envs(env.iter().copied())
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    git_in(&lib, env, &["init", "-q", "-b", "trunk"]);
    git_in(&lib, env, &["config", "user.name", "t"]);
    git_in(&lib, env, &["config", "user.email", "t@example.invalid"]);
    git_in(&lib, env, &["commit", "-q", "--allow-empty", "-m", "l"]);
    assert!(lib.join(".git").join("HEAD").is_file());
    assert!(!lib.join(".git").join("objects").exists());
    // Git's word, with the variable and without it.
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    let top = |dir: &Path, env: GitEnv<'_>| {
        canonical(Path::new(
            git_in(dir, env, &["rev-parse", "--show-toplevel"]).trim(),
        ))
    };
    assert_eq!(top(&lib, env), canonical(&lib));
    assert_eq!(top(&lib, &[]), canonical(d));

    ok_env(&lib, &["init"], None, env);
    let lib_db = lib.join(".git").join("nomd").join("state.db");
    let db = d.join(".git").join("nomd").join("state.db");
    assert!(lib_db.is_file());
    let startup = serde_json::json!({"source": "startup"});
    hook_env(&lib, "session-start", "cc-in", startup, env);
    ok_env(&lib, &["add", "cc-in, by its nomd"], Some("cc-in"), env);
    ok_env(&lib, &["add", "A person in vendor/lib"], None, env);
    ok_env(
        &lib,
        &["add", "cc-a, by its nomd in vendor/lib"],
        Some("cc-a"),
        env,
    );
    let call = |id: &str| {
        serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": id,
                           "tool_input": {"id": 1}})
    };
    hook_env(&lib, "pre-tool-use", "cc-in", call("tu-in"), env);
    hook_env(&lib, "pre-tool-use", "cc-a", call("tu-a"), env);
    let calls = |db: &Path, id: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM tool_calls WHERE tool_use_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!((calls(&lib_db, "tu-in"), calls(&db, "tu-in")), (1, 0));
    assert_eq!((calls(&lib_db, "tu-a"), calls(&db, "tu-a")), (0, 1));
    let nested = ok_env(&lib, &["ls"], None, env);
    let project = ok(d, &["ls"]);
    for title in ["cc-in, by its nomd", "A person in vendor/lib"] {
        assert!(
            nested.contains(title) && !project.contains(title),
            "{title}"
        );
    }
    let title = "cc-a, by its nomd in vendor/lib";
    assert!(project.contains(title) && !nested.contains(title));

    // Without it, a plain folder in the project, for git and for nomd.
    let person = ok(&lib, &["ls"]);
    assert!(
        person.contains(title) && !person.contains("A person"),
        "{person}"
    );
    hook_with(&lib, "pre-tool-use", "cc-a", call("tu-a, without"));
    assert_eq!(
        (calls(&lib_db, "tu-a, without"), calls(&db, "tu-a, without")),
        (0, 1)
    );

    // `GIT_DIR` at its `.git`, from the project's root: git looks for no
    // repository, that one is the folder's, which the `.git` entries do
    // not say; the hook before a call to a tool asks git, as the nomd run
    // there does, and both work in its database.
    let lib_git = lib.join(".git");
    let explicit: GitEnv = &[
        ("GIT_DIR", &lib_git),
        ("GIT_OBJECT_DIRECTORY", objects.path()),
    ];
    assert_eq!(top(d, explicit), canonical(d));
    let person = ok_env(d, &["ls"], None, explicit);
    assert!(person.contains("A person in vendor/lib"), "{person}");
    hook_env(d, "pre-tool-use", "cc-in", call("tu-in, GIT_DIR"), explicit);
    assert_eq!(
        (
            calls(&lib_db, "tu-in, GIT_DIR"),
            calls(&db, "tu-in, GIT_DIR")
        ),
        (1, 0)
    );
}

/// #290: a repository never initialized, below a folder with a database
/// of its own (`nomd init` run outside git, in a folder of projects): its
/// commands ask for `nomd init` instead of writing in the folder's
/// database, and a session that starts in it gets the warning of a
/// missing database, not the folder's brief. A session that started in
/// the folder and went into the repository keeps the folder's (#261).
/// Its own `nomd init` makes its database in git.
#[test]
fn a_repository_without_a_database_does_not_use_one_above_it() {
    let tmp = tempfile::tempdir().unwrap();
    let outer = tmp.path();
    ok(outer, &["init"]);
    ok(outer, &["brief", "--set", "Brief of the folder above"]);
    let outer_db = outer.join(".nomd").join("state.db");
    assert!(outer_db.is_file());
    let app = outer.join("app");
    let src = app.join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&app, &["init", "-q", "-b", "main"]);
    git(&app, &["config", "user.name", "t"]);
    git(&app, &["config", "user.email", "t@example.invalid"]);
    commit(&app, "a.txt");

    for dir in [&app, &src] {
        let out = run(dir, &["add", "Inside the repository"]);
        assert!(!out.status.success(), "written above from {dir:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("nomd init"), "{err}");
    }
    let out = hook(&app, "session-start", "cc-app");
    assert!(out.contains("no nomd database yet"), "{out}");
    assert!(!out.contains("Brief of the folder above"), "{out}");
    let out = hook(&src, "prompt", "cc-app");
    assert!(out.contains("no nomd database yet"), "{out}");

    // Nothing of the repository's in the folder's database.
    assert!(!ok(outer, &["ls", "--all"]).contains("Inside the repository"));
    let count = |db: &Path, sql: &str| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    let app_session = "SELECT count(*) FROM sessions WHERE external_id = 'cc-app'";
    assert_eq!(count(&outer_db, app_session), 0);
    assert!(!ok(outer, &["branch", "ls"]).contains("main"));

    // The folder's session, gone into the repository, keeps its database.
    hook(outer, "session-start", "cc-out");
    let out = hook(&app, "prompt", "cc-out");
    assert!(!out.contains("nomd init"), "{out}");

    // Its own init is not refused for the folder's database.
    ok(&app, &["init"]);
    let app_db = app.join(".git").join("nomd").join("state.db");
    assert!(app_db.is_file());
    ok(&src, &["add", "Inside the repository"]);
    assert!(ok(&app, &["ls"]).contains("Inside the repository"));
    assert!(!ok(outer, &["ls", "--all"]).contains("Inside the repository"));
}

/// #194, #290: a database made before `git init` (`.nomd/state.db` at the
/// root) is the repository's: found from a subfolder and from every
/// worktree, inside the main one (`.claude/worktrees/`) or beside it, by
/// the hooks too (#299), and `nomd init` in a worktree does not make a
/// second one in git. A
/// repository nested in it is not the project's (#196): a session that
/// starts there has no database, one that went into it keeps the
/// project's (#261).
#[test]
fn a_database_made_before_git_init_serves_every_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("proj");
    std::fs::create_dir(&d).unwrap();
    ok(&d, &["init"]);
    ok(&d, &["add", "Before git"]);
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["config", "user.name", "t"]);
    git(&d, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(d.join(".gitignore"), ".nomd/\n.claude/\n").unwrap();
    commit(&d, "a.txt");
    let sub = d.join("src");
    std::fs::create_dir(&sub).unwrap();
    assert!(ok(&sub, &["ls"]).contains("Before git"));

    let inside = d.join(".claude").join("worktrees").join("w");
    let beside = tmp.path().join("proj-feat");
    for (wt, branch) in [(&inside, "w"), (&beside, "feat")] {
        let path = wt.to_str().unwrap();
        git(&d, &["worktree", "add", "-q", "-b", branch, path]);
        assert!(ok(wt, &["ls"]).contains("Before git"), "from {wt:?}");
        let out = run(wt, &["init"]);
        assert!(!out.status.success(), "a second database from {wt:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("already has a database"), "{err}");
    }
    assert!(!d.join(".git").join("nomd").exists());

    // A call to the MCP from the worktree inside it is made there, as a
    // command run there (#454, #299): what it writes takes the worktree's
    // branch, not the main one's.
    hook(&inside, "session-start", "cc-w");
    hook_with(
        &inside,
        "pre-tool-use",
        "cc-w",
        serde_json::json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-w",
                           "tool_input": {"id": 1}}),
    );
    let call_dir: String = rusqlite::Connection::open(d.join(".nomd").join("state.db"))
        .unwrap()
        .query_row(
            "SELECT dir FROM tool_calls WHERE tool_use_id = 'tu-w'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(Path::new(&call_dir), inside);

    let lib = d.join("vendor").join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    git(&lib, &["config", "user.name", "t"]);
    git(&lib, &["config", "user.email", "t@example.invalid"]);
    commit(&lib, "l.txt");
    assert!(
        !run(&lib, &["ls"]).status.success(),
        "lib is not the project"
    );
    let out = hook(&lib, "session-start", "cc-lib");
    assert!(out.contains("no nomd database yet"), "{out}");
    hook(&d, "session-start", "cc-proj");
    let out = hook(&lib, "prompt", "cc-proj");
    assert!(!out.contains("nomd init"), "{out}");
}

/// #192: worktrees. One added finds the same database and writes on its
/// branch; its focus (kept by its root, #167) follows it when it is moved,
/// by its branch; a session left open in it ends once it is removed; a
/// focus with nowhere to go is dropped.
#[test]
fn adding_moving_and_removing_worktrees() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let wt = side.path().join("wt");
    let wt_s = wt.to_str().unwrap();
    git(d, &["worktree", "add", "-q", "-b", "feat", wt_s]);

    // The same database, the worktree's branch.
    hook(&wt, "session-start", "cc-w");
    ok(&wt, &["add", "On the worktree"]); // #1
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    assert_eq!(ok(&wt, &["focus", "imported"]), "focus: imported\n");
    ok(d, &["verify", "--fix"]);
    assert_eq!(ok(&wt, &["focus"]), "focus: imported\n", "untouched");
    // The session is active for the next `verify`, however long the
    // machine takes to get there: quiet for a minute in a folder that is
    // gone, it would end there, not at the removal (#731).
    let db = d.join(".git").join("nomd").join("state.db");
    let last_seen = |when: &str| {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(&format!(
                "UPDATE sessions SET activity_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '{when}')
                  WHERE ended_at IS NULL;
                 UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '{when}');"
            ))
            .unwrap();
    };
    last_seen("+1 hour");

    // Moved: the focus follows the branch to the new root.
    let moved = side.path().join("moved");
    git(d, &["worktree", "move", wt_s, moved.to_str().unwrap()]);
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("follows its branch"), "{report}");
    assert_eq!(ok(&moved, &["focus"]), "focus: imported\n");

    // Removed: the session left open there ends (after its quiet minute:
    // no hook and no call, #296).
    last_seen("-5 minutes");
    git(
        d,
        &["worktree", "remove", "--force", moved.to_str().unwrap()],
    );
    let report = ok(d, &["verify", "--fix"]);
    assert!(
        report.contains("in a worktree that was removed"),
        "{report}"
    );
    assert!(report.contains("is dropped"), "{report}");
    let open: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sessions WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 0);
    // The branch is still there, its work pending.
    assert!(active(d, "feat"));
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
}

/// #421: the markdown archive is one for every worktree, as the database
/// is, and a file's path is relative to the worktree it was archived
/// from. Asked back from another worktree, by `nomd md restore` or by
/// `md_done` with `keep` from a session working there, it goes into that
/// one, and the answer says where; archived in a worktree since removed,
/// into the one asking.
#[test]
fn putting_back_a_markdown_file_from_another_worktree() {
    let tmp = repo();
    let d = tmp.path();
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/notas.md"), "# Notas\n\n- Uma nota.\n").unwrap();
    std::fs::write(d.join("docs/guia.md"), "# Guia\n\n- Um passo.\n").unwrap();
    ok(d, &["md", "scan", "--apply"]);
    assert!(!d.join("docs/notas.md").exists());
    let side = tempfile::tempdir().unwrap();
    let feat = side.path().join("feat");
    git(
        d,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    let db = d.join(".git").join("nomd").join("state.db");
    let id = |path: &str| -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT id FROM md_files WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .unwrap()
    };

    // The reproduction (MD-13): from feat, back where it was.
    let notas = id("docs/notas.md").to_string();
    let said = ok(&feat, &["md", "restore", &notas]);
    assert!(
        said.starts_with(&format!("md #{notas}: put back at docs/notas.md in "))
            && said.contains("where it was archived from"),
        "{said}"
    );
    assert!(d.join("docs/notas.md").is_file());
    assert!(!feat.join("docs").exists());
    let ls = ok(&feat, &["md", "ls"]);
    assert!(
        ls.lines()
            .any(|l| l.contains("restored") && l.contains("docs/notas.md")),
        "{ls}"
    );
    // Asked again from feat: refused, nothing written in either.
    std::fs::write(d.join("docs/notas.md"), "# Notas, edited\n").unwrap();
    let again = run(&feat, &["md", "restore", &notas]);
    let err = String::from_utf8_lossy(&again.stderr);
    assert!(
        !again.status.success() && err.contains("was already put back"),
        "{err}"
    );
    assert!(!feat.join("docs").exists());
    assert_eq!(
        std::fs::read_to_string(d.join("docs/notas.md")).unwrap(),
        "# Notas, edited\n"
    );

    // A session working in feat, at the user's request.
    hook(d, "session-start", "cc-a");
    hook(d, "prompt", "cc-a");
    let mut mcp = Mcp::start(d, "cc-a");
    let said = mcp.call_from(
        &feat,
        "cc-a",
        "tu-1",
        "md_done",
        serde_json::json!({"id": id("docs/guia.md"), "keep": true, "note": "for people"}),
    );
    mcp.close();
    assert!(said.contains("where it was archived from"), "{said}");
    assert!(d.join("docs/guia.md").is_file());
    assert!(!feat.join("docs").exists());

    // Archived in feat, which is removed: into the worktree asking.
    std::fs::write(feat.join("plano.md"), "# Plano\n\n- Fazer.\n").unwrap();
    ok(&feat, &["md", "scan", "--apply"]);
    git(
        d,
        &["worktree", "remove", "--force", feat.to_str().unwrap()],
    );
    let said = ok(d, &["md", "restore", &id("plano.md").to_string()]);
    assert!(said.contains("is gone"), "{said}");
    assert!(d.join("plano.md").is_file());
}

/// #193: remotes. A branch merged on the remote (a PR) is pending until a
/// fetch, and merged after it without a pull, also on a remote not named
/// origin (the base's upstream). A rewritten branch pushed with --force
/// changes nothing; a `pull --rebase` of the base neither.
#[test]
fn fetching_pulling_and_force_pushing() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let s = side.path();
    git(s, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let bare = s.join("remote.git");
    let bare = bare.to_str().unwrap();
    git(d, &["remote", "add", "up", bare]);
    git(d, &["push", "-q", "-u", "up", "main"]);

    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #1
    commit(d, "b.txt");
    git(d, &["push", "-q", "up", "feat"]);
    git(d, &["switch", "-q", "main"]);

    // Someone merges it on the remote.
    git(s, &["clone", "-q", "-o", "up", bare, "other"]);
    let other = s.join("other");
    git(&other, &["config", "user.name", "o"]);
    git(&other, &["config", "user.email", "o@example.invalid"]);
    git(&other, &["merge", "-q", "--no-ff", "--no-edit", "up/feat"]);
    git(&other, &["push", "-q", "up", "main"]);

    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat"), "not fetched yet");
    git(d, &["fetch", "-q", "up"]);
    ok(d, &["verify", "--fix"]);
    assert!(!active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1"), None);

    // A rewritten branch pushed with --force: still pending.
    git(d, &["switch", "-q", "-c", "redo"]);
    ok(d, &["add", "On redo"]); // #2
    commit(d, "c.txt");
    git(d, &["push", "-q", "-u", "up", "redo"]);
    git(d, &["commit", "-q", "--amend", "-m", "c, again"]);
    git(d, &["push", "-q", "--force", "up", "redo"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "redo"));
    assert_eq!(pending(d, "2").as_deref(), Some("redo"));

    // The base pulled with --rebase over a local commit.
    git(d, &["switch", "-q", "main"]);
    commit(d, "d.txt");
    git(&other, &["pull", "-q", "--no-rebase", "up", "main"]);
    std::fs::write(other.join("e.txt"), "e").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "e"]);
    git(&other, &["push", "-q", "up", "main"]);
    git(d, &["pull", "-q", "--rebase", "up", "main"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "redo"));
    assert_eq!(pending(d, "1"), None);
}

/// `git <args>` with its clock (of the reflog entries it writes, and of
/// any commit) at `at`, in seconds since the epoch.
fn git_at(dir: &Path, at: u64, args: &[&str]) {
    let out = git_cmd()
        .args(args)
        .env("GIT_COMMITTER_DATE", format!("{at} +0000"))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #346: a branch whose commits were made in another clone and came only
/// by `git pull`. Merged once they are in the base, while it still exists,
/// also when its branch on the remote was deleted after the merge and the
/// fetch here pruned it. What its branch on the remote got from the base,
/// pulled here, is not
/// its own (#207 through the remote), and neither is what a push from here
/// put there.
#[test]
fn pulling_a_branch_worked_on_in_another_clone() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let s = side.path();
    git(s, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let bare = s.join("remote.git");
    let bare = bare.to_str().unwrap();
    git(d, &["remote", "add", "origin", bare]);
    git(d, &["push", "-q", "-u", "origin", "main"]);
    git(s, &["clone", "-q", bare, "other"]);
    let other = s.join("other");
    git(&other, &["config", "user.name", "o"]);
    git(&other, &["config", "user.email", "o@example.invalid"]);

    // The base merged into the branch on the remote, with nothing of its
    // own, and pulled here: inside the base and past its start, not merged.
    git(&other, &["switch", "-q", "-c", "synced"]);
    git(&other, &["push", "-q", "-u", "origin", "synced"]);
    git(d, &["fetch", "-q"]);
    git(d, &["switch", "-q", "synced"]);
    ok(d, &["add", "On synced"]); // #1
    git(&other, &["switch", "-q", "main"]);
    commit(&other, "m1.txt");
    git(&other, &["push", "-q", "origin", "main"]);
    git(&other, &["switch", "-q", "synced"]);
    git(&other, &["merge", "-q", "--ff-only", "main"]);
    git(&other, &["push", "-q"]);
    git(d, &["pull", "-q", "--no-rebase"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "synced"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("synced"));

    // The base merged here into a pushed branch with no commit, and pushed
    // again: what the push put on origin/pushed is not the branch's.
    git(d, &["switch", "-q", "main"]);
    git(d, &["pull", "-q", "--no-rebase"]);
    git(d, &["switch", "-q", "-c", "pushed"]);
    git(d, &["push", "-q", "-u", "origin", "pushed"]);
    ok(d, &["add", "On pushed"]); // #2
    git(d, &["switch", "-q", "main"]);
    commit(d, "m2.txt");
    git(d, &["switch", "-q", "pushed"]);
    git(d, &["merge", "-q", "--ff-only", "main"]);
    git(d, &["push", "-q"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "pushed"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "2").as_deref(), Some("pushed"));

    // Work committed in the other clone, pulled here, then merged there:
    // `feat` stays on the remote, `gone` is deleted after the merge (a PR
    // that deletes its branch), and the fetch here prunes it, reflog and
    // all; the pull itself says where it came from.
    for b in ["feat", "gone"] {
        git(&other, &["switch", "-q", "main"]);
        git(&other, &["switch", "-q", "-c", b]);
        commit(&other, &format!("{b}1.txt"));
        git(&other, &["push", "-q", "-u", "origin", b]);
    }
    git(d, &["fetch", "-q"]);
    git(d, &["switch", "-q", "feat"]);
    ok(d, &["add", "On feat"]); // #3
    git(d, &["switch", "-q", "gone"]);
    ok(d, &["add", "On gone"]); // #4
    for b in ["feat", "gone"] {
        git(&other, &["switch", "-q", b]);
        commit(&other, &format!("{b}2.txt"));
        git(&other, &["push", "-q"]);
        git(d, &["switch", "-q", b]);
        git(d, &["pull", "-q", "--no-rebase"]);
    }
    git(&other, &["switch", "-q", "main"]);
    git(&other, &["merge", "-q", "--no-ff", "--no-edit", "feat"]);
    git(&other, &["merge", "-q", "--no-ff", "--no-edit", "gone"]);
    git(&other, &["push", "-q", "origin", "main"]);
    git(&other, &["push", "-q", "origin", "--delete", "gone"]);
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat") && active(d, "gone"), "not fetched yet");
    // Fetched later than the pulls (reflog times are in seconds): the base
    // did not hold the pulled commits when the branches moved to them.
    let later = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    git_at(d, later, &["fetch", "-q", "--prune"]);
    ok(d, &["verify", "--fix"]);
    let ls = ok(d, &["branch", "ls"]);
    assert!(!active(d, "feat") && !active(d, "gone"), "{ls}");
    assert_eq!(pending(d, "3"), None);
    assert_eq!(pending(d, "4"), None);
    assert!(active(d, "synced") && active(d, "pushed"));
}

/// #191: `git stash` (push, pop, apply, drop). The session's changed files
/// are git status at each hook: they leave with the stash and come back
/// with pop or apply; the automatic handoff names what is there at the end
/// and says nothing of lost work. Branches are not touched.
#[test]
fn stashing() {
    let tmp = repo();
    let d = tmp.path();
    let files = |d: &Path| -> String {
        let db = rusqlite::Connection::open(d.join(".git/nomd/state.db")).unwrap();
        db.query_row(
            "SELECT coalesce(files, '') FROM sessions WHERE external_id = 'cc-s'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    hook(d, "session-start", "cc-s");
    std::fs::write(d.join("a.txt"), "changed").unwrap();
    std::fs::write(d.join("new.txt"), "new").unwrap();
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "a.txt\nnew.txt");

    git(d, &["stash", "push", "-q", "-u"]);
    git(d, &["switch", "-q", "-c", "other"]);
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "", "stashed: nothing changed in the worktree");
    git(d, &["switch", "-q", "main"]);
    git(d, &["stash", "pop", "-q"]);
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "a.txt\nnew.txt");

    git(d, &["stash", "push", "-q", "-u"]);
    git(d, &["stash", "apply", "-q"]);
    hook(d, "stop", "cc-s");
    assert_eq!(files(d), "a.txt\nnew.txt", "applied");

    // Stashed again and dropped: the work is gone from the worktree, and
    // the handoff says only what is there. The second stash holds other
    // content: the same tree on the same commit within the same second is
    // the same stash commit, and git adds no second entry for it (seen on
    // the Linux CI, where both pushes fall in one second).
    std::fs::write(d.join("a.txt"), "changed again").unwrap();
    git(d, &["stash", "push", "-q", "-u"]);
    git(d, &["stash", "drop", "-q", "stash@{0}"]);
    git(d, &["stash", "drop", "-q"]);
    hook(d, "session-end", "cc-s");
    let handoff = ok(d, &["handoff"]);
    assert!(
        !handoff.contains("a.txt") && !handoff.contains("new.txt"),
        "{handoff}"
    );
    assert!(!handoff.contains("lost"), "{handoff}");
    // No branch was registered or touched by the stash: `other` has no
    // writes and stays out of the list.
    let branches = ok(d, &["branch", "ls"]);
    assert!(!branches.contains("other"), "{branches}");
}

/// #195: commits the database names that git no longer has. A branch
/// deleted unmerged, then `gc --prune=now` with the reflogs expired:
/// verify still works and asks. The whole history rewritten
/// (`filter-branch`, as `filter-repo` does): nothing becomes merged or
/// discarded by itself, and `.git/nomd` is left alone.
#[test]
fn gc_and_rewritten_history() {
    let tmp = repo();
    let d = tmp.path();
    let db = d.join(".git/nomd/state.db");

    git(d, &["switch", "-q", "-c", "spike"]);
    hook(d, "session-start", "cc-g");
    ok(d, &["add", "Try a cache"]); // #1
    commit(d, "b.txt");
    hook(d, "session-end", "cc-g");
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "spike"]);
    git(d, &["reflog", "expire", "--expire=now", "--all"]);
    git(d, &["gc", "-q", "--prune=now"]);
    assert!(db.exists(), "gc leaves .git/nomd alone");
    let report = ok(d, &["verify", "--fix"]);
    assert!(report.contains("spike is gone"), "{report}");
    assert_eq!(pending(d, "1").as_deref(), Some("spike"));
    ok(d, &["verify", "--fix"]);
    assert_eq!(pending(d, "1").as_deref(), Some("spike"), "still asked");

    // Every commit rewritten, the base's included.
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #2
    commit(d, "c.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "d.txt");
    let out = git_cmd()
        .args([
            "filter-branch",
            "-f",
            "--msg-filter",
            "sed 's/^/rewritten: /'",
            "--",
            "--all",
        ])
        .env("FILTER_BRANCH_SQUELCH_WARNING", "1")
        .current_dir(d)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(db.exists(), "filter-branch leaves .git/nomd alone");
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "2").as_deref(), Some("feat"));
    assert_eq!(pending(d, "1").as_deref(), Some("spike"));
}

/// #196: a submodule is a repository of its own: inside it nomd finds the
/// submodule's database (`.git/modules/<name>/nomd`), not the
/// superproject's; without one, a command asks for `nomd init` and the
/// hooks do nothing. `md scan` leaves the submodule's files to it. With a
/// sparse checkout, files out of the cone are not on disk: `md scan` does
/// not list them.
#[test]
fn submodules_and_sparse_checkout() {
    let tmp = repo();
    let d = tmp.path();
    let side = tempfile::tempdir().unwrap();
    let lib = side.path().join("lib");
    std::fs::create_dir(&lib).unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    git(&lib, &["config", "user.name", "t"]);
    git(&lib, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(lib.join("NOTES.md"), "# Lib notes\n").unwrap();
    git(&lib, &["add", "-A"]);
    git(&lib, &["commit", "-qm", "lib"]);
    git(
        d,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "lib",
        ],
    );
    git(d, &["commit", "-qm", "add lib"]);
    let sub = d.join("lib");

    ok(d, &["add", "In the superproject"]); // #1
    let out = run(&sub, &["ls"]);
    assert!(!out.status.success(), "no database of its own yet");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nomd init"), "{err}");
    hook(&sub, "session-start", "cc-sub");
    ok(&sub, &["init"]);
    assert!(d.join(".git/modules/lib/nomd/state.db").is_file());
    let listed = ok(&sub, &["ls"]);
    assert!(!listed.contains("In the superproject"), "{listed}");
    assert!(ok(d, &["ls"]).contains("In the superproject"));
    let plan = ok(d, &["md", "scan"]);
    assert!(!plan.contains("NOTES.md"), "the submodule's own: {plan}");

    // Sparse checkout: only `keep/` is on disk.
    for dir in ["keep", "away"] {
        std::fs::create_dir(d.join(dir)).unwrap();
        std::fs::write(d.join(dir).join("TODO.md"), "- [ ] x\n").unwrap();
    }
    git(d, &["add", "keep", "away"]);
    git(d, &["commit", "-qm", "docs"]);
    git(d, &["sparse-checkout", "set", "keep"]);
    assert!(!d.join("away/TODO.md").exists());
    let plan = ok(d, &["md", "scan"]);
    assert!(plan.contains("keep/TODO.md"), "{plan}");
    assert!(!plan.contains("away/TODO.md"), "{plan}");
}

/// #197: files that items name, moved or removed. `git mv` (staged or
/// committed) is followed by `verify --fix`, which moves the reference;
/// `git rm` is only reported, for open items. `git clean -fdx` leaves the
/// database (in .git) and the md archive (in .git/nomd) alone.
#[test]
fn moving_and_removing_files_items_name() {
    let tmp = repo();
    let d = tmp.path();
    for f in ["old.rs", "staged.rs", "gone.rs"] {
        std::fs::write(d.join(f), "x").unwrap();
    }
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "files"]);
    ok(d, &["add", "Rename the module", "--file", "old.rs"]); // #1
    ok(d, &["add", "Staged move", "--file", "staged.rs"]); // #2
    ok(d, &["add", "Dropped", "--file", "gone.rs"]); // #3

    std::fs::create_dir(d.join("src")).unwrap();
    git(d, &["mv", "old.rs", "src/new.rs"]);
    git(d, &["commit", "-qm", "move"]);
    git(d, &["mv", "staged.rs", "moved.rs"]);
    git(d, &["rm", "-q", "gone.rs"]);
    git(d, &["commit", "-qm", "rm", "--", "gone.rs"]);

    let report = ok(d, &["verify"]);
    assert!(report.contains("#1 old.rs -> src/new.rs"), "{report}");
    assert!(report.contains("#2 staged.rs -> moved.rs"), "{report}");
    assert!(
        report.contains("no longer in the worktree: #3 gone.rs"),
        "{report}"
    );
    ok(d, &["verify", "--fix"]);
    let one = ok(d, &["show", "1", "--full"]);
    assert!(
        one.contains("file: src/new.rs") && !one.contains("old.rs"),
        "{one}"
    );
    assert!(ok(d, &["show", "2", "--full"]).contains("file: moved.rs"));
    assert!(
        ok(d, &["show", "3", "--full"]).contains("file: gone.rs"),
        "kept"
    );
    let again = ok(d, &["verify"]);
    assert!(!again.contains("renamed file"), "{again}");

    // git clean -fdx: nothing of nomd is in the worktree.
    std::fs::write(d.join("junk.tmp"), "x").unwrap();
    git(d, &["clean", "-q", "-fdx"]);
    assert!(d.join(".git/nomd/state.db").is_file());
    assert!(ok(d, &["show", "1"]).contains("Rename the module"));
}

/// #198: operations that do not touch branches, HEAD or files change
/// nothing (tag, notes, describe, log, blame, bundle, archive). A tag with
/// a branch's or the base's name does not stand in for the branch.
#[test]
fn tags_notes_and_read_only_commands() {
    let tmp = repo();
    let d = tmp.path();
    let first = git_out(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "-c", "feat"]);
    ok(d, &["add", "On feat"]); // #1
    commit(d, "b.txt");
    git(d, &["switch", "-q", "main"]);
    commit(d, "c.txt");
    let events = || ok(d, &["export"]);
    let before = events();

    // Tags named like the branch and the base, on other commits: the base
    // tag points at the branch's tip, so a short name would read feat as
    // merged.
    let tip = git_out(d, &["rev-parse", "refs/heads/feat"]);
    git(d, &["tag", "feat", &first]);
    git(d, &["tag", "-a", "-m", "base", "main", &tip]);
    git(d, &["notes", "add", "-m", "a note", "HEAD"]);
    for args in [
        &["describe", "--always"][..],
        &["log", "--oneline", "-3"],
        &["blame", "a.txt"],
        &["bundle", "create", "-q", ".git/x.bundle", "--all"],
        &["archive", "-o", ".git/x.tar", "HEAD"],
    ] {
        git(d, args);
    }
    ok(d, &["verify", "--fix"]);
    assert!(active(d, "feat"), "{}", ok(d, &["branch", "ls"]));
    assert_eq!(pending(d, "1").as_deref(), Some("feat"));
    assert_eq!(events(), before, "nothing changed in the database");
}

/// A repository of [`repo`] that reads no excludes file of the user's
/// (`core.excludesFile`, by default `~/.config/git/ignore`): whether git
/// leaves `.codex/` out is up to the test.
fn repo_without_users_excludes() -> tempfile::TempDir {
    let tmp = repo();
    let d = tmp.path();
    let none = d.join(".git").join("no-excludes");
    std::fs::write(&none, "").unwrap();
    git(d, &["config", "core.excludesFile", none.to_str().unwrap()]);
    tmp
}

/// #649: `init --harness codex` writes in the worktree root's `.codex/`,
/// from any folder of it, and keeps that folder out of git with one line
/// in the repository's `info/exclude`, which every worktree reads: not
/// added twice, nor where git already leaves it out. Files of `.codex/`
/// git already has are said, since the exclude does not hide them.
#[test]
fn codexs_folder_is_kept_out_of_git() {
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    let sub = d.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let exclude = d.join(".git").join("info").join("exclude");
    let lines = || {
        std::fs::read_to_string(&exclude)
            .unwrap()
            .lines()
            .filter(|l| l.contains(".codex"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let out = ok(&sub, &["init", "--harness", "codex"]);
    assert!(d.join(".codex").join("hooks.json").is_file(), "{out}");
    assert!(d.join(".codex").join("config.toml").is_file(), "{out}");
    assert!(!sub.join(".codex").exists(), "{out}");
    assert!(out.contains(".codex/ added to "), "{out}");
    assert!(!out.contains("git has files of .codex/"), "{out}");
    assert_eq!(lines(), [".codex/"]);
    assert!(git_out(d, &["status", "--porcelain"]).is_empty());

    let out = ok(&sub, &["init", "--harness", "codex"]);
    assert!(!out.contains(".codex/ added"), "{out}");
    assert_eq!(lines(), [".codex/"]);

    // Another worktree: its own .codex/, the same exclude.
    let wt = d.join("wt");
    git(
        d,
        &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
    );
    let out = ok(&wt, &["init", "--harness", "codex"]);
    assert!(wt.join(".codex").join("hooks.json").is_file(), "{out}");
    assert!(!out.contains(".codex/ added"), "{out}");
    assert_eq!(lines(), [".codex/"]);
    assert!(
        !git_out(&wt, &["status", "--porcelain"]).contains(".codex"),
        "{out}"
    );

    // A line that already leaves it out, with no line break at the end.
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    let exclude = d.join(".git").join("info").join("exclude");
    std::fs::write(&exclude, "*.log\n/.codex").unwrap();
    let out = ok(d, &["init", "--harness", "codex"]);
    assert!(!out.contains(".codex/ added"), "{out}");
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), "*.log\n/.codex");
    std::fs::write(&exclude, "*.log").unwrap();
    std::fs::remove_dir_all(d.join(".codex")).unwrap();
    ok(d, &["init", "--harness", "codex"]);
    assert_eq!(
        std::fs::read_to_string(&exclude).unwrap(),
        "*.log\n.codex/\n"
    );

    // Review of f1a6e3e: the lines read as git reads them. One that takes
    // it back in after the one that leaves it out: the line goes after
    // both. A pattern other than its name, or a .gitignore's line, that
    // leaves it out: nothing added.
    // What git shows of .codex/ is said.
    let init = |d: &Path| {
        let out = ok(d, &["init", "--harness", "codex"]);
        let status = git_out(d, &["status", "--porcelain", "--untracked-files=all"]);
        assert_eq!(
            status.contains(".codex/"),
            out.contains("note: .codex/ was added") || out.contains("note: .codex/ is already in"),
            "{status}\n{out}"
        );
        out
    };
    std::fs::write(&exclude, ".codex/\n!/.codex/\n").unwrap();
    let out = init(d);
    assert!(out.contains(".codex/ added to "), "{out}");
    assert_eq!(
        std::fs::read_to_string(&exclude).unwrap(),
        ".codex/\n!/.codex/\n.codex/\n"
    );
    for (excluded, gitignore) in [(".c*\n", None), ("", Some("/.codex/\n"))] {
        std::fs::write(&exclude, excluded).unwrap();
        if let Some(text) = gitignore {
            std::fs::write(d.join(".gitignore"), text).unwrap();
        }
        let out = init(d);
        assert!(!out.contains(".codex/ added"), "{out}");
        assert_eq!(std::fs::read_to_string(&exclude).unwrap(), excluded);
    }
    // A .gitignore, read before info/exclude, that takes it back in: the
    // line goes in, and init says it does not hold.
    std::fs::write(d.join(".gitignore"), "!/.codex/\n").unwrap();
    let out = init(d);
    assert!(
        out.contains("note: .codex/ was added to ") && out.contains("!/.codex/"),
        "{out}"
    );
    assert!(!out.contains("git has files of .codex/"), "{out}");
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), ".codex/\n");
    // Review of 5ccdc59: run again, the line already there is not added
    // once more, and init says it does not hold.
    let out = init(d);
    assert!(
        out.contains("note: .codex/ is already in ") && !out.contains(".codex/ added"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), ".codex/\n");

    // Files of .codex/ in git: said.
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    std::fs::create_dir_all(d.join(".codex")).unwrap();
    std::fs::write(d.join(".codex").join("config.toml"), "model = \"o9\"\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "codex"]);
    let out = ok(d, &["init", "--harness", "codex"]);
    assert!(out.contains("git has files of .codex/"), "{out}");
}

/// Review of b6794c0 (#649): the lines of `info/exclude` are read with or
/// without case as git reads them, by the repository's `core.ignoreCase`.
/// `.codex/` then `!.CODEX/` in it, and a `.gitignore` that takes `.codex/`
/// back in: under `core.ignoreCase=false` the negation takes nothing back,
/// the file's last word on `.codex/` is nomd's line, and nothing is added
/// (`init` wrote it again); under `true` it does, and the line goes after
/// it. Without the `.gitignore`, git agrees.
#[test]
fn codexs_exclude_reads_case_as_git_does() {
    let tmp = repo_without_users_excludes();
    let d = tmp.path();
    let exclude = d.join(".git").join("info").join("exclude");
    let gitignore = d.join(".gitignore");
    let text = ".codex/\n!.CODEX/\n";
    let ignored = || {
        git_cmd()
            .args(["check-ignore", "-q", "--no-index", ".codex/"])
            .current_dir(d)
            .status()
            .unwrap()
            .success()
    };
    for (ignore_case, kept) in [("false", true), ("true", false)] {
        git(d, &["config", "core.ignoreCase", ignore_case]);
        std::fs::write(&exclude, text).unwrap();
        if gitignore.exists() {
            std::fs::remove_file(&gitignore).unwrap();
        }
        assert_eq!(ignored(), kept, "{ignore_case}");
        std::fs::write(&gitignore, "!/.codex/\n").unwrap();
        let out = ok(d, &["init", "--harness", "codex"]);
        let now = std::fs::read_to_string(&exclude).unwrap();
        if kept {
            assert_eq!(now, text, "{out}");
            assert!(out.contains("note: .codex/ is already in "), "{out}");
        } else {
            assert_eq!(now, format!("{text}.codex/\n"), "{out}");
            assert!(out.contains("note: .codex/ was added to "), "{out}");
        }
    }
}

/// The file at `path` read-only while it lives, as Codex's sandbox leaves
/// the database in `.git/` (#663); writable again when it goes, also when
/// the test fails. `None` when that does not stop this user (root, on
/// Unix).
struct ReadOnly(std::path::PathBuf);

impl ReadOnly {
    fn new(path: &Path) -> Option<Self> {
        let held = Self(path.to_owned());
        held.set(true);
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .is_err()
            .then_some(held)
    }

    // Only the file's own write bit comes back, on Unix: no one else's.
    #[allow(clippy::permissions_set_readonly_false)]
    fn set(&self, read_only: bool) {
        let mut permissions = std::fs::metadata(&self.0).unwrap().permissions();
        permissions.set_readonly(read_only);
        std::fs::set_permissions(&self.0, permissions).unwrap();
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// #663: the agent's nomd in Codex's sandbox (`workspace-write`, its
/// default), which leaves `.git/` read-only, the database in it, and
/// nomd's state folder, outside the workspace: here the database file
/// read-only and the state folder denied. In the shell of Codex's agent
/// (`CODEX_SESSION_ID`) its reads read: `ls` and `show` succeed and say
/// nothing of what they write on the side and cannot, the session's log,
/// the pull `show` counts and the note of the session's database. A write
/// fails saying to write with nomd's MCP tools; another error says
/// nothing of them, and a note that fails for another reason than the
/// sandbox's is said. In Claude Code's shell all of it is said, as before.
/// The sessions are opened by hooks, outside the sandbox, as Codex's are.
/// Review of b8ff3e4: `nomd handoff` with handoffs pending reads them
/// there too, without recording the read; and the shell is Codex's only
/// when the session is: a `CODEX_SESSION_ID` left where Claude Code's
/// agent runs nomd, or under another `NOMD_SESSION_ID`, says all of it as
/// Claude Code's shell does, and a `NOMD_SESSION_ID` with Codex's own
/// session is Codex's.
#[test]
fn the_agents_nomd_in_codexs_sandbox_reads_and_says_where_to_write() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "A"]);
    // A handoff of a session of its own, pending: `nomd handoff` reads it,
    // and records the read inside a session.
    ok(d, &["handoff", "--summary", "S0 done", "--next", "N0 next"]);
    hook(d, "session-start", "019b-cx");
    hook(d, "session-start", "cc-1");
    let states = tempfile::tempdir().unwrap();
    let state = states.path().join("denied");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("probe"), "").unwrap();
    // A folder the note cannot go in for another reason: `sessions` is a
    // file there.
    let odd = states.path().join("odd");
    std::fs::create_dir(&odd).unwrap();
    std::fs::write(odd.join("sessions"), "").unwrap();
    let db = d.join(".git").join("nomd").join("state.db");
    let (Some(_denied), Some(_read_only)) = (
        Denied::new(&state, &state.join("probe")),
        ReadOnly::new(&db),
    ) else {
        return;
    };
    // The agent's shell, with the session variables `vars` and no other.
    let agent = |vars: &[(&str, &str)], args: &[&str], state: &Path| {
        let mut cmd = nomd_cmd();
        for name in [
            "NOMD_SESSION_ID",
            "CLAUDE_CODE_SESSION_ID",
            "KIMI_CODE_SESSION_ID",
            "OPENCODE_SESSION_ID",
            "CODEX_SESSION_ID",
        ] {
            cmd.env_remove(name);
        }
        let out = cmd
            .env("NOMD_KIND_JUDGE", "off")
            .env_remove("NOMD_DB")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_STATE_DIR", state)
            .envs(vars.iter().copied())
            .args(args)
            .current_dir(d)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            stderr,
        )
    };
    let codex: &[(&str, &str)] = &[("CODEX_SESSION_ID", "019b-cx")];
    let claude: &[(&str, &str)] = &[("CLAUDE_CODE_SESSION_ID", "cc-1")];
    let refused = "attempt to write a readonly database";
    let mcp = "nomd's MCP tools";
    let logged = "recording the command in the session's log";
    let pending = |out: &str| out.contains("S0 done") && out.contains("N0 next");

    let (read, out, err) = agent(codex, &["ls"], &state);
    assert!(read && out.contains("A") && err.is_empty(), "{out}{err}");
    let (read, out, err) = agent(codex, &["show", "1"], &state);
    assert!(
        read && out.starts_with("#1 A\n") && err.is_empty(),
        "{out}{err}"
    );
    let (read, out, err) = agent(codex, &["handoff"], &state);
    assert!(read && pending(&out) && err.is_empty(), "{out}{err}");
    let (wrote, _, err) = agent(codex, &["add", "B"], &state);
    assert!(
        !wrote && err.contains(refused) && err.contains(mcp),
        "{err}"
    );
    let (read, _, err) = agent(codex, &["show", "9"], &state);
    assert!(
        !read && err.contains("9 not found") && !err.contains(mcp),
        "{err}"
    );
    let (read, _, err) = agent(codex, &["ls"], &odd);
    assert!(read && err.contains("could not note"), "{err}");

    // Claude Code's shell, alone, with a CODEX_SESSION_ID left in it, and
    // under an adapter's NOMD_SESSION_ID of another session: the same.
    let both: &[(&str, &str)] = &[claude[0], codex[0]];
    let nomds: &[(&str, &str)] = &[("NOMD_SESSION_ID", "cc-1"), codex[0]];
    for shell in [claude, both, nomds] {
        let (read, _, err) = agent(shell, &["ls"], &state);
        assert!(read, "{shell:?}: {err}");
        assert!(err.contains(logged), "{shell:?}: {err}");
        assert!(
            err.contains("could not note") && !err.contains(mcp),
            "{shell:?}: {err}"
        );
        let (read, out, err) = agent(shell, &["show", "1"], &state);
        assert!(
            !read && out.starts_with("#1 A\n") && err.contains(refused),
            "{shell:?}: {err}"
        );
        let (read, out, err) = agent(shell, &["handoff"], &state);
        assert!(
            !read && pending(&out) && err.contains(refused),
            "{shell:?}: {out}{err}"
        );
        let (wrote, _, err) = agent(shell, &["add", "B"], &state);
        assert!(
            !wrote && err.contains(refused) && !err.contains(mcp),
            "{shell:?}: {err}"
        );
    }

    // NOMD_SESSION_ID with Codex's own session: Codex's shell.
    let same: &[(&str, &str)] = &[("NOMD_SESSION_ID", "019b-cx"), codex[0]];
    let (read, out, err) = agent(same, &["show", "1"], &state);
    assert!(
        read && out.starts_with("#1 A\n") && err.is_empty(),
        "{out}{err}"
    );
    let (wrote, _, err) = agent(same, &["add", "B"], &state);
    assert!(
        !wrote && err.contains(refused) && err.contains(mcp),
        "{err}"
    );
}

/// #420, from its fourth review: this file makes its nomd only in
/// `nomd_cmd` and its git only in `git_cmd`, both out of the git
/// environment of whoever runs the tests. Every command made (by
/// `process::command`, the one way, #657: any call of a `command` counts,
/// and std's `Command` made directly or either by another name is
/// refused) and every binary of the package named counts, not only the two
/// literals; the strings sought are split, so their own do not count. The
/// one other command, Windows' `icacls` in `Denied` (#455), reads no git.
#[test]
fn every_nomd_and_git_of_these_tests_is_made_out_of_the_callers_git_environment() {
    let source = include_str!("git_ops.rs");
    let count = |s: &str| source.matches(s).count();
    let made = [
        concat!("process::comm", "and(env!(\"CARGO_BIN_", "EXE_nomd\"))"),
        concat!("process::comm", "and(\"git\")"),
        concat!("process::comm", "and(\"icacls\")"),
    ];
    for one in made {
        assert_eq!(count(one), 1, "{one}");
    }
    let new = concat!("command", "(");
    assert_eq!(
        count(new),
        made.len(),
        "a {new} out of nomd_cmd and git_cmd"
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

/// #341: a git that does not answer in a repository is not a folder
/// outside git. Without git in the PATH, or with a repository git refuses
/// (here by a configuration it cannot read, as it does one of another
/// owner), no command writes with no branch, `init` makes no second
/// database, and the hooks let the message through with a warning.
#[test]
fn a_git_that_does_not_answer_is_not_a_folder_outside_git() {
    let tmp = repo();
    let d = tmp.path();
    let db = d.join(".git").join("nomd").join("state.db");
    let empty = tempfile::tempdir().unwrap();
    let no_git: GitEnv<'_> = &[("PATH", empty.path())];
    let config = d.join(".git").join("config");
    let kept = std::fs::read(&config).unwrap();
    let refused = |env: GitEnv<'_>, why: &str| {
        for args in [
            &["add", "Lost"][..],
            &["--db", db.to_str().unwrap(), "add", "Lost"],
            &["init"],
            &["init", "--hooks"],
        ] {
            let out = run_env(d, args, None, env);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{args:?}: {err}");
            assert!(
                err.contains("git did not answer") && err.contains(why),
                "{args:?}: {err}"
            );
        }
        let more = serde_json::json!({"prompt": "hi"});
        let out = hook_run_env(d, "prompt", "cc-1", more, env);
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{said}");
        assert!(
            said.contains("cannot tell the branch") && said.contains(why),
            "{said}"
        );
        assert!(!d.join(".nomd").exists());
        assert!(!d.join(".claude").exists());
    };
    refused(no_git, "could not be run");
    std::fs::write(&config, "[core\n").unwrap();
    refused(&[], "bad config");
    std::fs::write(&config, &kept).unwrap();
    assert!(!ok(d, &["ls"]).contains("Lost"));

    // Outside git, a machine without it works as before.
    let plain = tempfile::tempdir().unwrap();
    ok_env(plain.path(), &["init"], None, no_git);
    ok_env(plain.path(), &["add", "Kept"], None, no_git);
    assert!(plain.path().join(".nomd").join("state.db").is_file());
}

/// #629: a git that does not end (here `git status`, held by the
/// `core.fsmonitor` hook it runs) holds a hook no longer than the time it
/// has for git: the context goes out all the same, the start says so, and
/// what git did not say is not taken for a worktree with nothing changed.
#[test]
fn a_git_that_does_not_end_does_not_hold_the_hook() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "Parser of the files"]);
    let outside = tempfile::tempdir().unwrap();
    let gates = outside.path().join("gates");
    std::fs::create_dir(&gates).unwrap();
    for open in ["git-ends-soon", "start-decides", "start-ends"] {
        std::fs::write(gates.join(format!("{open}.go")), "").unwrap();
    }
    let env: GitEnv<'_> = &[("NOMD_TEST_GATES", &gates)];
    let files = || -> (Option<String>, Option<String>, Option<String>) {
        rusqlite::Connection::open(d.join(".git/nomd/state.db"))
            .unwrap()
            .query_row(
                "SELECT start_files, files, last_prompt FROM sessions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    };
    let hook = |event: &str, more: serde_json::Value, env: GitEnv<'_>| {
        let from = std::time::Instant::now();
        let out = hook_run_env(d, event, "cc-1", more, env);
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(0), "{said}{err}");
        (said, err, from.elapsed())
    };
    std::fs::write(d.join("before.txt"), "").unwrap();
    hook(
        "session-start",
        serde_json::json!({"source": "startup"}),
        &[],
    );
    hook("prompt", serde_json::json!({"prompt": "first"}), &[]);
    std::fs::write(d.join("own.txt"), "").unwrap();
    hook("stop", serde_json::json!({}), &[]);
    let read = (Some("before.txt".into()), Some("own.txt".into()));
    let (start, own, _) = files();
    assert_eq!((start, own), read);

    // Longer than a hook may take, so that only the cut ends it in time.
    let stuck = outside.path().join("stuck.sh");
    std::fs::write(&stuck, "#!/bin/sh\nsleep 40\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("'{}'", stuck.to_str().unwrap().replace('\\', "/"));
    git(d, &["config", "core.fsmonitor", &path]);
    std::fs::write(d.join("later.txt"), "").unwrap();

    let within = std::time::Duration::from_secs(25);
    let (said, err, took) = hook("prompt", serde_json::json!({"prompt": "see #1"}), env);
    assert!(took < within, "{took:?}");
    assert!(said.contains("Parser of the files"), "{said}");
    assert!(err.contains("git did not end in the time"), "{err}");
    let (start, own, prompt) = files();
    assert_eq!((start, own), read);
    assert_eq!(prompt.as_deref(), Some("see #1"));

    let more = serde_json::json!({"source": "resume"});
    let (said, _, took) = hook("session-start", more, env);
    assert!(took < within, "{took:?}");
    assert!(said.contains("git did not end in the time"), "{said}");

    // Unstuck, the next hook records what it left.
    git(d, &["config", "--unset", "core.fsmonitor"]);
    hook("prompt", serde_json::json!({"prompt": "on"}), &[]);
    let (start, own, _) = files();
    let seen = format!("{}\n{}", start.unwrap(), own.unwrap());
    assert!(seen.contains("later.txt"), "{seen}");
}

/// #651: `init --harness opencode` writes OpenCode's plugin, out of git,
/// once; a command trigger made after it turns the hook before shell
/// commands on (#708).
#[test]
fn opencodes_plugin_is_left_out_of_git_and_follows_the_rules() {
    let tmp = repo();
    let d = tmp.path();
    let init = ["init", "--harness", "opencode"];
    let plugin = d.join(".opencode/plugins/nomd/index.ts");
    let out = ok(d, &init);
    assert!(out.contains("OpenCode plugin installed"), "{out}");
    assert!(out.contains(".opencode/plugins/nomd/ added to"), "{out}");
    let text = std::fs::read_to_string(&plugin).unwrap();
    assert!(text.contains("const SHELL_RULES = false"), "{text}");
    let status = git_out(d, &["status", "--porcelain", "-uall"]);
    assert!(!status.contains(".opencode"), "{status}");
    let out = ok(d, &init);
    assert!(out.contains("OpenCode plugin already installed"), "{out}");
    assert!(!out.contains("added to"), "{out}");

    let out = run(d, &["rule", "add", "Tag", "--when-cmd", "git tag*"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("nomd added it: OpenCode"), "{said}");
    assert!(!said.contains("--hooks"), "{said}");
    let out = ok(d, &init);
    assert!(out.contains("OpenCode plugin already installed"), "{out}");
    let text = std::fs::read_to_string(&plugin).unwrap();
    assert!(text.contains("const SHELL_RULES = true"), "{text}");
}

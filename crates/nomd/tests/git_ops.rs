//! What nomd does under each git operation (#168): the binary in a real,
//! temporary git repository, with its database where `nomd init` puts it
//! (`.git/nomd/state.db`). One test per operation.

use std::path::Path;
use std::process::{Command, Output};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("NOMD_DB")
        .env("NOMD_RELEVANCE", "off")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "nomd {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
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

/// Runs `nomd hook <event>` for Claude Code session `session`.
fn hook(dir: &Path, event: &str, session: &str) {
    use std::io::Write;
    use std::process::Stdio;
    let input = format!(
        "{{\"session_id\": \"{session}\", \"cwd\": {:?}, \"reason\": \"other\"}}",
        dir.to_str().unwrap()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("NOMD_DB")
        .env("NOMD_RELEVANCE", "off")
        .env("NOMD_SUMMARY", "off")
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
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "hook {event}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
/// keeps the knowledge (#14).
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
}

/// Output of a git command, trimmed.
fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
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
    let rebase = Command::new("git")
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

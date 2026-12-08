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

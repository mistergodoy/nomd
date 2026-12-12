use std::path::Path;
use std::process::Command;

use nomd_core::git;

fn sh(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn changed_files_keep_their_full_path() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/parser.rs"), "a\n").unwrap();
    std::fs::write(d.join("old.rs"), "b\n").unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    assert!(git::changed_files(d).is_empty());
    assert!(git::head_commit(d).is_some());

    // Unstaged change first: porcelain starts that line with a space.
    std::fs::write(d.join("src/parser.rs"), "changed\n").unwrap();
    sh(d, &["mv", "old.rs", "new.rs"]);
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/notes.txt"), "c\n").unwrap();

    let mut files = git::changed_files(d);
    files.sort();
    assert_eq!(files, ["docs/notes.txt", "new.rs", "src/parser.rs"]);
}

/// #267: a path out of ASCII comes as it is from changed_files,
/// unpushed_files and renamed_to, never quoted with its bytes in octal, as
/// git writes it without `-z` while `core.quotepath` is on (its default,
/// set in the repository so the machine's configuration does not hide it).
#[test]
fn accented_paths_come_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    sh(d, &["init", "-q", "-b", "main"]);
    sh(d, &["config", "user.name", "t"]);
    sh(d, &["config", "user.email", "t@example.invalid"]);
    sh(d, &["config", "core.quotepath", "true"]);
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::write(d.join("docs/decisão.md"), "a\n").unwrap();
    std::fs::write(d.join("docs/índice.md"), "b\n").unwrap();
    std::fs::write(d.join("docs/velho.md"), "c\n").unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "init"]);
    // The commits past `base` are the ones not pushed.
    sh(d, &["branch", "-q", "base"]);
    sh(d, &["branch", "-q", "--set-upstream-to=base"]);
    assert!(git::unpushed_files(d).is_empty());

    // Modified, untracked, and renamed by git mv (staged).
    std::fs::write(d.join("docs/decisão.md"), "changed\n").unwrap();
    std::fs::write(d.join("docs/ação nova.md"), "d\n").unwrap();
    sh(d, &["mv", "docs/índice.md", "docs/sumário.md"]);
    let mut files = git::changed_files(d);
    files.sort();
    assert_eq!(
        files,
        ["docs/ação nova.md", "docs/decisão.md", "docs/sumário.md"]
    );
    assert_eq!(
        git::renamed_to(d, "docs/índice.md").as_deref(),
        Some("docs/sumário.md")
    );

    // Committed: not pushed yet, and the rename found in the log.
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-qm", "two"]);
    sh(d, &["mv", "docs/velho.md", "docs/ação.md"]);
    sh(d, &["commit", "-qm", "three"]);
    assert!(git::changed_files(d).is_empty());
    assert_eq!(
        git::unpushed_files(d),
        [
            "docs/ação nova.md",
            "docs/ação.md",
            "docs/decisão.md",
            "docs/sumário.md"
        ]
    );
    assert_eq!(
        git::renamed_to(d, "docs/índice.md").as_deref(),
        Some("docs/sumário.md")
    );
    assert_eq!(
        git::renamed_to(d, "docs/velho.md").as_deref(),
        Some("docs/ação.md")
    );
    assert_eq!(git::renamed_to(d, "docs/decisão.md"), None);
}

#[test]
fn outside_git_nothing_changed() {
    let dir = tempfile::tempdir().unwrap();
    assert!(git::changed_files(dir.path()).is_empty());
    assert_eq!(git::head_commit(dir.path()), None);
}

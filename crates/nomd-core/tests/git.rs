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

#[test]
fn outside_git_nothing_changed() {
    let dir = tempfile::tempdir().unwrap();
    assert!(git::changed_files(dir.path()).is_empty());
    assert_eq!(git::head_commit(dir.path()), None);
}

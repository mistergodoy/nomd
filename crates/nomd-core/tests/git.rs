use std::path::Path;
use std::process::Command;

use nomd_core::{git, location};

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

/// #299: `location::find_without_git` (the hooks before every tool call)
/// gives the database `location::find` gives, from the main worktree and
/// from the others, inside it (`.claude/worktrees/`) or beside it. A
/// `.nomd` in a subfolder of the repository (a project copied into it)
/// does not come before the database in git; without that one, the nearest
/// `.nomd` is the database, then the one made before `git init` at the
/// root of the main worktree (#194), which every worktree shares.
#[test]
fn finding_without_git_gives_what_find_gives() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("repo");
    std::fs::create_dir(&d).unwrap();
    sh(&d, &["init", "-q", "-b", "main"]);
    sh(&d, &["config", "user.name", "t"]);
    sh(&d, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    sh(&d, &["add", "-A"]);
    sh(&d, &["commit", "-qm", "init"]);
    let inside = d.join(".claude").join("worktrees").join("w");
    let beside = tmp.path().join("repo-feat");
    for (wt, branch) in [(&inside, "w"), (&beside, "feat")] {
        let path = wt.to_str().unwrap();
        sh(&d, &["worktree", "add", "-q", "-b", branch, path]);
    }
    let roots = [&d, &inside, &beside];

    let make = |p: &Path| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    };
    let in_git = d.join(".git").join("nomd").join("state.db");
    let copied = |root: &Path| root.join("tools").join(".nomd").join("state.db");
    let deep = |root: &Path| root.join("tools").join("deep");
    make(&in_git);
    for root in roots {
        make(&copied(root));
        std::fs::create_dir_all(deep(root)).unwrap();
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    let both = |cwd: &Path| {
        let found = location::find(cwd).map(|p| canonical(&p));
        let without = location::find_without_git(cwd).map(|p| canonical(&p));
        assert_eq!(without, found, "from {cwd:?}");
        found
    };
    for root in roots {
        for cwd in [root.to_path_buf(), root.join("tools"), deep(root)] {
            assert_eq!(both(&cwd), Some(canonical(&in_git)), "{cwd:?}");
        }
    }

    // Without the one in git: the nearest `.nomd` in the worktree.
    std::fs::remove_file(&in_git).unwrap();
    for root in roots {
        assert_eq!(both(root), None, "{root:?}");
        for cwd in [root.join("tools"), deep(root)] {
            assert_eq!(both(&cwd), Some(canonical(&copied(root))), "{cwd:?}");
        }
    }

    // Then the one at the root of the main worktree.
    let before_git = d.join(".nomd").join("state.db");
    make(&before_git);
    for root in roots {
        assert_eq!(both(root), Some(canonical(&before_git)), "{root:?}");
        assert_eq!(both(&deep(root)), Some(canonical(&copied(root))));
    }
}

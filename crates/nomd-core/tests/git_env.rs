//! #340: the tests run git, and nomd, out of the machine's git
//! configuration and of the git environment of whoever runs them.

mod common;

use std::path::Path;

use nomd_core::process;

/// Every test file, a part of one in its folder too, makes its git and its
/// nomd with `common::command`.
#[test]
fn every_git_and_nomd_of_the_tests_comes_from_common() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut read = 0;
    let mut folders = ["nomd-core/tests", "nomd/tests"]
        .map(|dir| crates.join(dir))
        .to_vec();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("common") {
                    folders.push(path);
                }
                continue;
            }
            read += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for made in [
                concat!("process::comm", "and(\"git\")"),
                concat!("process::comm", "and(env!("),
            ] {
                assert!(!text.contains(made), "{}: {made}", path.display());
            }
        }
    }
    assert!(read > 60, "{read} files read");
}

/// Every test of these files that has a repository, or reads git with nomd
/// in its own process, does it in a child out of both.
#[test]
fn every_test_that_reads_git_in_its_process_is_run_out_of_the_environment() {
    let isolated = concat!("out_of_git", "_env!();");
    for (file, source) in [
        ("branch.rs", include_str!("branch.rs")),
        ("context.rs", include_str!("context.rs")),
        ("mdarchive.rs", include_str!("mdarchive.rs")),
    ] {
        let mut found = 0;
        for test in source.split("#[test]").skip(1) {
            let test = test.replace("\r\n", "\n");
            let test = test.split("\n}\n").next().unwrap();
            let reads = [
                "new_repo(",
                "git(&",
                "git(root",
                "git(repo",
                "git(two",
                "repo_with_rules(&",
                "repository(&",
                "nomd_core::git::",
                "mdarchive::scan(",
                "archive_all(",
                "archive_but_rules(",
                "copies(",
            ];
            if reads.iter().any(|r| test.contains(r)) {
                found += 1;
                assert!(test.contains(isolated), "{file}:{test}");
            }
        }
        assert!(found > 0, "{file}");
    }
}

/// With a configuration and an environment that break every git command,
/// in a child of this binary: a fixture made with `common::command` works
/// and so do nomd's reads after `out_of_git_env!`.
#[test]
fn the_callers_git_reaches_neither_a_fixture_nor_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken");
    std::fs::write(&broken, "[core\n").unwrap();
    let hostile = [
        ("GIT_CONFIG_GLOBAL", broken.to_str().unwrap()),
        ("GIT_DIR", dir.path().join("none").to_str().unwrap()),
        ("GIT_INDEX_FILE", broken.to_str().unwrap()),
        ("GIT_CONFIG_PARAMETERS", "'commit.gpgsign=true'"),
    ]
    .map(|(k, v)| (k, v.to_owned()));
    for one in hostile {
        let child = process::command(std::env::current_exe().unwrap())
            .args(["a_commit_is_made_and_read", "--exact"])
            .envs([(one.0, &one.1), ("GPG_TTY", &String::new())])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && out.contains("1 passed"),
            "{one:?}: {out}"
        );
        // It does break a git that gets it, where a read shows it.
        if one.0 != "GIT_CONFIG_PARAMETERS" && one.0 != "GIT_INDEX_FILE" {
            let got = common::command("git")
                .args(["status", "-s"])
                .env(one.0, &one.1)
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .output()
                .unwrap();
            assert!(!got.status.success(), "{one:?}");
        }
    }
    assert!(!dir.path().join("none").exists());
}

#[test]
fn a_commit_is_made_and_read() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "t"],
        &["config", "user.email", "t@example.invalid"],
        &["commit", "-q", "--allow-empty", "-m", "first"],
    ] {
        let out = common::command("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }
    let (_, branch) = nomd_core::git::head_and_branch(dir.path()).unwrap();
    assert_eq!(branch.as_deref(), Some("main"));
}

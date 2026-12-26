//! The git nomd runs: one that does not answer or does not end, and none of
//! the environment of whoever runs these tests (#420).

use super::*;

/// #420, from its fourth review: these files make their nomd only in
/// `nomd_cmd`, and their git only by `common` (`git_cmd`), both out of the git
/// environment of whoever runs the tests. Every command made (by
/// `common::command` or `process::command`, the one way, #657: any call of a
/// `command` counts, and std's `Command` made directly or either by another
/// name is refused) and every binary of the package named counts, not only the
/// literal; the strings sought are split, so their own do not count. The one
/// other command, Windows' `icacls` in `Denied` (#455), reads no git.
#[test]
fn every_nomd_and_git_of_these_tests_is_made_out_of_the_callers_git_environment() {
    let source = common::source_of("git_ops");
    let count = |s: &str| source.matches(s).count();
    let made = [
        concat!("common::comm", "and(env!(\"CARGO_BIN_", "EXE_nomd\"))"),
        concat!("process::comm", "and(\"icacls\")"),
    ];
    for one in made {
        assert_eq!(count(one), 1, "{one}");
    }
    let new = concat!("command", "(");
    assert_eq!(count(new), made.len(), "a {new} out of nomd_cmd");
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

//! The git of the hooks: it takes no lock of the index, and the git
//! environment of whoever runs these tests reaches none of it (#420).

use super::*;

/// #420: no hook takes `.git/index.lock`, so a `git add` or a `git commit`
/// beside one never finds it taken; and a message's hook runs `git status`
/// once, its context taking the files the session's draft got. A file whose
/// stat no longer matches the index makes `git status` write it back unless
/// optional locks are off. `GIT_TRACE` lists the git commands each hook runs.
/// nomd runs here without the machine's git configuration too
/// (`NO_GIT_CONFIG`), and, as every nomd and git of these tests, without the
/// git environment they were run with (`nomd_cmd`, `git_cmd`,
/// `the_callers_git_environment_reaches_no_git_of_these_tests`). What it would
/// have seen is shown at the end (`IndexWatch::sees_the_locks`).
#[test]
fn hooks_read_git_without_taking_the_index_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = &dir.path().join("repo");
    std::fs::create_dir_all(d.join("src/parser")).unwrap();
    let db = d.join("state.db");
    new_repo(d, "main");
    git(d, &["config", "core.autocrlf", "false"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    std::fs::write(d.join("src/parser/lex.rs"), "fn lex() {}\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "first"]);
    for args in [
        &["init"][..],
        &["rule", "add", "Parsers never panic", "-s", "src/parser/**"],
    ] {
        let out = nomd_env(d, &db, args, "", None, &NO_GIT_CONFIG);
        assert!(
            out.status.success(),
            "nomd {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::write(d.join("src/parser/lex.rs"), "fn lex() { todo!() }\n").unwrap();
    // Its content as committed, its stat not.
    stat_changed(&d.join("a.txt"));
    let watch = IndexWatch::new(d);

    let input = json!({"session_id": "cc-locks", "cwd": d.to_str().unwrap()});
    // The git commands a hook ran, by GIT_TRACE's lines.
    let traced = |event: &str, input: Value| -> Vec<String> {
        let trace = dir.path().join(format!("{event}.trace"));
        let [nosystem, global] = NO_GIT_CONFIG;
        let out = nomd_env(
            d,
            &db,
            &["hook", event],
            &input.to_string(),
            None,
            &[("GIT_TRACE", trace.to_str().unwrap()), nosystem, global],
        );
        assert!(
            out.status.success(),
            "hook {event}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        if event == "prompt" {
            let v: Value = serde_json::from_str(&stdout).unwrap();
            assert!(context(&v).contains("Parsers never panic"), "{v}");
        }
        watch.untouched(&format!("hook {event}"));
        std::fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .filter_map(|l| {
                l.split_once("trace: built-in: git ")
                    .map(|(_, c)| c.to_owned())
            })
            .collect()
    };
    traced("session-start", input.clone());
    let mut prompt = input.clone();
    prompt["prompt"] = json!("go on with the lexer");
    let ran = traced("prompt", prompt);
    let status: Vec<&String> = ran.iter().filter(|c| c.starts_with("status")).collect();
    assert_eq!(status.len(), 1, "{ran:#?}");
    traced("stop", input);

    watch.sees_the_locks();
}

/// The tests the git environment of whoever runs them must not reach, in
/// `the_callers_git_environment_reaches_no_git_of_these_tests` (#420, from
/// its third review): the one whose fixture writes and whose hooks read the
/// worktree and the index, and every one that gives its nomd an
/// environment of its own instead of `nomd_env`'s, the one with no
/// database first. `GIT_TRACE` would be seen in any of them, and a
/// `GIT_DIR` at a repository with a database in the one with none; the
/// other environments would go unseen where nomd reads only HEAD and the
/// branch with git (the judges' tests), and run only in the first
/// (`READS_THE_WORKTREE`).
const EVERY_GIT_COMMAND: [&str; 6] = [
    "git_env::hooks_read_git_without_taking_the_index_lock",
    "failures::hooks_without_a_database_do_not_block",
    "judges::a_failing_relevance_judge_is_said_once_and_recorded",
    "judges::context_runs_the_judge_it_is_asked_for_or_says_why_not",
    "judges::a_key_in_the_message_never_reaches_the_relevance_judge",
    "judges::the_topic_judge_is_jev_by_default_and_claude_without_the_key",
];

/// The test of `EVERY_GIT_COMMAND` whose git commands write and read the
/// worktree and the index.
const READS_THE_WORKTREE: [&str; 1] = ["git_env::hooks_read_git_without_taking_the_index_lock"];

/// #420, from its second, third and fourth reviews: the git environment
/// `cargo test` comes with reaches no git command of the tests in
/// `EVERY_GIT_COMMAND`, neither their fixtures' (`git_cmd`) nor the ones of
/// the nomd they run (`nomd_cmd`), in any of `callers_git_environments`;
/// nor, with a `GIT_DIR` at `project`, a repository outside with a nomd
/// database (in `.git/nomd`), does a hook given no database find that one
/// and write in it. Each of them would have shown, the last by a hook. The
/// tests run one at a time
/// (`the_summary_left_running_does_not_hold_the_hooks_output` times a hook
/// beside them).
#[test]
fn the_callers_git_environment_reaches_no_git_of_these_tests() {
    let outside = make_outside();
    let o = outside.path();
    let project = o.join("project");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    let db = project.join(".git/nomd/state.db");
    ok(&project, &db, &["init"]);
    assert!(db.is_file(), "no database in {}", project.display());

    let mut probes = callers_git_environments(o, &READS_THE_WORKTREE, &EVERY_GIT_COMMAND);
    probes.push(CallersGitEnvironment {
        env: vec![("GIT_DIR", to_slashes(&project.join(".git")))],
        tests: &EVERY_GIT_COMMAND,
        seen: Seen::Writes("project/.git/nomd/"),
    });
    reaches_no_test(o, &probes, &["--test-threads=1"]);
    each_shows_where_it_says(o, &probes, |repo, probe| {
        hook_without_database(repo, "prompt", &probe.env);
    });
}

/// #420, from its third and fourth reviews: these files make their nomd only
/// in `nomd_cmd`, and their git and the children of
/// `the_callers_git_environment_reaches_no_git_of_these_tests` only by
/// `common`; the nomd and the git out of the git environment of whoever runs
/// the tests. A command made elsewhere, as the test with no database and the
/// judges' tests made theirs, would get it, and so would one made from a name
/// or a path kept elsewhere, or by the whole path of the type or another name:
/// every command made (by `common::command` or `process::command`, the one
/// way, #657: any call of a `command` counts, and std's `Command` made
/// directly is refused) and every binary of the package named counts, not only
/// the literal. The strings sought are split, so their own do not count.
#[test]
fn every_nomd_and_git_of_these_tests_is_made_out_of_the_callers_git_environment() {
    let source = common::source_of("hooks");
    let count = |s: &str| source.matches(s).count();
    let made = concat!("common::comm", "and(env!(\"CARGO_BIN_", "EXE_nomd\"))");
    assert_eq!(count(made), 1, "{made}");
    let new = concat!("command", "(");
    assert_eq!(count(new), 1, "a {new} out of nomd_cmd");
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

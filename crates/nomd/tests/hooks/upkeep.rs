//! The backup and the slow checks a start leaves running after it (#706), and
//! what the next one says of them.

use super::*;

/// A repository with work of a branch that is gone, unmerged, which only
/// the slow checks find (#706); and its database.
fn repo_with_a_gone_branch(d: &Path) -> std::path::PathBuf {
    let db = d.join("state.db");
    new_repo(d, "main");
    git(d, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(d, &db, &["init"]);
    git(d, &["switch", "-q", "-c", "gone"]);
    ok(d, &db, &["add", "Work of the branch"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "on gone"]);
    git(d, &["switch", "-q", "main"]);
    git(d, &["branch", "-q", "-D", "gone"]);
    db
}

/// Writes when the slow checks after a start were last asked for: `ago`
/// seconds before now, with no process running them.
fn upkeep_asked_for(db: &Path, ago: i64) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO meta(key, value)
             VALUES ('upkeep_since', CAST(strftime('%s', 'now') - ?1 AS TEXT))",
            [ago],
        )
        .unwrap();
}

/// #706: a session's start is to take under the 5 s Claude Code's desktop
/// app waits for it, and the Stop hook about 1 s. Not measured by the
/// clock, which tells more of what else the machine runs: git's processes,
/// most of the time of both, are counted (5 each, three of them side by
/// side; the start ran 12, and more for each branch), and the slow checks
/// are not among them. The checks are taken as still running, so that the
/// start leaves none whose git would be counted.
#[test]
fn the_start_and_the_stop_run_few_gits_and_no_slow_check() {
    let dir = tempfile::tempdir().unwrap();
    let d = &dir.path().join("repo");
    std::fs::create_dir_all(d).unwrap();
    let db = repo_with_a_gone_branch(d);
    upkeep_asked_for(&db, 0);
    let input = json!({"session_id": "cc-few", "cwd": d.to_str().unwrap(), "source": "startup"});
    for event in ["session-start", "stop"] {
        let trace = dir.path().join(format!("{event}.trace"));
        let env = [("GIT_TRACE", trace.to_str().unwrap()), ("NOMD_UPKEEP", "")];
        let args = ["hook", event];
        let out = nomd_env(d, &db, &args, &input.to_string(), None, &env);
        assert!(out.status.success(), "{event}: {out:?}");
        let trace = std::fs::read_to_string(&trace).unwrap();
        let gits: Vec<&str> = trace
            .lines()
            .filter_map(|l| l.split_once("trace: built-in: git ").map(|(_, c)| c))
            .collect();
        assert!((1..=5).contains(&gits.len()), "{event}: {gits:#?}");
        assert!(
            !gits.iter().any(|c| c.starts_with("worktree")),
            "{event}: {gits:#?}"
        );
    }
    // Nor the backup.
    assert!(!d.join("backups").exists());
}

/// #706: the start leaves the daily backup and the slow checks running
/// after it, and the next one gives what they found, until it is settled.
/// A run that never ended is said too, not lost.
#[test]
fn the_next_start_gives_what_the_slow_checks_found() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = repo_with_a_gone_branch(d);
    let start = |session: &str| -> String {
        let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
        let env = [("NOMD_UPKEEP", "")];
        let args = ["hook", "session-start"];
        let out = nomd_env(d, &db, &args, &input.to_string(), None, &env);
        assert!(out.status.success(), "{out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        context(&v).to_owned()
    };
    let gone = "gone is gone and not contained in the base";
    let first = start("cc-1");
    assert!(!first.contains("needs attention"), "{first}");

    // The process it left ends, and says so.
    let ended = || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'upkeep_notes')
                    AND NOT EXISTS (SELECT 1 FROM meta WHERE key = 'upkeep_since')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    };
    let wait = || {
        let from = std::time::Instant::now();
        while !ended() {
            assert!(
                from.elapsed().as_secs() < 120,
                "the slow checks never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    wait();
    assert_eq!(std::fs::read_dir(d.join("backups")).unwrap().count(), 1);

    // From here on taken as running: no start leaves a process.
    upkeep_asked_for(&db, 0);
    let second = start("cc-2");
    assert!(second.contains(gone), "{second}");
    ok(d, &db, &["branch", "discard", "gone", "--yes"]);
    let third = start("cc-3");
    assert!(!third.contains("needs attention"), "{third}");

    upkeep_asked_for(&db, 3600);
    let input = json!({"session_id": "cc-4", "cwd": d.to_str().unwrap()});
    let out = hook(d, &db, "session-start", input);
    assert!(
        !context(&out).contains("did not finish"),
        "waited for: {out}"
    );
    upkeep_asked_for(&db, 3600);
    let last = start("cc-5");
    assert!(last.contains("did not finish"), "{last}");
    // Tried again, and nothing outlives the test.
    wait();
}

/// A start of session `session` in `d` that leaves the slow checks running
/// after it, with more environment; its context.
fn start_not_waiting(d: &Path, db: &Path, session: &str, env: &[(&str, &str)]) -> String {
    let input = json!({"session_id": session, "cwd": d.to_str().unwrap(), "source": "startup"});
    let env = [&[("NOMD_UPKEEP", "")], env].concat();
    let args = ["hook", "session-start"];
    let out = nomd_env(d, db, &args, &input.to_string(), None, &env);
    assert!(out.status.success(), "{out:?}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    context(&v).to_owned()
}

/// The value of `key` in the `meta` of `db`.
fn meta_of(db: &Path, key: &str) -> Option<String> {
    use rusqlite::OptionalExtension as _;
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .unwrap()
}

/// Waits for the slow checks a start left running to end.
fn upkeep_ends(db: &Path) {
    let from = std::time::Instant::now();
    while meta_of(db, "upkeep_since").is_some() {
        assert!(
            from.elapsed().as_secs() < 120,
            "the slow checks never ended"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// #706, from its review: the start's hook ends, its output read to the
/// end, with the slow checks still running; and while they run, however
/// long ago they were asked for, another start neither runs them beside
/// nor says they did not finish. A process that comes too late, the checks
/// done, does nothing.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_start_ends_before_the_slow_checks_and_no_other_runs_beside_them() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = repo_with_a_gone_branch(d);
    // Stops at the slow checks, not where a start meets its message.
    let stop_there = || {
        let gates = Gates::new();
        gates.open("start-decides");
        gates.open("start-ends");
        gates
    };
    let gates = stop_there();
    start_not_waiting(d, &db, "cc-1", &[gates.env()]);
    gates.reached("upkeep-runs");
    assert!(meta_of(&db, "upkeep_since").is_some());
    assert_eq!(meta_of(&db, "upkeep_notes"), None);

    // Past the time a process has to start: it holds the lock.
    upkeep_asked_for(&db, 3600);
    let asked = meta_of(&db, "upkeep_since");
    let other = stop_there();
    let second = start_not_waiting(d, &db, "cc-2", &[other.env()]);
    assert!(!second.contains("did not finish"), "{second}");
    assert_eq!(meta_of(&db, "upkeep_since"), asked, "asked for again");
    // Nor one that was asked for all the same.
    let repo = d.to_str().unwrap();
    let args = ["upkeep", "--repo", repo];
    assert!(
        nomd_env(d, &db, &args, "", None, &[other.env()])
            .status
            .success()
    );
    assert!(!other.was_reached("upkeep-runs"));
    assert_eq!(meta_of(&db, "upkeep_since"), asked);

    gates.open("upkeep-runs");
    upkeep_ends(&db);
    let notes = meta_of(&db, "upkeep_notes").unwrap();
    assert!(notes.contains("gone is gone"), "{notes}");
    assert!(
        nomd_env(d, &db, &args, "", None, &[other.env()])
            .status
            .success()
    );
    assert!(!other.was_reached("upkeep-runs"));
}

/// #706, from its review: a database given by a relative path is the same
/// one for the process the start leaves, which runs in another folder.
#[test]
fn the_slow_checks_find_a_database_given_by_a_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q", "-b", "main"]);
    std::fs::create_dir(d.join("data")).unwrap();
    let db = d.join("data").join("state.db");
    ok(d, &db, &["init"]);
    start_not_waiting(d, Path::new("data/state.db"), "cc-1", &[]);
    upkeep_ends(&db);
    assert!(d.join("data").join("backups").exists());
    assert!(!d.join("data").join("data").exists());
}

/// #706, from its review: a base renamed since the last session is
/// followed by the start itself, not by the checks after it: the first
/// turn's writes are the base's, not pending. A base gone with no rename
/// is said by that same start.
#[test]
fn the_start_follows_a_renamed_base_before_the_first_turn() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = repo_with_a_gone_branch(d);
    ok(d, &db, &["branch", "discard", "gone", "--yes"]);
    git(d, &["branch", "-m", "main", "trunk"]);
    // Taken as running: the start leaves no process.
    upkeep_asked_for(&db, 0);
    start_not_waiting(d, &db, "cc-1", &[]);
    assert_eq!(meta_of(&db, "base_branch").as_deref(), Some("trunk"));
    // The backup came before the repair.
    let backup = std::fs::read_dir(d.join("backups")).unwrap();
    let backup = backup.last().unwrap().unwrap().path();
    assert_eq!(meta_of(&backup, "base_branch").as_deref(), Some("main"));

    git(d, &["switch", "-q", "--orphan", "other"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "other"]);
    git(d, &["branch", "-q", "-D", "trunk"]);
    let text = start_not_waiting(d, &db, "cc-2", &[]);
    assert!(
        text.contains("the base branch trunk is not in the repository"),
        "{text}"
    );
}

/// #706, from its review: a run outside git, which looks at no branch,
/// keeps what the last one found about them; and a branch back in the
/// repository is no longer said to be gone.
#[test]
fn what_the_slow_checks_found_is_neither_lost_nor_said_once_settled() {
    let dir = tempfile::tempdir().unwrap();
    let d = &dir.path().join("repo");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(d).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let db = repo_with_a_gone_branch(d);
    let gone = "gone is gone and not contained in the base";
    let start = |at: &Path, session: &str| {
        let input = json!({"session_id": session, "cwd": at.to_str().unwrap()});
        context(&hook(at, &db, "session-start", input)).to_owned()
    };
    assert!(start(d, "cc-1").contains(gone));
    start(&outside, "cc-2");
    upkeep_asked_for(&db, 0);
    let kept = start_not_waiting(d, &db, "cc-3", &[]);
    assert!(kept.contains(gone), "{kept}");
    git(d, &["branch", "gone"]);
    let back = start_not_waiting(d, &db, "cc-4", &[]);
    assert!(!back.contains(gone), "{back}");
}

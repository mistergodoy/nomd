//! A compaction opens the session's new context window once, whichever hook
//! takes it (#449).

use super::*;

/// #449: the conversation was compacted and nomd's SessionStart hook
/// failed before it advanced the context epoch (here the database is busy
/// past the hook's busy timeout: another connection holds the write lock
/// the whole run). The compaction still opens a new context window: the
/// next message says the start did not come and brings the `always` rules
/// again, as after a start that never came (#257). A compaction whose start
/// came opens one window, not two; a mark whose compaction was taken, left
/// behind by a hook that died before removing it, opens none.
#[test]
fn a_compaction_whose_start_failed_still_opens_a_new_context_window() {
    let p = Compacting::new();
    let start = context_of(&p.run("session-start", json!({"source": "startup"})));
    assert!(start.contains(ALWAYS), "{start}");
    let first = context_of(&p.run("prompt", json!({"prompt": "hello"})));
    assert!(!first.contains(ALWAYS), "given by the start: {first}");
    assert!(!first.contains(MISSED), "{first}");
    // PreCompact prints plain text, the summary's instructions.
    assert!(
        p.run("pre-compact", json!({"trigger": "auto"}))
            .status
            .success()
    );
    assert_eq!(p.epoch(), 0);

    // The compaction, with the database busy the whole time.
    p.failed_compaction();
    assert_eq!(p.epoch(), 0);

    // The next message is in the compacted conversation: a new window.
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(next.contains(MISSED), "{next}");
    assert!(next.contains(ALWAYS), "{next}");
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
    let again = context_of(&p.run("prompt", json!({"prompt": "and now?"})));
    assert!(
        !again.contains(MISSED) && !again.contains(ALWAYS),
        "{again}"
    );
    assert_eq!(p.epoch(), 1, "once");

    // A compaction whose start came: one window more, not two.
    let start = context_of(&p.run("session-start", json!({"source": "compact"})));
    assert!(start.contains(BRIEF), "{start}");
    assert_eq!(p.epoch(), 2);
    assert!(p.marks().is_empty());
    let after = context_of(&p.run("prompt", json!({"prompt": "next"})));
    assert!(
        !after.contains(MISSED) && !after.contains(ALWAYS),
        "{after}"
    );
    assert_eq!(p.epoch(), 2);

    // A resume of the conversation in the same window: what is new only.
    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(!resumed.contains(BRIEF), "{resumed}");
    assert_eq!(p.epoch(), 2);
    // One whose compaction never got its window (the mark left, made here
    // by hand): a new window, and its start comes whole.
    std::fs::write(p.marks_dir().join("73.0123456789abcdef"), "").unwrap();
    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(resumed.contains(BRIEF), "{resumed}");
    assert_eq!(p.epoch(), 3);
    assert!(p.marks().is_empty());

    // A mark whose compaction was taken: the hook that took it died before
    // removing it. It opens nothing again, and goes.
    let conn = rusqlite::Connection::open(&p.db).unwrap();
    conn.execute(
        "INSERT INTO compactions(session_id, token)
         SELECT id, 'feed' FROM sessions WHERE external_id = 's'",
        [],
    )
    .unwrap();
    drop(conn);
    std::fs::write(p.marks_dir().join("73.feed"), "").unwrap();
    let still = context_of(&p.run("prompt", json!({"prompt": "still here?"})));
    assert!(
        !still.contains(MISSED) && !still.contains(ALWAYS),
        "{still}"
    );
    assert_eq!(p.epoch(), 3);
    assert!(p.marks().is_empty());
}

/// #449: hooks of the session running at the same time take a
/// compaction's mark, all of them waiting for the database together: its
/// window opens once, and none of them goes by the window the
/// conversation lost, because the mark goes only after the epoch
/// advanced. Each one shows it: what it brings (an item the message
/// cites, a rule the command triggers) was given in the lost window, and
/// comes again. Also with the compaction's own start among them, which
/// opens its window once whoever takes its mark.
#[test]
fn hooks_at_the_same_time_open_a_compactions_window_once() {
    let p = Compacting::new();
    let rules = [
        ("Write the release notes by hand", "git tag*", "git tag v1"),
        (
            "Publish only after CI",
            "gh release*",
            "gh release create v1",
        ),
    ];
    for (text, trigger, _) in rules {
        ok(
            p.path(),
            &p.db,
            &["rule", "add", text, "--when-cmd", trigger],
        );
    }
    let items: Vec<String> = (0..6).map(|n| format!("Write part {n}")).collect();
    for title in &items {
        ok(p.path(), &p.db, &["add", title]);
    }
    let prompt = |n: usize| json!({"prompt": format!("look at #{}", n + 1)});
    let shell = |command: &str| json!({"tool_name": "Bash", "tool_input": {"command": command}});
    context_of(&p.run("session-start", json!({"source": "startup"})));
    // All of it given in the window the compaction loses.
    for (n, title) in items.iter().enumerate() {
        let given = context_of(&p.run("prompt", prompt(n)));
        assert!(given.contains(title.as_str()), "{given}");
        let again = context_of(&p.run("prompt", prompt(n)));
        assert!(!again.contains(title.as_str()), "once a window: {again}");
    }
    for (text, _, command) in rules {
        let given = context_of(&p.run("pre-tool-use", shell(command)));
        assert!(given.contains(text), "{given}");
        let again = context_of(&p.run("pre-tool-use", shell(command)));
        assert!(!again.contains(text), "once a window: {again}");
    }
    p.failed_compaction();
    let given_before = |epoch: i64| -> i64 {
        rusqlite::Connection::open(&p.db)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM injections i JOIN sessions s ON s.id = i.session_id
                  WHERE s.external_id = 's' AND i.epoch < ?1",
                [epoch],
                |r| r.get(0),
            )
            .unwrap()
    };
    let lost = given_before(1);
    // They all start with the database busy, so that they find the mark
    // and wait for the lock together; it is let go well within their busy
    // timeout. What each one gave. All in this thread's folder of the
    // user, as a session's hooks share the user's: a message finds there
    // the start still running among them, and waits for it (#700).
    // Under the gates, with the start's open, no message gives up waiting
    // for it by the clock, which would silence it, and none gives up on
    // the database before the hooks' own time limit (#728).
    let state = common::state_dir();
    let gates = Gates::new();
    gates.open("start-decides");
    gates.open("start-ends");
    let state_env = [("NOMD_STATE_DIR", state.to_str().unwrap()), gates.env()];
    // That limit is spent too on a loaded disk (#861): a message or a tool
    // call refused by the lock after all of it runs again. What it gives is
    // recorded in its last write that can fail it, so a refused one gave
    // nothing. Not the start: run again, it would be another compaction.
    let whole = std::time::Duration::from_secs(29);
    let run_hook = |event: &str, extra: &Value| -> String {
        let run = || {
            let out = p.run_on_env(&p.db, "s", event, extra, &state_env);
            if out.status.success() {
                Ok(context_of(&out))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).into_owned())
            }
        };
        let wait = if event == "session-start" {
            std::time::Duration::MAX
        } else {
            whole
        };
        common::past_the_lock(wait, run)
            .unwrap_or_else(|(e, waited)| panic!("{event}, after {waited:?}: {e}"))
    };
    let all = |events: &[(&str, Value)]| -> Vec<String> {
        let p = &p;
        let run_hook = &run_hook;
        let lock = rusqlite::Connection::open(&p.db).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::scope(|s| {
            let runs: Vec<_> = events
                .iter()
                .map(|(event, extra)| {
                    let run = s.spawn(move || run_hook(event, extra));
                    // The others run once the start has marked that it runs
                    // and its compaction: a message that looked before
                    // would find no start to wait for, and could tell the
                    // new window, opened meanwhile, that it did not come
                    // (#728).
                    let from = std::time::Instant::now();
                    while *event == "session-start" && p.marks().is_empty() {
                        assert!(from.elapsed().as_secs() < 60, "the start made no mark");
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    run
                })
                .collect();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            lock.execute_batch("ROLLBACK").unwrap();
            runs.into_iter().map(|run| run.join().unwrap()).collect()
        })
    };

    let mut events: Vec<(&str, Value)> = rules
        .iter()
        .map(|(_, _, command)| ("pre-tool-use", shell(command)))
        .collect();
    events.extend((0..items.len()).map(|n| ("prompt", prompt(n))));
    let gave = all(&events);
    assert_eq!(p.epoch(), 1, "once");
    assert!(p.marks().is_empty());
    assert_eq!(given_before(1), lost, "nothing given in the lost window");
    // Each one went by the new window: what it brings came again.
    let wanted: Vec<&str> = rules
        .iter()
        .map(|(text, ..)| *text)
        .chain(items.iter().map(String::as_str))
        .collect();
    for ((gave, wanted), (event, extra)) in gave.iter().zip(&wanted).zip(&events) {
        assert!(gave.contains(wanted), "{event} {extra}: {gave}");
    }

    // The compaction's start among the hooks: one window more.
    let mut events = vec![("session-start", json!({"source": "compact"}))];
    for n in 0..5 {
        events.push(("prompt", json!({"prompt": format!("next {n}")})));
    }
    let gave = all(&events);
    assert!(gave[0].contains(BRIEF), "{}", gave[0]);
    assert_eq!(p.epoch(), 2, "once");
    assert!(p.marks().is_empty());
    // None says the start did not come: each waited for it (#700).
    for message in &gave[1..] {
        assert!(!message.contains(MISSED), "{message}");
    }
}

/// What keeps a file from being removed until it is dropped: on Windows
/// the file open without sharing its deletion, on Unix its folder
/// read-only.
struct Held {
    #[cfg(windows)]
    _file: std::fs::File,
    #[cfg(unix)]
    dir: std::path::PathBuf,
}

#[cfg(unix)]
impl Drop for Held {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Keeps `file` from being removed ([`Held`]). `None` where that does not
/// stop this user (root, on Unix).
fn hold(file: &Path) -> Option<Held> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(file)
            .unwrap();
        Some(Held { _file: file })
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = file.parent().unwrap().to_owned();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let held = Held { dir };
        let probe = held.dir.join("probe");
        if std::fs::write(&probe, "").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return None;
        }
        Some(held)
    }
}

/// #449: a hook that cannot take a compaction (the database busy) fails
/// and leaves its mark to the next one. One that takes it and cannot
/// remove its mark (said on stderr) leaves it behind: the mark opens
/// nothing again, and goes once it can.
#[test]
fn a_compaction_mark_left_behind_opens_its_window_once() {
    let p = Compacting::new();
    context_of(&p.run("session-start", json!({"source": "startup"})));
    p.failed_compaction();

    // The next hook cannot take it either: the database is still busy.
    let lock = rusqlite::Connection::open(&p.db).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let busy = p.run("prompt", json!({"prompt": "go on"}));
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    assert!(!busy.status.success());
    assert_eq!(p.epoch(), 0);
    assert_eq!(p.marks().len(), 1, "the compaction still waits");

    // The one after takes it, and cannot remove the mark.
    let mark = p.marks_dir().join(&p.marks()[0]);
    let Some(held) = hold(&mark) else {
        return;
    };
    let out = p.run("prompt", json!({"prompt": "go on"}));
    let next = context_of(&out);
    assert!(next.contains(MISSED) && next.contains(ALWAYS), "{next}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could not remove the mark"), "{err}");
    assert_eq!(p.epoch(), 1);
    assert_eq!(p.marks().len(), 1, "left behind");
    let again = context_of(&p.run("prompt", json!({"prompt": "and now?"})));
    assert!(
        !again.contains(MISSED) && !again.contains(ALWAYS),
        "{again}"
    );
    assert_eq!(p.epoch(), 1, "once");

    drop(held);
    context_of(&p.run("prompt", json!({"prompt": "and then?"})));
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
}

/// #449: compactions that cannot be read hold the conversation instead of
/// letting it go by a context window it may have lost. The folder where
/// they wait cannot be listed (no read permission; it still takes the new
/// mark): the compaction's start fails, the next message is blocked
/// (exit 2) saying why, and the nomd the agent runs fails too (as the MCP
/// server's call does); the hook before a tool call fails without
/// blocking it. Once the folder can be read, the message opens the
/// window. Unix only, and not as root, whom no permission stops.
#[cfg(unix)]
#[test]
fn compactions_that_cannot_be_read_hold_the_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let p = Compacting::new();
    ok(p.path(), &p.db, &["add", "Write the parser"]);
    context_of(&p.run("session-start", json!({"source": "startup"})));
    let dir = p.marks_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    // Search and write, no read.
    mode(0o333);
    if std::fs::read_dir(&dir).is_ok() {
        mode(0o755);
        return;
    }
    let start = p.run("session-start", json!({"source": "compact"}));
    let err = String::from_utf8_lossy(&start.stderr);
    assert_eq!(start.status.code(), Some(1), "{err}");
    assert!(
        err.contains("could not read the compactions waiting"),
        "{err}"
    );
    let message = p.run("prompt", json!({"prompt": "go on"}));
    let err = String::from_utf8_lossy(&message.stderr);
    assert_eq!(message.status.code(), Some(2), "blocked: {err}");
    assert!(err.contains("make the folder readable"), "{err}");
    let show = nomd_as(p.path(), &p.db, &["show", "1"], "", Some("s"));
    let err = String::from_utf8_lossy(&show.stderr);
    assert!(!show.status.success(), "{err}");
    assert!(
        err.contains("could not read the compactions waiting"),
        "{err}"
    );
    let call = json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1"});
    assert_eq!(p.run("pre-tool-use", call).status.code(), Some(1));
    assert_eq!(p.epoch(), 0);

    mode(0o755);
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(next.contains(MISSED) && next.contains(ALWAYS), "{next}");
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
}

/// #449: a compaction waits for its own database: the session's hooks on
/// another one in the same folder, which does not know the session or
/// does, neither take its mark nor remove it.
#[test]
fn a_compaction_waits_for_its_own_database() {
    let p = Compacting::new();
    let other = p.path().join("other.db");
    ok(p.path(), &other, &["init"]);
    context_of(&p.run("session-start", json!({"source": "startup"})));
    p.failed_compaction();

    // The first does not know the session (and opens it), the second does.
    for n in 0..2 {
        let prompt = json!({"prompt": format!("elsewhere {n}")});
        context_of(&p.run_on(&other, "s", "prompt", &prompt));
        assert_eq!(p.marks().len(), 1, "it still waits");
        assert_eq!(epoch_on(&other, "s"), 0);
    }
    let next = context_of(&p.run("prompt", json!({"prompt": "back"})));
    assert!(next.contains(MISSED), "{next}");
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
    assert_eq!(epoch_on(&other, "s"), 0);
}

/// #449: a compaction whose mark cannot be made (said on stderr) opens
/// its window when its start gets to the database, once.
#[test]
fn a_compaction_whose_mark_cannot_be_made_opens_its_window_at_its_start() {
    let p = Compacting::new();
    context_of(&p.run("session-start", json!({"source": "startup"})));
    // A file where the marks' folder goes.
    std::fs::write(p.path().join("compactions"), "").unwrap();
    let out = p.run("session-start", json!({"source": "compact"}));
    let start = context_of(&out);
    assert!(start.contains(BRIEF), "{start}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could not mark the compaction"), "{err}");
    assert_eq!(p.epoch(), 1);
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(!next.contains(MISSED) && !next.contains(ALWAYS), "{next}");
    assert_eq!(p.epoch(), 1);
}

/// #449: the nomd the agent runs (`CLAUDE_CODE_SESSION_ID`) takes its
/// conversation's compactions too: after one no hook took, an item the
/// conversation got before comes whole again, not as unchanged.
#[test]
fn the_nomd_the_agent_runs_takes_its_conversations_compactions() {
    let p = Compacting::new();
    ok(p.path(), &p.db, &["add", "Write the parser"]);
    context_of(&p.run("session-start", json!({"source": "startup"})));
    let show = || ok_as(p.path(), &p.db, &["show", "1"], "s");
    let unchanged = "unchanged since you got it";
    assert!(!show().contains(unchanged));
    assert!(show().contains(unchanged));
    p.failed_compaction();
    let after = show();
    assert!(
        after.contains("Write the parser") && !after.contains(unchanged),
        "{after}"
    );
    assert_eq!(p.epoch(), 1);
    assert!(p.marks().is_empty());
}

/// #449: the start of a session takes the compactions other sessions left
/// waiting (one whose hooks never reached the database again); one of a
/// session the database does not know goes with nothing to open, and what
/// is not a mark stays. A resume after such a compaction gets its start
/// whole: what the conversation has is what its window has, whichever
/// hook opened the window.
#[test]
fn a_start_takes_the_compactions_other_sessions_left() {
    let p = Compacting::new();
    let startup = json!({"source": "startup"});
    context_of(&p.run_on(&p.db, "s", "session-start", &startup));
    context_of(&p.run_on(&p.db, "t", "session-start", &startup));
    let dir = p.marks_dir();
    std::fs::create_dir_all(dir.join("73.cc")).unwrap();
    for name in ["74.aa", "75.bb", "junk"] {
        std::fs::write(dir.join(name), "").unwrap();
    }

    context_of(&p.run_on(&p.db, "n", "session-start", &startup));
    // "t" ("74"): its compaction opened its window; "u" ("75") is no
    // session; a folder is no mark.
    assert_eq!(epoch_on(&p.db, "t"), 1);
    assert_eq!(p.epoch(), 0);
    assert_eq!(p.marks(), ["73.cc", "junk"]);
    let mut store = open(&p.db);
    assert_eq!(store.attach_session("u").unwrap(), None);
    drop(store);

    let resume = json!({"source": "resume"});
    let t = context_of(&p.run_on(&p.db, "t", "session-start", &resume));
    assert!(t.contains(BRIEF), "compacted, its start comes whole: {t}");
    let s = context_of(&p.run_on(&p.db, "s", "session-start", &resume));
    assert!(!s.contains(BRIEF), "in its window, what is new only: {s}");
}

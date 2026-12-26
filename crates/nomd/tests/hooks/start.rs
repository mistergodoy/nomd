//! The context a start gives, a start still running when the message comes
//! (#700) and one that never came (#257, #707).

use super::*;

/// #244: Claude Code passes a hook's text on whole up to 10,000
/// characters. The start stays under it, and what it left out is named
/// and not recorded.
#[test]
fn the_start_stays_under_claude_codes_limit() {
    let (dir, db) = new_project();
    let d = dir.path();
    let long = "Words of a standing instruction that the owner wants in every session. ".repeat(20);
    for n in 0..10 {
        ok(
            d,
            &db,
            &["rule", "add", &format!("Rule {n}: {long}"), "--always"],
        );
    }
    let cwd = d.to_str().unwrap();
    let (_, last) = recorded_since(&db, 0);
    let start = hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "big", "cwd": cwd}),
    );
    let text = context(&start);
    assert!(
        text.encode_utf16().count() <= nomd_core::context::START_CHARS,
        "{} characters",
        text.encode_utf16().count()
    );
    assert!(text.contains("Rule 0: "), "{text}");
    assert!(!text.contains("Rule 9: "), "{text}");
    assert!(text.contains("list_rules has them"), "{text}");
    let (recorded, _) = recorded_since(&db, last);
    assert_eq!(recorded, text);
}

/// #257: the start never reached the conversation (nomd's SessionStart
/// hook failed or timed out) and the message hook opened the session. The
/// message says so, once per context epoch, before its context, and points
/// to `todo`; the `always` rules come with that context. Without nomd's
/// start hook installed, or after a start that came, no such line.
#[test]
fn a_message_says_when_the_start_never_came() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    ok(d, &db, &["brief", "--set", "A parser for config files."]);
    let cwd = d.to_str().unwrap();
    // The user's own ~/.claude settings stay out of the test.
    let home = [("USERPROFILE", cwd), ("HOME", cwd)];
    let run = |event: &str, input: Value| -> String {
        let out = nomd_env(d, &db, &["hook", event], &input.to_string(), None, &home);
        assert!(
            out.status.success(),
            "hook {event}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        if text.trim().is_empty() {
            return String::new();
        }
        let v: Value = serde_json::from_str(&text).unwrap();
        context(&v).to_owned()
    };
    let prompt = |session: &str, text: &str| {
        run(
            "prompt",
            json!({"session_id": session, "cwd": cwd, "prompt": text}),
        )
    };
    let missed = "did not reach this conversation";

    // No start hook: nothing was meant to start the conversation.
    let plain = prompt("plain", "hello");
    assert!(plain.contains("Answer in Portuguese"), "{plain}");
    assert!(!plain.contains(missed), "{plain}");

    ok(d, &db, &["init", "--hooks"]);
    let (_, last) = recorded_since(&db, 0);
    let first = prompt("failed", "hello");
    assert!(
        first.starts_with("nomd: the start of this session's nomd context did not reach"),
        "{first}"
    );
    assert!(first.contains("Call the nomd tool todo"), "{first}");
    assert!(first.contains("Answer in Portuguese"), "{first}");
    let (recorded, _) = recorded_since(&db, last);
    assert_eq!(recorded, first, "recorded as sent (#103)");
    assert!(!prompt("failed", "and now?").contains(missed), "once");

    // A start that came gave the guide: nothing to say.
    let start = run(
        "session-start",
        json!({"session_id": "fine", "cwd": cwd, "source": "startup"}),
    );
    assert!(start.contains("A parser for config files."), "{start}");
    assert!(!prompt("fine", "hello").contains(missed));
}

/// The marks of the starts of the session whose id is `hex` in hex, in
/// this thread's folder of the user (#700): `start.<id>` and
/// `decided.<id>`, sorted. The notes of its databases are not among them.
fn start_marks(hex: &str) -> Vec<String> {
    let dir = common::state_dir().join("sessions").join(hex);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains('.'))
        .collect();
    names.sort();
    names
}

/// #700: Claude Code's desktop app sends a session's first message on
/// after waiting about 5 s for its start, which may still be running, and
/// a start that ends after the message's hook is held back to the next
/// turn. The message waits for it (its mark in nomd's folder of the user)
/// until the start has written its output: here the start is held after
/// it wrote it, and the message is still waiting; it ends after the start,
/// and nothing says the start did not come. The message's turn stays open:
/// the start closed the turn before. A mark older than the hooks' time
/// limit, left by a start Claude Code killed, is not waited for, and goes.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_message_waits_until_its_sessions_start_has_given_its_context() {
    use std::io::BufRead as _;
    let p = Compacting::new();
    let gates = Gates::new();
    let env = [gates.env()];
    let mut start = p.spawn("s", "session-start", &json!({"source": "startup"}), &env);
    gates.reached("start-decides");
    let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
    gates.reached("message-waits");
    gates.open("start-decides");
    gates.reached("start-ends");
    // The start's output is out, its mark still there, and its decision.
    let mut line = String::new();
    std::io::BufReader::new(start.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let given: Value = serde_json::from_str(&line).unwrap();
    assert!(context(&given).contains(BRIEF), "{line}");
    let marks = start_marks("73");
    assert!(
        marks.len() == 2 && marks[0].starts_with("decided.") && marks[1].starts_with("start."),
        "{marks:?}"
    );
    let dir = common::state_dir().join("sessions").join("73");
    assert_eq!(
        std::fs::read_to_string(dir.join(&marks[0])).unwrap(),
        "give"
    );
    let mut message = message;
    assert!(
        message.try_wait().unwrap().is_none(),
        "the message waits for the start's end"
    );
    gates.open("start-ends");
    let start = start.wait_with_output().unwrap();
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    let message = context_of(&message.wait_with_output().unwrap());
    assert!(!message.contains(MISSED), "{message}");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));
    assert!(p.turn_open("s"));

    // Session "k" ("6b"): a mark left by a start killed a minute ago.
    let dir = common::state_dir().join("sessions").join("6b");
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(dir.join("start.999999")).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    let gates = Gates::new();
    let killed = p.spawn("k", "prompt", &json!({"prompt": "hello"}), &[gates.env()]);
    let killed = context_of(&killed.wait_with_output().unwrap());
    assert!(!gates.was_reached("message-waits"));
    assert!(killed.contains(MISSED), "{killed}");
    assert!(start_marks("6b").is_empty(), "{:?}", start_marks("6b"));
}

/// #700: a start the message waited for no more (here the message stops
/// waiting while the start is held before it decides whether it gives its
/// context) gives nothing: the message said it did not come, and the start,
/// held back by Claude Code to the next turn, would say what was so before
/// that turn. It records nothing as given, so `todo`, where the message
/// sent the agent, brings it as it is then; nor does it give what its
/// maintenance found (review of 0ec07c7: it went out alone, a turn late);
/// and it leaves open the turn the message opened. A start right after (a
/// resume), in the same second as the notice, is whole: it decides by its
/// own mark, not by the clock.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_start_the_message_waited_for_no_more_gives_nothing_and_leaves_the_turn() {
    let p = Compacting::new();
    // Work gone quiet: each start's verify notes it.
    ok(p.path(), &p.db, &["add", "Quiet work"]);
    ok(p.path(), &p.db, &["status", "1", "in_progress"]);
    rusqlite::Connection::open(&p.db)
        .unwrap()
        .execute_batch("UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = 1")
        .unwrap();
    let gates = Gates::new();
    let env = [gates.env()];
    let start = p.spawn("s", "session-start", &json!({"source": "startup"}), &env);
    gates.reached("start-decides");
    let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
    gates.reached("message-waits");
    gates.open("message-gives-up");
    let message = context_of(&message.wait_with_output().unwrap());
    assert!(message.contains(MISSED), "{message}");
    assert!(p.turn_open("s"));

    gates.open("start-ends");
    gates.open("start-decides");
    let late = start.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&late.stderr);
    assert!(err.contains("[stale work]"), "said on stderr: {err}");
    assert_eq!(context_of(&late), "", "nothing at all");
    assert_eq!(p.guides("s"), 0, "not given: todo brings it");
    let logged: String = rusqlite::Connection::open(&p.db)
        .unwrap()
        .query_row(
            "SELECT c.args FROM calls c JOIN sessions s ON s.id = c.session_id
              WHERE s.external_id = 's' AND c.name LIKE 'SessionStart%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(logged.starts_with("late:"), "{logged}");
    assert!(p.turn_open("s"), "the message's turn stays open");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));

    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(resumed.contains(BRIEF), "{resumed}");
    assert!(resumed.contains("[stale work]"), "{resumed}");
    assert_eq!(p.guides("s"), 1);
}

/// #716: the turn of the message that waited for the start no more may end
/// (the Stop hook) before that start gets to decide: the start, late, does
/// not open it again, in a new session or a resumed one. Nor does one that
/// finds the notice given (#707). A turn an earlier process left open is
/// still ended by a resume's start.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_late_start_does_not_open_again_a_turn_that_ended() {
    let p = Compacting::new();
    let stop = || {
        let out = p.run("stop", json!({"stop_hook_active": true}));
        assert!(out.status.success());
        assert!(!p.turn_open("s"), "the Stop hook ended it");
    };
    for source in ["startup", "resume"] {
        let gates = Gates::new();
        let env = [gates.env()];
        let start = p.spawn("s", "session-start", &json!({"source": source}), &env);
        gates.reached("start-decides");
        let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
        gates.reached("message-waits");
        gates.open("message-gives-up");
        context_of(&message.wait_with_output().unwrap());
        assert!(p.turn_open("s"), "{source}");
        stop();
        gates.open("start-ends");
        gates.open("start-decides");
        assert_eq!(context_of(&start.wait_with_output().unwrap()), "");
        assert!(!p.turn_open("s"), "{source}: the turn stays ended");
    }

    // The start that finds the notice given, not waited for.
    let late = p.run("session-start", json!({"source": "startup"}));
    assert_eq!(context_of(&late), "");
    assert!(!p.turn_open("s"));

    // Interrupted: no Stop hook. The next process's start ends the turn.
    context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(p.turn_open("s"));
    context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(!p.turn_open("s"), "left open by an earlier process");
}

/// #700: starts of a session that overlap each have their mark: one that
/// ends does not take the other's, and the message waits for the one still
/// running.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn a_message_waits_for_each_start_of_its_session_still_running() {
    let p = Compacting::new();
    let gates = Gates::new();
    let env = [gates.env()];
    let first = p.spawn("s", "session-start", &json!({"source": "startup"}), &env);
    gates.reached("start-decides");
    let second = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(second.contains(BRIEF), "{second}");
    let marks = start_marks("73");
    assert!(
        marks.len() == 1 && marks[0].starts_with("start."),
        "the first's stays: {marks:?}"
    );
    let message = p.spawn("s", "prompt", &json!({"prompt": "hello"}), &env);
    gates.reached("message-waits");
    gates.open("start-ends");
    gates.open("start-decides");
    context_of(&first.wait_with_output().unwrap());
    let message = context_of(&message.wait_with_output().unwrap());
    assert!(!message.contains(MISSED), "{message}");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));
}

/// #740: of two starts of a session that overlap, the one that records its
/// context last does not give the guide and the brief again: it sees what
/// the other gave since it opened the session, and gives what is new. A
/// compaction's start is whole all the same.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "the test gates are in debug builds only"
)]
fn of_two_starts_at_once_one_gives_the_guide_and_the_brief() {
    let p = Compacting::new();
    for (source, whole) in [("resume", false), ("compact", true)] {
        let given = p.guides("s");
        let gates = Gates::new();
        let env = [gates.env()];
        let first = p.spawn("s", "session-start", &json!({"source": source}), &env);
        gates.reached("start-decides");
        if !whole {
            let second = context_of(&p.run("session-start", json!({"source": "resume"})));
            assert!(second.contains(BRIEF), "{second}");
        }
        gates.open("start-ends");
        gates.open("start-decides");
        let first = context_of(&first.wait_with_output().unwrap());
        assert_eq!(first.contains(BRIEF), whole, "{source}: {first}");
        assert_eq!(first.contains(ALWAYS), whole, "{source}: {first}");
        assert_eq!(p.guides("s"), given + 1, "{source}");
    }
}

/// #707: a start the message hook did not find running (it had not made
/// its mark yet when the message looked, or makes none: no folder of the
/// user) gets to record its context after the message told the
/// conversation it did not come. Claude Code would hold it back to a later
/// turn: it gives nothing and records nothing as given, so `todo`, where
/// the notice sent the agent, brings the start as it is then; nor does it
/// give its notes, and it leaves the message's turn open. A resume after
/// the notice, which the notice is not about, gives its start whole, and
/// no message tells again.
#[test]
fn a_start_that_finds_the_notice_given_gives_nothing() {
    let p = Compacting::new();
    // Work gone quiet: each start's verify notes it.
    ok(p.path(), &p.db, &["add", "Quiet work"]);
    ok(p.path(), &p.db, &["status", "1", "in_progress"]);
    rusqlite::Connection::open(&p.db)
        .unwrap()
        .execute_batch("UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = 1")
        .unwrap();
    // The message first: no start is running yet.
    let message = context_of(&p.run("prompt", json!({"prompt": "hello"})));
    assert!(
        message.contains(MISSED) && message.contains(ALWAYS),
        "{message}"
    );

    let late = p.run("session-start", json!({"source": "startup"}));
    let err = String::from_utf8_lossy(&late.stderr);
    assert!(err.contains("[stale work]"), "said on stderr: {err}");
    assert_eq!(context_of(&late), "", "nothing at all");
    assert_eq!(p.guides("s"), 0, "not given: todo brings it");
    let logged: String = rusqlite::Connection::open(&p.db)
        .unwrap()
        .query_row(
            "SELECT c.args FROM calls c JOIN sessions s ON s.id = c.session_id
              WHERE s.external_id = 's' AND c.name LIKE 'SessionStart%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        logged.starts_with("late:") && logged.contains("told"),
        "{logged}"
    );
    assert!(p.turn_open("s"), "the message's turn stays open");
    assert!(start_marks("73").is_empty(), "{:?}", start_marks("73"));

    let resumed = context_of(&p.run("session-start", json!({"source": "resume"})));
    assert!(
        resumed.contains(BRIEF) && resumed.contains("[stale work]"),
        "{resumed}"
    );
    assert_eq!(p.guides("s"), 1);
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(!next.contains(MISSED), "{next}");
}

/// #707: a message that recorded its notice that the start did not come
/// and ended before writing it (here, nothing reads its output) told the
/// conversation nothing, and the start that found the notice gave nothing:
/// the next message tells it, and only that one.
#[test]
fn a_notice_never_written_is_told_by_the_next_message() {
    let p = Compacting::new();
    let cut = p.spawn_read("s", "prompt", &json!({"prompt": "hello"}), &[], false);
    let cut = cut.wait_with_output().unwrap();
    assert!(!cut.status.success(), "it could not write its output");
    let late = p.run("session-start", json!({"source": "startup"}));
    assert_eq!(context_of(&late), "", "it found the notice");
    let next = context_of(&p.run("prompt", json!({"prompt": "go on"})));
    assert!(next.contains(MISSED), "{next}");
    let after = context_of(&p.run("prompt", json!({"prompt": "and now?"})));
    assert!(!after.contains(MISSED), "once: {after}");
}

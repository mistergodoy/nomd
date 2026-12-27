//! The handoff of a session that ends without one: its draft, and the summary
//! a model writes of the transcript, apart from the hook.

use super::*;

/// #260: `nomd handoff --summary` from a plain terminal, with an agent's
/// session open in the same worktree, goes into a session of its own,
/// ended at once: the agent's handoff is not replaced and its Stop still
/// asks for one. Run by Claude Code with a session not open here, it goes
/// to the newest open one and says so; with none open, apart too.
#[test]
fn a_handoff_from_a_terminal_is_not_the_open_sessions() {
    let (dir, db) = new_project();
    let d = dir.path();
    let input = json!({"session_id": "cc-1", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());
    ok_as(d, &db, &["add", "The agent's task"], "cc-1");

    fn handoff(summary: &str) -> [&str; 5] {
        ["handoff", "--summary", summary, "--next", "a step"]
    }
    let out = ok(d, &db, &handoff("the owner's text"));
    let store = open(&db);
    let conn = store.connection();
    let session = |external: &str| -> i64 {
        conn.query_row(
            "SELECT id FROM sessions WHERE external_id = ?1",
            [external],
            |r| r.get(0),
        )
        .unwrap()
    };
    let agent = session("cc-1");
    let by_summary = |summary: &str| -> (i64, Option<String>, bool) {
        conn.query_row(
            "SELECT id, external_id, ended_at IS NOT NULL FROM sessions WHERE summary = ?1",
            [summary],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let (own, external, ended) = by_summary("the owner's text");
    // #842: in no harness's name, whichever the agent's is.
    assert_eq!(
        out,
        format!(
            "session {own} recorded, a session of its own, already ended: not run by an \
             agent's open session\n"
        )
    );
    assert!(own != agent && external.is_none() && ended, "{out}");
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(
        stop["decision"], "block",
        "the agent's is still due: {stop}"
    );

    // The agent's own: the owner's stays pending, it never got it.
    let out = ok_as(d, &db, &handoff("the agent's text"), "cc-1");
    assert_eq!(out, format!("session {agent} recorded\n"));
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);
    let pending = ok(d, &db, &["handoff"]);
    assert!(
        pending.contains("the owner's text") && pending.contains("the agent's text"),
        "{pending}"
    );

    // Claude Code's, but a session not open here: a guess, said as one.
    let out = nomd_as(d, &db, &handoff("a guess"), "", Some("cc-404"));
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("session {agent} recorded\n")
    );
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .starts_with("nomd: session cc-404 is not open in this database"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Nothing open to guess: apart.
    hook(d, &db, "session-end", input);
    let out = ok_as(d, &db, &handoff("no session"), "cc-404");
    let (apart, external, ended) = by_summary("no session");
    assert!(out.starts_with(&format!("session {apart} recorded, a session of its own")));
    assert!(apart != agent && external.is_none() && ended, "{out}");
}

/// How long the model of [`fake_claude`], `held`, waits to be let go.
const HELD_SECS: u32 = 120;

/// A stand-in for the `claude` CLI: saves the prompt it reads next to
/// itself and answers like `claude -p --output-format json`. `held`, only
/// once the file `go` is next to it; after [`HELD_SECS`] without it, it
/// writes `gave-up` there and answers all the same. On Windows a `.cmd`,
/// as npm installs it: the answer comes from a process under `cmd.exe`.
fn fake_claude(dir: &Path, held: bool) -> std::path::PathBuf {
    let answer = r#"{"is_error":false,"result":"{\"done\": \"Fixed the parser (from the transcript)\", \"next\": \"Ship it\"}"}"#;
    if cfg!(windows) {
        let p = dir.join("fake-claude.cmd");
        let wait = if held {
            format!(
                "set n=0\r\n:wait\r\nif exist \"%~dp0go\" goto answer\r\nset /a n+=1\r\n\
                 if %n% gtr {HELD_SECS} goto late\r\nping -n 2 127.0.0.1 > nul\r\ngoto wait\r\n\
                 :late\r\necho late > \"%~dp0gave-up\"\r\n:answer\r\n"
            )
        } else {
            String::new()
        };
        std::fs::write(
            &p,
            format!("@echo off\r\nfindstr \"^\" > \"%~dp0prompt.txt\"\r\n{wait}echo {answer}\r\n"),
        )
        .unwrap();
        p
    } else {
        let p = dir.join("fake-claude");
        let wait = if held {
            format!(
                "n=0\nwhile [ ! -e \"$d/go\" ]; do\n  n=$((n+1))\n  \
                 if [ $n -gt {HELD_SECS} ]; then echo late > \"$d/gave-up\"; break; fi\n  \
                 sleep 1\ndone\n"
            )
        } else {
            String::new()
        };
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nd=$(dirname \"$0\")\ncat > \"$d/prompt.txt\"\n{wait}echo '{answer}'\n"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }
}

#[test]
fn a_session_that_ends_without_a_handoff_gets_one_from_its_transcript() {
    let (dir, db) = new_project();
    let d = dir.path();
    let transcript = d.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        [
            r#"{"type":"user","message":{"role":"user","content":"fix the parser BOM bug"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Fixed in src/parse.rs."}]}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let fake = fake_claude(d, false);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let input = |extra: Value| {
        let mut v = json!({
            "session_id": "cc-auto",
            "cwd": d.to_str().unwrap(),
            "transcript_path": transcript.to_str().unwrap(),
        });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v.to_string()
    };
    let run = |event: &str, extra: Value| {
        let out = nomd_env(d, &db, &["hook", event], &input(extra), None, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    run("session-start", json!({"source": "startup"}));
    run("prompt", json!({"prompt": "fix the parser BOM bug"}));
    ok_as(d, &db, &["add", "Parser drops BOM", "-k", "bug"], "cc-auto");

    // Another session sees it as open, with what it did so far.
    let other = nomd_env(
        d,
        &db,
        &["hook", "session-start"],
        &json!({"session_id": "cc-other", "cwd": d.to_str().unwrap()}).to_string(),
        None,
        &[],
    );
    let other: Value = serde_json::from_slice(&other.stdout).unwrap();
    let ctx = context(&other);
    assert!(ctx.contains("## other open sessions"), "{ctx}");
    assert!(
        ctx.contains("#1") && ctx.contains("fix the parser BOM bug"),
        "{ctx}"
    );

    // It ends without record_session (the agent forgot, or the user quit).
    run("session-end", json!({"reason": "prompt_input_exit"}));
    let store = open(&db);
    let sid: i64 = store
        .connection()
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-auto'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // The draft handoff is there at once; the model's replaces it in the
    // background.
    let mut s = store.get_session(sid).unwrap().unwrap();
    assert!(s.summary.is_some());
    for _ in 0..200 {
        if s.handoff_source.as_deref() == Some("model") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        s = store.get_session(sid).unwrap().unwrap();
    }
    assert_eq!(s.handoff_source.as_deref(), Some("model"), "{s:?}");
    assert_eq!(
        s.summary.as_deref(),
        Some("Fixed the parser (from the transcript)")
    );
    assert_eq!(s.next_step.as_deref(), Some("Ship it"));
    assert!(s.taken_over_at.is_none(), "pending");

    let prompt = std::fs::read_to_string(d.join("prompt.txt")).unwrap();
    assert!(prompt.contains("user: fix the parser BOM bug"), "{prompt}");
    assert!(
        prompt.contains("assistant: Fixed in src/parse.rs."),
        "{prompt}"
    );
    assert!(
        prompt.contains("created #1"),
        "the draft goes along: {prompt}"
    );
    summary_logged(d, &format!("session {sid}: summarized"));

    // The next session gets it, marked automatic.
    let next = hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "cc-next", "cwd": d.to_str().unwrap()}),
    );
    let ctx = context(&next);
    assert!(ctx.contains("summarized from the transcript"), "{ctx}");
    assert!(ctx.contains("next: Ship it"), "{ctx}");
}

/// Waits for the line `line` in the `summary.log` of the folder `dir`, the
/// last thing a summary writes.
fn summary_logged(dir: &Path, line: &str) {
    let from = std::time::Instant::now();
    loop {
        let log = std::fs::read_to_string(dir.join("summary.log")).unwrap_or_default();
        if log.contains(line) {
            return;
        }
        assert!(
            from.elapsed() < std::time::Duration::from_secs(120),
            "no {line:?} in summary.log: {log:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Session `session` of Claude Code, with its transcript at `transcript`,
/// that recorded an item and was left open, with no model to summarize it.
fn session_with_a_transcript(d: &Path, db: &Path, session: &str, transcript: &Path) {
    let input = json!({
        "session_id": session, "cwd": d, "transcript_path": transcript,
        "source": "startup", "prompt": "fix the parser",
    });
    hook(d, db, "session-start", input.clone());
    hook(d, db, "prompt", input);
    ok_as(d, db, &["add", &format!("Work of {session}")], session);
}

/// The id, the handoff and where it came from of session `session`.
fn handoff_of(db: &Path, session: &str) -> (i64, Option<String>, Option<String>) {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT id, summary, handoff_source FROM sessions WHERE external_id = ?1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

/// #419: a summary that fails (no transcript, a model that fails or says
/// it did, an answer with no JSON) says why in `summary.log` and leaves
/// the draft handoff, and is not tried again.
#[test]
fn a_summary_that_fails_keeps_the_draft_and_says_why() {
    const LOGIN: &str = "Invalid API key: run /login";
    let limited = json!({"is_error": true, "result": "rate limited"}).to_string();
    type Fake<'a> = &'a dyn Fn(&Path) -> std::path::PathBuf;
    let cases: [(&str, bool, Fake<'_>, &str); 4] = [
        (
            "no transcript",
            false,
            &|d| fake_claude(d, false),
            "reading the transcript",
        ),
        (
            "claude fails",
            true,
            &|d| fake_claude_failing(d, LOGIN.as_bytes()),
            LOGIN,
        ),
        (
            "claude says it failed",
            true,
            &|d| fake_claude_printing(d, limited.as_bytes()),
            "claude reported an error: rate limited",
        ),
        (
            "no JSON",
            true,
            &|d| fake_claude_answering(d, "I fixed the parser."),
            "the answer had no JSON",
        ),
    ];
    for (case, transcript, fake, why) in cases {
        let (dir, db) = new_project();
        let d = dir.path();
        let path = d.join("transcript.jsonl");
        if transcript {
            let line = json!({"type": "user", "message": {"content": "fix the parser"}});
            std::fs::write(&path, line.to_string()).unwrap();
        }
        session_with_a_transcript(d, &db, "cc-fail", &path);
        hook(
            d,
            &db,
            "session-end",
            json!({"session_id": "cc-fail", "cwd": d}),
        );
        let (id, draft, source) = handoff_of(&db, "cc-fail");
        assert!(draft.is_some(), "{case}");
        assert_eq!(source.as_deref(), Some("draft"), "{case}");

        let fake = fake(d);
        let env = [
            ("NOMD_SUMMARY", "claude"),
            ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
        ];
        let args = ["summarize-session", &id.to_string()];
        let out = nomd_env(d, &db, &args, "", None, &env);
        assert!(!out.status.success(), "{case}");
        let log = std::fs::read_to_string(d.join("summary.log")).unwrap();
        assert!(
            log.contains(&format!("session {id}: failed: ")) && log.contains(why),
            "{case}: {log}"
        );
        assert_eq!(handoff_of(&db, "cc-fail"), (id, draft, source), "{case}");

        let again = nomd_env(d, &db, &args, "", None, &env);
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(said.contains("nothing to do"), "{case}: {said}");
    }
}

/// #419: a session whose process died, with no SessionEnd, is ended by the
/// next start, which starts its summary.
#[test]
fn a_start_summarizes_the_dead_session_it_ends() {
    let (dir, db) = new_project();
    let d = dir.path();
    let path = d.join("transcript.jsonl");
    let line = json!({"type": "user", "message": {"content": "fix the parser"}});
    std::fs::write(&path, line.to_string()).unwrap();
    session_with_a_transcript(d, &db, "cc-dead", &path);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "UPDATE sessions SET activity_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days');
             UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days');",
        )
        .unwrap();
    let fake = fake_claude(d, false);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let input = json!({"session_id": "cc-next", "cwd": d, "source": "startup"}).to_string();
    let out = nomd_env(d, &db, &["hook", "session-start"], &input, None, &env);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (id, ..) = handoff_of(&db, "cc-dead");
    summary_logged(d, &format!("session {id}: summarized"));
    let (_, summary, source) = handoff_of(&db, "cc-dead");
    assert_eq!(source.as_deref(), Some("model"));
    assert_eq!(
        summary.as_deref(),
        Some("Fixed the parser (from the transcript)")
    );
}

/// #335: the summary the hook leaves running does not hold the hook's
/// stdout and stderr. Claude Code reads them to the end: they close when
/// the hook exits, not when the model answers. Told by the order, not by a
/// limit on the hook's time, which a loaded machine went past (#632): the
/// model answers only once the test, with the hook's output closed, lets
/// it.
#[test]
fn the_summary_left_running_does_not_hold_the_hooks_output() {
    let (dir, db) = new_project();
    let d = dir.path();
    let transcript = d.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        r#"{"type":"user","message":{"role":"user","content":"fix the parser"}}"#,
    )
    .unwrap();
    let fake = fake_claude(d, true);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let run = |event: &str, prompt: Option<&str>| {
        let input = json!({
            "session_id": "cc-slow",
            "cwd": d.to_str().unwrap(),
            "transcript_path": transcript.to_str().unwrap(),
            "prompt": prompt,
        });
        let out = nomd_env(d, &db, &["hook", event], &input.to_string(), None, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run("session-start", None);
    run("prompt", Some("fix the parser"));
    ok_as(d, &db, &["add", "Parser drops BOM", "-k", "bug"], "cc-slow");

    // `nomd_env` reads stdout and stderr to the end, as Claude Code does:
    // held by the model, they would close only once it gave up.
    run("session-end", None);
    let gave_up = d.join("gave-up").exists();
    let (id, _, source) = handoff_of(&db, "cc-slow");
    std::fs::write(d.join("go"), "").unwrap();

    // The summary still ends, and before the directory goes.
    summary_logged(d, &format!("session {id}: summarized"));
    assert_eq!(handoff_of(&db, "cc-slow").2.as_deref(), Some("model"));
    assert!(!gave_up, "the hook's output waited for the model");
    assert_eq!(source.as_deref(), Some("draft"));
}

/// #391: the summary's prompt is filled in one pass. A `{conversation}` in
/// the draft (the user's last message) stays as written, instead of
/// becoming a second copy of the transcript.
#[test]
fn keys_written_in_the_draft_reach_the_summary_as_written() {
    let (dir, db) = new_project();
    let d = dir.path();
    let message = "fill {conversation} and {draft} in one pass";
    let transcript = d.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        [
            json!({"type": "user", "message": {"role": "user", "content": message}}),
            json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "Filled in src/prompt.rs."}]}}),
        ]
        .map(|v| v.to_string())
        .join("\n"),
    )
    .unwrap();
    let fake = fake_claude(d, false);
    let env = [
        ("NOMD_SUMMARY", "claude"),
        ("NOMD_SUMMARY_CMD", fake.to_str().unwrap()),
    ];
    let run = |event: &str, extra: Value| {
        let mut input = json!({
            "session_id": "cc-auto",
            "cwd": d.to_str().unwrap(),
            "transcript_path": transcript.to_str().unwrap(),
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let out = nomd_env(d, &db, &["hook", event], &input.to_string(), None, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run("session-start", json!({"source": "startup"}));
    run("prompt", json!({"prompt": message}));
    ok_as(
        d,
        &db,
        &["add", "Fill prompts in one pass", "-k", "bug"],
        "cc-auto",
    );
    run("session-end", json!({"reason": "prompt_input_exit"}));

    // The summary runs in the background; its line in summary.log ends it.
    let log = || std::fs::read_to_string(d.join("summary.log")).unwrap_or_default();
    for _ in 0..200 {
        if log().ends_with('\n') {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let logged = log();
    assert!(logged.contains(": summarized by "), "{logged}");
    let prompt = std::fs::read_to_string(d.join("prompt.txt")).unwrap();
    assert!(
        prompt.contains(&format!("last request: \"{message}\"")),
        "{prompt}"
    );
    assert_eq!(
        prompt
            .matches("assistant: Filled in src/prompt.rs.")
            .count(),
        1,
        "{prompt}"
    );
}

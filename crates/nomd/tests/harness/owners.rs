//! The session an MCP call works in and who ends it (#644): the one its
//! `_meta` names, with one server for many conversations, many servers in one
//! session, and a hook of the harness that takes it over.

use super::*;

/// Whether each session of `db` ended, by id.
fn ended(db: &Path) -> Vec<(i64, bool)> {
    session_rows(db).iter().map(|r| (r.0, r.2)).collect()
}

/// Whether each session of `db` ended, and what ended it (`ended_by`), by
/// id.
fn ended_by(db: &Path) -> Vec<(i64, bool, Option<String>)> {
    let s = open(db);
    let mut stmt = s
        .connection()
        .prepare("SELECT id, ended_at IS NOT NULL, ended_by FROM sessions ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// #648: one server serves every conversation of its folder in OpenCode,
/// each call naming its session in `_meta` (`ai.opencode/sessionID`; also
/// ChatGPT's `openai/session`): it works in that session, before the
/// session of its environment; one no hook opened is opened under its id
/// (#644). The record of its hooks still comes first (#254, #454): in
/// OpenCode a subagent's, by its own session's id (#651); a call's id under
/// Claude Code's name is not read there.
#[test]
fn an_mcp_call_works_in_the_session_its_meta_names() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D", "E", "F"]);
    let cwd = d.to_str().unwrap();
    for (harness, session) in [
        (Some("opencode"), "ses_a"),
        (Some("opencode"), "ses_b"),
        (None, "cc-x"),
    ] {
        let input = json!({"session_id": session, "cwd": cwd, "source": "startup"});
        hook(d, &db, harness, "session-start", &input);
    }
    let pre = json!({"session_id": "cc-x", "cwd": cwd, "tool_name": "mcp__nomd__claim",
                     "tool_use_id": "toolu_x"});
    hook(d, &db, None, "pre-tool-use", &pre);

    let (mut server, _) = Client::start(
        d,
        &db,
        &["--harness", "opencode"],
        &[("CLAUDE_CODE_SESSION_ID", "cc-x")],
    );
    for (item, meta, holder) in [
        (1, json!({"ai.opencode/sessionID": "ses_b"}), "session-2"),
        (2, json!({"ai.opencode/sessionID": "ses_a"}), "session-1"),
        (3, json!({"openai/session": "ses_b"}), "session-2"),
        // Without one in `_meta`, the newest its harness's hooks opened: the
        // environment's is Claude Code's, inherited from its shell (#655).
        (4, json!({}), "session-2"),
        // One no hook opened is opened under its id (#644), not left for
        // the environment's.
        (5, json!({"ai.opencode/sessionID": "ses_none"}), "session-4"),
        (
            6,
            json!({"claudecode/toolUseId": "toolu_x", "ai.opencode/sessionID": "ses_a"}),
            "session-1",
        ),
    ] {
        let text = server.call("claim", json!({"id": item}), meta.clone());
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{meta}: {text}"
        );
    }
    server.close();
}

/// #655: a harness started from another's shell inherits its variable,
/// which names that one's conversation: the server of `--harness` goes by
/// its own harness's, or nomd's, and passes over the other's.
#[test]
fn a_server_passes_over_the_session_of_another_harness() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D"]);
    let cwd = d.to_str().unwrap();
    for (harness, session) in [(None, "cc-x"), (Some("kimi"), "k-a"), (Some("kimi"), "k-b")] {
        let input = json!({"session_id": session, "cwd": cwd, "source": "startup"});
        hook(d, &db, harness, "session-start", &input);
    }
    let cc = ("CLAUDE_CODE_SESSION_ID", "cc-x");
    let kimi = ("KIMI_CODE_SESSION_ID", "k-a");
    for (item, args, env, holder) in [
        (1, &["--harness", "kimi"][..], &[cc, kimi][..], "session-2"),
        (2, &["--harness", "codex"], &[cc], "session-4"),
        (3, &["--harness", "zcode"], &[cc], "session-1"),
        (
            4,
            &["--harness", "kimi"],
            &[kimi, ("NOMD_SESSION_ID", "k-b")],
            "session-3",
        ),
    ] {
        let (mut server, _) = Client::start(d, &db, args, env);
        let text = server.call("claim", json!({"id": item}), json!({}));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{args:?} {env:?}: {text}"
        );
        server.close();
    }
}

/// #644 (review of #648): with no hook, each conversation one server
/// serves has its own session, however their calls interleave. A session
/// the call's `_meta` names that is not open is opened under that id, as
/// SessionStart would, before the environment's session (which an OpenCode
/// started from Claude Code's shell inherits, #655), and the server ends it
/// when its client goes (#317): its claims released, its handoff its own.
/// A conversation resumed by another server gets its session back,
/// reopened; one a hook keeps open is joined and left to its hooks.
#[test]
fn each_conversation_of_one_server_has_its_own_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D", "E", "F", "G"]);
    let cwd = d.to_str().unwrap();
    // Claude Code's session, open (session-1), whose variable OpenCode
    // inherited.
    let start = json!({"session_id": "cc-x", "cwd": cwd, "source": "startup"});
    hook(d, &db, None, "session-start", &start);
    let env = [("CLAUDE_CODE_SESSION_ID", "cc-x")];
    let oc = |s: &str| json!({"ai.opencode/sessionID": s});
    let claim = |server: &mut Client, item: i64, session: &str, holder: &str| {
        let text = server.call("claim", json!({"id": item}), oc(session));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{session}: {text}"
        );
    };

    let (mut server, _) = Client::start(d, &db, &["--harness", "opencode"], &env);
    claim(&mut server, 1, "ses_a", "session-2");
    claim(&mut server, 2, "ses_b", "session-3");
    claim(&mut server, 3, "ses_a", "session-2");
    claim(&mut server, 4, "ses_b", "session-3");
    claim(&mut server, 5, "cc-x", "session-1");
    for (session, said) in [("ses_b", "B"), ("ses_a", "A")] {
        let args = json!({"summary": format!("{said} did"), "next_step": format!("{said} next")});
        server.call("record_session", args, oc(session));
    }
    server.close();

    let s = open(&db);
    let sessions = || -> Vec<(i64, String, bool, Option<String>)> {
        let mut stmt = s
            .connection()
            .prepare(
                "SELECT id, external_id, ended_at IS NOT NULL, summary FROM sessions ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let held = || -> Vec<(i64, Option<String>)> {
        let mut stmt = s
            .connection()
            .prepare("SELECT id, claimed_by FROM items ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        sessions(),
        [
            (1, "cc-x".into(), false, None),
            (2, "ses_a".into(), true, Some("A did".into())),
            (3, "ses_b".into(), true, Some("B did".into())),
        ]
    );
    let cc = Some("session-1".to_owned());
    assert_eq!(
        held(),
        [
            (1, None),
            (2, None),
            (3, None),
            (4, None),
            (5, cc.clone()),
            (6, None),
            (7, None),
        ]
    );

    // OpenCode again, a new process: the conversation it resumes has its
    // session back; a new one gets one of its own.
    let (mut server, _) = Client::start(d, &db, &["--harness", "opencode"], &env);
    claim(&mut server, 6, "ses_b", "session-3");
    claim(&mut server, 7, "ses_c", "session-4");
    server.close();
    let ended: Vec<(i64, bool)> = sessions().iter().map(|r| (r.0, r.2)).collect();
    assert_eq!(ended, [(1, false), (2, true), (3, true), (4, true)]);
    assert!(
        held()
            .iter()
            .all(|(id, by)| *by == if *id == 5 { cc.clone() } else { None })
    );
}

/// #648 (its review's blocker): the case with nothing to fall back on. No
/// SessionStart of any harness, no session open in the database, no
/// session variable in the environment (`nomd_cmd` takes them all away):
/// two OpenCode conversations whose calls interleave in one server each
/// work in the session their `_meta` names, opened under that id, and the
/// handoff each records is its own, not the other's written over it. With
/// the server of e0625a2, the first call started a session with no id and
/// the second, not finding its own, took that one.
#[test]
fn two_conversations_with_no_hook_and_no_session_keep_their_handoffs_apart() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D"]);
    let oc = |s: &str| json!({"ai.opencode/sessionID": s});
    let (mut server, _) = Client::start(d, &db, &["--harness", "opencode"], &[]);
    for (item, session, holder) in [
        (1, "ses_a", "session-1"),
        (2, "ses_b", "session-2"),
        (3, "ses_a", "session-1"),
    ] {
        let text = server.call("claim", json!({"id": item}), oc(session));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{session}: {text}"
        );
    }
    let handoff = |server: &mut Client, session: &str, said: &str| {
        let args = json!({"summary": format!("{said} did"), "next_step": format!("{said} next")});
        server.call("record_session", args, oc(session));
    };
    handoff(&mut server, "ses_a", "A");
    let text = server.call("claim", json!({"id": 4}), oc("ses_b"));
    assert!(text.starts_with("#4 claimed by session-2"), "{text}");
    handoff(&mut server, "ses_b", "B");
    // A again, after B's handoff: still its own session.
    let text = server.call("claim", json!({"id": 1}), oc("ses_a"));
    assert!(text.contains("session-1"), "{text}");
    server.close();

    let s = open(&db);
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT id, external_id, ended_at IS NOT NULL, summary, next_step
               FROM sessions ORDER BY id",
        )
        .unwrap();
    type Row = (i64, Option<String>, bool, Option<String>, Option<String>);
    let sessions: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let row = |id: i64, ext: &str, said: &str| -> Row {
        (
            id,
            Some(ext.into()),
            true,
            Some(format!("{said} did")),
            Some(format!("{said} next")),
        )
    };
    assert_eq!(sessions, [row(1, "ses_a", "A"), row(2, "ses_b", "B")]);
    let claimed: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM items WHERE claimed_by IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(claimed, 0, "the server ended both, their claims released");
}

/// #644 (review of 3d3fc2a): a conversation resumed in a new server after
/// the one that opened its session died. The session, opened by an MCP
/// server under the id of the call's `_meta`, is still open with its claim
/// (no one ended it); the new server joins it and becomes one of its owners,
/// and ends it when it stops, its claims released, the dead one's included.
/// With 3d3fc2a, the server that joined it did not take it as its own and
/// left it open, the claims held, until `verify --fix` a day later.
#[test]
fn a_session_whose_server_died_is_ended_by_the_server_that_resumed_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let args = ["--harness", "opencode"];

    let (mut a, _) = Client::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    a.kill();
    assert_eq!(ended(&db), [(1, false)]);
    let held = Some("session-1".to_owned());
    assert_eq!(holders(&db), [(1, held.clone()), (2, None), (3, None)]);

    let (mut b, _) = Client::start(d, &db, &args, &[]);
    claim_in(&mut b, 2, "ses_a", "session-1");
    assert_eq!(holders(&db), [(1, held.clone()), (2, held), (3, None)]);
    b.close();
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            true,
            Some("opencode".into()),
            Some("mcp".into())
        )]
    );
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// #644 (review of 3d3fc2a): two servers work in one session at the same
/// time (the conversation resumed in another process while the first
/// runs): server A opens it, server B joins it, and one of them stops
/// (`first`, A or B). The one that stops leaves it open, with every claim,
/// while the other works in it; the last to stop ends it, its claims
/// released.
fn two_servers_in_one_session(first: char) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Client::start(d, &db, &args, &[]);
    let (mut b, _) = Client::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    claim_in(&mut b, 2, "ses_a", "session-1");
    let mut last = if first == 'A' {
        a.close();
        b
    } else {
        b.close();
        a
    };
    assert_eq!(ended(&db), [(1, false)], "{first} stopped first");
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db)[..2], [(1, s1.clone()), (2, s1)]);
    claim_in(&mut last, 3, "ses_a", "session-1");
    last.close();
    assert_eq!(ended(&db), [(1, true)], "{first} stopped first");
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// [`two_servers_in_one_session`], the one that opened the session stopping
/// first. With 3d3fc2a, it ended the session on stopping and released the
/// claims of the other under it.
#[test]
fn a_session_two_servers_work_in_outlives_the_one_that_opened_it() {
    two_servers_in_one_session('A');
}

/// [`two_servers_in_one_session`], the one that opened the session stopping
/// last: the other, which joined it, does not end it under it.
#[test]
fn a_session_two_servers_work_in_outlives_the_one_that_joined_it() {
    two_servers_in_one_session('B');
}

/// #644: a session an MCP server opened under the id of the call's `_meta`
/// and that a hook of the harness then goes on with (its plugin installed
/// meanwhile) is the hooks' from then on: the server keeps working in it,
/// and leaves it open when it stops, for the hooks to end.
#[test]
fn a_session_a_hook_took_over_is_left_to_its_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let (mut server, _) = Client::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut server, 1, "ses_a", "session-1");
    let input = json!({"session_id": "ses_a", "cwd": d.to_str().unwrap(), "prompt": "go on"});
    hook(d, &db, Some("opencode"), "prompt", &input);
    claim_in(&mut server, 2, "ses_a", "session-1");
    server.close();
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db), [(1, s1.clone()), (2, s1)]);
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            false,
            Some("opencode".into()),
            Some("hook".into())
        )]
    );
}

/// #644 (review of 053de1e): a hook of the harness takes the session over
/// in the instant its last server ends it. The server, its client gone,
/// finds no other owner and goes to end the session; the hook's write
/// (played here by the test, in its own transaction, which holds the
/// database's write lock until the server waits on it) makes the hooks who
/// opened it before the server's transaction gets the lock. The server
/// leaves it open, with its claim, to the hooks. With 053de1e, the server
/// read who opened it before waiting, and its update, which looked only at
/// whether it had ended, ended it and released the claim under the hook.
#[test]
fn a_session_a_hook_takes_over_as_its_last_server_ends_it_is_left_to_the_hook() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A"]);
    let (mut server, _) = Client::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut server, 1, "ses_a", "session-1");
    let hook = open(&db);
    let hook = hook.connection();
    hook.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut stopping = server.hang_up();
    // The server gives up its place among the owners, finds none left and
    // waits on the lock to end the session.
    std::thread::sleep(std::time::Duration::from_secs(1));
    hook.execute_batch(
        "UPDATE sessions SET harness = 'opencode', opened_by = 'hook' WHERE external_id = 'ses_a';
         COMMIT",
    )
    .unwrap();
    assert!(stopping.wait().unwrap().success());
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            false,
            Some("opencode".into()),
            Some("hook".into())
        )]
    );
    assert_eq!(holders(&db), [(1, Some("session-1".to_owned()))]);
}

/// #644 (review of 053de1e), the other way round: a hook of the harness
/// goes on with the session its server opened, and the server ends it in
/// the instant between the hook finding it open and taking it over (the
/// server's end played here by the test, in a transaction that holds the
/// database's write lock until the hook waits on it). The hook reads the
/// session again under the lock, finds it ended and reopens it as its own:
/// it is open, the hooks', not ended under a hook that goes on in it.
#[test]
fn a_hook_reopens_the_session_its_last_server_ended_as_the_hook_took_it_over() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A"]);
    let opener = nomd_core::Opener {
        harness: "opencode",
        by: nomd_core::SessionBy::Mcp,
    };
    let mut server = open(&db);
    server.open_session(Some("ses_a"), opener).unwrap();
    server
        .connection()
        .execute_batch("BEGIN IMMEDIATE")
        .unwrap();
    let mut hook = nomd_cmd(d, &db)
        .args(["hook", "--harness", "opencode", "prompt"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"session_id": "ses_a", "cwd": d.to_str().unwrap(), "prompt": "go on"});
    let mut stdin = hook.stdin.take().unwrap();
    stdin.write_all(input.to_string().as_bytes()).unwrap();
    drop(stdin);
    // The hook finds the session open, its server's, and waits on the lock
    // to take it over.
    std::thread::sleep(std::time::Duration::from_secs(1));
    server
        .connection()
        .execute_batch(
            "UPDATE sessions SET ended_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
              WHERE external_id = 'ses_a';
             COMMIT",
        )
        .unwrap();
    let out = hook.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        session_rows(&db),
        [(
            1,
            Some("ses_a".into()),
            false,
            Some("opencode".into()),
            Some("hook".into())
        )]
    );
}

/// #644 (review of 053de1e): server A opens session `ses_a` under the id
/// of its call's `_meta`; server B, started with that id in the
/// environment (`NOMD_SESSION_ID`), works in it with calls that name no
/// session, and becomes one of its owners as one that came by `_meta`
/// does. A stops (`dies`: killed): with B working in it, the session stays
/// open, with every claim, and B, the last, ends it when it stops, the
/// claims released, A's too. With 053de1e, B worked in it without being
/// an owner: A stopping ended it under B, releasing B's claims, and A dead
/// left it open when B stopped.
fn a_server_that_came_by_the_environment_is_an_owner(dies: bool) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Client::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    let (mut b, _) = Client::start(d, &db, &args, &[("NOMD_SESSION_ID", "ses_a")]);
    let unnamed = |b: &mut Client, item: i64| {
        let text = b.call("claim", json!({"id": item}), json!({}));
        assert!(
            text.starts_with(&format!("#{item} claimed by session-1")),
            "{text}"
        );
    };
    unnamed(&mut b, 2);
    if dies {
        a.kill();
    } else {
        a.close();
    }
    assert_eq!(ended(&db), [(1, false)], "A stopped (killed: {dies})");
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db)[..2], [(1, s1.clone()), (2, s1)]);
    unnamed(&mut b, 3);
    b.close();
    assert_eq!(ended(&db), [(1, true)], "A stopped (killed: {dies})");
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// [`a_server_that_came_by_the_environment_is_an_owner`], A stopping first.
#[test]
fn a_session_outlives_its_opener_under_a_server_that_came_by_the_environment() {
    a_server_that_came_by_the_environment_is_an_owner(false);
}

/// [`a_server_that_came_by_the_environment_is_an_owner`], A dying first.
#[test]
fn a_server_that_came_by_the_environment_ends_the_session_of_a_dead_opener() {
    a_server_that_came_by_the_environment_is_an_owner(true);
}

/// #644 (review of 650dd97): the harness's SessionEnd hook ends the
/// session its MCP server opened under the id of the call's `_meta`, with
/// the server still running: the claim is released, and the end is kept as
/// the hook's (`ended_by`). The server, stopping, ends nothing, and the
/// hook's end stays. A server that comes to the session by the environment
/// (`NOMD_SESSION_ID`) finds it over and goes to a session of its own,
/// which it ends as the last of its servers.
#[test]
fn a_session_its_hooks_end_is_kept_as_their_end() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Client::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    let end = json!({"session_id": "ses_a", "cwd": d.to_str().unwrap(), "reason": "exit"});
    hook(d, &db, Some("opencode"), "session-end", &end);
    let hooks = (1, true, Some("hook".to_owned()));
    assert_eq!(ended_by(&db), std::slice::from_ref(&hooks));
    assert_eq!(holders(&db)[0], (1, None));
    a.close();
    assert_eq!(ended_by(&db), std::slice::from_ref(&hooks));

    let (mut b, _) = Client::start(d, &db, &args, &[("NOMD_SESSION_ID", "ses_a")]);
    let text = b.call("claim", json!({"id": 2}), json!({}));
    assert!(text.starts_with("#2 claimed by session-2"), "{text}");
    b.close();
    assert_eq!(ended_by(&db), [hooks, (2, true, Some("mcp".to_owned()))]);
}

/// #644 (review of 053de1e): a server that cannot note itself among the
/// owners of the session (here a folder where its file would go) does not
/// work in it: the call is refused, saying why, and nothing is written;
/// the next call, once it can, goes in as an owner. So the server that
/// opened the session, stopping, leaves it open under the other. With
/// 053de1e, the call went on with the server unnoted: the other one,
/// stopping, ended the session under it and released its claims.
#[test]
fn a_server_that_cannot_note_itself_as_an_owner_works_in_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B"]);
    let args = ["--harness", "opencode"];
    let (mut a, _) = Client::start(d, &db, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    let (mut b, _) = Client::start(d, &db, &args, &[]);
    let blocked = d
        .join("owners")
        .join("state.db")
        .join("1")
        .join(b.pid().to_string());
    std::fs::create_dir_all(&blocked).unwrap();
    let meta = json!({"ai.opencode/sessionID": "ses_a"});
    let refused = b
        .answer("claim", json!({"id": 2}), meta.clone())
        .unwrap_err();
    assert!(
        refused.contains("could not note this MCP server"),
        "{refused}"
    );
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db), [(1, s1.clone()), (2, None)]);
    std::fs::remove_dir(&blocked).unwrap();
    claim_in(&mut b, 2, "ses_a", "session-1");
    a.close();
    assert_eq!(ended(&db), [(1, false)]);
    assert_eq!(holders(&db), [(1, s1.clone()), (2, s1)]);
    b.close();
    assert_eq!(ended(&db), [(1, true)]);
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// #644 (review of 053de1e): two servers given two paths to one database,
/// the database and a link to it (`--db alias.db`), keep one list of the
/// owners of its sessions, by the database's own path: A, by the
/// database, opens the session, B, by the link, works in it, and A stopping
/// leaves it open under B, which ends it. With 053de1e, each kept its own
/// list beside the path it was given, and A ended the session under B,
/// releasing B's claim. Unix only: SQLite on Windows names the database's
/// WAL after the path it was given, without following the link
/// (`winFullPathname`, which reads links only under Cygwin), so two paths
/// there are two databases to it, and the case does not come up; the
/// owners' folder there is tested apart (`owners.rs`).
#[cfg(unix)]
#[test]
fn two_paths_to_one_database_keep_one_list_of_owners() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C"]);
    let alias = d.join("alias.db");
    std::os::unix::fs::symlink(&db, &alias).unwrap();
    let args = ["--harness", "opencode"];
    let (mut a, _) = Client::start(d, &db, &args, &[]);
    let (mut b, _) = Client::start(d, &alias, &args, &[]);
    claim_in(&mut a, 1, "ses_a", "session-1");
    claim_in(&mut b, 2, "ses_a", "session-1");
    a.close();
    assert_eq!(ended(&db), [(1, false)]);
    let s1 = Some("session-1".to_owned());
    assert_eq!(holders(&db)[..2], [(1, s1.clone()), (2, s1)]);
    claim_in(&mut b, 3, "ses_a", "session-1");
    b.close();
    assert_eq!(ended(&db), [(1, true)]);
    assert!(holders(&db).iter().all(|(_, by)| by.is_none()));
}

/// #644 (review of 3d3fc2a), #61, #254: Claude Code's MCP server with no
/// record of the PreToolUse hook and no session in its environment guesses
/// its conversation's session among the ones Claude Code's hooks opened in
/// its worktree, the newest: not a newer one OpenCode's server opened under
/// the id of its conversation, nor one Codex's hooks opened. With none, it
/// opens one of its own. The agent's `nomd handoff` from a Claude Code
/// session that is not open guesses among the sessions some harness's hooks
/// opened, not one an MCP server opened. With 3d3fc2a, both took the newest
/// open session with an id, whoever opened it.
#[test]
fn claude_codes_server_guesses_only_a_session_its_hooks_opened() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = project(d, &["A", "B", "C", "D"]);
    let cwd = d.to_str().unwrap();
    let unrecorded = |server: &mut Client, item: i64, holder: &str| {
        let text = server.call("claim", json!({"id": item}), json!({}));
        assert!(
            text.starts_with(&format!("#{item} claimed by {holder}")),
            "{text}"
        );
    };

    let (mut oc, _) = Client::start(d, &db, &["--harness", "opencode"], &[]);
    claim_in(&mut oc, 1, "ses_a", "session-1");
    // No session of Claude Code's hooks: one of its own, ended when it stops.
    let (mut cc, _) = Client::start(d, &db, &[], &[]);
    unrecorded(&mut cc, 2, "session-2");
    cc.close();

    let start = json!({"session_id": "cc-x", "cwd": cwd, "source": "startup"});
    hook(d, &db, None, "session-start", &start);
    claim_in(&mut oc, 3, "ses_b", "session-4");
    let out = run(
        d,
        &db,
        &["handoff", "--summary", "did", "--next", "next"],
        "",
        &[("CLAUDE_CODE_SESSION_ID", "cc-gone")],
    );
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.starts_with("session 3 recorded"), "{said}");

    let start = json!({"session_id": "cx-y", "cwd": cwd, "source": "startup"});
    hook(d, &db, Some("codex"), "session-start", &start);
    let (mut cc, _) = Client::start(d, &db, &[], &[]);
    unrecorded(&mut cc, 4, "session-3");
    cc.close();
    oc.close();

    let row = |id, ext: &str, ended, harness: &str, by: &str| -> SessionRow {
        (
            id,
            Some(ext.into()),
            ended,
            Some(harness.into()),
            Some(by.into()),
        )
    };
    assert_eq!(
        session_rows(&db),
        [
            row(1, "ses_a", true, "opencode", "mcp"),
            (2, None, true, Some("claude".into()), Some("mcp".into())),
            // Joined, a hook's: left to its hooks.
            row(3, "cc-x", false, "claude", "hook"),
            row(4, "ses_b", true, "opencode", "mcp"),
            row(5, "cx-y", false, "codex", "hook"),
        ]
    );
}

//! The session the calls work in, with nomd's hooks and without them, and what
//! its conversation was already given: the start's context, a compaction, a
//! subagent, the session's log.

use super::*;

/// #296: with no hooks, the session the server opens never gets
/// `activity_at`. Opened more than a day ago and still calling, it is not
/// ended by `verify --fix` (which every other conversation's SessionStart
/// runs), and keeps what it holds.
#[test]
fn a_session_without_hooks_is_alive_while_it_calls() {
    let (dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_item", json!({"title": "held"}));
    c.ok("start", json!({"id": 1}));
    let s = common::open(&db);
    s.connection()
        .execute(
            "UPDATE sessions
                SET started_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-30 hours')",
            [],
        )
        .unwrap();
    let verify = || {
        let out = common::command(env!("CARGO_BIN_EXE_nomd"))
            .args(["verify", "--fix"])
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_DB", &db)
            .current_dir(dir.path())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let report = verify();
    assert!(!report.contains("never ended"), "{report}");
    let session = |s: &Store| -> (Option<String>, Option<String>) {
        s.connection()
            .query_row(
                "SELECT s.ended_at, i.claimed_by FROM sessions s, items i WHERE i.id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    assert_eq!(session(&s), (None, Some("session-1".into())));
    // The same session goes on.
    c.ok("claim", json!({"id": 1}));
    // Killed, the server does not end its session (#317): quiet for a day,
    // verify does.
    c.kill();
    s.connection()
        .execute(
            "UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-25 hours')",
            [],
        )
        .unwrap();
    let report = verify();
    assert!(report.contains("quiet for a day"), "{report}");
    let (ended, held) = session(&s);
    assert!(ended.is_some() && held.is_none(), "{report}");
}

/// #317: with no hooks, the server ends the session it started when its
/// client goes (closes stdin), as SessionEnd would. The next conversation,
/// another process, finds the item the first left in progress free to
/// take, the first's draft as its pending handoff, and no other session
/// open.
#[test]
fn a_server_without_hooks_ends_its_session_when_the_client_goes() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn(&db);
    c.ok("create_item", json!({"title": "Retry the upload"}));
    c.ok("start", json!({"id": 1}));
    c.close();

    let s = common::open(&db);
    type Row = (Option<String>, bool, Option<String>);
    let session = |id: i64| -> Row {
        s.connection()
            .query_row(
                "SELECT external_id, ended_at IS NOT NULL, handoff_source
                   FROM sessions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    };
    let item = || -> (String, Option<String>) {
        s.connection()
            .query_row(
                "SELECT status, claimed_by FROM items WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    assert_eq!(session(1), (None, true, Some("draft".into())));
    assert_eq!(item(), ("in_progress".into(), None));

    let mut c = Client::spawn(&db);
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.contains("pending handoffs:\nsession 1 ") && !todo.contains("other open sessions"),
        "{todo}"
    );
    assert!(
        c.ok("claim", json!({"id": 1}))
            .starts_with("#1 claimed by session-2")
    );
    c.close();
    assert!(session(2).1, "session 2 not ended");
    assert_eq!(item(), ("in_progress".into(), None));
}

/// nomd's SessionStart hook in the worktree `dir`'s settings, as `init
/// --hooks` writes it: exec form (#519).
fn install_start_hook(dir: &Path) {
    install_start_hook_as(
        dir,
        json!({"type": "command", "command": "nomd", "args": ["hook", "session-start"]}),
    );
}

/// nomd's SessionStart hook in the worktree `dir`'s settings, as `hook`.
fn install_start_hook_as(dir: &Path, hook: Value) {
    std::fs::create_dir_all(dir.join(".claude")).unwrap();
    std::fs::write(
        dir.join(".claude").join("settings.local.json"),
        json!({"hooks": {"SessionStart": [{"hooks": [hook]}]}}).to_string(),
    )
    .unwrap();
}

/// With nomd's SessionStart hook installed, the guide comes with the start
/// context: the server's instructions only point to it (#82). In either
/// form: exec, or shell, what `init --hooks` wrote before #519.
#[test]
fn instructions_point_to_the_guide_when_the_start_hook_brings_it() {
    let shell = json!({"type": "command", "command": "nomd hook session-start"});
    for shell_form in [false, true] {
        let (dir, db) = common::new_db();
        if shell_form {
            install_start_hook_as(dir.path(), shell.clone());
        } else {
            install_start_hook(dir.path());
        }

        let mut c = Client::start(&db, None, &[]);
        let init = c.initialize();
        let text = init["result"]["instructions"].as_str().unwrap();
        assert!(text.contains("opens every session"), "{shell_form}: {init}");
        assert!(!text.contains("record_session"), "the guide itself: {init}");
        c.close();
    }
}

/// #833: a SessionStart hook of nomd's for some sources alone (`startup`)
/// leaves a resumed session with no start context: the instructions bring
/// the guide themselves, until the settings files between them cover every
/// source.
#[test]
fn instructions_bring_the_guide_when_the_start_hook_is_partial() {
    let (dir, db) = common::new_db();
    let folder = dir.path().join(".claude");
    std::fs::create_dir_all(&folder).unwrap();
    let hook = json!({"type": "command", "command": "nomd", "args": ["hook", "session-start"]});
    for (file, matcher, whole) in [
        ("settings.local.json", "startup", false),
        ("settings.json", "resume|clear|compact|fork", true),
    ] {
        let settings =
            json!({"hooks": {"SessionStart": [{"matcher": matcher, "hooks": [hook.clone()]}]}});
        std::fs::write(folder.join(file), settings.to_string()).unwrap();
        let mut c = Client::start(&db, None, &[]);
        let init = c.initialize();
        let text = init["result"]["instructions"].as_str().unwrap();
        assert_eq!(text.contains("opens every session"), whole, "{init}");
        assert_eq!(text.contains("record_session"), !whole, "{init}");
        c.close();
    }
}

/// #834: the user's settings are in the folder `CLAUDE_CONFIG_DIR` names,
/// when it is set, and only there; an empty one counts as not set.
#[test]
fn the_start_hook_in_the_users_settings_is_found_where_claude_code_keeps_them() {
    let hook = json!({"type": "command", "command": "nomd", "args": ["hook", "session-start"]});
    let settings = json!({"hooks": {"SessionStart": [{"hooks": [hook]}]}}).to_string();
    // Where the file is (moved or not), the variable, and whether the hook
    // is found.
    for (in_moved, var, found) in [
        (true, "moved", true),
        (true, "", false),
        (false, "moved", false),
        (false, "", true),
    ] {
        // The user's folder, apart from the project's: `.claude` there is not
        // the worktree's.
        let user = tempfile::tempdir().unwrap();
        let (moved, usual) = (user.path().join("moved"), user.path().join(".claude"));
        let folder = if in_moved { &moved } else { &usual };
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("settings.json"), &settings).unwrap();
        let home = user.path().to_str().unwrap();
        let config = if var.is_empty() {
            ""
        } else {
            moved.to_str().unwrap()
        };
        let (_dir, db) = common::new_db();
        let env = [
            ("USERPROFILE", home),
            ("HOME", home),
            ("CLAUDE_CONFIG_DIR", config),
        ];
        let mut c = Client::start(&db, None, &env);
        let init = c.initialize();
        let text = init["result"]["instructions"].as_str().unwrap();
        assert_eq!(
            text.contains("opens every session"),
            found,
            "in the moved folder: {in_moved}, CLAUDE_CONFIG_DIR: {var:?}: {init}"
        );
        c.close();
    }
}

/// `todo` right after the start context (#80): the guide, the brief and
/// the handoffs the hook injected are not sent again, and are not recorded
/// as read.
#[test]
fn todo_does_not_repeat_the_start_context() {
    let (dir, db) = common::new_db();
    install_start_hook(dir.path());
    let mut s = common::open(&db);
    s.set_brief("A parser for config files. Rust.").unwrap();
    s.start_session(Some("cc-old")).unwrap();
    s.record_session("did the parser", "write the hooks")
        .unwrap();
    let old = s.actor().session_id.unwrap();
    s.end_session(None).unwrap();
    // As the SessionStart hook does: the start context, recorded.
    let new = s.start_session(Some("cc-new")).unwrap();
    let start = s
        .context_start(
            nomd_core::context::START_BUDGET,
            &nomd_core::context::DEFAULT_COUNTER,
        )
        .unwrap();
    assert!(
        start.text.contains("next: write the hooks"),
        "{}",
        start.text
    );
    drop(s);

    let mut c = Client::spawn_as(&db, "cc-new");
    let todo = c.ok("todo", json!({}));
    assert!(!todo.contains(GUIDE), "{todo}");
    assert!(!todo.contains("A parser for config files"), "{todo}");
    assert!(
        todo.contains("project: the brief, already in this conversation"),
        "{todo}"
    );
    assert!(!todo.contains("write the hooks"), "{todo}");
    assert!(
        todo.contains(&format!("session {old}: already in this conversation")),
        "{todo}"
    );
    c.close();

    let s = common::open(&db);
    let pulled: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM injections WHERE session_id = ?1 AND origin = 'pulled'",
            [new],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pulled, 0);
}

/// `todo` in a session whose start did not give the brief (#244, #257):
/// opened as the message hook opens one, with Claude Code's id but no
/// start context recorded. The brief comes whole.
#[test]
fn todo_brings_the_brief_the_start_did_not_give() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    s.set_brief("A parser for config files. Rust.").unwrap();
    s.start_session(Some("cc-new")).unwrap();
    drop(s);

    let mut c = Client::spawn_as(&db, "cc-new");
    let todo = c.ok("todo", json!({}));
    assert!(todo.contains("A parser for config files"), "{todo}");
    assert!(!todo.contains("already in this conversation"), "{todo}");
    // Recorded as given (#257): the next call does not send it again.
    let again = c.ok("todo", json!({}));
    assert!(!again.contains("A parser for config files"), "{again}");
    assert!(
        again.contains("project: the brief, already in this conversation"),
        "{again}"
    );
    c.close();
}

/// #257: with nomd's start hook installed, the server's instructions only
/// point to the guide. A conversation that start never reached (the hook
/// failed or timed out, and the message hook opened the session) gets the
/// guide from `todo`, once, recorded as given, with the start's line on
/// the markdown files still to convert (#700); a subagent whose
/// SubagentStart failed gets the subagent's.
#[test]
fn todo_brings_the_guide_the_start_did_not_give() {
    let (dir, db) = common::new_db();
    install_start_hook(dir.path());
    std::fs::write(dir.path().join("NOTES.md"), "# Notes\n\nTo convert.\n").unwrap();
    let mut s = common::open(&db);
    let found = nomd_core::mdarchive::scan(&s, dir.path(), &[]).unwrap();
    let archive_root = s.md_archive_dir().unwrap();
    nomd_core::mdarchive::archive(&mut s, dir.path(), &archive_root, &found).unwrap();
    let md = s.md_pending_line().unwrap().unwrap();
    let sid = s.start_session(Some("cc-new")).unwrap();
    drop(s);

    let mut c = Client::spawn_as(&db, "cc-new");
    let todo = c.ok("todo", json!({}));
    assert!(todo.starts_with(GUIDE), "{todo}");
    assert!(todo.contains(&md), "{todo}");
    let again = c.ok("todo", json!({}));
    assert!(!again.contains(GUIDE), "once: {again}");
    assert!(!again.contains(&md), "once: {again}");

    // A subagent of the session, as the PreToolUse hook records its call.
    pre_tool_use(&db, "cc-new", "toolu_sub", Some("a1"));
    let sub = c.ok_call("todo", json!({}), "toolu_sub");
    assert!(sub.starts_with("nomd: "), "{sub}");
    assert!(sub.contains("You are a subagent"), "{sub}");
    assert!(!sub.contains(GUIDE), "{sub}");
    c.close();

    let s = common::open(&db);
    let pulled: Vec<(Option<String>, String)> = s
        .connection()
        .prepare(
            "SELECT agent, text FROM injections
              WHERE session_id = ?1 AND origin = 'pulled' AND piece = 'guide'
                AND via = 'MCP todo' ORDER BY id",
        )
        .unwrap()
        .query_map([sid], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(pulled.len(), 2, "{pulled:?}");
    assert_eq!(pulled[0], (None, GUIDE.to_owned()));
    assert_eq!(pulled[1].0.as_deref(), Some("a1"));
    assert!(
        sub.starts_with(&pulled[1].1),
        "recorded as sent: {pulled:?}"
    );
}

/// #707: after the message hook's notice that the start did not come,
/// `todo` brings the guide, the brief and the handoffs, each recorded as
/// pulled by it, once. When a start gave them after the notice (a resume),
/// `todo` does not send them again.
#[test]
fn todo_after_the_notice_brings_the_start_unless_a_later_one_gave_it() {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    let (dir, db) = common::new_db();
    install_start_hook(dir.path());
    let mut s = common::open(&db);
    s.set_brief("A parser for config files. Rust.").unwrap();
    s.start_session(Some("cc-old")).unwrap();
    s.record_session("did the parser", "write the hooks")
        .unwrap();
    let old = s.actor().session_id.unwrap();
    s.end_session(None).unwrap();
    let mut told = |session: &str| {
        let id = s.start_session(Some(session)).unwrap();
        s.tell_missed_start(
            "nomd: the start did not reach this conversation",
            &DEFAULT_COUNTER,
        )
        .unwrap();
        s.missed_start_written().unwrap();
        id
    };
    let missed = told("cc-missed");
    let resumed = told("cc-resumed");
    let start = s.context_start(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    assert!(start.text.starts_with(GUIDE), "{}", start.text);
    assert!(start.text.contains("write the hooks"), "{}", start.text);
    drop(s);

    let has_all = |todo: &str| {
        assert!(!todo.contains(GUIDE), "{todo}");
        assert!(!todo.contains("write the hooks"), "{todo}");
        assert!(
            todo.contains("project: the brief, already in this conversation"),
            "{todo}"
        );
        assert!(
            todo.contains(&format!("session {old}: already in this conversation")),
            "{todo}"
        );
    };
    let mut c = Client::spawn_as(&db, "cc-missed");
    let todo = c.ok("todo", json!({}));
    assert!(todo.starts_with(GUIDE), "{todo}");
    assert!(todo.contains("A parser for config files"), "{todo}");
    assert!(todo.contains("write the hooks"), "{todo}");
    assert!(!todo.contains("already in this conversation"), "{todo}");
    has_all(&c.ok("todo", json!({})));
    c.close();
    let mut c = Client::spawn_as(&db, "cc-resumed");
    has_all(&c.ok("todo", json!({})));
    c.close();

    // What `todo` recorded as given, of the start's: (texts, handoffs).
    let s = common::open(&db);
    let pulled = |session: i64| -> (Vec<String>, Vec<i64>) {
        let conn = s.connection();
        let mut texts = conn
            .prepare(
                "SELECT piece FROM injections WHERE session_id = ?1 AND origin = 'pulled'
                    AND via = 'MCP todo' AND target_type = 'text' ORDER BY id",
            )
            .unwrap();
        let mut handoffs = conn
            .prepare(
                "SELECT target_id FROM injections WHERE session_id = ?1 AND origin = 'pulled'
                    AND via = 'MCP todo' AND target_type = 'session' ORDER BY id",
            )
            .unwrap();
        (
            texts
                .query_map([session], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap(),
            handoffs
                .query_map([session], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap(),
        )
    };
    assert_eq!(
        pulled(missed),
        (vec!["guide".to_owned(), "project".to_owned()], vec![old])
    );
    assert_eq!(pulled(resumed), (vec![], vec![]));
}

/// #449: a compaction no hook took (its start failed after marking it,
/// and nomd's PreToolUse hook before the call failed too, which blocks no
/// call, or did not run) is taken by the call itself: `todo` goes by the
/// conversation's new context window and brings the brief again, instead
/// of saying the conversation has it. Whether the hook recorded the call
/// or not.
#[test]
fn a_call_takes_the_compaction_no_hook_took() {
    let (dir, db) = common::new_db();
    let mut s = common::open(&db);
    s.set_brief("A parser for config files. Rust.").unwrap();
    s.start_session(Some("cc-a")).unwrap();
    drop(s);
    // Where the SessionStart hook marks them; "cc-a" in hex.
    let marks = dir.path().join("compactions").join("state.db");
    let compacted = |token: &str| {
        std::fs::create_dir_all(&marks).unwrap();
        std::fs::write(marks.join(format!("63632d61.{token}")), "").unwrap();
    };
    let brief = "A parser for config files";
    let has = "project: the brief, already in this conversation";

    let mut c = Client::spawn_as(&db, "cc-a");
    assert!(c.ok("todo", json!({})).contains(brief));
    assert!(c.ok("todo", json!({})).contains(has));
    compacted("0123abcd");
    let todo = c.ok("todo", json!({}));
    assert!(todo.contains(brief) && !todo.contains(has), "{todo}");
    assert_eq!(std::fs::read_dir(&marks).unwrap().count(), 0);
    assert!(c.ok("todo", json!({})).contains(has), "once");

    // The hook recorded the call before the compaction was marked.
    pre_tool_use(&db, "cc-a", "tu-1", None);
    compacted("4567cdef");
    let todo = c.ok_call("todo", json!({}), "tu-1");
    assert!(todo.contains(brief) && !todo.contains(has), "{todo}");
    assert_eq!(std::fs::read_dir(&marks).unwrap().count(), 0);
    c.close();
}

#[test]
fn server_started_by_claude_code_joins_that_session() {
    let (_dir, db) = common::new_db();
    // Two Claude Code sessions open in the same worktree, as the hooks
    // leave them; without the environment the server would take the newest.
    let mut s = common::open(&db);
    let older = s.start_session(Some("cc-older")).unwrap();
    s.start_session(Some("cc-newer")).unwrap();
    drop(s);

    let mut c = Client::spawn_as(&db, "cc-older");
    c.ok("create_item", json!({"title": "from the older session"}));
    c.close();

    let s = common::open(&db);
    let by: Option<i64> = s
        .connection()
        .query_row(
            "SELECT session_id FROM events
              WHERE target_type = 'item' AND target_id = '1' AND action = 'create'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(by, Some(older));
    // The session it joined is its hooks' to end, not the server's (#317).
    let open: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM sessions WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 2);
}

/// #254: after a `/clear`, Claude Code goes on in another session, but
/// this server's process stays, with the old session in
/// `CLAUDE_CODE_SESSION_ID`. Another conversation in the same worktree
/// started in between, so the newest open session is not this one's. The
/// PreToolUse hook records whose each call is: the call works there,
/// whether the `/clear` ended the old session or not (its SessionEnd may
/// not run).
#[test]
fn after_a_clear_each_call_works_in_the_session_the_hook_recorded() {
    for old_ended in [true, false] {
        let (_dir, db) = common::new_db();
        let mut s = common::open(&db);
        let id = s
            .create_item(nomd_core::NewItem::new(
                nomd_core::Kind::Task,
                "Retry the upload",
            ))
            .unwrap();
        s.start_session(Some("cc-a")).unwrap();
        if old_ended {
            s.end_session(None).unwrap();
        }
        // The /clear's next session, then another conversation's.
        let next = s.start_session(Some("cc-a2")).unwrap();
        s.start_session(Some("cc-b")).unwrap();
        drop(s);

        let mut c = Client::spawn_as(&db, "cc-a");
        pre_tool_use(&db, "cc-a2", "tu-1", None);
        let started = c.ok_call("start", json!({"id": id}), "tu-1");
        assert!(
            started.contains(&format!("claimed by session-{next}")),
            "{started}"
        );
        pre_tool_use(&db, "cc-a2", "tu-2", None);
        c.ok_call("create_item", json!({"title": "after the clear"}), "tu-2");
        pre_tool_use(&db, "cc-a2", "tu-3", None);
        c.ok_call(
            "record_session",
            json!({"summary": "retried the upload", "next_step": "ship it"}),
            "tu-3",
        );
        c.close();

        let s = common::open(&db);
        let query = |sql: &str| -> Vec<String> {
            s.connection()
                .prepare(sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let writers = query(
            "SELECT DISTINCT s.external_id FROM events e JOIN sessions s ON s.id = e.session_id
              WHERE e.target_type = 'item'",
        );
        assert_eq!(writers, ["cc-a2"], "old session ended: {old_ended}");
        let handoffs = query("SELECT external_id FROM sessions WHERE summary IS NOT NULL");
        assert_eq!(handoffs, ["cc-a2"], "old session ended: {old_ended}");
    }
}

/// A subagent shares the session and this server with the main
/// conversation, not what it was given (#146): the PreToolUse hook records
/// which subagent made a call, the server reads the call's id in `_meta`,
/// and `show` gives each conversation the whole item the first time.
#[test]
fn a_subagent_gets_the_whole_item_the_main_conversation_already_has() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    let id = s
        .create_item(nomd_core::NewItem {
            body: Some("the body only a full show has".into()),
            ..nomd_core::NewItem::new(nomd_core::Kind::Task, "Retry the upload")
        })
        .unwrap();
    s.start_session(Some("cc-main")).unwrap();
    drop(s);
    let pre_tool_use = |call: &str, agent: Option<&str>| pre_tool_use(&db, "cc-main", call, agent);

    let mut c = Client::spawn_as(&db, "cc-main");
    let show = json!({"id": id});

    // The main conversation gets it, then only that nothing changed.
    pre_tool_use("tu-1", None);
    assert!(
        c.ok_call("show", show.clone(), "tu-1")
            .contains("the body only")
    );
    pre_tool_use("tu-2", None);
    assert!(
        c.ok_call("show", show.clone(), "tu-2")
            .contains("unchanged since")
    );
    // A subagent has not got it: whole, then unchanged for it.
    pre_tool_use("tu-3", Some("agent-a"));
    let sub = c.ok_call("show", show.clone(), "tu-3");
    assert!(sub.contains("the body only"), "{sub}");
    pre_tool_use("tu-4", Some("agent-a"));
    assert!(
        c.ok_call("show", show.clone(), "tu-4")
            .contains("unchanged since")
    );
    // Another subagent has its own conversation too.
    pre_tool_use("tu-5", Some("agent-b"));
    assert!(
        c.ok_call("show", show.clone(), "tu-5")
            .contains("the body only")
    );
    // What a subagent writes is its own: the main conversation gets the
    // change, the subagent does not get its own change back.
    pre_tool_use("tu-6", Some("agent-a"));
    c.ok_call(
        "set_status",
        json!({"id": id, "status": "in_progress"}),
        "tu-6",
    );
    pre_tool_use("tu-7", None);
    let main = c.ok_call("show", show.clone(), "tu-7");
    assert!(main.contains("status: open -> in_progress"), "{main}");
    c.close();

    let s = common::open(&db);
    let agents: Vec<Option<String>> = s
        .connection()
        // The hints (#221) aside.
        .prepare(
            "SELECT agent FROM injections WHERE origin = 'pulled'
               AND coalesce(piece, '') NOT LIKE 'hint-%' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let a = || Some("agent-a".to_owned());
    assert_eq!(
        agents,
        [None, None, a(), a(), Some("agent-b".to_owned()), None]
    );
    let writer: Option<String> = s
        .connection()
        .query_row(
            "SELECT agent FROM events WHERE field = 'status' ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(writer, a());
}

/// #165: a newer nomd migrates the database while this server runs. The server
/// refuses every call instead of reading or writing a schema it does not know,
/// and says to restart it. #431: while a review round is open, an item a
/// subagent creates is created, with a word on where a finding of the round
/// goes; the main conversation's, or any once the round is closed, comes as
/// before.
#[test]
fn a_subagent_creating_an_item_during_a_round_is_told_where_findings_go() {
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    let review = s
        .create_item(nomd_core::NewItem::new(
            nomd_core::Kind::Task,
            "Review the parser",
        ))
        .unwrap();
    let round = s.open_round(review, None, "orchestrator").unwrap();
    s.start_session(Some("cc-main")).unwrap();
    drop(s);
    let pre_tool_use = |call: &str, agent: Option<&str>| pre_tool_use(&db, "cc-main", call, agent);
    let mut c = Client::spawn_as(&db, "cc-main");
    let note = format!("Review round {round} (for #{review}) is open");

    pre_tool_use("tu-1", Some("agent-a"));
    let sub = c.ok_call(
        "create_item",
        json!({"title": "Lexer drops the last token", "kind": "bug"}),
        "tu-1",
    );
    assert!(sub.starts_with("created #"), "{sub}");
    assert!(sub.contains(&note), "{sub}");
    assert!(sub.contains(&format!("nomd round add {round}")), "{sub}");
    pre_tool_use("tu-2", None);
    let main = c.ok_call(
        "create_item",
        json!({"title": "Release notes for 0.4", "kind": "task"}),
        "tu-2",
    );
    assert!(!main.contains("round"), "{main}");
    c.close();

    let mut s = common::open(&db);
    s.close_round(round, false).unwrap();
    drop(s);
    let mut c = Client::spawn_as(&db, "cc-main");
    pre_tool_use("tu-3", Some("agent-a"));
    let sub = c.ok_call(
        "create_item",
        json!({"title": "Comment parsing is slow", "kind": "debt"}),
        "tu-3",
    );
    assert!(!sub.contains("round"), "{sub}");
    c.close();
}

/// #221: one-line hints where the agent picks its next step, once per
/// conversation: how to start, after showing an open work item; how to
/// close, when work starts.
#[test]
fn hints_come_once_per_conversation() {
    let (_dir, db) = common::new_db();
    let mut c = Client::spawn_as(&db, "conv-221");
    c.ok(
        "create_item",
        json!({"title": "Fix the parser", "kind": "bug"}),
    );
    c.ok("create_item", json!({"title": "Use X", "kind": "decision"}));
    c.ok("create_item", json!({"title": "Write the docs"}));

    // Not for a decision.
    let decision = c.ok("show", json!({"id": 2}));
    assert!(!decision.contains("To work on it"), "{decision}");
    let shown = c.ok("show", json!({"id": 1}));
    assert!(shown.contains("To work on it: start 1"), "{shown}");
    let other = c.ok("show", json!({"id": 3}));
    assert!(!other.contains("To work on it"), "once: {other}");

    let started = c.ok("start", json!({"id": 1}));
    assert!(
        started.contains("When it is done: set_status done with a summary"),
        "{started}"
    );
    let next = c.ok("set_status", json!({"id": 3, "status": "in_progress"}));
    assert!(!next.contains("When it is done"), "once: {next}");
    c.close();
}

/// Every call goes into the session's log (#499), in its conversation:
/// the ones that only read, and those refused by their work or before it
/// (arguments that do not parse), with their arguments and what they
/// failed with or what their answer weighed.
#[test]
fn every_call_goes_into_the_sessions_log() {
    use nomd_core::session_log::Entry;
    let (_dir, db) = common::new_db();
    let mut s = common::open(&db);
    let id = s
        .create_item(nomd_core::NewItem::new(
            nomd_core::Kind::Task,
            "Log the calls",
        ))
        .unwrap();
    let sid = s.start_session(Some("cc-log")).unwrap();
    drop(s);

    let mut c = Client::spawn_as(&db, "cc-log");
    // Whether the call failed.
    let mut call = |tool: &str, args: Value, tu: &str, agent: Option<&str>| -> bool {
        pre_tool_use(&db, "cc-log", tu, agent);
        let resp = c.request(
            "tools/call",
            json!({"name": tool, "arguments": args,
                   "_meta": {"claudecode/toolUseId": tu}}),
        );
        resp.get("error").is_some() || resp["result"]["isError"].as_bool().unwrap_or(false)
    };
    assert!(!call("search", json!({"query": "calls"}), "tu-1", None));
    assert!(!call("show", json!({"id": id}), "tu-2", Some("agent-a")));
    let done = json!({"id": id, "status": "done", "summary": "s", "no_notes": "n"});
    assert!(call("set_status", done, "tu-3", None), "done from open");
    let bad = json!({"id": id, "status": "nonsense"});
    assert!(call("set_status", bad, "tu-4", None));
    assert!(call("show", json!({"id": "not a number"}), "tu-5", None));
    c.close();

    let store = common::open(&db);
    let calls = store.session_calls(sid).unwrap();
    let seen: Vec<(&str, Option<&str>, bool, Option<&str>)> = calls
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.args.as_deref(),
                c.error.is_some(),
                c.agent.as_deref(),
            )
        })
        .collect();
    let show = format!(r#"{{"id":{id}}}"#);
    let done = format!(r#"{{"id":{id},"status":"done","summary":"s","no_notes":"n"}}"#);
    let bad = format!(r#"{{"id":{id},"status":"nonsense"}}"#);
    assert_eq!(
        seen,
        [
            ("search", Some(r#"{"query":"calls"}"#), false, None),
            ("show", Some(show.as_str()), false, Some("agent-a")),
            ("set_status", Some(done.as_str()), true, None),
            ("set_status", Some(bad.as_str()), true, None),
            ("show", Some(r#"{"id":"not a number"}"#), true, None),
        ]
    );
    assert!(calls.iter().all(|c| c.via.as_str() == "mcp"));
    assert!(calls[0].tokens.is_some() && calls[2].tokens.is_none());
    assert!(
        calls[2].error.as_deref().unwrap().contains("in_progress"),
        "{calls:?}"
    );
    // The show comes before the item it gave.
    let log = store.session_log(sid).unwrap();
    let show_call = log
        .iter()
        .position(|e| matches!(e, Entry::Call(c) if c.name == "show"))
        .unwrap();
    let given = log
        .iter()
        .position(|e| matches!(e, Entry::Context(j) if j.target_type == "item"))
        .unwrap();
    assert!(show_call < given, "{log:#?}");
}

/// #539: with no hooks, the first call of a server does the maintenance
/// the SessionStart hook would: the daily backup, and the end of a session
/// whose server was killed, quiet for a day, with its claims. What it
/// cannot repair comes once, in `todo`.
#[test]
fn a_server_without_hooks_does_the_maintenance_of_a_start() {
    let (dir, db) = common::new_db();
    let mut s = common::open(&db);
    create_tasks(&mut s, 2, &["Write the lexer", "Write the parser"]);
    let backups = || {
        std::fs::read_dir(dir.path().join("backups")).map_or(0, |d| {
            d.filter(|f| {
                let name = f.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("daily-")
            })
            .count()
        })
    };
    let mut dead = Client::spawn(&db);
    // A health check opens no session, and does nothing.
    assert_eq!(backups(), 0);
    dead.ok("start", json!({"id": 1}));
    assert_eq!(backups(), 1);
    dead.kill();
    // Two days later; and work in progress no one touched for a month.
    s.set_status(2, nomd_core::Status::InProgress, None)
        .unwrap();
    s.connection()
        .execute_batch(
            "UPDATE sessions SET started_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days'),
                                 activity_at = NULL;
             UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days');
             UPDATE items SET updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-30 days')
              WHERE id = 2;",
        )
        .unwrap();
    assert_eq!(
        s.get_item(1).unwrap().claimed_by.as_deref(),
        Some("session-1")
    );

    let mut c = Client::spawn(&db);
    c.ok("claim", json!({"id": 1}));
    assert!(s.get_session(1).unwrap().unwrap().ended_at.is_some());
    assert_eq!(
        s.get_item(1).unwrap().claimed_by.as_deref(),
        Some("session-2")
    );
    let todo = c.ok("todo", json!({}));
    assert!(
        todo.contains("## needs attention (nomd verify)") && todo.contains("[stale work]"),
        "{todo}"
    );
    let again = c.ok("todo", json!({}));
    assert!(!again.contains("needs attention"), "{again}");
    c.close();
}

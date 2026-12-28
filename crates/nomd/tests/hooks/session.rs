//! The life of a session through its hooks: whose each write is (the main
//! conversation's, a subagent's, nomd's own), the end of a turn, the session's
//! log and the numbers of `nomd stats`.

use super::*;

/// A subagent's conversation starts with the subagent guide, recorded as
/// its own; when it stops, its claims go (#150).
#[test]
fn a_subagent_gets_its_guide_and_its_claims_end_with_it() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let sub = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-1",
                     "agent_type": "general-purpose"});
    let out = hook(d, &db, "subagent-start", sub.clone());
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "SubagentStart");
    assert!(context(&out).contains("You are a subagent"), "{out}");
    // No review round open: no word of rounds (#431).
    assert!(!context(&out).contains("round"), "{out}");
    // With one open, where its findings go; closed, nothing again.
    ok(d, &db, &["round", "open", "--for", "1"]);
    let other = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-2",
                       "agent_type": "general-purpose"});
    let out = hook(d, &db, "subagent-start", other.clone());
    assert!(
        context(&out).contains(
            "- Review round 1 (for #1) is open: if you review for it, each finding goes to \
             `nomd round add 1`"
        ),
        "{out}"
    );
    ok(d, &db, &["round", "close", "1"]);
    // A refactoring one (#904): where its script is, too.
    ok(
        d,
        &db,
        &["round", "open", "--for", "1", "--kind", "refactor"],
    );
    let out = hook(d, &db, "subagent-start", other.clone());
    assert!(
        context(&out).contains(
            "- Refactoring round 2 (for #1) is open: if you work for it, `nomd round guide 2` \
             says what to look for; each finding goes to `nomd round add 2`"
        ),
        "{out}"
    );
    ok(d, &db, &["round", "close", "2"]);
    assert!(!context(&hook(d, &db, "subagent-start", other)).contains("round"));
    // Without an agent id (never sent so): nothing.
    assert_eq!(
        hook(
            d,
            &db,
            "subagent-start",
            json!({"session_id": "claude-1", "cwd": cwd})
        ),
        Value::Null
    );

    let mut s = open(&db);
    let (sid, agent): (i64, Option<String>) = s
        .connection()
        .query_row(
            "SELECT session_id, agent FROM injections WHERE via = 'SubagentStart'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(agent.as_deref(), Some("agent-1"));
    s.claim(1, &nomd_core::conversation_holder(sid, Some("agent-1")))
        .unwrap();
    drop(s);

    assert_eq!(hook(d, &db, "subagent-stop", sub), Value::Null);
    let s = open(&db);
    assert_eq!(s.get_item(1).unwrap().claimed_by, None);
}

/// #285: the start of a session ends a dead one and releases its claims,
/// and the end of a session releases its own. Neither is the work of the
/// session whose hook did it: one that only answered a question is not
/// asked for a handoff and leaves none, and one resumed with nothing new
/// is not asked again and keeps the handoff that names what it held.
#[test]
fn what_nomd_writes_in_a_sessions_name_is_not_its_work() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    let input = |session: &str, extra: Value| {
        let mut v = json!({"session_id": session, "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let startup = json!({"source": "startup"});
    let end = json!({"reason": "prompt_input_exit"});
    let handoff = |session: &str| -> (Option<String>, Option<String>) {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.query_row(
            "SELECT summary, next_step FROM sessions WHERE external_id = ?1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };

    // A session takes #1 and dies; two days go by.
    hook(
        d,
        &db,
        "session-start",
        input("claude-dead", startup.clone()),
    );
    let mut s = open(&db);
    let dead = s.attach_session("claude-dead").unwrap().unwrap();
    s.claim(1, &session_holder(dead)).unwrap();
    s.connection()
        .execute_batch(&format!(
            "UPDATE sessions SET activity_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days')
              WHERE id = {dead};
             UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days')
              WHERE session_id = {dead};"
        ))
        .unwrap();
    drop(s);

    // The next one only asks a question; its start ends the dead one.
    hook(d, &db, "session-start", input("claude-new", startup));
    let q = json!({"prompt": "what does verify check?"});
    hook(d, &db, "prompt", input("claude-new", q));
    assert_eq!(
        hook(d, &db, "stop", input("claude-new", json!({}))),
        Value::Null
    );
    hook(d, &db, "session-end", input("claude-new", end.clone()));
    assert_eq!(handoff("claude-new"), (None, None));
    let (_, next) = handoff("claude-dead");
    let next = next.unwrap();
    assert!(next.contains("continue #1"), "{next}");

    // The dead one is resumed and only answers a question.
    let resume = json!({"source": "resume"});
    hook(d, &db, "session-start", input("claude-dead", resume));
    let q = json!({"prompt": "where were we?"});
    hook(d, &db, "prompt", input("claude-dead", q));
    assert_eq!(
        hook(d, &db, "stop", input("claude-dead", json!({}))),
        Value::Null
    );
    hook(d, &db, "session-end", input("claude-dead", end));
    assert_eq!(handoff("claude-dead").1.as_deref(), Some(next.as_str()));
}

/// The PreToolUse hook on nomd's tools records which conversation makes
/// each call, the main one's too (#146, #254); the end of a subagent, or
/// of the session, deletes the record of its calls (#336).
#[test]
fn every_nomd_call_is_recorded_until_its_conversation_ends() {
    let (dir, db) = new_project();
    let d = dir.path();
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let call = |session: &str, id: Option<&str>, agent: Option<&str>| {
        let mut input = json!({"session_id": session, "cwd": cwd,
                               "tool_name": "mcp__nomd__show", "tool_input": {"id": 1}});
        if let Some(id) = id {
            input["tool_use_id"] = json!(id);
        }
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
            input["agent_type"] = json!("general-purpose");
        }
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    call("claude-1", Some("tu-main"), None);
    call("claude-1", Some("tu-sub"), Some("agent-1"));
    // A session the hooks did not open, or a call without an id: nothing.
    call("unknown", Some("tu-other"), None);
    call("claude-1", None, None);
    let calls = || -> Vec<(String, Option<String>)> {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.prepare(
            "SELECT t.tool_use_id || ' ' || s.external_id, t.agent_id
               FROM tool_calls t JOIN sessions s ON s.id = t.session_id
              ORDER BY t.tool_use_id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(
        calls(),
        [
            ("tu-main claude-1".to_owned(), None),
            ("tu-sub claude-1".to_owned(), Some("agent-1".to_owned())),
        ]
    );
    let sub = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-1"});
    assert_eq!(hook(d, &db, "subagent-stop", sub), Value::Null);
    assert_eq!(calls(), [("tu-main claude-1".to_owned(), None)]);
    hook(
        d,
        &db,
        "session-end",
        json!({"session_id": "claude-1", "cwd": cwd, "reason": "clear"}),
    );
    assert_eq!(calls(), []);
}

/// #525: the nomd a subagent runs in the shell is that subagent's. The
/// hook before the command records whose each run of nomd in it is, and
/// the nomd takes it by its command line: what it gives goes to the
/// subagent's conversation (the main one still gets the item whole), and
/// its line in the session's log names the subagent. Without a record (no
/// hook on shell commands), the main conversation's, as before; a record
/// whose nomd never ran goes with its subagent.
#[test]
fn the_nomd_a_subagent_runs_in_the_shell_is_its_conversation() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let before = |agent: Option<&str>, tool: &str, command: &str| {
        let mut input = json!({"session_id": "claude-1", "cwd": cwd, "tool_name": tool,
                               "tool_input": {"command": command}, "tool_use_id": "toolu_1"});
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
            input["agent_type"] = json!("general-purpose");
        }
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    let show = || ok_as(d, &db, &["show", "1"], "claude-1");
    let rows = || -> i64 {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT count(*) FROM shell_calls", [], |r| r.get(0))
            .unwrap()
    };

    before(
        Some("agent-1"),
        "Bash",
        "cd /x && nomd show 1 2>&1 | head -40",
    );
    assert_eq!(rows(), 1);
    let whole = show();
    assert!(whole.contains("Parser drops BOM"), "{whole}");
    assert_eq!(rows(), 0, "taken by the nomd it started");
    // The subagent has it now: only what changed.
    before(Some("agent-1"), "Bash", "nomd show 1");
    let again = show();
    assert!(again.len() < whole.len(), "{again}");
    // The main conversation never got it (no record: its own command).
    assert_eq!(show(), whole);
    // Another subagent, in PowerShell.
    before(
        Some("agent-2"),
        "PowerShell",
        "& nomd show 1 | Select-Object -First 5",
    );
    assert_eq!(show(), whole);

    let c = rusqlite::Connection::open(&db).unwrap();
    let agents: Vec<Option<String>> = c
        .prepare("SELECT agent FROM calls WHERE via = 'cli' ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let (one, two) = (Some("agent-1".to_owned()), Some("agent-2".to_owned()));
    assert_eq!(agents, [one.clone(), one, None, two]);

    // A run of nomd that never ran goes with its subagent.
    before(Some("agent-3"), "Bash", "false && nomd ls");
    assert_eq!(rows(), 1);
    let sub = json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-3"});
    assert_eq!(hook(d, &db, "subagent-stop", sub), Value::Null);
    assert_eq!(rows(), 0);
}

/// #720: two conversations wait to run the same line, one that has the
/// item and one that never got it. Whichever nomd runs first, both give the
/// item whole; the next line, of one alone, only what changed.
#[test]
fn two_conversations_with_the_same_line_get_the_item_whole() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let before = |agent: &str, command: &str| {
        let input = json!({"session_id": "claude-1", "cwd": cwd, "tool_name": "Bash",
                           "tool_input": {"command": command}, "tool_use_id": "toolu_1",
                           "agent_id": agent, "agent_type": "general-purpose"});
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    let run = |args: &[&str]| ok_as(d, &db, args, "claude-1");
    let show = || run(&["show", "1"]);

    before("agent-1", "nomd show 1");
    let whole = show();
    before("agent-1", "nomd show 1");
    assert!(show().len() < whole.len(), "agent-1 has it");

    // The row left for the second nomd is agent-1's, which has the item.
    before("agent-1", "nomd show 1");
    before("agent-2", "nomd show 1");
    assert_eq!(show(), whole);
    assert_eq!(show(), whole, "the second sees one row, marked");
    // The first nomd takes the row of the one that has it.
    before("agent-3", "nomd show 1");
    before("agent-1", "nomd show 1");
    assert_eq!(show(), whole);
    assert_eq!(show(), whole);
    // One alone again.
    before("agent-1", "nomd show 1");
    assert!(show().len() < whole.len());

    // `start` too: the item whole, with its body.
    ok(d, &db, &["add", "Lexer", "--body", "loses the last token"]);
    before("agent-1", "nomd show 2");
    run(&["show", "2"]);
    before("agent-2", "nomd start 2");
    before("agent-1", "nomd start 2");
    let started = run(&["start", "2"]);
    assert!(started.contains("loses the last token"), "{started}");
}

/// #819: the row of a subagent that ended is taken as the main
/// conversation's; what its nomd gives does not count as given to that one,
/// which never got it.
#[test]
fn what_an_ambiguous_line_gives_does_not_count_as_given() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["add", "Parser drops BOM"]);
    let cwd = d.to_str().unwrap();
    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "claude-1", "cwd": cwd, "source": "startup"}),
    );
    let before = |agent: Option<&str>| {
        let mut input = json!({"session_id": "claude-1", "cwd": cwd, "tool_name": "Bash",
                               "tool_input": {"command": "nomd show 1"},
                               "tool_use_id": "toolu_1"});
        if let Some(agent) = agent {
            input["agent_id"] = json!(agent);
            input["agent_type"] = json!("general-purpose");
        }
        assert_eq!(hook(d, &db, "pre-tool-use", input), Value::Null);
    };
    let show = || ok_as(d, &db, &["show", "1"], "claude-1");

    before(Some("agent-1"));
    before(Some("agent-2"));
    let whole = show();
    hook(
        d,
        &db,
        "subagent-stop",
        json!({"session_id": "claude-1", "cwd": cwd, "agent_id": "agent-1",
               "agent_type": "general-purpose"}),
    );
    assert_eq!(show(), whole, "agent-2's, by the row left to the main one");

    // Neither the main conversation nor agent-2 counts as having it.
    for agent in [None, Some("agent-2")] {
        before(agent);
        assert_eq!(show(), whole, "{agent:?} is given it for the first time");
        before(agent);
        assert!(show().len() < whole.len(), "{agent:?} has it now");
    }
}

#[test]
fn session_lifecycle() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["rule", "add", "Answer in Portuguese", "--always"]);
    ok(
        d,
        &db,
        &["add", "Parser drops BOM", "--body", "seen on Windows files"],
    );
    ok(d, &db, &["brief", "--set", "A parser for config files."]);
    let cwd = d.to_str().unwrap();
    let input = |extra: Value| {
        let mut v = json!({"session_id": "claude-1", "cwd": cwd});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };

    let start = hook(d, &db, "session-start", input(json!({"source": "startup"})));
    assert_eq!(start["hookSpecificOutput"]["hookEventName"], "SessionStart");
    assert!(context(&start).contains("Answer in Portuguese"), "{start}");
    assert!(
        context(&start).contains("A parser for config files"),
        "{start}"
    );

    let p = hook(d, &db, "prompt", input(json!({"prompt": "look at #1"})));
    assert_eq!(p["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    assert!(context(&p).contains("seen on Windows files"), "{p}");
    assert!(
        !context(&p).contains("Answer in Portuguese"),
        "already given: {p}"
    );
    assert_eq!(
        hook(d, &db, "prompt", input(json!({"prompt": "look at #1"}))),
        Value::Null,
        "nothing new"
    );

    // A resume keeps the conversation (#83): the guide, the brief and what
    // was given are not sent again; a rule added since is.
    assert_eq!(
        hook(d, &db, "session-start", input(json!({"source": "resume"}))),
        Value::Null,
        "resume: nothing new"
    );
    ok(d, &db, &["rule", "add", "Keep commits small", "--always"]);
    let resumed = hook(d, &db, "session-start", input(json!({"source": "resume"})));
    let r = context(&resumed);
    assert!(r.contains("Keep commits small"), "{resumed}");
    assert!(
        !r.contains("Answer in Portuguese")
            && !r.contains("A parser for config files")
            && !r.contains("memory lives in the nomd database"),
        "{resumed}"
    );

    // Nothing written yet: Stop lets the agent stop.
    assert_eq!(hook(d, &db, "stop", input(json!({}))), Value::Null);

    // The MCP server of the same worktree joins the hook's session; its
    // writes make Stop ask for a handoff.
    let mut mcp = open(&db);
    let sid = mcp.ensure_session().unwrap();
    let id = mcp.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    mcp.claim(id, &session_holder(sid)).unwrap();
    let stop = hook(d, &db, "stop", input(json!({})));
    assert_eq!(stop["decision"], "block", "{stop}");
    let reason = stop["reason"].as_str().unwrap();
    assert!(reason.contains("record_session"));
    assert!(!reason.contains("  "), "runs of spaces in {reason:?}");
    assert_eq!(
        hook(d, &db, "stop", input(json!({"stop_hook_active": true}))),
        Value::Null,
        "no loop"
    );
    mcp.record_session("did x", "do y").unwrap();
    assert_eq!(hook(d, &db, "stop", input(json!({}))), Value::Null);

    // After a compaction the start context comes back in full.
    let again = hook(d, &db, "session-start", input(json!({"source": "compact"})));
    assert!(context(&again).contains("Answer in Portuguese"), "{again}");
    assert!(
        context(&again).contains("A parser for config files"),
        "{again}"
    );

    hook(
        d,
        &db,
        "session-end",
        input(json!({"reason": "prompt_input_exit"})),
    );
    let s = mcp.get_session(sid).unwrap().unwrap();
    assert!(s.ended_at.is_some());
    assert_eq!(mcp.get_item(id).unwrap().claimed_by, None, "claim released");

    // Each entry says what brought it: the hook with its source, and the
    // message a prompt entry answered.
    let via: Vec<(String, Option<String>)> = mcp
        .connection()
        .prepare("SELECT via, message FROM injections WHERE session_id = ?1 ORDER BY id")
        .unwrap()
        .query_map([sid], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let first = |v: &str| via.iter().find(|(w, _)| w == v).cloned();
    assert_eq!(
        first("SessionStart startup"),
        Some(("SessionStart startup".into(), None)),
        "{via:?}"
    );
    assert_eq!(
        first("UserPromptSubmit"),
        Some(("UserPromptSubmit".into(), Some("look at #1".into()))),
        "{via:?}"
    );
    assert!(first("SessionStart resume").is_some(), "{via:?}");
    assert!(first("SessionStart compact").is_some(), "{via:?}");
}

/// A /clear gives the agent no turn: the handoff must already be current,
/// so a commit after it is asked for at the end of the turn, like a write.
#[test]
fn stop_asks_for_a_handoff_after_a_commit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    new_repo(d, "main");
    git(d, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(d, &db, &["init"]);
    let input = json!({"session_id": "cc-commit", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());

    // Files changed, nothing committed: no handoff asked for.
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);

    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "second"]);
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    assert!(stop["reason"].as_str().unwrap().contains("committed"));

    // The agent records it (here through the CLI): HEAD is covered.
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "did a", "--next", "do b"],
        "cc-commit",
    );
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);

    // Another commit asks again.
    git(d, &["commit", "-q", "--allow-empty", "-m", "third"]);
    assert_eq!(hook(d, &db, "stop", input.clone())["decision"], "block");
}

/// What a subagent still running writes asks for no handoff (#703): the
/// turns that end meanwhile are not held for it, and the one after it
/// stops is, once. The main conversation's own writes ask at once, and a
/// subagent whose process died is not running once the session is resumed.
#[test]
fn a_running_subagents_writes_ask_for_the_handoff_when_it_stops() {
    let (dir, db) = new_project();
    let d = dir.path();
    let input = |extra: Value| {
        let mut v = json!({"session_id": "cc-sub", "cwd": d.to_str().unwrap()});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let agent = |event: &str, id: &str| {
        hook(
            d,
            &db,
            event,
            input(json!({"agent_id": id, "agent_type": "general-purpose"})),
        );
    };
    let write = |agent: Option<&str>, title: &str| {
        let mut s = open(&db);
        s.attach_session("cc-sub").unwrap().unwrap();
        s.set_agent(agent.map(str::to_owned));
        s.create_item(NewItem::new(Kind::Task, title)).unwrap();
    };
    let handoff = || {
        ok_as(
            d,
            &db,
            &["handoff", "--summary", "started them", "--next", "wait"],
            "cc-sub",
        );
    };
    let asked = || hook(d, &db, "stop", input(json!({})))["decision"] == "block";

    hook(d, &db, "session-start", input(json!({"source": "startup"})));
    agent("subagent-start", "a1");
    agent("subagent-start", "a2");
    write(None, "main's");
    write(Some("a1"), "a1's first");
    assert!(asked(), "the main conversation wrote");
    handoff();
    write(Some("a1"), "a1's second");
    write(Some("a2"), "a2's");
    assert!(!asked(), "only running subagents wrote");

    // One stops, the other goes on.
    agent("subagent-stop", "a1");
    assert!(asked(), "a1 is done");
    handoff();
    assert!(!asked());

    // Resumed, it runs again.
    agent("subagent-start", "a1");
    write(Some("a1"), "a1's third");
    assert!(!asked());
    // A compaction ends no subagent.
    hook(d, &db, "session-start", input(json!({"source": "compact"})));
    assert!(!asked());
    agent("subagent-stop", "a1");
    assert!(asked());
    handoff();

    // The process dies with a2 running: resumed, what it wrote is due.
    write(Some("a2"), "a2's last");
    assert!(!asked());
    hook(d, &db, "session-start", input(json!({"source": "resume"})));
    assert!(asked());
}

/// The turn that leaves an item waiting on the owner ends with it shown
/// to them (#554, decision #591): a `systemMessage` with the question and
/// its alternatives, beside the handoff request when there is one, once:
/// the next Stop does not show it again, and an answered item is not shown.
#[test]
fn stop_shows_the_owner_what_the_turn_left_waiting_on_them() {
    let (dir, db) = new_project();
    let d = dir.path();
    let input = json!({"session_id": "cc-ask", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());
    ok(d, &db, &["add", "Pick a storage"]);
    ok(d, &db, &["add", "Pick a name"]);
    let ask = |id: &str, q: &str| {
        ok_as(d, &db, &["start", id], "cc-ask");
        ok_as(
            d,
            &db,
            &[
                "status",
                id,
                "awaiting_owner",
                "--reason",
                q,
                "--choice",
                "SQLite: one file",
                "--choice",
                "Postgres",
            ],
            "cc-ask",
        );
    };
    ask("1", "Which storage?");

    // With the handoff request: both, the request to the agent.
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    let shown = stop["systemMessage"].as_str().unwrap();
    assert!(
        shown.starts_with(
            "nomd: waiting on you:\n#1 Pick a storage: Which storage? (a) SQLite; b) Postgres)\n"
        ),
        "{shown}"
    );
    assert!(shown.contains("nomd answer"), "{shown}");
    assert!(!stop["reason"].as_str().unwrap().contains("waiting on you"));
    // The agent's next stop: shown already.
    let mut again = input.clone();
    again["stop_hook_active"] = json!(true);
    assert_eq!(hook(d, &db, "stop", again), Value::Null);

    // Without the handoff request: the notice alone, for this turn's
    // question; an answered one is not shown.
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "asked", "--next", "wait"],
        "cc-ask",
    );
    ask("2", "Which name?");
    ok(d, &db, &["answer", "1", "b"]);
    ok_as(
        d,
        &db,
        &["handoff", "--summary", "asked again", "--next", "wait"],
        "cc-ask",
    );
    let stop = hook(d, &db, "stop", input.clone());
    assert!(stop.get("decision").is_none(), "{stop}");
    let shown = stop["systemMessage"].as_str().unwrap();
    assert!(shown.contains("#2 Pick a name: Which name?"), "{shown}");
    assert!(!shown.contains("#1"), "{shown}");
    assert_eq!(hook(d, &db, "stop", input), Value::Null);
}

#[test]
fn cli_run_by_the_agent_belongs_to_its_session() {
    let (dir, db) = new_project();
    let d = dir.path();
    let input = json!({"session_id": "cc-1", "cwd": d.to_str().unwrap()});
    hook(d, &db, "session-start", input.clone());

    ok(d, &db, &["add", "typed by a person"]);
    ok_as(d, &db, &["add", "added by the agent"], "cc-1");
    ok_as(d, &db, &["add", "unknown session"], "cc-404");
    // `context` only previews: it joins nothing and records nothing.
    ok_as(d, &db, &["context", "--prompt", "#1"], "cc-1");
    ok_as(d, &db, &["show", "1"], "cc-1");

    let store = open(&db);
    let conn = store.connection();
    let sid: i64 = conn
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let creator = |item: i64| -> Option<i64> {
        conn.query_row(
            "SELECT session_id FROM events
              WHERE target_type = 'item' AND target_id = ?1 AND action = 'create'",
            [item.to_string()],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        (creator(1), creator(2), creator(3)),
        (None, Some(sid), None)
    );
    let recorded: Vec<(String, i64, String)> = conn
        .prepare(
            "SELECT origin, target_id, via FROM injections
              WHERE session_id = ?1 AND target_type <> 'text'",
        )
        .unwrap()
        .query_map([sid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        recorded,
        [("pulled".to_owned(), 1, "nomd show".to_owned())],
        "show is a pull"
    );

    // The agent wrote through the CLI: Stop asks for the handoff.
    let stop = hook(d, &db, "stop", input.clone());
    assert_eq!(stop["decision"], "block", "{stop}");
    assert!(stop["reason"].as_str().unwrap().contains("nomd handoff"));
    // Without the MCP tools, the handoff goes through the CLI too.
    assert!(
        ok_as(
            d,
            &db,
            &[
                "handoff",
                "--summary",
                "added an item",
                "--next",
                "review it"
            ],
            "cc-1"
        )
        .contains(&format!("session {sid} recorded"))
    );
    assert_eq!(hook(d, &db, "stop", input.clone()), Value::Null);
    assert!(ok(d, &db, &["handoff"]).contains("review it"));

    // An ended session is not joined again.
    hook(d, &db, "session-end", input);
    ok_as(d, &db, &["add", "after the end"], "cc-1");
    assert_eq!(creator(4), None);
}

/// The session's log (#499): each hook but the one before every tool
/// call, with the message, the subagent and the commits it saw; each
/// command the session's agent ran, with what it failed with; nothing of a
/// person's command at a terminal.
#[test]
fn hooks_and_commands_go_into_the_sessions_log() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    new_repo(d, "main");
    git(d, &["commit", "-q", "--allow-empty", "-m", "first"]);
    ok(d, &db, &["init"]);
    let cwd = d.to_str().unwrap();
    let input = json!({"session_id": "cc-log", "cwd": cwd});
    let with = |more: Value| {
        let mut v = input.clone();
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };
    hook(d, &db, "session-start", with(json!({"source": "startup"})));
    hook(
        d,
        &db,
        "prompt",
        with(json!({"prompt": "write the parser"})),
    );
    ok_as(d, &db, &["add", "Write the parser"], "cc-log");
    assert!(
        !nomd_as(d, &db, &["show", "99"], "", Some("cc-log"))
            .status
            .success()
    );
    ok(d, &db, &["ls"]);
    git(d, &["commit", "-q", "--allow-empty", "-m", "second"]);
    hook(d, &db, "stop", input.clone());
    let sub = json!({"agent_id": "agent-1", "agent_type": "Explore"});
    hook(d, &db, "subagent-start", with(sub.clone()));
    let pre = json!({"tool_name": "mcp__nomd__show", "tool_use_id": "tu-1",
                     "tool_input": {"id": 1}});
    assert_eq!(hook(d, &db, "pre-tool-use", with(pre)), Value::Null);
    hook(d, &db, "subagent-stop", with(sub));
    hook(d, &db, "session-end", input);

    let store = open(&db);
    let sid: i64 = store
        .connection()
        .query_row(
            "SELECT id FROM sessions WHERE external_id = 'cc-log'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let calls = store.session_calls(sid).unwrap();
    let seen: Vec<String> = calls
        .iter()
        .map(|c| format!("{} {}", c.via.as_str(), c.name))
        .collect();
    assert_eq!(
        seen,
        [
            "hook SessionStart startup",
            "hook UserPromptSubmit",
            "cli add",
            "cli show",
            "hook Stop",
            "hook SubagentStart",
            "hook SubagentStop",
            "hook SessionEnd",
        ]
    );
    assert_eq!(calls[1].args.as_deref(), Some("write the parser"));
    assert_eq!(calls[2].args.as_deref(), Some("add \"Write the parser\""));
    assert_eq!(calls[2].error, None);
    assert!(
        calls[3].error.as_deref().unwrap().contains("99"),
        "{calls:?}"
    );
    // HEAD moved between the message and the end of the turn.
    assert_eq!(calls[0].commits, None);
    let stop = calls[4].commits.as_deref().unwrap();
    assert!(
        stop.ends_with(" second") && !stop.contains("first"),
        "{stop}"
    );
    for c in &calls[5..7] {
        assert_eq!(
            (c.agent.as_deref(), c.args.as_deref()),
            (Some("agent-1"), Some("Explore"))
        );
    }
    // Each comes before what it did: the command before the item it added.
    let log = store.session_log(sid).unwrap();
    let at = |f: &dyn Fn(&nomd_core::session_log::Entry) -> bool| log.iter().position(f).unwrap();
    use nomd_core::session_log::Entry;
    let add = at(&|e| matches!(e, Entry::Call(c) if c.name == "add"));
    let created = at(
        &|e| matches!(e, Entry::Change(c) if c.event.target_type == "item" && c.event.action == "create"),
    );
    assert!(add < created, "{log:#?}");
}

/// #382: each number of `nomd stats` under its name. A session of the
/// hooks is given six items, changes one, reads two, and looks up four it
/// was not given: no two counts are the same, so two fields swapped show.
#[test]
fn stats_puts_each_number_under_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let db = d.join("state.db");
    let cwd = d.to_str().unwrap();
    ok(d, &db, &["init"]);
    assert_eq!(ok(d, &db, &["stats"]), "(no sessions with context yet)\n");

    hook(
        d,
        &db,
        "session-start",
        json!({"session_id": "cc-1", "cwd": cwd, "source": "startup"}),
    );
    // After the start, so that it lists none of them.
    for title in [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
        "juliett",
    ] {
        ok(d, &db, &["add", title, "--kind", "note"]);
    }
    let v = hook(
        d,
        &db,
        "prompt",
        json!({"session_id": "cc-1", "cwd": cwd, "prompt": "#1 #2 #3 #4 #5 #6"}),
    );
    assert!(context(&v).contains("foxtrot"), "{v}");
    ok_as(d, &db, &["update", "1", "-p", "0"], "cc-1");
    for id in ["2", "3", "7", "8", "9", "10"] {
        ok_as(d, &db, &["show", id], "cc-1");
    }
    // A subagent's share is said apart.
    let mut s = open(&db);
    s.set_session(Some(1));
    s.set_agent(Some("agent-1".into()));
    for id in [4, 5] {
        common::pull(&mut s, id, "MCP show", "the item");
    }
    let st = s.session_stat(1).unwrap().unwrap();
    drop(s);
    let tokens = std::collections::BTreeSet::from([
        st.start_tokens,
        st.prompt_tokens,
        st.pulled_tokens,
        st.other_tokens,
    ]);
    assert_eq!(tokens.len(), 4, "all different: {st:?}");

    std::fs::write(d.join("a.md"), "one two three four five six\n").unwrap();
    std::fs::write(d.join("b.md"), "one two three\n").unwrap();
    let args = ["stats", "--baseline", "a.md", "--baseline", "b.md"];
    let out = ok(d, &db, &args);
    let words = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        words(lines[0]),
        "session started start prompt pulled other prompts items hit read noise miss"
    );
    let row = words(lines[1]);
    assert!(row.starts_with("1 "), "{out}");
    let numbers = format!(
        " {} {} {} {} 1 6 1 2 3 4",
        st.start_tokens, st.prompt_tokens, st.pulled_tokens, st.other_tokens
    );
    assert!(row.ends_with(&numbers), "{numbers}\n{out}");
    let summary = format!(
        "1 session(s): ~{} tokens of context per session; of 6 items given, 1 changed (17%), \
         2 read (33%), 3 noise (50%); 4 looked up without being given",
        st.tokens()
    );
    assert!(lines.contains(&summary.as_str()), "{summary}\n{out}");
    let subagents = format!(
        "subagents: 1 (not in the numbers above), ~{} tokens, 2 item(s) pulled",
        st.subagent_tokens
    );
    assert!(lines.contains(&subagents.as_str()), "{subagents}\n{out}");
    // The one message had no judge, which is counted too (#503).
    let judge = "relevance judge by message (1 recorded): answered 0 (kept 0 of 0 entries), \
                 failed 0, no time left 0, nothing to ask 0, no judge 1";
    assert!(lines.contains(&judge), "{out}");

    let at = lines.iter().position(|l| l.starts_with("signal "));
    let at = at.unwrap_or_else(|| panic!("{out}"));
    assert_eq!(words(lines[at]), "signal items hit read noise noise%");
    assert_eq!(words(lines[at + 1]), "cited 6 1 2 3 50%", "{out}");

    let weight = |name: &str| -> usize {
        let start = format!("baseline {name}: ~");
        let line = lines.iter().find_map(|l| l.strip_prefix(&start));
        let n = line.and_then(|l| l.strip_suffix(" tokens"));
        n.unwrap_or_else(|| panic!("{name}: {out}"))
            .parse()
            .unwrap()
    };
    let (a, b) = (weight("a.md"), weight("b.md"));
    assert!(a > b && b > 0, "{out}");
    let total = format!("baseline: ~{} tokens loaded every session", a + b);
    assert!(lines.last().unwrap().starts_with(&total), "{out}");

    // The same text in UTF-16 weighs the same (#841).
    std::fs::write(
        d.join("a.md"),
        common::utf16("one two three four five six\n"),
    )
    .unwrap();
    let again = ok(d, &db, &["stats", "--baseline", "a.md"]);
    let line = format!("baseline a.md: ~{a} tokens");
    assert!(again.lines().any(|l| l == line), "{line}\n{again}");

    let missing = nomd(d, &db, &["stats", "--baseline", "none.md"], "");
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("reading none.md"));
}

use nomd_core::{Actor, Error, Kind, NewItem, Store};

fn store() -> Store {
    Store::open_in_memory(Actor {
        session_id: None,
        agent: None,
        branch: Some("main".into()),
        worktree: Some("/repo".into()),
    })
    .unwrap()
}

#[test]
fn sessions_are_started_lazily_and_tag_events() {
    let mut s = store();
    assert_eq!(s.actor().session_id, None);
    let sid = s.ensure_session().unwrap();
    assert_eq!(s.ensure_session().unwrap(), sid, "same session on reuse");

    let id = s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    let ev = s.item_events(id).unwrap();
    assert_eq!(ev[0].session_id, Some(sid));

    let sess = s.get_session(sid).unwrap().unwrap();
    assert_eq!(sess.branch.as_deref(), Some("main"));
    assert_eq!(sess.worktree.as_deref(), Some("/repo"));
}

/// #655: among the sessions an environment names, the one opened last that
/// is still open; a subagent's id counts as its session, and on a tie the
/// first named stays.
#[test]
fn the_newest_open_session_among_the_named() {
    let mut s = store();
    let ids = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    s.start_session(Some("outer")).unwrap();
    let inner = s.start_session(Some("inner")).unwrap();
    s.record_call("kid", Some("kid"), None, None).unwrap();
    let both = ids(&["outer", "inner"]);
    assert_eq!(s.newest_open_among(&both).unwrap(), Some("inner"));
    let kid = ids(&["outer", "gone", "kid", "inner"]);
    assert_eq!(s.newest_open_among(&kid).unwrap(), Some("kid"));
    s.close_session(inner, None).unwrap();
    assert_eq!(s.newest_open_among(&both).unwrap(), Some("outer"));
    assert_eq!(s.newest_open_among(&kid).unwrap(), Some("outer"));
    assert_eq!(s.newest_open_among(&ids(&["gone"])).unwrap(), None);
    assert_eq!(s.newest_open_among(&[]).unwrap(), None);
}

#[test]
fn external_id_resumes_the_same_session() {
    let mut s = store();
    let a = s.start_session(Some("claude-abc")).unwrap();
    let b = s.start_session(Some("claude-abc")).unwrap();
    let c = s.start_session(Some("claude-xyz")).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
}

/// #455: whether a database on the way up knows a session
/// (`db::knows_session`). `false` only as its answer: no such session, or
/// no schema (a file nomd never opened: version 0, no `sessions` table).
/// One whose version was zeroed with its tables there is asked all the
/// same: the version alone would pass over the session's database. One
/// that is no database is an error.
#[test]
fn a_database_says_whether_it_knows_a_session() {
    use nomd_core::db;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.start_session(Some("claude-abc")).unwrap();
    drop(s);
    assert!(db::knows_session(&path, " claude-abc\n").unwrap());
    assert!(!db::knows_session(&path, "claude-xyz").unwrap());

    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 0)
        .unwrap();
    assert!(db::knows_session(&path, "claude-abc").unwrap(), "zeroed");
    assert!(!db::knows_session(&path, "claude-xyz").unwrap());

    let empty = tmp.path().join("empty.db");
    std::fs::write(&empty, b"").unwrap();
    assert!(!db::knows_session(&empty, "claude-abc").unwrap());
    let other = tmp.path().join("other.db");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE t (x)")
        .unwrap();
    assert!(!db::knows_session(&other, "claude-abc").unwrap());
    let junk = tmp.path().join("junk.db");
    std::fs::write(&junk, vec![b'x'; 4096]).unwrap();
    assert!(db::knows_session(&junk, "claude-abc").is_err());
}

/// #476: asked with a deadline (a hook's search for its database), a
/// database another connection holds whole is waited for until the
/// deadline, not a whole busy timeout (5 s). Let go, it answers.
#[test]
fn a_database_held_whole_is_waited_for_until_the_deadline() {
    use nomd_core::db;
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = Store::open(&path, Actor::default()).unwrap();
    s.start_session(Some("claude-abc")).unwrap();
    drop(s);
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch(
        "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
         UPDATE sessions SET ended_at = ended_at;",
    )
    .unwrap();
    let started = Instant::now();
    let asked = db::knows_session_until(&path, "claude-abc", started + Duration::from_millis(300));
    let took = started.elapsed();
    drop(lock);
    let err = asked.unwrap_err().to_string();
    assert!(err.contains("database is locked"), "{err}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    let until = Instant::now() + Duration::from_secs(5);
    assert!(db::knows_session_until(&path, "claude-abc", until).unwrap());
}

/// #449: a compaction opens its session's new context window once,
/// whoever takes it and however many times: its token is recorded with
/// the window. One of a session the database does not know opens nothing
/// and records nothing.
#[test]
fn a_compaction_opens_its_window_once() {
    use nomd_core::Compaction;
    let mut s = store();
    s.start_session(Some("claude-abc")).unwrap();
    let other = s.start_session(Some("claude-xyz")).unwrap();
    let epoch = |s: &mut Store, id: &str| {
        s.attach_session(id).unwrap().unwrap();
        s.context_epoch().unwrap()
    };
    assert_eq!(epoch(&mut s, "claude-abc"), 0);

    // The id as Claude Code gives it, spaces and all, is the session's.
    assert_eq!(
        s.take_compaction(" claude-abc\n", "t1").unwrap(),
        Compaction::Opened
    );
    assert_eq!(epoch(&mut s, "claude-abc"), 1);
    assert_eq!(
        s.take_compaction("claude-abc", "t1").unwrap(),
        Compaction::Taken
    );
    assert_eq!(epoch(&mut s, "claude-abc"), 1, "once");
    // Another compaction of the same session: another window.
    assert_eq!(
        s.take_compaction("claude-abc", "t2").unwrap(),
        Compaction::Opened
    );
    assert_eq!(epoch(&mut s, "claude-abc"), 2);
    // The same token is another session's own.
    assert_eq!(
        s.take_compaction("claude-xyz", "t1").unwrap(),
        Compaction::Opened
    );
    assert_eq!(epoch(&mut s, "claude-xyz"), 1);
    assert_eq!(s.actor().session_id, Some(other));

    assert_eq!(
        s.take_compaction("claude-new", "t3").unwrap(),
        Compaction::NoSession
    );
    let recorded: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM compactions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(recorded, 3);
}

#[test]
fn handoff_is_the_latest_session_with_a_summary() {
    let mut s = store();
    assert!(s.last_handoff().unwrap().is_none());
    assert!(matches!(
        s.record_session("  ", "next"),
        Err(Error::Invalid(_))
    ));

    s.record_session("did A", "do B").unwrap();
    s.record_session("did A and C", "do B").unwrap();
    let h = s.last_handoff().unwrap().unwrap();
    assert_eq!(h.summary.as_deref(), Some("did A and C"));
    assert_eq!(h.next_step.as_deref(), Some("do B"));

    // A newer session without a summary does not hide the handoff.
    s.start_session(Some("new")).unwrap();
    assert_eq!(s.last_handoff().unwrap().unwrap().id, h.id);
}

#[test]
fn pulls_are_recorded_only_with_a_session() {
    let mut s = store();
    let id = s.create_item(NewItem::new(Kind::Note, "n")).unwrap();
    s.record_pull(id, "MCP show", "").unwrap();
    let count = |s: &Store| -> i64 {
        s.connection()
            .query_row(
                "SELECT count(*) FROM injections WHERE origin = 'pulled'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(count(&s), 0);
    s.ensure_session().unwrap();
    s.record_pull(id, "MCP show", "").unwrap();
    assert_eq!(count(&s), 1);
}

#[test]
fn rules_are_listed_deactivated_and_never_deleted() {
    let mut s = store();
    let a = s
        .create_rule("project", "Respond in Portuguese", true)
        .unwrap();
    let b = s
        .create_rule("src/parser/**", "Parser must not allocate", false)
        .unwrap();
    assert!(matches!(
        s.create_rule(" ", "x", false),
        Err(Error::Invalid(_))
    ));

    let ids: Vec<_> = s.list_rules(false).unwrap().iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![a, b], "always first");

    s.set_rule_active(b, false).unwrap();
    assert!(matches!(
        s.set_rule_active(b, false),
        Err(Error::Invalid(_))
    ));
    assert_eq!(s.list_rules(false).unwrap().len(), 1);
    assert_eq!(s.list_rules(true).unwrap().len(), 2);

    let e = s
        .connection()
        .execute("DELETE FROM rules WHERE id = ?1", [a])
        .unwrap_err();
    assert!(e.to_string().contains("never deleted"), "{e}");

    // Rules are indexed for search (Phase 4 selects them by relevance).
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM rules_fts WHERE rules_fts MATCH ?1",
            [nomd_core::search::search_text("alocar")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "different stem: allocate vs alocar");
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM rules_fts WHERE rules_fts MATCH ?1",
            [nomd_core::search::search_text("parsers")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn ending_a_session_releases_its_claims() {
    let mut s = store();
    let sid = s.start_session(Some("hook-1")).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.claim(id, &nomd_core::session_holder(sid)).unwrap();
    s.end_session(Some("abc123")).unwrap();
    assert_eq!(s.get_item(id).unwrap().claimed_by, None);
    let sess = s.get_session(sid).unwrap().unwrap();
    assert!(sess.ended_at.is_some());
    assert_eq!(sess.commit_hash.as_deref(), Some("abc123"));
    s.end_session(None).unwrap(); // already ended: no-op

    // Resuming reopens it.
    assert_eq!(s.start_session(Some("hook-1")).unwrap(), sid);
    assert!(s.get_session(sid).unwrap().unwrap().ended_at.is_none());
}

#[test]
fn handoff_is_needed_only_after_writes() {
    let mut s = store();
    s.start_session(Some("hook-1")).unwrap();
    assert!(!s.needs_handoff().unwrap(), "nothing written yet");
    let id = s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    assert!(s.needs_handoff().unwrap());
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
    done(&mut s, id).unwrap();
    assert!(s.needs_handoff().unwrap());
    // Same summary text again still counts as a new handoff.
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
}

#[test]
fn handoff_is_needed_after_a_commit() {
    use nomd_core::draft::Activity;
    let mut s = store();
    s.start_session(Some("hook-1")).unwrap();
    let at = |s: &mut Store, head: &str| {
        s.note_activity(&Activity {
            head: Some(head),
            ..Activity::default()
        })
        .unwrap();
    };
    at(&mut s, "aaa");
    assert!(!s.needs_handoff().unwrap(), "HEAD where it started");
    at(&mut s, "bbb");
    assert!(s.needs_handoff().unwrap(), "committed, no handoff yet");
    // No git at the actor's worktree here: the HEAD the hooks last saw.
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
    at(&mut s, "ccc");
    assert!(s.needs_handoff().unwrap());
}

#[test]
fn mcp_process_joins_the_hook_session_of_its_worktree() {
    let path = tempfile::tempdir().unwrap();
    let db = path.path().join("state.db");
    let actor = |wt: &str| Actor {
        session_id: None,
        agent: None,
        branch: Some("main".into()),
        worktree: Some(wt.into()),
    };
    // The hook opens the session for /repo.
    let mut hook = Store::open(&db, actor("/repo")).unwrap();
    let sid = hook.start_session(Some("claude-1")).unwrap();

    // MCP servers of /repo and of another worktree.
    let mut mcp = Store::open(&db, actor("/repo")).unwrap();
    assert_eq!(mcp.ensure_session().unwrap(), sid);
    let mut other = Store::open(&db, actor("/other")).unwrap();
    assert_ne!(other.ensure_session().unwrap(), sid);

    // /clear: the hook ends this session and opens a new one; the MCP
    // server follows on its next call.
    hook.end_session(None).unwrap();
    let sid2 = hook.start_session(Some("claude-2")).unwrap();
    assert_eq!(mcp.ensure_session().unwrap(), sid2);
}

/// #644: a session keeps who opened it. A process of a harness that does
/// not know its session joins only one that harness's hooks opened, the
/// newest; one an MCP server opened under the id of a conversation, or
/// another harness's hooks, it leaves; with none it opens its own, as an
/// MCP server. A hook that goes on with a session an MCP server opened
/// takes it over, and whoever reopens one that ended becomes who opened it.
#[test]
fn a_session_keeps_who_opened_it_and_the_guess_goes_by_it() {
    use nomd_core::{Opener, SessionBy};
    let mut s = store();
    let hook = |harness| Opener {
        harness,
        by: SessionBy::Hook,
    };
    let mcp = |harness| Opener {
        harness,
        by: SessionBy::Mcp,
    };
    let claude = s.open_session(Some("cc-1"), hook("claude")).unwrap();
    let codex = s.open_session(Some("cx-1"), hook("codex")).unwrap();
    let meta = s.open_session(Some("ses_1"), mcp("opencode")).unwrap();
    let meta_claude = s.open_session(Some("other"), mcp("claude")).unwrap();
    assert_eq!(s.opened_by(claude).unwrap(), Some(SessionBy::Hook));
    assert_eq!(s.opened_by(meta).unwrap(), Some(SessionBy::Mcp));
    assert_eq!(s.opened_by(999).unwrap(), None);

    assert_eq!(s.newest_open_session(Some("claude")).unwrap(), Some(claude));
    assert_eq!(s.newest_open_session(Some("codex")).unwrap(), Some(codex));
    assert_eq!(s.newest_open_session(Some("opencode")).unwrap(), None);
    assert_eq!(s.newest_open_session(None).unwrap(), Some(codex));
    s.set_session(None);
    assert_eq!(s.join_or_start_session("claude").unwrap(), (claude, false));
    s.set_session(None);
    let (own, started) = s.join_or_start_session("opencode").unwrap();
    assert!(started);
    assert_eq!(s.opened_by(own).unwrap(), Some(SessionBy::Mcp));
    assert!(![claude, codex, meta, meta_claude].contains(&own));

    // A hook goes on with the session an MCP server opened: its hooks end
    // it from now on, and it is that harness's to guess.
    assert_eq!(
        s.open_session(Some("ses_1"), hook("opencode")).unwrap(),
        meta
    );
    assert_eq!(s.opened_by(meta).unwrap(), Some(SessionBy::Hook));
    assert_eq!(s.newest_open_session(Some("opencode")).unwrap(), Some(meta));
    // An MCP server joining a hook's leaves it the hook's.
    s.open_session(Some("ses_1"), mcp("opencode")).unwrap();
    assert_eq!(s.opened_by(meta).unwrap(), Some(SessionBy::Hook));
    // Ended, then reopened by an MCP server: the server's.
    s.close_session(claude, None).unwrap();
    s.open_session(Some("cc-1"), mcp("claude")).unwrap();
    assert_eq!(s.opened_by(claude).unwrap(), Some(SessionBy::Mcp));
    assert_eq!(s.newest_open_session(Some("claude")).unwrap(), None);
}

/// #644 (review of 053de1e): the MCP server ends a session only while an
/// MCP server is who opened it, read by the update that ends it: one a
/// hook took over stays open, with its claims; one a server opened ends,
/// its claims released. Each says whether it ended it.
#[test]
fn a_server_ends_only_a_session_a_server_opened() {
    use nomd_core::{Opener, SessionBy, SessionKey};
    let mut s = store();
    let mcp = Opener {
        harness: "opencode",
        by: SessionBy::Mcp,
    };
    let hook = Opener {
        by: SessionBy::Hook,
        ..mcp
    };
    let held = |s: &Store, id| s.get_item(id).unwrap().claimed_by;
    let seen = |s: &Store, id| {
        let seen = s.see_session(SessionKey::Id(id)).unwrap().unwrap();
        (seen.open, seen.opened_by)
    };
    let taken = s.open_session(Some("ses_a"), mcp).unwrap();
    let a = s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    s.claim(a, &nomd_core::session_holder(taken)).unwrap();
    s.open_session(Some("ses_a"), hook).unwrap();
    assert!(
        !s.close_session_opened_by(taken, None, SessionBy::Mcp)
            .unwrap()
    );
    assert_eq!(seen(&s, taken), (true, Some(SessionBy::Hook)));
    assert_eq!(held(&s, a), Some(nomd_core::session_holder(taken)));

    let own = s.open_session(Some("ses_b"), mcp).unwrap();
    let b = s.create_item(NewItem::new(Kind::Task, "b")).unwrap();
    s.claim(b, &nomd_core::session_holder(own)).unwrap();
    assert_eq!(seen(&s, own), (true, Some(SessionBy::Mcp)));
    assert!(
        s.close_session_opened_by(own, None, SessionBy::Mcp)
            .unwrap()
    );
    assert_eq!(seen(&s, own), (false, Some(SessionBy::Mcp)));
    assert_eq!(held(&s, b), None);
    // Ended already: nothing to end.
    assert!(
        !s.close_session_opened_by(own, None, SessionBy::Mcp)
            .unwrap()
    );
}

/// #644 (review of 650dd97): a session keeps who ended it, read with
/// whether it is open (`SessionSeen::ended_by`): the harness's SessionEnd
/// hook, whatever opened it, kept as the hook's; its last MCP server,
/// kept as the server's; anything else (`verify --fix`, a handoff recorded
/// apart), as no one's. A server's end of a session the hook ended ends
/// nothing and keeps the hook's end, and a reopening clears it. An MCP
/// server reopens only a session its last server ended (`nomd mcp`).
#[test]
fn a_session_keeps_who_ended_it() {
    use nomd_core::{Opener, SessionBy, SessionKey};
    let mut s = store();
    let mcp = Opener {
        harness: "opencode",
        by: SessionBy::Mcp,
    };
    let ended_by = |s: &Store, id| {
        let seen = s.see_session(SessionKey::Id(id)).unwrap().unwrap();
        (seen.open, seen.ended_by)
    };
    let by_hook = s.open_session(Some("ses_a"), mcp).unwrap();
    let held = s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    s.claim(held, &nomd_core::session_holder(by_hook)).unwrap();
    assert_eq!(ended_by(&s, by_hook), (true, None));
    s.end_session_by_hook(None).unwrap();
    assert_eq!(ended_by(&s, by_hook), (false, Some(SessionBy::Hook)));
    assert_eq!(s.get_item(held).unwrap().claimed_by, None);
    assert!(
        !s.close_session_opened_by(by_hook, None, SessionBy::Mcp)
            .unwrap()
    );
    assert_eq!(ended_by(&s, by_hook), (false, Some(SessionBy::Hook)));

    let by_server = s.open_session(Some("ses_b"), mcp).unwrap();
    assert!(
        s.close_session_opened_by(by_server, None, SessionBy::Mcp)
            .unwrap()
    );
    assert_eq!(ended_by(&s, by_server), (false, Some(SessionBy::Mcp)));
    // A hook's end of an ended session ends nothing.
    s.end_session_by_hook(None).unwrap();
    assert_eq!(ended_by(&s, by_server), (false, Some(SessionBy::Mcp)));
    s.open_session(Some("ses_b"), mcp).unwrap();
    assert_eq!(ended_by(&s, by_server), (true, None));

    let quiet = s.open_session(Some("ses_c"), mcp).unwrap();
    s.close_session(quiet, None).unwrap();
    assert_eq!(ended_by(&s, quiet), (false, None));
    s.start_session(Some("ses_c")).unwrap();
    assert_eq!(ended_by(&s, quiet), (true, None));
    s.end_session_by_hook(None).unwrap();
    assert_eq!(ended_by(&s, quiet), (false, Some(SessionBy::Hook)));

    let apart = s.record_handoff_apart(None, "did", "next").unwrap();
    assert_eq!(ended_by(&s, apart), (false, None));
}

/// #644 (review of 0b253b4): no claim is written for a conversation of a
/// session that has ended, whichever way it would be taken: `claim`,
/// `start`, `start` to review, `set_status in_progress` (the actor's), a
/// subagent's. Its end released its claims, and none would release this
/// one. The session reopened, the claim goes in; another holder (a person,
/// a name given) is not a session's.
#[test]
fn a_claim_for_a_session_that_ended_is_refused() {
    use nomd_core::Status;
    let mut s = store();
    let task = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Task, t)).unwrap();
    let (a, b, c, d, e) = (
        task(&mut s, "a"),
        task(&mut s, "b"),
        task(&mut s, "c"),
        task(&mut s, "d"),
        task(&mut s, "e"),
    );
    let reviewed = task(&mut s, "reviewed");
    s.start_item(Some(reviewed), "cli").unwrap();
    let kept = nomd_core::Kept::Nothing("nothing to keep in a test".into());
    s.submit_review(reviewed, Some("written"), Some(&kept))
        .unwrap();
    let id = s.start_session(Some("cc-a")).unwrap();
    let holder = nomd_core::session_holder(id);
    s.end_session(None).unwrap();
    let refused = |r: nomd_core::Result<()>| {
        let e = r.unwrap_err().to_string();
        assert!(e.contains(&format!("session {id} has ended")), "{e}");
    };
    refused(s.claim(a, &holder));
    refused(s.claim(b, &format!("{holder}/agent-1")));
    refused(s.start_item(Some(c), &holder).map(drop));
    refused(s.start_review(Some(reviewed), &holder).map(drop));
    // The actor's own session, ended: whoever moves work to in progress
    // takes it.
    refused(s.set_status(d, Status::InProgress, None).map(drop));
    for id in [a, b, c, d] {
        let i = s.get_item(id).unwrap();
        assert_eq!((i.status, i.claimed_by), (Status::Open, None), "#{id}");
    }
    let r = s.get_item(reviewed).unwrap();
    assert_eq!((r.status, r.claimed_by), (Status::Review, None));

    s.claim(e, "a person").unwrap();
    s.start_session(Some("cc-a")).unwrap();
    s.claim(a, &holder).unwrap();
    assert_eq!(s.get_item(a).unwrap().claimed_by, Some(holder));
}

/// #644 (review of 0b253b4): what `open_session_then` runs on the session
/// it opens, in the transaction that opens it, refused, leaves nothing
/// opened nor reopened: no session made under the id, an ended one still
/// ended, and the actor's session as it was. The MCP server notes itself so
/// among the owners: noted after, a failure left a session open that no
/// server would end.
#[test]
fn a_session_whose_opening_is_refused_is_not_opened() {
    use nomd_core::{Opener, SessionBy, SessionKey};
    let mut s = store();
    let mcp = Opener {
        harness: "opencode",
        by: SessionBy::Mcp,
    };
    let no = |_| -> nomd_core::Result<()> { Err(Error::Io(std::io::Error::other("no owner"))) };
    let e = s.open_session_then(Some("ses_new"), mcp, no).unwrap_err();
    assert!(e.to_string().contains("no owner"), "{e}");
    assert_eq!(
        s.see_session(SessionKey::External("ses_new")).unwrap(),
        None
    );
    assert_eq!(s.actor().session_id, None);

    let ended = s.open_session(Some("ses_old"), mcp).unwrap();
    s.close_session(ended, None).unwrap();
    s.set_session(None);
    s.open_session_then(Some("ses_old"), mcp, no).unwrap_err();
    assert!(s.get_session(ended).unwrap().unwrap().ended_at.is_some());
    assert_eq!(s.actor().session_id, None);

    // Let through, it is opened, and given the session's id.
    let (id, seen) = s.open_session_then(Some("ses_old"), mcp, Ok).unwrap();
    assert_eq!((id, seen), (ended, ended));
    assert!(s.get_session(ended).unwrap().unwrap().ended_at.is_none());
    assert_eq!(s.actor().session_id, Some(ended));
}

/// Start of a session as the SessionStart hook does it: the handoffs shown
/// are recorded as given to that session.
fn start(s: &mut Store, external: &str) -> String {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    s.start_session(Some(external)).unwrap();
    s.context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text
}

fn pending(s: &Store) -> Vec<i64> {
    s.pending_handoffs().unwrap().iter().map(|h| h.id).collect()
}

#[test]
fn a_handoff_is_pending_until_a_session_that_got_it_records_its_own() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do B").unwrap();
    assert_eq!(pending(&s), vec![a]);

    // Two sessions in parallel both receive A.
    assert!(start(&mut s, "b").contains("did A"));
    let b = s.actor().session_id.unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();

    // B records: A is carried on by B. C has not recorded yet.
    s.set_session(Some(b));
    s.record_session("did B", "do D").unwrap();
    assert_eq!(pending(&s), vec![b]);
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!(got.taken_over_by, Some(b));
    assert!(got.taken_over_at.is_some());

    // C never saw B's handoff: it stays pending beside C's own.
    s.set_session(Some(c));
    s.record_session("did C", "do E").unwrap();
    assert_eq!(pending(&s), vec![c, b]);
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(b));

    // The next session gets both, newest first, and takes both over.
    let text = start(&mut s, "d");
    let (c_at, b_at) = (text.find("did C").unwrap(), text.find("did B").unwrap());
    assert!(c_at < b_at, "{text}");
    assert!(!text.contains("did A"), "taken over: not given again");
    s.record_session("did D", "next").unwrap();
    assert_eq!(pending(&s).len(), 1);

    // The events say who took over what.
    let taken: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_type = 'session' AND field = 'taken_over'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(taken, 3);
}

#[test]
fn a_handoff_written_again_after_it_was_taken_over_is_pending_again() {
    // #211: sessions 30, 31 and 32 of the pilot.
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();

    // B is opened beside A, gets A's handoff and records its own.
    assert!(start(&mut s, "b").contains("did A"));
    let b = s.actor().session_id.unwrap();
    s.record_session("did B", "do B2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(b));

    // A goes on (compacted, it gets B's handoff) and records again.
    assert!(start(&mut s, "a").contains("did B"));
    assert_eq!(s.actor().session_id, Some(a));
    // The same text again: B saw it, it stays taken over.
    s.record_session("did A", "do A2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(b));
    // Something new: B saw an older version, A's is pending again.
    s.record_session("did A and more", "do A3").unwrap();
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!((got.taken_over_at, got.taken_over_by), (None, None));
    assert_eq!(pending(&s), vec![a], "B's taken over by A");
    let reset: String = s
        .connection()
        .query_row(
            "SELECT old_value || '>' || new_value FROM events
              WHERE target_type = 'session' AND target_id = ?1 AND field = 'taken_over'
              ORDER BY id DESC LIMIT 1",
            [a.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reset, format!("{b}>pending"));

    // B, still open, records again: it got A's handoff before A's last
    // change (in the same second: by event id, #252), so it does not take
    // the new one over (B's own, taken over by A in an older version, is
    // pending again too).
    s.set_session(Some(b));
    s.record_session("did B and more", "do B3").unwrap();
    assert_eq!(pending(&s), vec![b, a]);

    // The next session gets A's last version and carries both on.
    let text = start(&mut s, "c");
    assert!(
        text.contains("did A and more") && text.contains("do A3"),
        "{text}"
    );
    let c = s.record_session("did C", "do C2").unwrap();
    assert_eq!(pending(&s), vec![c]);
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));
}

/// #223: a handoff rewritten after the session read it is not "already in
/// this conversation": the next reading brings the new version, and then
/// recording takes it over.
#[test]
fn a_handoff_rewritten_after_it_was_read_is_given_again() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();
    assert!(s.handoff_given(a).unwrap());

    // A writes it again; C read the old one.
    s.set_session(Some(a));
    s.record_session("did A and more", "do A3").unwrap();
    s.set_session(Some(c));
    assert!(!s.handoff_given(a).unwrap(), "a new version");

    // Read again (as todo does), it is given, and C takes it over.
    read_handoffs(&mut s);
    assert!(s.handoff_given(a).unwrap());
    s.record_session("did C", "do C2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));
}

/// #309: a resume in the same epoch leaves out a handoff the conversation
/// got only as it is now: one rewritten since comes again, as in `todo`
/// (#223), and recording then takes it over.
#[test]
fn a_resume_brings_a_handoff_rewritten_after_the_start_again() {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    let resume = |s: &mut Store| {
        s.context_resume(START_BUDGET, &DEFAULT_COUNTER)
            .unwrap()
            .text
    };
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();

    // Unchanged: the conversation has it, the resume does not repeat it.
    assert!(!resume(&mut s).contains("did A"));

    // A, still open, writes it again; C is resumed.
    s.set_session(Some(a));
    s.record_session("did A and more", "do A3").unwrap();
    s.set_session(Some(c));
    let text = resume(&mut s);
    assert!(
        text.contains("did A and more") && text.contains("do A3"),
        "{text}"
    );
    assert!(s.handoff_given(a).unwrap());
    // Given now: the next resume does not repeat it.
    assert!(!resume(&mut s).contains("did A"));

    // C records its own and takes A's over.
    s.record_session("did C", "do C2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));
}

/// What `todo` and `nomd handoff` do: the mark, then the read, then the
/// record.
fn read_handoffs(s: &mut Store) {
    let mark = s.event_mark().unwrap();
    let read = s.pending_handoffs().unwrap();
    s.record_handoffs_read(&read, "MCP todo", mark).unwrap();
}

/// The last change of session `id`'s handoff, as an event id.
fn handoff_event(s: &Store, id: i64) -> i64 {
    s.connection()
        .query_row(
            "SELECT max(id) FROM events
              WHERE target_type = 'session' AND target_id = ?1
                AND field IN ('summary', 'next_step')",
            [id.to_string()],
            |r| r.get(0),
        )
        .unwrap()
}

/// #252: a handoff rewritten in the same second as its delivery, or
/// between the read and the record, is not counted as seen: the session
/// does not take over a version it never got. Event ids decide, as for
/// items (#132); rows without `seen_event` still compare by time.
#[test]
fn a_handoff_rewritten_in_the_same_second_as_its_delivery_is_not_seen() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();

    // A rewrites it; the delivery to C is dated the same second.
    s.set_session(Some(a));
    s.record_session("did A and more", "do A3").unwrap();
    s.connection()
        .execute(
            "UPDATE injections SET at = (SELECT max(at) FROM events) WHERE session_id = ?1",
            [c],
        )
        .unwrap();
    s.set_session(Some(c));
    assert!(!s.handoff_given(a).unwrap(), "the new version is not seen");
    s.record_session("did C", "do C2").unwrap();
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!((got.taken_over_at, got.taken_over_by), (None, None));

    // `todo` reads it, and A rewrites it before the read is recorded.
    let mark = s.event_mark().unwrap();
    let read = s.pending_handoffs().unwrap();
    assert!(read.iter().any(|h| h.id == a));
    s.set_session(Some(a));
    s.record_session("did A, more and more", "do A4").unwrap();
    s.set_session(Some(c));
    s.record_handoffs_read(&read, "MCP todo", mark).unwrap();
    assert!(!s.handoff_given(a).unwrap(), "read before the rewrite");
    // What is recorded is the version read.
    let text: String = s
        .connection()
        .query_row(
            "SELECT text FROM injections WHERE session_id = ?1 AND target_type = 'session'
              ORDER BY id DESC LIMIT 1",
            [c],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        text.contains("did A and more") && !text.contains("more and more"),
        "{text}"
    );
    s.record_session("did C again", "do C3").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, None);

    // Read again after the rewrite: given, and C takes it over.
    read_handoffs(&mut s);
    assert!(s.handoff_given(a).unwrap());
    s.record_session("did C and A4", "do C4").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));

    // A row from before the marks compares by time: at or after the last
    // change counts as seen, before it does not.
    s.set_session(Some(a));
    s.record_session("did A5", "do A6").unwrap();
    s.set_session(Some(c));
    read_handoffs(&mut s);
    assert!(s.handoff_given(a).unwrap());
    let last = handoff_event(&s, a);
    s.connection()
        .execute(
            "UPDATE injections SET seen_event = NULL,
                    at = (SELECT at FROM events WHERE id = ?2)
              WHERE session_id = ?1",
            [c, last],
        )
        .unwrap();
    assert!(s.handoff_given(a).unwrap(), "same second, by time");
    s.connection()
        .execute(
            "UPDATE injections SET at = '2000-01-01T00:00:00Z' WHERE session_id = ?1",
            [c],
        )
        .unwrap();
    assert!(!s.handoff_given(a).unwrap(), "before the change, by time");
}

/// #258: a handoff only a subagent of the session read is not taken over
/// when the main conversation records: it never had it, and cannot carry
/// it on. Read by the main conversation, it is.
#[test]
fn a_handoff_only_a_subagent_read_is_not_taken_over_by_the_main_conversation() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.actor().session_id.unwrap();
    // B, opened beside A, records its handoff after A started.
    start(&mut s, "b");
    let b = s.record_session("did B", "do B2").unwrap();

    // A subagent of A reads it (`todo`); the main conversation did not.
    s.set_session(Some(a));
    s.set_agent(Some("sub-1".into()));
    read_handoffs(&mut s);
    assert!(s.handoff_given(b).unwrap());
    s.set_agent(None);
    assert!(!s.handoff_given(b).unwrap());
    s.record_session("did A", "do A2").unwrap();
    let got = s.get_session(b).unwrap().unwrap();
    assert_eq!((got.taken_over_at, got.taken_over_by), (None, None));
    assert_eq!(pending(&s), vec![b, a]);

    // The main conversation reads it: recording again takes it over.
    read_handoffs(&mut s);
    s.record_session("did A and B2", "do A3").unwrap();
    assert_eq!(s.get_session(b).unwrap().unwrap().taken_over_by, Some(a));
    assert_eq!(pending(&s), vec![a]);
}

#[test]
fn a_handoff_can_be_closed_by_hand() {
    let mut s = store();
    let a = s.record_session("did A", "do B").unwrap();
    // Without a session (plain CLI): closed by nobody.
    s.set_session(None);
    s.close_handoff(a).unwrap();
    let got = s.get_session(a).unwrap().unwrap();
    assert!(got.taken_over_at.is_some());
    assert_eq!(got.taken_over_by, None);
    assert!(pending(&s).is_empty());
    assert!(
        s.close_handoff(a)
            .unwrap_err()
            .to_string()
            .contains("already")
    );

    let empty = s.start_session(Some("no-summary")).unwrap();
    assert!(
        s.close_handoff(empty)
            .unwrap_err()
            .to_string()
            .contains("no handoff")
    );
}

/// Whether the handoff is pending is read under the lock of the write that
/// closes it (#321): one another session takes over between the call and
/// its write is refused, and its history keeps that take-over alone.
#[test]
fn closing_a_handoff_sees_it_as_its_write_finds_it() {
    use std::sync::{Arc, Mutex};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = Store::open(&path, Actor::default()).unwrap();
    let a = s.record_session("did A", "do B").unwrap();
    s.set_session(None);
    let mut other = Store::open(&path, Actor::default()).unwrap();
    let b = other.start_session(Some("b")).unwrap();
    let mark = Arc::new(Mutex::new(0));

    let (take, after) = (Mutex::new(Some(other)), Arc::clone(&mark));
    s.set_interrupt(Some(Arc::new(move || {
        if let Some(mut o) = take.lock().unwrap().take() {
            o.close_handoff(a).unwrap();
            *after.lock().unwrap() = o.event_mark().unwrap();
        }
        false
    })));
    let e = s.close_handoff(a).unwrap_err().to_string();
    s.set_interrupt(None);
    assert!(
        e.contains(&format!("already taken over by session {b}")),
        "{e}"
    );
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!(got.taken_over_by, Some(b));
    assert_eq!(s.event_mark().unwrap(), *mark.lock().unwrap());
}

#[test]
fn the_brief_is_one_text_with_its_history() {
    let mut s = store();
    assert_eq!(s.brief().unwrap(), None);
    assert!(s.set_brief("A tracker. Rust.").unwrap());
    assert!(!s.set_brief("  A tracker. Rust.  ").unwrap(), "same text");
    assert!(s.set_brief("A tracker for agents. Rust.").unwrap());
    assert_eq!(
        s.brief().unwrap().as_deref(),
        Some("A tracker for agents. Rust.")
    );

    let too_long = "x".repeat(nomd_core::BRIEF_MAX_CHARS + 1);
    assert!(
        s.set_brief(&too_long)
            .unwrap_err()
            .to_string()
            .contains("start of every session")
    );

    assert!(s.set_brief("").unwrap());
    assert_eq!(s.brief().unwrap(), None);
    let events: Vec<(String, Option<String>)> = s
        .connection()
        .prepare("SELECT action, new_value FROM events WHERE target_type = 'project' ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        vec![
            ("create".into(), Some("A tracker. Rust.".into())),
            ("update".into(), Some("A tracker for agents. Rust.".into())),
            ("update".into(), None),
        ]
    );
}

/// Review of abed461 (#668): the version of an item's title and body,
/// which an agent's reading of an item an update makes a decision names:
/// the start of a SHA-256 (stable across builds), each part trimmed, no
/// body and an empty one alike, and another for any other text, a word
/// moved from the title to the body included.
#[test]
fn an_items_text_has_a_version() {
    use nomd_core::item_version;
    assert_eq!(item_version("abc", None), "783701f7");
    let v = item_version("Uploads", None);
    assert_eq!(item_version(" Uploads ", Some("  ")), v);
    assert_ne!(item_version("Uploads", Some("Kept a week.")), v);
    assert_ne!(item_version("Uploads kept", None), v);
    assert_ne!(
        item_version("Uploads", Some("kept a week")),
        item_version("Uploads kept", Some("a week"))
    );
}

/// #668: the objective is a text of its own, with its history, shown
/// below the brief at the start of a session, in the start's budget.
#[test]
fn the_objective_comes_below_the_brief() {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    use nomd_core::{OBJECTIVE_MAX_CHARS, objective_heading, objective_version};
    let mut s = store();
    assert_eq!(s.objective().unwrap(), None);
    assert_eq!(s.project_text().unwrap(), None);
    assert!(s.set_objective("Local memory for any agent.").unwrap());
    assert!(
        !s.set_objective("  Local memory for any agent. ").unwrap(),
        "same text"
    );
    // Alone, it is the whole project text, under its heading, which names
    // its version (the start of its SHA-256: stable across builds).
    let heading = objective_heading("Local memory for any agent.");
    assert_eq!(objective_version(" abc "), "ba7816bf");
    let version = objective_version("Local memory for any agent.");
    assert!(
        heading.starts_with(&format!("Objective, version {version} (")),
        "{heading}"
    );
    assert_eq!(
        s.project_text().unwrap().as_deref(),
        Some(format!("{heading}\nLocal memory for any agent.").as_str())
    );
    s.set_brief("A tracker for agents.").unwrap();
    assert_eq!(
        s.project_text().unwrap().unwrap(),
        format!("A tracker for agents.\n\n{heading}\nLocal memory for any agent.")
    );
    let text = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    let brief = text.find("## project\nA tracker for agents.").unwrap();
    let objective = text.find("Local memory for any agent.").unwrap();
    assert!(brief < objective, "{text}");
    assert!(text.contains(&heading), "{text}");
    // The brief alone reads as before.
    let mut b = store();
    b.set_brief("A tracker for agents.").unwrap();
    assert_eq!(
        b.project_text().unwrap().as_deref(),
        Some("A tracker for agents.")
    );

    let too_long = "x".repeat(OBJECTIVE_MAX_CHARS + 1);
    let err = s.set_objective(&too_long).unwrap_err().to_string();
    assert!(err.contains("start of every session"), "{err}");
    let err = s
        .set_objective("Ship with ghp_1234567890abcdefghijABCDEFGHIJ123456")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("the objective") && !err.contains("ghp_"),
        "{err}"
    );
    // The start's budget holds it with the brief: a brief that fills it
    // leaves no room for an objective, and nothing is written.
    let mut full = store();
    let room = START_BUDGET as f64 * DEFAULT_COUNTER.0;
    let mut brief = String::new();
    while (brief.len() as f64) < room - 600.0 {
        brief.push_str("Brief text. ");
    }
    // Past the brief's own limit: written straight, as an older nomd could.
    full.connection()
        .execute(
            "INSERT INTO meta(key, value) VALUES ('brief', ?1)",
            [brief.as_str()],
        )
        .unwrap();
    let err = full
        .set_objective(&"Where it goes. ".repeat(60))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("the brief, the objective and the pending handoffs")
            && err.contains("shorten the objective"),
        "{err}"
    );
    assert_eq!(full.objective().unwrap(), None);

    assert!(s.set_objective("Local memory for any harness.").unwrap());
    assert!(s.set_objective("").unwrap());
    assert_eq!(s.objective().unwrap(), None);
    let events: Vec<(String, Option<String>)> = s
        .connection()
        .prepare(
            "SELECT action, new_value FROM events
              WHERE target_type = 'project' AND target_id = 'objective' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        vec![
            ("create".into(), Some("Local memory for any agent.".into())),
            (
                "update".into(),
                Some("Local memory for any harness.".into())
            ),
            ("delete".into(), None),
        ]
    );
}

/// #668: the value before is read under the write lock. A store that read
/// no objective, then waited for the lock while another connection wrote
/// one, records an update of that one, not a second create from nothing.
#[test]
fn the_objective_written_meanwhile_is_what_the_next_write_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut late = Store::open(&path, Actor::default()).unwrap();
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch(
        "BEGIN IMMEDIATE;
         INSERT INTO meta(key, value) VALUES ('objective', 'Written by the other one.');",
    )
    .unwrap();
    let writer = std::thread::spawn(move || {
        late.set_objective("Written late.").unwrap();
        late
    });
    // Long enough for `late` to read and wait on the lock; its busy
    // timeout is longer.
    std::thread::sleep(std::time::Duration::from_millis(300));
    lock.execute_batch("COMMIT").unwrap();
    let late = writer.join().unwrap();
    assert_eq!(late.objective().unwrap().as_deref(), Some("Written late."));
    let events: Vec<(String, Option<String>)> = late
        .connection()
        .prepare(
            "SELECT action, old_value FROM events
              WHERE target_type = 'project' AND target_id = 'objective' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        [("update".into(), Some("Written by the other one.".into()))]
    );
}

/// #668 (review of 64f7f76): what decides a decision no judge checked is
/// the objective read in the transaction that writes it: one another
/// connection sets while the write waits on the lock stops an import with
/// nothing to check the decision against it, nothing of it written, and
/// one cleared meanwhile is not what `create_decision_with` is given.
#[test]
fn a_decision_written_unchecked_reads_the_objective_it_was_written_under() {
    use nomd_core::import::{FileClass, parse};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let other = |sql: &str, s: Store, write: fn(Store) -> (Store, bool)| {
        let lock = rusqlite::Connection::open(&path).unwrap();
        lock.execute_batch(&format!("BEGIN IMMEDIATE; {sql}"))
            .unwrap();
        let writer = std::thread::spawn(move || write(s));
        // Long enough for the write to wait on the lock; its busy timeout
        // is longer.
        std::thread::sleep(std::time::Duration::from_millis(300));
        lock.execute_batch("COMMIT").unwrap();
        writer.join().unwrap()
    };
    let s = Store::open(&path, Actor::default()).unwrap();
    let (s, stopped) = other(
        "INSERT INTO meta(key, value) VALUES ('objective', 'Never lose an upload.');",
        s,
        |mut s| {
            let entries = parse(
                FileClass::Sections(Kind::Decision),
                "decisions",
                "## Uploads are never retried\n\nThe client gives up.\n",
            );
            let stopped = s.import_entries("decisions.md", &entries).is_err();
            (s, stopped)
        },
    );
    assert!(stopped, "the objective set meanwhile is missed");
    let items: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(items, 0, "the unchecked decision was written");
    let (s, had) = other("DELETE FROM meta WHERE key = 'objective';", s, |mut s| {
        let new = NewItem::new(Kind::Decision, "Uploads go through the queue");
        let mut had = None;
        s.create_decision_with(new, |objective| {
            had = Some(objective.is_some());
            Ok(None)
        })
        .unwrap();
        (s, had == Some(true))
    });
    assert!(!had, "the objective cleared meanwhile is read");
    assert_eq!(s.objective().unwrap(), None);
}

/// #668: a decision that diverges from the objective is created with
/// its question to the owner, in one write.
#[test]
fn an_item_is_created_with_a_question_to_the_owner() {
    use nomd_core::{Choice, LinkKind, OwnerQuestion, Status};
    let mut s = store();
    let seen = s.list_topics().unwrap().0;
    s.create_topic(
        nomd_core::topics::NewTopic {
            name: "storage".into(),
            description: "Where the data lives".into(),
            seen_version: Some(seen),
            ..Default::default()
        },
        &nomd_core::topics::NoJudge,
    )
    .unwrap();
    let mut new = NewItem::new(Kind::Decision, "The database moves to a hosted service");
    new.priority = 1;
    new.tags = vec!["storage".into()];
    let question = |id: i64| OwnerQuestion {
        title: format!("Decision #{id} diverges from the project objective"),
        body: format!("What #{id} says against the objective."),
        question: format!("Does #{id} hold?"),
        choices: vec![
            Choice::new("Keep it", None),
            Choice::new("Discard it", Some("It goes.".into())),
        ],
    };
    let (id, task) = s.create_item_asking_owner(new, question).unwrap();
    let d = s.show(id).unwrap();
    assert_eq!(d.item.kind, Kind::Decision);
    assert_eq!(d.item.status, Status::Open);
    let t = s.show(task).unwrap();
    assert_eq!(t.item.kind, Kind::Task);
    assert_eq!(t.item.status, Status::AwaitingOwner);
    assert_eq!(t.item.priority, 1);
    assert_eq!(t.tags, ["storage"]);
    assert_eq!(
        t.item.blocked_reason.as_deref(),
        Some(format!("Does #{id} hold?").as_str())
    );
    assert_eq!(t.item.choices.len(), 2);
    assert_eq!(
        t.item.body.as_deref(),
        Some(format!("What #{id} says against the objective.").as_str())
    );
    assert!(
        t.links
            .iter()
            .any(|l| l.kind == LinkKind::Related && l.outgoing && l.other_id == id),
        "{:?}",
        t.links
    );
    assert_eq!(
        s.awaiting_owner()
            .unwrap()
            .iter()
            .map(|i| i.id)
            .collect::<Vec<_>>(),
        [task]
    );

    // A question refused creates neither.
    let before = s.list_items(&Default::default()).unwrap().len();
    let one = |id: i64| OwnerQuestion {
        title: format!("About #{id}"),
        body: String::new(),
        question: "Does it hold?".into(),
        choices: vec![Choice::new("Keep it", None)],
    };
    let err = s
        .create_item_asking_owner(NewItem::new(Kind::Decision, "Another"), one)
        .unwrap_err()
        .to_string();
    assert!(err.contains("at least two"), "{err}");
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
}

#[test]
fn the_start_of_a_session_opens_with_the_guide_and_the_brief() {
    use nomd_core::context::{DEFAULT_COUNTER, GUIDE, START_BUDGET};
    let mut s = store();
    // An empty project still gets the guide: that is when it matters most.
    let empty = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    // Then the time (#119), and nothing else.
    let now = empty.strip_prefix(&format!("{GUIDE}\n")).unwrap();
    assert!(
        now.starts_with("now: ") && now.ends_with("; the times below are UTC\n"),
        "{now}"
    );
    assert_eq!(now.lines().count(), 1, "{now}");
    s.create_rule("project", "Answer in Portuguese", true)
        .unwrap();
    s.set_brief("A tracker for agents.").unwrap();
    let text = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(text.starts_with(GUIDE), "{text}");
    let brief = text.find("## project\nA tracker for agents.").unwrap();
    assert!(brief < text.find("Answer in Portuguese").unwrap(), "{text}");
}

#[test]
fn migrating_marks_every_handoff_but_the_latest_as_taken_over() {
    use rusqlite::Connection;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    {
        // A database at schema 6: each session got only the latest handoff.
        let conn = Connection::open(&path).unwrap();
        for sql in &nomd_core::db::MIGRATIONS[..6] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 6).unwrap();
        conn.execute_batch(
            "INSERT INTO sessions(id, started_at, summary, next_step) VALUES
               (1, '2026-12-01T10:00:00Z', 'one', 'n1'),
               (2, '2026-12-02T10:00:00Z', NULL, NULL),
               (3, '2026-12-03T10:00:00Z', 'three', 'n3'),
               (4, '2026-12-04T10:00:00Z', 'four', 'n4');",
        )
        .unwrap();
    }
    let s = Store::open(&path, Actor::default()).unwrap();
    let one = s.get_session(1).unwrap().unwrap();
    assert_eq!(one.taken_over_by, Some(3));
    assert_eq!(one.taken_over_at.as_deref(), Some("2026-12-03T10:00:00Z"));
    assert_eq!(s.get_session(3).unwrap().unwrap().taken_over_by, Some(4));
    assert_eq!(pending(&s), vec![4]);
    assert_eq!(s.get_session(2).unwrap().unwrap().taken_over_at, None);
}

// ------------------------------------------------- the draft and automatic handoffs

use nomd_core::draft::Activity;

/// Closes work as the rules ask (#229): through in_progress, with a
/// summary.
fn done(s: &mut Store, id: i64) -> nomd_core::Result<()> {
    let i = s.get_item(id)?;
    if i.kind.is_work() && i.status != nomd_core::Status::InProgress {
        s.set_status(id, nomd_core::Status::InProgress, None)?;
    }
    s.finish_item(
        id,
        Some("done in a test"),
        Some(&nomd_core::Kept::Nothing(
            "nothing to keep in a test".into(),
        )),
    )
}

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_session_that_ends_without_a_handoff_leaves_its_draft_as_one() {
    let mut s = store();
    let sid = s.start_session(Some("claude-a")).unwrap();
    // The baseline: what was already changed when it opened.
    let before = files(&["old.rs"]);
    s.note_activity(&Activity {
        files: &before,
        head: Some("1111111aaaa"),
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    let made = s.create_item(NewItem::new(Kind::Task, "made")).unwrap();
    let closed = s.create_item(NewItem::new(Kind::Task, "done")).unwrap();
    done(&mut s, closed).unwrap();
    s.claim(made, &nomd_core::session_holder(sid)).unwrap();
    let prompt = format!("Fix the upload {}", "x".repeat(400));
    let after = files(&["old.rs", "src/new.rs"]);
    s.note_activity(&Activity {
        prompt: Some(&prompt),
        files: &after,
        head: Some("2222222bbbb"),
        branch: None,
        transcript: None,
    })
    .unwrap();

    let d = s.draft(sid).unwrap();
    assert_eq!(d.files, ["src/new.rs"], "only what changed since it opened");
    assert_eq!(d.claimed, [made]);
    assert!(d.did_something());

    s.end_session(Some("2222222bbbb")).unwrap();
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    let summary = h.summary.unwrap();
    assert!(
        summary.contains("last request: \"Fix the upload"),
        "{summary}"
    );
    assert!(summary.contains('…'), "cut: {summary}");
    assert!(
        summary.contains(&format!("created #{made}, #{closed}")),
        "{summary}"
    );
    assert!(
        summary.contains("src/new.rs") && !summary.contains("old.rs"),
        "{summary}"
    );
    assert!(summary.contains("commits: 1111111..2222222"), "{summary}");
    assert!(
        h.next_step.unwrap().contains(&format!("continue #{made}")),
        "names what it held"
    );
    assert_eq!(
        s.get_item(made).unwrap().claimed_by,
        None,
        "claims released"
    );
    assert_eq!(pending(&s), vec![sid], "an automatic handoff is pending");
    assert_eq!(s.sessions_to_summarize().unwrap(), vec![sid]);
    let text = nomd_core::render::handoff(&s.get_session(sid).unwrap().unwrap());
    assert!(text.contains("automatic"), "{text}");
}

#[test]
fn a_session_that_did_nothing_leaves_no_handoff() {
    let mut s = store();
    let sid = s.start_session(Some("claude-q")).unwrap();
    s.note_activity(&Activity {
        prompt: Some("what does verify check?"),
        ..Activity::default()
    })
    .unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.summary, None);
    assert_eq!(h.last_prompt.as_deref(), Some("what does verify check?"));
    assert!(pending(&s).is_empty());
}

/// `prefix01.txt`, `prefix02.txt`… for each number of `range`.
fn numbered(prefix: &str, range: std::ops::RangeInclusive<usize>) -> Vec<String> {
    range.map(|i| format!("{prefix}{i:02}.txt")).collect()
}

/// What a hook in a session's turn sees: only the files.
fn saw(s: &mut Store, files: &[String]) {
    s.note_activity(&Activity {
        files,
        ..Activity::default()
    })
    .unwrap();
}

/// #284: past 50 changed files, the baseline and the files of each hook
/// are kept whole. A file the session makes after the 50th in order
/// counts, and the baseline's files do not once others leave the status.
#[test]
fn more_than_fifty_changed_files_are_compared_whole() {
    let before = numbered("b", 1..=60);

    // It makes z.txt, which sorts after all of them; then someone else
    // commits b01…b10.
    let mut s = store();
    let sid = s.start_session(Some("claude-z")).unwrap();
    saw(&mut s, &before);
    let mut now = before.clone();
    now.push("z.txt".into());
    saw(&mut s, &now);
    assert_eq!(s.draft(sid).unwrap().files, ["z.txt"]);
    saw(&mut s, &now[10..]);
    assert_eq!(s.draft(sid).unwrap().files, ["z.txt"]);
    s.end_session(None).unwrap();
    let summary = s.get_session(sid).unwrap().unwrap().summary.unwrap();
    assert!(
        summary.contains("z.txt") && !summary.contains("b5"),
        "{summary}"
    );

    // It touches nothing while someone else commits b01…b10: nothing is
    // its own, and it leaves no handoff.
    let mut s = store();
    let sid = s.start_session(Some("claude-none")).unwrap();
    saw(&mut s, &before);
    saw(&mut s, &before[10..]);
    let d = s.draft(sid).unwrap();
    assert!(d.files.is_empty(), "{:?}", d.files);
    assert!(!d.did_something());
    s.end_session(None).unwrap();
    assert_eq!(s.get_session(sid).unwrap().unwrap().summary, None);
}

/// #284: the draft names its first `SHOWN_FILES` files (12) and counts
/// the rest; all of them stay the session's between its turns.
#[test]
fn a_session_with_sixty_files_of_its_own_keeps_them_all() {
    let mut s = store();
    let sid = s.start_session(Some("claude-sixty")).unwrap();
    s.note_idle(&Activity::default()).unwrap();
    saw(&mut s, &[]);
    s.set_turn_open(true).unwrap();
    let mine = numbered("f", 1..=60);
    saw(&mut s, &mine);
    // The turn ends; someone else makes x.txt before the next message.
    s.set_turn_open(false).unwrap();
    let mut now = mine.clone();
    now.push("x.txt".into());
    let next = Activity {
        files: &now,
        ..Activity::default()
    };
    s.note_idle(&next).unwrap();
    s.note_activity(&next).unwrap();

    let d = s.draft(sid).unwrap();
    assert_eq!(d.files, mine, "x.txt came while it was idle");
    assert!(d.line().contains("60 file(s) changed"), "{}", d.line());
    let summary = d.summary();
    assert!(
        summary.contains("f01.txt, f02.txt")
            && summary.contains("f12.txt (+48 more)")
            && !summary.contains("f13.txt"),
        "{summary}"
    );
}

#[test]
fn the_agents_handoff_is_never_replaced() {
    let mut s = store();
    let sid = s.start_session(Some("claude-r")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.record_session("did x", "do y").unwrap();
    s.create_item(NewItem::new(Kind::Task, "z")).unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.summary.as_deref(), Some("did x"));
    assert_eq!(h.handoff_source, None);
    assert!(s.sessions_to_summarize().unwrap().is_empty());
}

#[test]
fn a_model_rewrites_the_draft_handoff_once() {
    let mut s = store();
    let sid = s.start_session(Some("claude-m")).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.end_session(None).unwrap();

    let job = s.take_summary_job(sid).unwrap().unwrap();
    assert_eq!(job.transcript, "/tmp/t.jsonl");
    assert!(job.draft.contains("created #1"), "{}", job.draft);
    assert!(s.take_summary_job(sid).unwrap().is_none(), "once");
    assert!(s.sessions_to_summarize().unwrap().is_empty());

    assert!(
        s.set_model_handoff(sid, "Started #1.", "Finish #1.")
            .unwrap()
    );
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("model"));
    assert_eq!(h.summary.as_deref(), Some("Started #1."));
    assert_eq!(pending(&s), vec![sid]);

    // Resumed, it records its own: the model's is no longer wanted.
    s.start_session(Some("claude-m")).unwrap();
    s.record_session("Did #1 by hand", "Ship").unwrap();
    assert!(!s.set_model_handoff(sid, "late", "late").unwrap());
    assert_eq!(
        s.get_session(sid).unwrap().unwrap().summary.as_deref(),
        Some("Did #1 by hand")
    );
}

/// A session that ends without a handoff and has a transcript for the
/// model: its draft becomes its handoff.
fn ends_with_a_draft(s: &mut Store, external: &str, title: &str) -> i64 {
    let id = s.start_session(Some(external)).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, title)).unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(id).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    id
}

/// #333: the model's rewrite of a draft handoff is no new version. The
/// summary runs detached after the end: a session that got the draft
/// before it landed has the handoff as it is now, is not given it again,
/// and takes it over when it records its own; the next start leaves it out.
#[test]
fn a_model_rewrite_after_the_draft_was_given_is_the_same_version() {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    let mut s = store();
    let n = ends_with_a_draft(&mut s, "claude-n", "x");
    let draft = s.get_session(n).unwrap().unwrap().summary.unwrap();
    assert!(start(&mut s, "claude-n1").contains(&draft));
    let n1 = s.actor().session_id.unwrap();

    assert!(s.take_summary_job(n).unwrap().is_some());
    assert!(s.set_model_handoff(n, "Started #1.", "Finish #1.").unwrap());
    assert!(s.handoff_given(n).unwrap(), "the version it got");
    let resume = s
        .context_resume(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(!resume.contains("Started #1."), "{resume}");

    s.record_session("did N1", "do N1b").unwrap();
    assert_eq!(s.get_session(n).unwrap().unwrap().taken_over_by, Some(n1));
    assert_eq!(pending(&s), vec![n1]);
    let text = start(&mut s, "claude-n2");
    assert!(
        text.contains("did N1") && !text.contains("Started #1."),
        "{text}"
    );
}

/// #333: the model's rewrite covers what its draft covered, up to the same
/// event. What the session, resumed meanwhile, wrote after the draft still
/// asks for a handoff, and the draft made again at its end is a new version
/// for a session that got the first one.
#[test]
fn a_model_rewrite_covers_what_its_draft_covered() {
    let mut s = store();
    let n = ends_with_a_draft(&mut s, "claude-n", "x");
    start(&mut s, "claude-c");
    let c = s.actor().session_id.unwrap();
    assert!(s.handoff_given(n).unwrap());

    // N is resumed and writes before the summary lands.
    s.start_session(Some("claude-n")).unwrap();
    let y = s.create_item(NewItem::new(Kind::Task, "y")).unwrap();
    assert!(s.take_summary_job(n).unwrap().is_some());
    assert!(s.set_model_handoff(n, "Started #1.", "Finish #1.").unwrap());
    assert!(s.needs_handoff().unwrap(), "#{y} is after the handoff");

    // Its end makes the draft again, with #y: new to C.
    s.end_session(None).unwrap();
    let again = s.get_session(n).unwrap().unwrap();
    assert_eq!(again.handoff_source.as_deref(), Some("draft"));
    assert!(again.summary.unwrap().contains(&format!("#{y}")));
    s.set_session(Some(c));
    assert!(!s.handoff_given(n).unwrap(), "a new draft");
    s.record_session("did C", "do C2").unwrap();
    assert_eq!(s.get_session(n).unwrap().unwrap().taken_over_by, None);
}

#[test]
fn open_sessions_show_as_one_line_at_the_start() {
    let mut s = store();
    let a = s.start_session(Some("claude-par")).unwrap();
    let id = s
        .create_item(NewItem::new(Kind::Task, "parallel work"))
        .unwrap();
    s.note_activity(&Activity {
        prompt: Some("work on the parser"),
        ..Activity::default()
    })
    .unwrap();
    let b = s.start_session(Some("claude-me")).unwrap();
    let open = s.open_sessions().unwrap();
    assert_eq!(open.iter().map(|o| o.id).collect::<Vec<_>>(), vec![a]);
    let ctx = s
        .context_start(10_000, &nomd_core::context::DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(ctx.contains("## other open sessions"), "{ctx}");
    assert!(
        ctx.contains(&format!("session {a} open on main")) && ctx.contains(&format!("#{id}")),
        "{ctx}"
    );
    assert!(
        ctx.contains("last request: \"work on the parser\""),
        "{ctx}"
    );
    assert!(!ctx.contains(&format!("session {b} open")), "not itself");

    // One that recorded a handoff shows as that, not as open.
    s.start_session(Some("claude-par")).unwrap();
    s.record_session("parser half done", "finish it").unwrap();
    s.start_session(Some("claude-me")).unwrap();
    assert!(s.open_sessions().unwrap().is_empty());
}

#[test]
fn verify_closes_a_dead_session_and_its_draft_becomes_a_handoff() {
    let mut s = store();
    let dead = s.start_session(Some("claude-dead")).unwrap();
    s.create_item(NewItem::new(Kind::Bug, "found it")).unwrap();
    let quiet = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days')";
    s.connection()
        .execute(
            &format!("UPDATE sessions SET activity_at = {quiet}, started_at = {quiet}"),
            [],
        )
        .unwrap();
    // Long but active: not closed.
    let alive = s.start_session(Some("claude-alive")).unwrap();
    s.connection()
        .execute(
            &format!("UPDATE sessions SET started_at = {quiet} WHERE id = ?1"),
            [alive],
        )
        .unwrap();
    s.note_activity(&Activity::default()).unwrap();
    let mut other = s;
    other.start_session(Some("claude-now")).unwrap();
    other
        .verify(
            None,
            nomd_core::verify::VerifyOptions {
                full: false,
                fix: true,
            },
        )
        .unwrap();
    let d = other.get_session(dead).unwrap().unwrap();
    assert!(d.ended_at.is_some());
    assert_eq!(d.handoff_source.as_deref(), Some("draft"));
    assert!(
        other
            .get_session(alive)
            .unwrap()
            .unwrap()
            .ended_at
            .is_none()
    );
}

/// The last change of item `id`'s claim: (new holder, session that signed
/// it).
fn last_claim_event(s: &Store, id: i64) -> (Option<String>, Option<i64>) {
    let e = s
        .item_events(id)
        .unwrap()
        .into_iter()
        .rfind(|e| e.field.as_deref() == Some("claimed_by"))
        .unwrap();
    (e.new_value, e.session_id)
}

/// #285: the start of a session ends a dead one and releases the claims
/// left behind. That is nomd's upkeep, signed by no session: one that then
/// only answers a question has nothing in its draft, is not asked for a
/// handoff and leaves none.
#[test]
fn the_upkeep_at_a_start_is_not_the_new_sessions_work() {
    let mut s = store();
    let dead = s.start_session(Some("claude-dead")).unwrap();
    let held = s.create_item(NewItem::new(Kind::Task, "held")).unwrap();
    s.claim(held, &nomd_core::session_holder(dead)).unwrap();
    let quiet = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days')";
    s.connection()
        .execute(
            &format!(
                "UPDATE sessions SET activity_at = {quiet}, started_at = {quiet} WHERE id = ?1"
            ),
            [dead],
        )
        .unwrap();
    // A claim held by a session that already ended: left by an older nomd,
    // which ended a session without releasing them (no claim is taken for
    // an ended one, #644).
    let gone = s.start_session(Some("claude-gone")).unwrap();
    let left = s.create_item(NewItem::new(Kind::Task, "left")).unwrap();
    s.claim(left, &nomd_core::session_holder(gone)).unwrap();
    s.connection()
        .execute(
            "UPDATE sessions SET ended_at = strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE id = ?1",
            [gone],
        )
        .unwrap();
    s.set_session(None);

    let new = s.start_session(Some("claude-new")).unwrap();
    s.note_activity(&Activity {
        prompt: Some("what does verify check?"),
        ..Activity::default()
    })
    .unwrap();
    let fix = nomd_core::verify::VerifyOptions {
        full: false,
        fix: true,
    };
    s.verify(None, fix).unwrap();
    assert!(s.get_session(dead).unwrap().unwrap().ended_at.is_some());
    assert_eq!(s.actor().session_id, Some(new), "still the actor's session");
    for id in [held, left] {
        assert_eq!(last_claim_event(&s, id), (None, None), "#{id}");
    }

    let d = s.draft(new).unwrap();
    assert!(d.changed.is_empty() && d.other_writes == 0, "{d:?}");
    assert!(!d.did_something());
    assert!(!s.needs_handoff().unwrap());
    s.end_session(None).unwrap();
    assert_eq!(s.get_session(new).unwrap().unwrap().summary, None);
    // The dead one's draft still names what it held.
    let h = s.get_session(dead).unwrap().unwrap();
    assert!(
        h.next_step.unwrap().contains(&format!("continue #{held}")),
        "{:?}",
        h.summary
    );
}

/// #285: the end of a session releases its claims after its handoff is
/// written. Resumed with nothing new, it is not asked for a handoff again,
/// and ending again keeps the one it had: the draft that names what it
/// held, or the model's rewrite of it.
#[test]
fn a_session_resumed_with_nothing_new_keeps_its_handoff() {
    let mut s = store();
    let sid = s.start_session(Some("claude-c")).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    let held = s.create_item(NewItem::new(Kind::Task, "held")).unwrap();
    s.claim(held, &nomd_core::session_holder(sid)).unwrap();
    s.end_session(None).unwrap();
    assert_eq!(last_claim_event(&s, held), (None, None));
    let first = s.get_session(sid).unwrap().unwrap();
    assert_eq!(first.handoff_source.as_deref(), Some("draft"));
    let next = first.next_step.unwrap();
    assert!(next.contains(&format!("continue #{held}")), "{next}");

    s.start_session(Some("claude-c")).unwrap();
    assert!(!s.needs_handoff().unwrap(), "nothing new since its handoff");
    s.end_session(None).unwrap();
    let again = s.get_session(sid).unwrap().unwrap();
    assert_eq!(again.next_step.as_deref(), Some(next.as_str()));

    // Rewritten by the model: a resume with nothing new leaves it.
    assert!(s.take_summary_job(sid).unwrap().is_some());
    assert!(
        s.set_model_handoff(sid, "Started the task.", "Finish it.")
            .unwrap()
    );
    s.start_session(Some("claude-c")).unwrap();
    s.end_session(None).unwrap();
    let model = s.get_session(sid).unwrap().unwrap();
    assert_eq!(model.handoff_source.as_deref(), Some("model"));
    assert_eq!(model.next_step.as_deref(), Some("Finish it."));
    assert!(s.sessions_to_summarize().unwrap().is_empty());

    // The agent's own handoff, recorded while it held a claim: the same.
    let other = s.start_session(Some("claude-d")).unwrap();
    let mine = s.create_item(NewItem::new(Kind::Task, "mine")).unwrap();
    s.claim(mine, &nomd_core::session_holder(other)).unwrap();
    s.record_session("started it", "finish it").unwrap();
    s.end_session(None).unwrap();
    s.start_session(Some("claude-d")).unwrap();
    assert!(!s.needs_handoff().unwrap());
}

/// What one hook sees, recorded as hook.rs does: a hook that can run
/// between turns (`between`: the message, the start, the end) first leaves
/// out what moved while the session was idle.
fn hook(s: &mut Store, between: bool, prompt: Option<&str>, files: &[String], head: &str) {
    let seen = Activity {
        prompt,
        files,
        head: Some(head),
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    };
    if between {
        s.note_idle(&seen).unwrap();
    }
    s.note_activity(&seen).unwrap();
}

/// #700, #716: the start of a process ends the turn an earlier one left
/// open, never one opened since it began, nor does it open one that ended.
#[test]
fn a_start_ends_only_a_turn_opened_before_it_began() {
    use std::time::{Duration, SystemTime};
    let mut s = store();
    let sid = s.start_session(Some("claude-turns")).unwrap();
    let open = |s: &Store| -> bool {
        s.connection()
            .query_row("SELECT turn_open FROM sessions WHERE id = ?1", [sid], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let began = SystemTime::now();
    s.set_turn_open(true).unwrap();
    s.close_turn_before(began).unwrap();
    assert!(open(&s), "opened while the start ran");
    s.set_turn_open(false).unwrap();
    s.close_turn_before(began).unwrap();
    assert!(!open(&s), "ended meanwhile");
    s.set_turn_open(true).unwrap();
    s.close_turn_before(SystemTime::now() + Duration::from_secs(1))
        .unwrap();
    assert!(!open(&s), "left open by an earlier process");
    // Opened before the time was kept (schema 37).
    s.set_turn_open(true).unwrap();
    s.connection()
        .execute("UPDATE sessions SET turn_opened_at = NULL", [])
        .unwrap();
    s.close_turn_before(began).unwrap();
    assert!(!open(&s));
}

/// A resume of session `ext`, then one turn: the message `prompt` with the
/// worktree as `before`, the turn leaving it as `after`, and the end of the
/// process (the agent records no handoff). Answers the session's handoff.
fn resumed_turn(
    s: &mut Store,
    ext: &str,
    prompt: &str,
    before: (&[String], &str),
    after: (&[String], &str),
) -> nomd_core::Session {
    let id = s.start_session(Some(ext)).unwrap();
    hook(s, true, None, before.0, before.1);
    s.set_turn_open(false).unwrap();
    hook(s, true, Some(prompt), before.0, before.1);
    s.set_turn_open(true).unwrap();
    // The Stop hook: what moved in the turn is the session's.
    hook(s, false, None, after.0, after.1);
    s.set_turn_open(false).unwrap();
    hook(s, true, None, after.0, after.1);
    s.end_session(Some(after.1)).unwrap();
    s.get_session(id).unwrap().unwrap()
}

/// #362: a session resumed after nomd wrote its automatic handoff gets a
/// new one at its end when it did something since, as `did_something`
/// counts it: wrote to the database, committed, or changed files. It used
/// to be made again only after a write: one that only edited files and
/// committed kept the last request, the files and the commits of before
/// the resume. One that only answered a question keeps its handoff.
#[test]
fn a_resumed_session_that_only_changes_files_or_commits_gets_a_new_handoff() {
    let (a, b, c) = ("1111111aaaa", "2222222bbbb", "3333333cccc");
    let none: &[String] = &[];
    let new = files(&["src/new.rs"]);
    let mut s = store();
    let sid = s.start_session(Some("claude-r")).unwrap();
    hook(&mut s, true, None, none, a);
    hook(&mut s, true, Some("first request"), none, a);
    s.set_turn_open(true).unwrap();
    let one = s.create_item(NewItem::new(Kind::Task, "one")).unwrap();
    hook(&mut s, false, None, none, a);
    s.set_turn_open(false).unwrap();
    s.end_session(Some(a)).unwrap();
    let first = s.get_session(sid).unwrap().unwrap().summary.unwrap();
    assert!(first.contains("\"first request\""), "{first}");

    // It only makes a file.
    let h = resumed_turn(&mut s, "claude-r", "second request", (none, a), (&new, a));
    let summary = h.summary.unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    assert!(
        summary.contains("\"second request\"")
            && summary.contains(&format!("created #{one}"))
            && summary.contains("src/new.rs"),
        "{summary}"
    );
    assert_eq!(pending(&s), vec![sid]);

    // It only commits it.
    let h = resumed_turn(&mut s, "claude-r", "third request", (&new, a), (none, b));
    let summary = h.summary.unwrap();
    assert!(
        summary.contains("\"third request\"")
            && summary.contains("commits: 1111111..2222222")
            && !summary.contains("src/new.rs"),
        "{summary}"
    );

    // It only answers a question: the handoff stays.
    let h = resumed_turn(&mut s, "claude-r", "a question", (none, b), (none, b));
    assert_eq!(h.summary.as_deref(), Some(summary.as_str()));

    // Rewritten by the model, it is made from the draft again after a
    // file changed.
    assert!(s.take_summary_job(sid).unwrap().is_some());
    assert!(s.set_model_handoff(sid, "Made #1.", "Go on.").unwrap());
    let h = resumed_turn(&mut s, "claude-r", "fourth request", (none, b), (&new, b));
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    assert!(
        h.summary.as_deref().unwrap().contains("\"fourth request\""),
        "{:?}",
        h.summary
    );

    // Someone else commits its file while it is idle: not its work. HEAD
    // and the file left the handoff, which stays.
    let before = s.get_session(sid).unwrap().unwrap().summary;
    let h = resumed_turn(&mut s, "claude-r", "another question", (none, c), (none, c));
    assert_eq!(h.summary, before);

    // It restores a file it had changed: the handoff names it no more.
    let h = resumed_turn(&mut s, "claude-r", "fifth request", (none, c), (&new, c));
    assert!(h.summary.unwrap().contains("src/new.rs"));
    let h = resumed_turn(&mut s, "claude-r", "undo it", (&new, c), (none, c));
    let summary = h.summary.unwrap();
    assert!(
        summary.contains("\"undo it\"") && !summary.contains("src/new.rs"),
        "{summary}"
    );
}

/// #285: the claims of a subagent released when it stops are not a write
/// of the session's: a handoff recorded before is still current.
#[test]
fn a_subagents_claims_released_when_it_stops_ask_for_no_handoff() {
    let mut s = store();
    let sid = s.start_session(Some("claude-s")).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.claim(id, &nomd_core::conversation_holder(sid, Some("agent-1")))
        .unwrap();
    s.record_session("a subagent works on x", "read its report")
        .unwrap();
    s.end_agent("agent-1").unwrap();
    assert_eq!(last_claim_event(&s, id), (None, None));
    assert!(!s.needs_handoff().unwrap());
}

/// #324: the end of a session releases its subagents' claims too, and the
/// history keeps who held each one: the subagent, not the session.
#[test]
fn the_released_claim_keeps_its_real_holder_in_the_history() {
    let mut s = store();
    let sid = s.start_session(Some("claude-h")).unwrap();
    let own = s.create_item(NewItem::new(Kind::Task, "own")).unwrap();
    let sub = s.create_item(NewItem::new(Kind::Task, "sub")).unwrap();
    let main = nomd_core::session_holder(sid);
    let agent = nomd_core::conversation_holder(sid, Some("agent-1"));
    s.claim(own, &main).unwrap();
    s.claim(sub, &agent).unwrap();
    // The subagent never stopped: the end of the session releases both.
    s.end_session(None).unwrap();
    let released = |id| {
        let e = s
            .item_events(id)
            .unwrap()
            .into_iter()
            .rfind(|e| e.field.as_deref() == Some("claimed_by"))
            .unwrap();
        (e.old_value, e.new_value)
    };
    assert_eq!(released(own), (Some(main), None));
    assert_eq!(released(sub), (Some(agent), None));
}

/// A session on a side branch takes over only that branch's handoffs: the
/// base's work goes on there, and its next session must get the handoff
/// (#149). A session on the base takes over whatever it received. A
/// discarded branch gives back the handoffs from elsewhere it closed.
#[test]
fn a_side_branch_takes_over_only_its_own_handoffs() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "a");
    let a = s.record_session("did A on main", "do B").unwrap();

    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    assert!(start(&mut s, "b").contains("did A on main"));
    let b = s.record_session("tried on feat", "go on on feat").unwrap();
    assert_eq!(pending(&s), vec![b, a], "main's stays pending");

    // The next one on feat carries on feat's, not main's.
    start(&mut s, "c");
    let c = s.record_session("more on feat", "merge feat").unwrap();
    assert_eq!(pending(&s), vec![c, a]);
    assert_eq!(s.get_session(b).unwrap().unwrap().taken_over_by, Some(c));

    // Back on main: everything it received.
    s.set_location(Some("main".into()), Some("/repo".into()));
    start(&mut s, "d");
    let d = s.record_session("merged feat", "release").unwrap();
    assert_eq!(pending(&s), vec![d]);

    // A session on a branch closes main's handoff by hand; the branch is
    // discarded: the handoff is pending again. The branch's own stay.
    s.set_location(Some("spike".into()), Some("/wt/spike".into()));
    start(&mut s, "e");
    s.close_handoff(d).unwrap();
    let e = s.record_session("spiked", "drop it").unwrap();
    assert_eq!(pending(&s), vec![e]);
    s.set_location(Some("main".into()), Some("/repo".into()));
    let plan = s.discard_plan("spike").unwrap();
    assert_eq!(plan.handoffs, [d]);
    s.discard_branch("spike").unwrap();
    assert_eq!(pending(&s), vec![e, d]);
    assert!(s.discard_plan("spike").is_err(), "already discarded");
}

/// Whether the start text `t` has session `id`'s handoff whole and once
/// (`Some(true)`), or gives no part of it: neither its heading line nor
/// the start of what it did or of what comes next (`Some(false)`). Never
/// cut, nor both (#244): `None` otherwise. Which ones it names as left out
/// is [`named_left_out`]'s.
fn handoff_at_start(s: &Store, t: &str, id: i64) -> Option<bool> {
    let h = s.get_session(id).unwrap().unwrap();
    let (summary, next) = (h.summary.unwrap(), h.next_step.unwrap());
    let whole = format!("done: {summary}\nnext: {next}\n");
    let head = |text: &str| text.chars().take(24).collect::<String>();
    let part = [
        format!("session {id} ("),
        format!("done: {}", head(&summary)),
        format!("next: {}", head(&next)),
    ]
    .iter()
    .any(|p| t.contains(p.as_str()));
    match (t.matches(whole.as_str()).count(), part) {
        (1, true) => Some(true),
        (0, false) => Some(false),
        _ => None,
    }
}

/// Every id the start text `t` names as a pending handoff left out, in
/// order, and the count its closing line gives past them, as it gives it
/// (#244, #437): `None` with no count, `Some(0)` for an "and 0 more" (the
/// review of ce390c6 tells them apart), `([], None)` with no such line. Two
/// such lines, or one that does not read so, fail.
fn named_left_out(t: &str) -> (Vec<i64>, Option<usize>) {
    let lines: Vec<&str> = t
        .lines()
        .filter_map(|l| l.strip_prefix("- pending handoffs of session(s) "))
        .collect();
    let [line] = lines.as_slice() else {
        assert!(lines.is_empty(), "one line at most: {t}");
        return (Vec::new(), None);
    };
    let list = line.strip_suffix(": call todo for them").expect(t);
    let (ids, more) = match list.split_once(" and ") {
        Some((ids, more)) => {
            let more = more.strip_suffix(" more").expect(t);
            (ids, Some(more.parse().expect(t)))
        }
        None => (list, None),
    };
    let ids = ids.split(", ").map(|n| n.parse().expect(t)).collect();
    (ids, more)
}

/// What the start text `t` had placed when the turn of session `id`'s
/// pending handoff came: the handoffs come newest first, each where it
/// fits, so `t` up to the first older one it gave, or to the end of the
/// pending handoffs.
fn placed_before(s: &Store, t: &str, id: i64) -> String {
    let section = t.find("## pending handoffs\n").expect(t);
    let end = t[section + 1..]
        .find("\n## ")
        .map_or(t.len(), |i| section + 1 + i + 1);
    pending(s)
        .into_iter()
        .filter(|&older| older < id)
        .filter_map(|older| t.find(&format!("session {older} (")))
        .min()
        .map_or(&t[..end], |at| &t[..at])
        .to_owned()
}

/// The start text `t` gives each of the pending handoffs `ids` (all of
/// them, newest first, as the start places them) whole but those in `out`,
/// and gives no part of these: each would have taken the text past
/// `START_CHARS` where its turn came. Its closing line names exactly the
/// first `LEFT_OUT_IDS` of `out`, in that order, and counts the rest, if
/// there is any: no id more, none less, no other count (the review of
/// a1300ec), and no count at all, not even "and 0 more", when it names
/// them all (the review of ce390c6). Only those it gave count as given,
/// so `todo` brings the others (#244, #437).
fn start_leaves_out_exactly(s: &Store, t: &str, ids: &[i64], out: &[i64]) {
    use nomd_core::context::{LEFT_OUT_IDS, START_CHARS, utf16_len};
    assert!(utf16_len(t) <= START_CHARS, "{} characters", utf16_len(t));
    assert_eq!(pending(s), ids, "every pending handoff, in order");
    for &id in ids {
        let left = out.contains(&id);
        assert_eq!(
            handoff_at_start(s, t, id),
            Some(!left),
            "session {id}, left out: {left}: {t}"
        );
        assert_eq!(s.handoff_given(id).unwrap(), !left, "session {id}");
        if left {
            let h = s.get_session(id).unwrap().unwrap();
            let would =
                utf16_len(&placed_before(s, t, id)) + utf16_len(&nomd_core::render::handoff(&h));
            assert!(would > START_CHARS, "session {id} fits: {would}: {t}");
        }
    }
    let left: Vec<i64> = ids.iter().copied().filter(|id| out.contains(id)).collect();
    assert_eq!(left, out, "left out, in the start's order");
    let named = out.len().min(LEFT_OUT_IDS);
    let rest = out.len() - named;
    assert_eq!(
        named_left_out(t),
        (out[..named].to_vec(), (rest > 0).then_some(rest)),
        "named and counted as left out: {t}"
    );
}

/// Each of `ids` is pending again: neither taken over nor closed, with
/// its close on `branch` reverted and one `pending` event of the discard
/// (#345).
fn put_back(s: &Store, ids: &[i64], branch: &str) {
    for &id in ids {
        let h = s.get_session(id).unwrap().unwrap();
        assert_eq!((h.taken_over_at, h.taken_over_by), (None, None), "{id}");
        assert_eq!(take_over_events(s, id, branch), (1, 0), "{id}");
        let undo = format!("discard:{branch}");
        assert_eq!(take_over_events(s, id, &undo), (1, 1), "{id}");
    }
}

/// #345, the owner's answer (20/12/2026): the start budget is a guide, not
/// a ceiling on a discard. Every handoff from elsewhere the branch closed is
/// pending again, even past it; the start reads each whole or names it as
/// left out, exactly those that do not fit. The budget still holds where
/// someone chooses what to write: `record_session` and `set_brief` are
/// refused until enough are closed.
#[test]
fn a_discard_puts_back_its_handoffs_even_past_the_start_budget() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "a");
    let a = s
        .record_session(
            &"Did a long piece of A on main. ".repeat(170),
            "Go on with A",
        )
        .unwrap();

    // On feat, A's handoff is closed by hand (as a `record_session` the
    // budget refuses says to, #172), and feat records its own: it fits.
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    start(&mut s, "b");
    s.close_handoff(a).unwrap();
    let b = s
        .record_session(&"Tried B on feat, at length. ".repeat(100), "Drop feat")
        .unwrap();
    assert_eq!(pending(&s), vec![b]);
    let before = start_tokens(&s);
    assert!(before <= 3500, "{before}");

    // The plan and the discard put A back, past the budget.
    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_plan("feat").unwrap().handoffs, [a]);
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [a]);
    assert_eq!(pending(&s), vec![b, a]);
    put_back(&s, &[a], "feat");
    let after = start_tokens(&s);
    assert!(after > 3500, "{before} -> {after}");
    assert!(s.discard_plan("feat").is_err(), "discarded");

    // The next start gives feat's whole (the newest, first) and leaves A
    // out whole, named: it does not fit after feat's.
    let t = start(&mut s, "c");
    start_leaves_out_exactly(&s, &t, &[b, a], &[a]);

    // A session that got neither records its own: refused, as a brief is,
    // naming the handoffs to close.
    s.start_session(Some("d")).unwrap();
    let err = s
        .record_session("short", "nothing")
        .unwrap_err()
        .to_string();
    for part in [
        "past the 3500".to_owned(),
        "close_handoff".to_owned(),
        format!("session {a}"),
        format!("session {b}"),
    ] {
        assert!(err.contains(&part), "{part:?} in {err}");
    }
    assert!(s.set_brief("A short brief.").is_err());
    // Closing feat's own, whose work the discard reverted, makes room.
    s.close_handoff(b).unwrap();
    s.record_session("short", "nothing").unwrap();
}

/// #345, the owner's answer: handoffs put back that take the start past
/// its budget even alone, with nothing pending to close and no brief, are
/// put back too, all of them. The start leaves out whole, named for
/// `todo`, exactly those that do not fit under the harness's limit where
/// their turn comes (newest first): an older one that fits after one left
/// out still comes whole.
#[test]
fn a_discard_puts_back_handoffs_past_the_budget_even_alone() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    // Three handoffs of main, each closed on feat as it comes: A short, C
    // and E long.
    let mut closed = Vec::new();
    for (what, long) in [("A", false), ("C", true), ("E", true)] {
        s.set_location(Some("main".into()), Some("/repo".into()));
        start(&mut s, what);
        let summary = if long {
            format!("Did a long piece of {what} on main. ").repeat(140)
        } else {
            format!("Did {what} on main.")
        };
        let id = s
            .record_session(&summary, &format!("Go on with {what}"))
            .unwrap();
        s.set_location(Some("feat".into()), Some("/wt/feat".into()));
        s.start_session(Some("feat")).unwrap();
        s.close_handoff(id).unwrap();
        closed.push(id);
    }
    let &[a, c, e] = closed.as_slice() else {
        unreachable!()
    };
    let b = s.record_session("Tried on feat", "Drop feat").unwrap();
    // feat's own closed too, on feat: it stays closed (the branch module's
    // docs), so nothing is pending and there is no brief.
    s.close_handoff(b).unwrap();
    assert_eq!(pending(&s), Vec::<i64>::new());
    assert_eq!(start_tokens(&s), 0);

    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_plan("feat").unwrap().handoffs, [a, c, e]);
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [a, c, e]);
    assert_eq!(pending(&s), vec![e, c, a]);
    put_back(&s, &[a, c, e], "feat");
    assert!(start_tokens(&s) > 3500, "{}", start_tokens(&s));

    // E comes whole; C does not fit after it and is left out whole, named,
    // not counted as given; A, short, still fits and comes whole.
    let t = start(&mut s, "d");
    start_leaves_out_exactly(&s, &t, &[e, c, a], &[c]);
    // The review of a1300ec: the check is exact. An id more (one that is
    // no session), or a count where there is none, fails it; the review of
    // ce390c6: so does "and 0 more", as the start names every one left out.
    let line = format!("- pending handoffs of session(s) {c}");
    assert!(t.contains(&format!("{line}: call todo for them\n")), "{t}");
    for wrong in [
        t.replace(&line, &format!("{line}, 999")),
        t.replace(&line, &format!("{line}, {a}")),
        t.replace(&line, &format!("{line} and 1 more")),
        t.replace(&line, &format!("{line} and 0 more")),
    ] {
        assert_ne!(wrong, t);
        assert!(misnamed(&s, &wrong, &[e, c, a], &[c]), "{wrong}");
    }
}

/// Whether [`start_leaves_out_exactly`] fails on the start text `t`.
fn misnamed(s: &Store, t: &str, ids: &[i64], out: &[i64]) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        start_leaves_out_exactly(s, t, ids, out)
    }))
    .is_err()
}

/// #345, the review of a1300ec: ten long handoffs of main, closed on feat
/// and put back by its discard. The start gives the newest whole and
/// leaves the nine others out whole: it names the first eight
/// (`LEFT_OUT_IDS`, the number the guide says) and says there is one
/// more; `todo` brings them all (none counts as given). The check of what
/// it names is exact: an id more, one fewer, two swapped or another count
/// fails it.
#[test]
fn a_discard_of_many_handoffs_names_the_first_left_out_and_counts_the_rest() {
    use nomd_core::context::LEFT_OUT_IDS;
    let (mut s, ids) = discard_of_long_handoffs(10);
    let t = start(&mut s, "n");
    let out = &ids[1..];
    assert_eq!(out.len(), LEFT_OUT_IDS + 1);
    start_leaves_out_exactly(&s, &t, &ids, out);
    let named: Vec<String> = out[..LEFT_OUT_IDS].iter().map(i64::to_string).collect();
    let line = format!(
        "- pending handoffs of session(s) {} and 1 more: call todo for them\n",
        named.join(", ")
    );
    assert!(t.contains(&line), "{line:?} in {t}");

    let (first, second) = (out[0], out[1]);
    let head = |a: i64, b: i64| format!("session(s) {a}, {b}, ");
    for wrong in [
        t.replace(&line, &line.replacen(" and", ", 999 and", 1)),
        t.replace(
            &line,
            &line.replacen(" and", &format!(", {} and", out[LEFT_OUT_IDS]), 1),
        ),
        t.replace(
            &line,
            &line.replacen(&head(first, second), &format!("session(s) {first}, "), 1),
        ),
        t.replace(
            &line,
            &line.replacen(&head(first, second), &head(second, first), 1),
        ),
        t.replace(&line, &line.replacen("1 more", "2 more", 1)),
        t.replace(&line, &line.replacen(" and 1 more", "", 1)),
    ] {
        assert_ne!(wrong, t);
        assert!(misnamed(&s, &wrong, &ids, out), "{wrong}");
    }
}

/// #345, the review of ce390c6: one more long handoff than `LEFT_OUT_IDS`,
/// put back by a discard. The start gives the newest whole and leaves out
/// exactly `LEFT_OUT_IDS`: it names them all and gives no count, not
/// "and 0 more". The check requires it: a count of 0 or 1 after them, or
/// one fewer named with "and 1 more" (a cap of one less), fails it.
#[test]
fn a_discard_that_leaves_out_as_many_as_the_start_names_gives_no_count() {
    use nomd_core::context::LEFT_OUT_IDS;
    let (mut s, ids) = discard_of_long_handoffs(LEFT_OUT_IDS + 1);
    let t = start(&mut s, "n");
    let out = &ids[1..];
    assert_eq!(out.len(), LEFT_OUT_IDS);
    start_leaves_out_exactly(&s, &t, &ids, out);
    let named: Vec<String> = out.iter().map(i64::to_string).collect();
    let line = format!(
        "- pending handoffs of session(s) {}: call todo for them\n",
        named.join(", ")
    );
    assert!(t.contains(&line), "{line:?} in {t}");
    assert!(!t.contains(" more: call todo"), "{t}");

    let cap = |named: &[String]| {
        format!(
            "- pending handoffs of session(s) {} and 1 more: call todo for them\n",
            named.join(", ")
        )
    };
    for wrong in [
        t.replace(&line, &line.replacen(": call", " and 0 more: call", 1)),
        t.replace(&line, &line.replacen(": call", " and 1 more: call", 1)),
        t.replace(&line, &cap(&named[..LEFT_OUT_IDS - 1])),
    ] {
        assert_ne!(wrong, t);
        assert!(misnamed(&s, &wrong, &ids, out), "{wrong}");
    }
}

/// `n` long handoffs of main, each closed on feat as it comes, and feat's
/// own closed on it, then feat discarded from main: the store and the `n`
/// put back, newest first (the start's order). Each takes over half of
/// what the start reads, so it gives only the newest whole.
fn discard_of_long_handoffs(n: usize) -> (Store, Vec<i64>) {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    let mut closed = Vec::new();
    for k in 1..=n {
        let what = format!("H{k:02}");
        s.set_location(Some("main".into()), Some("/repo".into()));
        start(&mut s, &what);
        let id = s
            .record_session(
                &format!("{what}: did a long piece on main. ").repeat(140),
                &format!("Go on with {what}"),
            )
            .unwrap();
        s.set_location(Some("feat".into()), Some("/wt/feat".into()));
        s.start_session(Some("feat")).unwrap();
        s.close_handoff(id).unwrap();
        closed.push(id);
    }
    let b = s.record_session("Tried on feat", "Drop feat").unwrap();
    s.close_handoff(b).unwrap();
    assert_eq!(pending(&s), Vec::<i64>::new());

    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_branch("feat").unwrap().handoffs, closed);
    put_back(&s, &closed, "feat");
    closed.reverse();
    (s, closed)
}

/// #345, the review of 790048c: the discard puts back every handoff from
/// elsewhere the branch closed, the base's and another branch's (#59, the
/// owner's answer of 20/12/2026), and leaves the branch's own as it left
/// them: one taken over by the next session on it, one closed by hand on
/// it, and the last one, pending. They tell of the work the discard
/// reverts (the branch module's docs).
#[test]
fn a_discard_leaves_the_branchs_own_handoffs_as_it_left_them() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "m");
    let m = s.record_session("Did M on main", "Go on with M").unwrap();
    s.set_location(Some("other".into()), Some("/wt/other".into()));
    start(&mut s, "o");
    let o = s.record_session("Did O on other", "Go on with O").unwrap();
    assert_eq!(pending(&s), vec![o, m]);

    // On feat: main's and other's closed by hand; feat's first handoff
    // taken over by the next session there, whose own the third closes by
    // hand before writing the last.
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    start(&mut s, "f1");
    s.close_handoff(m).unwrap();
    s.close_handoff(o).unwrap();
    let f1 = s.record_session("Did F1 on feat", "Go on with F1").unwrap();
    start(&mut s, "f2");
    let f2 = s.record_session("Did F2 on feat", "Go on with F2").unwrap();
    start(&mut s, "f3");
    s.close_handoff(f2).unwrap();
    let f3 = s.record_session("Did F3 on feat", "Drop feat").unwrap();
    assert_eq!(pending(&s), vec![f3]);
    fn by(s: &Store, id: i64) -> Option<i64> {
        s.get_session(id).unwrap().unwrap().taken_over_by
    }
    let (taken, closed) = (by(&s, f1), by(&s, f2));
    assert_eq!((taken, closed), (Some(f2), Some(f3)));

    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_plan("feat").unwrap().handoffs, [m, o]);
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [m, o]);
    assert_eq!(pending(&s), vec![f3, o, m]);
    put_back(&s, &[m, o], "feat");
    // feat's own, as feat left them: their events stand.
    assert_eq!((by(&s, f1), by(&s, f2)), (taken, closed));
    for id in [f1, f2] {
        assert_eq!(take_over_events(&s, id, "feat"), (1, 1), "{id}");
        assert_eq!(take_over_events(&s, id, "discard:feat"), (0, 0), "{id}");
    }

    // The next start brings what is pending, whole, and none of feat's
    // closed ones.
    let t = start(&mut s, "n");
    start_leaves_out_exactly(&s, &t, &[f3, o, m], &[]);
    for id in [f1, f2] {
        assert!(!t.contains(&format!("session {id} (")), "{id}: {t}");
    }
}

/// `taken_over` events of session `id`'s handoff on `branch`, and how many
/// of them are not reverted.
fn take_over_events(s: &Store, id: i64, branch: &str) -> (i64, i64) {
    s.connection()
        .query_row(
            "SELECT count(*), count(*) - count(reverted_at) FROM events
              WHERE target_type = 'session' AND target_id = ?1
                AND field = 'taken_over' AND branch = ?2",
            rusqlite::params![id.to_string(), branch],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// #345, from the review: a handoff closed on the branch, written again by
/// its session (pending again, #211) and closed there again has two
/// `taken_over` events on the branch. The discard puts it back once, with
/// one event, and marks both closes reverted.
#[test]
fn a_handoff_closed_twice_on_the_branch_is_put_back_once() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "a");
    let a = s.record_session("Did A on main", "Go on with A").unwrap();

    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    start(&mut s, "b");
    s.close_handoff(a).unwrap();
    let b = s.record_session("Tried B on feat", "Drop feat").unwrap();

    // A's session writes its handoff again, on main: pending again.
    s.set_location(Some("main".into()), Some("/repo".into()));
    s.start_session(Some("a")).unwrap();
    s.record_session("Did more of A on main", "Go on with A, again")
        .unwrap();
    assert_eq!(pending(&s), vec![b, a]);

    // Closed again on feat.
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    s.start_session(Some("b")).unwrap();
    s.close_handoff(a).unwrap();
    assert_eq!(pending(&s), vec![b]);
    assert_eq!(take_over_events(&s, a, "feat"), (2, 2));

    s.set_location(Some("main".into()), Some("/repo".into()));
    let plan = s.discard_plan("feat").unwrap();
    assert_eq!(plan.handoffs, [a], "put back once");
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [a]);
    assert_eq!(pending(&s), vec![b, a]);
    // Both closes reverted, one put back.
    assert_eq!(take_over_events(&s, a, "feat"), (2, 0));
    assert_eq!(take_over_events(&s, a, "discard:feat"), (1, 1));
}

#[test]
fn a_handoff_past_the_start_budget_is_refused_when_written() {
    // #172: the start reads the brief and the pending handoffs whole, so
    // their budget is checked when they are written.
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(109);
    let a = s.record_session(&long, "Go on with the parser").unwrap();
    // A session that did not get it (in parallel): it stays pending.
    s.start_session(Some("b")).unwrap();
    let err = s
        .record_session(&long, "And the lexer too")
        .unwrap_err()
        .to_string();
    assert!(err.contains("past the 3500"), "{err}");
    assert!(
        err.contains("close_handoff") && err.contains(&format!("session {a}")),
        "{err}"
    );
    assert_eq!(pending(&s), vec![a], "nothing was recorded");
    let b = s
        .record_session("Short: lexer started", "Finish the lexer")
        .unwrap();
    assert_eq!(pending(&s), vec![b, a]);

    // The brief shares the budget.
    let err = s
        .set_brief(&"The project brief, a long one. ".repeat(60))
        .unwrap_err()
        .to_string();
    assert!(err.contains("shorten the brief"), "{err}");
    assert_eq!(s.brief().unwrap(), None);
}

/// #260: a handoff from outside the hooks' sessions (a person at a
/// terminal) goes into a session of its own, ended at once, and the next
/// session gets it. The agent's session open in the worktree keeps its own
/// handoff to write, and the actor's session is left as it was. Refused,
/// it leaves no session behind.
#[test]
fn a_handoff_apart_takes_no_open_sessions_place() {
    let mut s = store();
    let agent = s.start_session(Some("claude-1")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "The agent's work"))
        .unwrap();
    // The person's process: no session.
    s.set_session(None);
    let own = s
        .record_handoff_apart(None, "the owner's text", "a step")
        .unwrap();
    assert_ne!(own, agent);
    assert_eq!(s.actor().session_id, None);
    let h = s.get_session(own).unwrap().unwrap();
    assert_eq!(
        (h.external_id, h.summary.as_deref(), h.next_step.as_deref()),
        (None, Some("the owner's text"), Some("a step"))
    );
    assert!(h.ended_at.is_some());
    let a = s.get_session(agent).unwrap().unwrap();
    assert_eq!((a.summary, a.ended_at), (None, None));
    // What it recorded is that session's doing.
    let own_events: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events
              WHERE target_type = 'session' AND target_id = ?1 AND session_id = ?1",
            [own],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(own_events, 3, "summary, next step, end");
    assert_eq!(pending(&s), vec![own]);
    s.set_session(Some(agent));
    assert!(s.needs_handoff().unwrap(), "the agent's is still due");
    s.set_session(None);

    // Past the start budget: refused, and no session is left.
    let sessions = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    let before = sessions(&s);
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(240);
    let err = s
        .record_handoff_apart(None, &long, "Go on")
        .unwrap_err()
        .to_string();
    assert!(err.contains("past the 3500"), "{err}");
    assert_eq!(sessions(&s), before);
    assert_eq!(pending(&s), vec![own]);
}

#[test]
fn an_automatic_handoff_is_cut_to_the_room_left() {
    // #172: written when a session ends, it cannot be refused.
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(109);
    s.record_session(&long, "Go on with the parser").unwrap();
    let sid = s.start_session(Some("claude-m")).unwrap();
    s.note_activity(&nomd_core::draft::Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..nomd_core::draft::Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.end_session(None).unwrap();
    s.take_summary_job(sid).unwrap().unwrap();
    let summary = "The model summarized a long transcript at length. ".repeat(100);
    assert!(s.set_model_handoff(sid, &summary, "Finish #1.").unwrap());
    let h = s.get_session(sid).unwrap().unwrap();
    let got = h.summary.unwrap();
    assert!(got.ends_with('…'), "{got}");
    assert!(got.chars().count() < summary.chars().count() / 2, "{got}");
    assert!(got.chars().count() >= 200, "{got}");
    assert_eq!(h.next_step.as_deref(), Some("Finish #1."));
}

/// Tokens the start reads whole from what was recorded: the brief and the
/// pending handoffs (#172).
fn start_tokens(s: &Store) -> usize {
    use nomd_core::context::{DEFAULT_COUNTER, TokenCounter};
    let brief = s
        .brief()
        .unwrap()
        .map_or(0, |b| DEFAULT_COUNTER.tokens(&format!("{b}\n")));
    brief
        + s.pending_handoffs()
            .unwrap()
            .iter()
            .map(|h| DEFAULT_COUNTER.tokens(&nomd_core::render::handoff(h)))
            .sum::<usize>()
}

/// A session that changes files, with a long last message, and ends
/// without a handoff: its draft becomes one.
fn ends_without_a_handoff(s: &mut Store, n: usize) -> i64 {
    let sid = s.start_session(Some(&format!("claude-{n}"))).unwrap();
    saw(s, &[]);
    let prompt = format!(
        "Session {n}: {}",
        "go on with the parser and the lexer ".repeat(10)
    );
    let changed = numbered(&format!("crates/parser/src/lexer_{n}_"), 1..=12);
    s.note_activity(&Activity {
        prompt: Some(&prompt),
        files: &changed,
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.end_session(None).unwrap();
    sid
}

/// #286: sessions ending in a row without a handoff, with the start's
/// budget all but full. Each automatic handoff used to keep 200 + 200
/// characters however full the budget was, and they piled up past it.
/// Now one is cut to the room left, and with too little room it is
/// written whole but closed: in the history, not at the start.
#[test]
fn automatic_handoffs_never_take_the_start_past_its_budget() {
    use nomd_core::context::START_BUDGET;
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(91);
    let a = s.record_session(&long, "Go on with the parser").unwrap();

    let mut sessions = Vec::new();
    for n in 1..=10 {
        sessions.push(ends_without_a_handoff(&mut s, n));
        assert!(
            start_tokens(&s) <= START_BUDGET,
            "after {n}: {}",
            start_tokens(&s)
        );
    }
    let (mut whole, mut cut, mut closed) = (0, 0, 0);
    for &id in &sessions {
        let h = s.get_session(id).unwrap().unwrap();
        assert_eq!(h.handoff_source.as_deref(), Some("draft"));
        let summary = h.summary.clone().unwrap();
        let draft = s.draft(id).unwrap().summary();
        match (h.taken_over_at.is_some(), summary == draft) {
            (false, true) => whole += 1,
            (false, false) => {
                assert!(summary.ends_with('…'), "{summary}");
                assert!(summary.chars().count() >= 200, "{summary}");
                cut += 1;
            }
            (true, keeps_all) => {
                assert!(keeps_all, "written whole: {summary}");
                assert_eq!(h.taken_over_by, None, "no session took it over");
                closed += 1;
            }
        }
    }
    assert!(whole > 0 && cut > 0 && closed > 0, "{whole} {cut} {closed}");
    assert_eq!(whole + cut + closed, 10);
    // The event says why: no one closed it.
    let last = *sessions.last().unwrap();
    let why: String = s
        .connection()
        .query_row(
            "SELECT new_value FROM events
              WHERE target_type = 'session' AND target_id = ?1 AND field = 'taken_over'",
            [last],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(why, "no room at the start");
    // Told apart from one closed by hand (#489).
    let without = s.handoffs_without_room().unwrap();
    assert_eq!(without.len(), closed);
    assert!(without.contains(&last) && !without.contains(&a));
    let text = start(&mut s, "b");
    assert!(!text.contains(&format!("session {last} (")), "{text}");
    // One line names them, the first eight and how many more (#489).
    let said = "No room for the automatic handoff of session(s) ";
    let crowded = s.handoffs_crowded_out().unwrap();
    assert_eq!(crowded, without.iter().copied().collect::<Vec<_>>());
    let mut names = crowded
        .iter()
        .take(8)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    if closed > 8 {
        names += &format!(" and {} more", closed - 8);
    }
    assert_eq!(text.matches(said).count(), 1, "{text}");
    assert!(text.contains(&format!("{said}{names}: ")), "{text}");

    // Room again: the next one is pending.
    s.close_handoff(a).unwrap();
    assert_eq!(s.handoffs_without_room().unwrap(), without);
    let next = ends_without_a_handoff(&mut s, 11);
    assert!(pending(&s).contains(&next));
    assert!(start_tokens(&s) <= START_BUDGET);

    // Those that took the room closed, the start says no more of it.
    for id in pending(&s) {
        if id != next {
            s.close_handoff(id).unwrap();
        }
    }
    assert_eq!(s.handoffs_without_room().unwrap(), without);
    let text = start(&mut s, "c");
    assert!(text.contains(&format!("session {next} (")), "{text}");
    assert!(!text.contains(said), "{text}");
}

/// #286: the model's summary takes the place of the draft it rewrites. A
/// draft closed for lack of room stays closed, now with the model's text
/// whole; a pending draft whose room cannot hold 200 characters of each
/// part of the summary stays as it is.
#[test]
fn a_model_summary_takes_only_the_place_of_the_draft_it_rewrites() {
    use nomd_core::context::START_BUDGET;
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(100);
    s.record_session(&long, "Go on with the parser").unwrap();
    // A short draft: it fits whole in what is left, then the rest fills.
    let short = s.start_session(Some("claude-short")).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/short.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.end_session(None).unwrap();
    let draft = s.get_session(short).unwrap().unwrap();
    let mut n = 0;
    let closed = loop {
        n += 1;
        let id = ends_without_a_handoff(&mut s, n);
        if s.get_session(id).unwrap().unwrap().taken_over_at.is_some() {
            break id;
        }
    };
    assert!(pending(&s).contains(&short));

    let summary = "The model summarized a long transcript at length. ".repeat(20);
    let next = "Finish the lexer and its tests, then the parser's error recovery. ".repeat(5);
    s.take_summary_job(short).unwrap().unwrap();
    assert!(!s.set_model_handoff(short, &summary, &next).unwrap());
    assert_eq!(
        s.get_session(short).unwrap().unwrap(),
        draft,
        "the draft stays, pending"
    );
    assert!(start_tokens(&s) <= START_BUDGET);

    s.take_summary_job(closed).unwrap().unwrap();
    assert!(s.set_model_handoff(closed, &summary, &next).unwrap());
    let h = s.get_session(closed).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("model"));
    assert!(h.taken_over_at.is_some(), "still closed");
    assert_eq!(h.summary.as_deref(), Some(summary.trim()), "whole");
    assert_eq!(h.next_step.as_deref(), Some(next.trim()));
    assert!(start_tokens(&s) <= START_BUDGET);
}

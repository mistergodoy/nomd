//! A session opened, resumed, joined and ended, by whom, and what its end
//! releases.

use super::*;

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
    let worktree: Option<String> = s
        .connection()
        .query_row("SELECT worktree FROM sessions WHERE id = ?1", [sid], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(worktree.as_deref(), Some("/repo"));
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
    let mut s = open(&path);
    s.start_session(Some("claude-abc")).unwrap();
    drop(s);
    assert!(db::knows_session(&path, " claude-abc\n", None).unwrap());
    assert!(!db::knows_session(&path, "claude-xyz", None).unwrap());

    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 0)
        .unwrap();
    assert!(
        db::knows_session(&path, "claude-abc", None).unwrap(),
        "zeroed"
    );
    assert!(!db::knows_session(&path, "claude-xyz", None).unwrap());

    let empty = tmp.path().join("empty.db");
    std::fs::write(&empty, b"").unwrap();
    assert!(!db::knows_session(&empty, "claude-abc", None).unwrap());
    let other = tmp.path().join("other.db");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE t (x)")
        .unwrap();
    assert!(!db::knows_session(&other, "claude-abc", None).unwrap());
    let junk = tmp.path().join("junk.db");
    std::fs::write(&junk, vec![b'x'; 4096]).unwrap();
    assert!(db::knows_session(&junk, "claude-abc", None).is_err());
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
    let mut s = open(&path);
    s.start_session(Some("claude-abc")).unwrap();
    drop(s);
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch(
        "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; \
         UPDATE sessions SET ended_at = ended_at;",
    )
    .unwrap();
    let started = Instant::now();
    let until = started + Duration::from_millis(300);
    let asked = db::knows_session(&path, "claude-abc", Some(until));
    let took = started.elapsed();
    drop(lock);
    let err = asked.unwrap_err().to_string();
    assert!(err.contains("database is locked"), "{err}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    let until = Instant::now() + Duration::from_secs(5);
    assert!(db::knows_session(&path, "claude-abc", Some(until)).unwrap());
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
fn pulls_are_recorded_only_with_a_session() {
    let mut s = store();
    let id = s.create_item(NewItem::new(Kind::Note, "n")).unwrap();
    pull(&mut s, id, "MCP show", "");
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
    pull(&mut s, id, "MCP show", "");
    assert_eq!(count(&s), 1);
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
    use nomd_core::{Opener, SessionBy, SessionKey};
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
    let opened_by = |s: &Store, id: i64| -> Option<SessionBy> {
        s.see_session(SessionKey::Id(id)).unwrap()?.opened_by
    };
    assert_eq!(opened_by(&s, claude), Some(SessionBy::Hook));
    assert_eq!(opened_by(&s, meta), Some(SessionBy::Mcp));
    assert_eq!(opened_by(&s, 999), None);

    assert_eq!(s.newest_open_session(Some("claude")).unwrap(), Some(claude));
    assert_eq!(s.newest_open_session(Some("codex")).unwrap(), Some(codex));
    assert_eq!(s.newest_open_session(Some("opencode")).unwrap(), None);
    assert_eq!(s.newest_open_session(None).unwrap(), Some(codex));
    s.set_session(None);
    assert_eq!(s.join_or_start_session("claude").unwrap(), (claude, false));
    s.set_session(None);
    let (own, started) = s.join_or_start_session("opencode").unwrap();
    assert!(started);
    assert_eq!(opened_by(&s, own), Some(SessionBy::Mcp));
    assert!(![claude, codex, meta, meta_claude].contains(&own));

    // A hook goes on with the session an MCP server opened: its hooks end
    // it from now on, and it is that harness's to guess.
    assert_eq!(
        s.open_session(Some("ses_1"), hook("opencode")).unwrap(),
        meta
    );
    assert_eq!(opened_by(&s, meta), Some(SessionBy::Hook));
    assert_eq!(s.newest_open_session(Some("opencode")).unwrap(), Some(meta));
    // An MCP server joining a hook's leaves it the hook's.
    s.open_session(Some("ses_1"), mcp("opencode")).unwrap();
    assert_eq!(opened_by(&s, meta), Some(SessionBy::Hook));
    // Ended, then reopened by an MCP server: the server's.
    s.close_session(claude, None).unwrap();
    s.open_session(Some("cc-1"), mcp("claude")).unwrap();
    assert_eq!(opened_by(&s, claude), Some(SessionBy::Mcp));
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
    s.start_item(reviewed, "cli").unwrap();
    let kept = nothing();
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
    refused(s.start_item(c, &holder).map(drop));
    refused(s.start_review(reviewed, &holder).map(drop));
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

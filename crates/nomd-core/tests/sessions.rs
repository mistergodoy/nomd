use nomd_core::{Actor, Error, Kind, NewItem, Store};

fn store() -> Store {
    Store::open_in_memory(Actor {
        session_id: None,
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

#[test]
fn external_id_resumes_the_same_session() {
    let mut s = store();
    let a = s.start_session(Some("claude-abc")).unwrap();
    let b = s.start_session(Some("claude-abc")).unwrap();
    let c = s.start_session(Some("claude-xyz")).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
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
    s.record_pull(id).unwrap();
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
    s.record_pull(id).unwrap();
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
    s.set_status(id, nomd_core::Status::Done, None).unwrap();
    assert!(s.needs_handoff().unwrap());
    // Same summary text again still counts as a new handoff.
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
}

#[test]
fn mcp_process_joins_the_hook_session_of_its_worktree() {
    let path = tempfile::tempdir().unwrap();
    let db = path.path().join("state.db");
    let actor = |wt: &str| Actor {
        session_id: None,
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

#[test]
fn the_start_of_a_session_opens_with_the_guide_and_the_brief() {
    use nomd_core::context::{DEFAULT_COUNTER, GUIDE, START_BUDGET};
    let mut s = store();
    // An empty project still gets the guide: that is when it matters most.
    let empty = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert_eq!(empty.trim_end(), GUIDE);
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

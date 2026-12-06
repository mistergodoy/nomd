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

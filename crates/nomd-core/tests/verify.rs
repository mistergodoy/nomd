use nomd_core::verify::{Finding, Severity, VerifyOptions};
use nomd_core::{Actor, Kind, NewItem, Status, Store};

fn store() -> Store {
    Store::open_in_memory(Actor {
        session_id: None,
        branch: Some("main".into()),
        worktree: Some("/repo".into()),
    })
    .unwrap()
}

const CHECK: VerifyOptions = VerifyOptions {
    full: true,
    fix: false,
};
const FIX: VerifyOptions = VerifyOptions {
    full: true,
    fix: true,
};

fn find<'a>(f: &'a [Finding], check: &str) -> Option<&'a Finding> {
    f.iter().find(|x| x.check == check)
}

fn sql(s: &Store, q: &str) {
    s.connection().execute_batch(q).unwrap();
}

#[test]
fn healthy_database_has_nothing_to_say() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();
    s.create_rule("project", "r", false).unwrap();
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
}

#[test]
fn search_index_problems_are_found_and_fixed() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "Sessões")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Outro")).unwrap();
    // Outdated shadow column, and an index entry removed behind its back.
    sql(
        &s,
        &format!("UPDATE items SET search_title = 'velho' WHERE id = {a}"),
    );
    sql(
        &s,
        "INSERT INTO items_fts(items_fts, rowid, search_title, search_body)
         SELECT 'delete', id, search_title, search_body FROM items WHERE id = 2",
    );

    let f = s.verify(None, CHECK).unwrap();
    let idx = find(&f, "search index").unwrap();
    assert_eq!(idx.severity, Severity::Warning);
    assert!(
        idx.message.contains("items_fts") && idx.message.contains("1 row"),
        "{idx:?}"
    );
    assert!(!idx.fixed);

    assert!(
        find(&s.verify(None, FIX).unwrap(), "search index")
            .unwrap()
            .fixed
    );
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
    assert_eq!(s.search("sessão", 5).unwrap().len(), 1);
}

#[test]
fn cycles_made_outside_the_core_are_errors() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    let b = s.create_item(NewItem::new(Kind::Task, "b")).unwrap();
    sql(
        &s,
        &format!(
            "INSERT INTO links(src_id, dst_id, kind) VALUES ({a}, {b}, 'blocks'), ({b}, {a}, 'blocks');
             UPDATE items SET parent_id = {b} WHERE id = {a};
             UPDATE items SET parent_id = {a} WHERE id = {b};"
        ),
    );
    let f = s.verify(None, CHECK).unwrap();
    let cycles: Vec<&Finding> = f.iter().filter(|x| x.check == "cycles").collect();
    assert_eq!(cycles.len(), 2, "{f:?}");
    assert!(cycles.iter().all(|c| c.severity == Severity::Error));
    assert_eq!(f[0].severity, Severity::Error, "errors first");
}

#[test]
fn stale_work_sessions_and_claims() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "quiet")).unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();
    let b = s.create_item(NewItem::new(Kind::Task, "held")).unwrap();
    let c = s
        .create_item(NewItem::new(Kind::Task, "old claim"))
        .unwrap();
    s.claim(c, "someone").unwrap();

    // A session that ended still holding a claim (written before
    // SessionEnd released claims), and one never ended.
    let ended = s.start_session(Some("x")).unwrap();
    s.close_session(ended, None).unwrap();
    s.claim(b, &nomd_core::session_holder(ended)).unwrap();
    let never = s.start_session(Some("y")).unwrap();
    let current = s.start_session(Some("z")).unwrap();
    sql(
        &s,
        &format!(
            "UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = {a};
             UPDATE items SET claimed_at = '2020-01-01T00:00:00Z' WHERE id = {c};
             UPDATE sessions SET started_at = '2020-01-01T00:00:00Z' WHERE id IN ({never}, {current});"
        ),
    );

    let f = s.verify(None, CHECK).unwrap();
    assert!(
        find(&f, "stale work")
            .unwrap()
            .message
            .contains(&format!("#{a}"))
    );
    let sessions = find(&f, "sessions").unwrap();
    assert!(
        sessions.message.contains(&never.to_string()),
        "{sessions:?}"
    );
    assert!(
        !sessions.message.contains(&current.to_string()),
        "the running session is not stale"
    );
    let claims: Vec<&Finding> = f.iter().filter(|x| x.check == "claims").collect();
    assert_eq!(claims.len(), 2, "{claims:?}");

    s.verify(None, FIX).unwrap();
    assert_eq!(s.get_item(b).unwrap().claimed_by, None, "orphan released");
    assert_eq!(
        s.get_item(c).unwrap().claimed_by.as_deref(),
        Some("someone"),
        "an old claim is only reported"
    );
    assert!(s.get_session(never).unwrap().unwrap().ended_at.is_some());
    assert!(s.get_session(current).unwrap().unwrap().ended_at.is_none());
}

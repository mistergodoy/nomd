//! Claims and branches: whose work a claim released by nomd is (#338), and one
//! put back by a discard.

use super::*;

/// #271: a claim put back on work closed elsewhere in the meantime. The
/// branch only released the claim, so its history shows no conflict, and
/// the claim alone would go back onto a done task.
#[test]
fn a_claim_put_back_on_closed_work_is_a_conflict() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Shared");
    s.claim(a, "session-1").unwrap();

    on(&mut s, "feat");
    s.release(a, None).unwrap();

    on(&mut s, "main");
    done(&mut s, a).unwrap();

    let d = s.discard_branch("feat").unwrap();
    assert_eq!(d.conflicts.len(), 1, "{:?}", d.conflicts);
    assert!(
        d.conflicts[0].contains("task done claimed by session-1"),
        "{:?}",
        d.conflicts
    );
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::Done, None));
}

/// #225: discarding a branch puts back the status it changed, which is
/// not starting work: work in progress whose claim was released (its
/// session ended) goes back to in_progress without a holder, past the
/// trigger that asks a claim of work moved there.
#[test]
fn discard_puts_back_work_in_progress_without_a_holder() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Long task");
    s.set_status(a, Status::InProgress, None).unwrap();
    s.release(a, None).unwrap();

    on(&mut s, "feat");
    s.set_status(a, Status::Blocked, Some("the vendor"))
        .unwrap();
    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::InProgress, None));
    // The mark that let it through is gone with the transaction.
    let marks: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM meta WHERE key = 'restoring'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(marks, 0);
    // And the rule holds again outside the discard.
    let b = task(&mut s, Kind::Task, "Other");
    assert!(
        s.connection()
            .execute("UPDATE items SET status = 'in_progress' WHERE id = ?1", [b])
            .is_err()
    );
}

/// The last event on item `id`'s claim: (branch, old holder, new holder).
fn last_claim_event(s: &Store, id: i64) -> (Option<String>, Option<String>, Option<String>) {
    let e = s
        .item_events(id)
        .unwrap()
        .into_iter()
        .rfind(|e| e.field.as_deref() == Some("claimed_by"))
        .unwrap();
    (e.branch, e.old_value, e.new_value)
}

/// #338 (and #324): a claim made on the base and released by nomd at the
/// end of a session on a branch is not that branch's work. The release is
/// definitive, on the base, with the subagent that held the claim; the
/// discard of the branch does not put back the claim of a session that is
/// over.
#[test]
fn a_claim_released_at_the_end_is_not_the_branchs_work() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Delegated");
    let sid = s.start_session(Some("claude-b")).unwrap();
    let agent = nomd_core::conversation_holder(sid, Some("agent-1"));
    s.claim(a, &agent).unwrap();

    on(&mut s, "feat");
    s.end_session(None).unwrap();
    assert_eq!(
        last_claim_event(&s, a),
        (Some("main".into()), Some(agent), None)
    );
    assert_eq!(s.get_item(a).unwrap().pending_on, Vec::<String>::new());
    on(&mut s, "main");
    let plan = s.discard_plan("feat").unwrap();
    assert!(plan.restore.is_empty(), "{:?}", plan.restore);
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::InProgress, None));
}

/// #338: a claim made on a branch and released by nomd when the session
/// ends elsewhere goes with the branch: its discard sees the claim come
/// and go (before, the release on the base was a change made elsewhere,
/// a conflict), and the task goes back to open.
#[test]
fn a_claim_made_on_a_branch_is_released_on_it() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Tried on feat");
    on(&mut s, "feat");
    let sid = s.start_session(Some("claude-c")).unwrap();
    s.claim(a, &nomd_core::session_holder(sid)).unwrap();

    on(&mut s, "main");
    s.end_session(None).unwrap();
    assert_eq!(last_claim_event(&s, a).0.as_deref(), Some("feat"));
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.claimed_by), (Status::Open, None));
}

/// #338: the claims nomd releases on a branch already merged (the end of
/// a session or subagent that stayed on it, verify finding a session over)
/// do not make it active again: the merge made the claim definitive, and
/// its release is too. New work still does (#219).
#[test]
fn releasing_claims_does_not_resume_a_merged_branch() {
    let mut s = store();
    on(&mut s, "feat");
    let a = task(&mut s, Kind::Task, "Held to the end");
    let b = task(&mut s, Kind::Task, "Held by a subagent");
    let c = task(&mut s, Kind::Task, "Held by a session gone");
    let gone = s.start_session(Some("claude-gone")).unwrap();
    s.claim(c, &nomd_core::session_holder(gone)).unwrap();
    let sid = s.start_session(Some("claude-d")).unwrap();
    s.claim(a, &nomd_core::session_holder(sid)).unwrap();
    s.claim(b, &nomd_core::conversation_holder(sid, Some("agent-1")))
        .unwrap();
    // The session that held `c` ended with its claim left behind.
    s.connection()
        .execute(
            "UPDATE sessions SET ended_at = strftime('%Y-%m-%dT%H:%M:%SZ','now') WHERE id = ?1",
            [gone],
        )
        .unwrap();

    on(&mut s, "main");
    s.merge_branch("feat").unwrap();
    on(&mut s, "feat");
    let state = |s: &Store| {
        s.list_branches()
            .unwrap()
            .into_iter()
            .find(|i| i.name == "feat")
            .unwrap()
            .state
    };
    s.end_agent("agent-1").unwrap();
    s.verify(
        None,
        nomd_core::verify::VerifyOptions {
            full: false,
            fix: true,
        },
    )
    .unwrap();
    s.end_session(None).unwrap();
    assert_eq!(state(&s), "merged");
    for id in [a, b, c] {
        assert_eq!(s.get_item(id).unwrap().claimed_by, None, "#{id}");
        assert_eq!(last_claim_event(&s, id).0.as_deref(), Some("main"), "#{id}");
    }
    let report = s
        .verify(
            None,
            nomd_core::verify::VerifyOptions {
                full: false,
                fix: false,
            },
        )
        .unwrap();
    assert!(
        !report
            .iter()
            .any(|f| f.message.contains("after it was resolved")),
        "{report:?}"
    );

    task(&mut s, Kind::Task, "New work");
    assert_eq!(state(&s), "active");
}

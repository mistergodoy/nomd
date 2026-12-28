//! A discard puts back each field its branch changed, unless it changed
//! elsewhere since: that is a conflict, said and left.

use super::*;

#[test]
fn discard_reverts_work_and_keeps_knowledge() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Existing task");
    let b = task(&mut s, Kind::Bug, "Existing bug");

    on(&mut s, "feat");
    let c = task(&mut s, Kind::Task, "Branch task");
    let mut child = NewItem::new(Kind::Task, "Branch subtask");
    child.parent_id = Some(c);
    let d = s.create_item(child).unwrap();
    // Claiming what is open starts it.
    s.claim(a, "session-9").unwrap();
    s.update_item(
        a,
        ItemPatch {
            title: Some("Renamed on branch".into()),
            ..Default::default()
        },
    )
    .unwrap();
    done(&mut s, b).unwrap();
    let note = task(&mut s, Kind::Note, "Learned on branch");
    let bug = task(&mut s, Kind::Bug, "Found on branch");
    done(&mut s, bug).unwrap();
    let mut perm = NewItem::new(Kind::Task, "Permanent task");
    perm.permanent = true;
    let perm = s.create_item(perm).unwrap();
    let rule = s.create_rule("project", "Rule from branch", false).unwrap();
    s.link(c, LinkKind::Blocks, a).unwrap();

    on(&mut s, "main");
    let plan = s.discard_plan("feat").unwrap();
    let discarded: Vec<i64> = plan.discard.iter().map(|i| i.id).collect();
    assert_eq!(discarded, [d, c], "children first");
    let kept: Vec<i64> = plan.kept_items.iter().map(|i| i.id).collect();
    assert_eq!(kept, [note, bug, perm]);
    assert_eq!(plan.kept_rules, [(rule, "Rule from branch".to_owned())]);
    assert_eq!(plan.links.len(), 1);
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    let fields: Vec<(i64, &str)> = plan
        .restore
        .iter()
        .map(|c| (c.item, c.field.as_str()))
        .collect();
    assert_eq!(
        fields,
        [
            (a, "claimed_by"),
            (a, "status"),
            (a, "title"),
            (b, "status"),
            (bug, "status")
        ]
    );
    // The plan writes nothing.
    assert_eq!(s.get_item(a).unwrap().status, Status::InProgress);

    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);

    let a = s.get_item(a).unwrap();
    assert_eq!(
        (a.status, a.title.as_str()),
        (Status::Open, "Existing task")
    );
    assert_eq!(a.claimed_by, None);
    assert_eq!(s.get_item(b).unwrap().status, Status::Open);
    assert_eq!(s.get_item(c).unwrap().status, Status::Discarded);
    assert_eq!(s.get_item(d).unwrap().status, Status::Discarded);
    assert_eq!(s.get_item(note).unwrap().status, Status::Open, "kept");
    assert_eq!(
        s.get_item(bug).unwrap().status,
        Status::Open,
        "kept, work undone"
    );
    assert_eq!(
        s.get_item(perm).unwrap().status,
        Status::Open,
        "permanent kept"
    );
    assert_eq!(s.list_rules(false).unwrap().len(), 1, "rule kept");
    assert!(s.show(a.id).unwrap().links.is_empty(), "link undone");
    // Search follows the restored title.
    assert_eq!(s.search("existing task", 5).unwrap()[0].id, a.id);

    let branches = s.list_branches().unwrap();
    assert_eq!(branches[0].state, "discarded");
    let reverted: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE branch = 'feat' AND reverted_at IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // c, d created; a status, claim, title; link; b and bug each through
    // in_progress (#229): status, claim, status, release.
    // Creations of kept items stay unreverted.
    assert_eq!(reverted, 14);
    assert!(s.discard_branch("feat").is_err(), "already discarded");
}

#[test]
fn a_field_changed_elsewhere_is_a_conflict_not_overwritten() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Shared");

    on(&mut s, "feat");
    s.update_item(
        a,
        ItemPatch {
            priority: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();

    on(&mut s, "main");
    s.update_item(
        a,
        ItemPatch {
            priority: Some(1),
            ..Default::default()
        },
    )
    .unwrap();

    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.conflicts.len(), 1, "{:?}", done.conflicts);
    assert!(done.conflicts[0].contains("priority"));
    let a = s.get_item(a).unwrap();
    assert_eq!(a.priority, 1, "main's change stays");
    assert_eq!(a.status, Status::Open, "the rest is reverted");
}

/// #664: the mark of the owner's wait goes back with the wait. The
/// owner's answer to wait, discarded, leaves the question as it was,
/// unmarked; their release, discarded, leaves the item waiting for their
/// go-ahead again. One marked with no event that puts the mark back (its
/// events undone) loses it with the wait.
#[test]
fn the_owners_wait_goes_back_with_its_mark() {
    use nomd_core::{Choice, OwnerAnswer};
    let mut s = store();
    let wait = [
        Choice::new("publish", None),
        Choice::new("wait", None).waiting(),
    ];
    let a = task(&mut s, Kind::Task, "Publish");
    s.ask_owner(a, "Publish now?", &wait).unwrap();
    let b = task(&mut s, Kind::Task, "Announce");
    s.ask_owner(b, "Announce now?", &wait).unwrap();
    s.answer_owner(b, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    let c = task(&mut s, Kind::Task, "Rename");
    s.ask_owner(c, "Rename now?", &wait).unwrap();

    on(&mut s, "feat");
    s.answer_owner(a, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    s.answer_owner(b, &OwnerAnswer::Release(None), "web", false)
        .unwrap();
    s.answer_owner(c, &OwnerAnswer::Choice(1, None), "web", false)
        .unwrap();
    assert!(s.get_item(a).unwrap().waits_for_owner_release());
    assert!(!s.get_item(b).unwrap().owner_wait);
    // c's mark with no event of it.
    s.connection()
        .execute(
            "UPDATE events SET reverted_at = '2026-12-19T00:00:00Z'
              WHERE target_type = 'item' AND target_id = ?1 AND field = 'owner_wait'",
            [c.to_string()],
        )
        .unwrap();

    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    for id in [a, c] {
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.owner_wait, i.choices.len()),
            (Status::AwaitingOwner, false, 2),
            "#{id}"
        );
    }
    let i = s.get_item(b).unwrap();
    assert_eq!((i.status, i.owner_wait), (Status::Blocked, true));
    let told: Vec<i64> = s.owner_waits().unwrap().iter().map(|i| i.id).collect();
    assert_eq!(told, [b]);
    s.answer_owner(b, &OwnerAnswer::Release(None), "web", false)
        .unwrap();
    assert_eq!(s.get_item(b).unwrap().status, Status::Open);
}

/// Review of ace351b (#664): the mark goes back only with the wait it
/// marked. The owner released the item on a branch, and main blocked it
/// on a supplier since: discarding the branch keeps main's wait, as a
/// conflict, and the mark off with it. Put back alone, it would let the
/// owner release the supplier's wait. Nor when main only changed the
/// reason, with the status as the branch left it.
#[test]
fn the_owners_mark_does_not_go_back_onto_a_wait_from_outside() {
    use nomd_core::{Choice, OwnerAnswer};
    let mut s = store();
    let wait = [
        Choice::new("publish", None),
        Choice::new("wait", None).waiting(),
    ];
    let a = task(&mut s, Kind::Task, "Publish");
    let b = task(&mut s, Kind::Task, "Announce");
    for id in [a, b] {
        s.ask_owner(id, "Now?", &wait).unwrap();
        s.answer_owner(id, &OwnerAnswer::Choice(1, None), "web", false)
            .unwrap();
    }

    on(&mut s, "feat");
    s.answer_owner(a, &OwnerAnswer::Release(None), "web", false)
        .unwrap();
    // b waits on something else now: the branch's change of the reason
    // takes the mark off.
    s.set_status(b, Status::Blocked, Some("the lawyer"))
        .unwrap();
    assert!(!s.get_item(b).unwrap().owner_wait);

    on(&mut s, "main");
    s.set_status(a, Status::Blocked, Some("supplier approval"))
        .unwrap();
    s.set_status(b, Status::Blocked, Some("supplier approval"))
        .unwrap();
    let plan = s.discard_plan("feat").unwrap();
    assert!(
        plan.restore.iter().all(|c| c.field != "owner_wait"),
        "{:?}",
        plan.restore
    );
    let done = s.discard_branch("feat").unwrap();
    for id in [a, b] {
        assert!(
            done.conflicts
                .iter()
                .any(|c| c.starts_with(&format!("#{id} owner_wait:"))),
            "#{id}: {:?}",
            done.conflicts
        );
        let i = s.get_item(id).unwrap();
        assert_eq!(
            (i.status, i.blocked_reason.as_deref(), i.owner_wait),
            (Status::Blocked, Some("supplier approval"), false),
            "#{id}"
        );
        let e = s
            .answer_owner(id, &OwnerAnswer::Release(None), "web", false)
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("only an item the owner told to wait"),
            "#{id}: {e}"
        );
    }
    assert!(s.owner_waits().unwrap().is_empty());
}

/// #344: the history holds values masked (#176). A body from before #169
/// with a password in it is in the branch's first event only masked: put
/// back, the item would hold a text it never had, with no word of it. A
/// conflict that never shows the password; the title the branch changed
/// with it still goes back.
#[test]
fn a_value_the_history_holds_masked_is_not_put_back() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Deploy");
    // Written before #169, outside the checks.
    s.connection()
        .execute(
            "UPDATE items SET body = ?1 WHERE id = ?2",
            rusqlite::params!["deploy with password=hunter2hunter2 on staging", a],
        )
        .unwrap();

    on(&mut s, "feat");
    s.update_item(
        a,
        ItemPatch {
            title: Some("Deploy, renamed".into()),
            body: Some(Some("rewritten on the branch".into())),
            ..Default::default()
        },
    )
    .unwrap();

    on(&mut s, "main");
    let plan = s.discard_plan("feat").unwrap();
    assert_eq!(plan.conflicts.len(), 1, "{:?}", plan.conflicts);
    let conflict = &plan.conflicts[0];
    assert!(
        conflict.contains(&format!("#{a} body")) && conflict.contains("masked"),
        "{conflict}"
    );
    assert!(!conflict.contains("hunter2"), "{conflict}");
    let fields: Vec<&str> = plan.restore.iter().map(|c| c.field.as_str()).collect();
    assert_eq!(fields, ["title"], "the body is not put back");

    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.conflicts, plan.conflicts);
    let a = s.get_item(a).unwrap();
    assert_eq!(a.title, "Deploy", "the rest goes back");
    assert_eq!(
        a.body.as_deref(),
        Some("rewritten on the branch"),
        "kept as it is, not replaced by the masked text"
    );
}

/// The value the branch wrote last is compared as the history holds it:
/// an older nomd wrote a token in the body on the branch and kept it whole
/// in the history, which `verify --fix` masked since. That is not a change
/// elsewhere, and no conflict shows the token: the body goes back.
#[test]
fn the_last_value_is_compared_masked() {
    const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Deploy");
    s.update_item(
        a,
        ItemPatch {
            body: Some(Some("before the branch".into())),
            ..Default::default()
        },
    )
    .unwrap();

    on(&mut s, "feat");
    s.update_item(
        a,
        ItemPatch {
            title: Some("Deploy, renamed".into()),
            ..Default::default()
        },
    )
    .unwrap();
    // Written before #169, outside the checks; its event as `verify
    // --fix` leaves it.
    let body = format!("deploy with {GH}");
    s.connection()
        .execute(
            "UPDATE items SET body = ?1 WHERE id = ?2",
            rusqlite::params![body, a],
        )
        .unwrap();
    s.connection()
        .execute(
            "INSERT INTO events(target_type, target_id, action, field, old_value, new_value,
                                branch)
             VALUES ('item', ?1, 'update', 'body', 'before the branch', ?2, 'feat')",
            rusqlite::params![a.to_string(), nomd_core::secrets::mask(&body)],
        )
        .unwrap();

    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let shown = format!("{:?}", done.restore);
    assert!(shown.contains("[secret: a GitHub token]"), "{shown}");
    assert!(!shown.contains("ghp_"), "{shown}");
    let a = s.get_item(a).unwrap();
    assert_eq!(a.title, "Deploy");
    assert_eq!(a.body.as_deref(), Some("before the branch"));
}

/// #271: a task in progress that the branch released and made a note. The
/// kind is content, kept on what is knowledge now, and putting back its
/// status and claim would leave a note in progress with a claim, which the
/// write path never does: a conflict, shown by the plan already.
#[test]
fn a_task_made_a_note_on_the_branch_does_not_get_back_its_status_and_claim() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Started on main");
    s.claim(a, "session-77").unwrap();

    on(&mut s, "feat");
    s.set_status(a, Status::Open, None).unwrap();
    s.update_item(
        a,
        ItemPatch {
            kind: Some(Kind::Note),
            ..Default::default()
        },
    )
    .unwrap();

    on(&mut s, "main");
    let plan = s.discard_plan("feat").unwrap();
    assert!(plan.restore.is_empty(), "{:?}", plan.restore);
    assert_eq!(plan.conflicts.len(), 1, "{:?}", plan.conflicts);
    assert!(
        plan.conflicts[0].contains(&format!("#{a}"))
            && plan.conflicts[0].contains("note in_progress"),
        "{:?}",
        plan.conflicts
    );

    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.conflicts, plan.conflicts);
    let i = s.get_item(a).unwrap();
    assert_eq!(
        (i.kind, i.status, i.claimed_by),
        (Kind::Note, Status::Open, None),
        "stays as the branch left it"
    );
}

/// #271: states from before v18, which the `restoring` mark let a discard
/// put back. A decision done (the v17 variant) does not go back to done;
/// a claim left on an open item (#295) does not stop another field from
/// going back, since the restore touches neither status nor claim.
#[test]
fn states_from_before_v18_are_held_only_where_the_restore_touches_them() {
    let mut s = store();
    let d = task(&mut s, Kind::Decision, "Decided long ago");
    let a = task(&mut s, Kind::Task, "Claimed under v17");
    // What v17 allowed, as a database migrated to v18 may still hold.
    s.connection()
        .execute_batch(&format!(
            "INSERT INTO meta(key, value) VALUES ('restoring', '1');
             UPDATE items SET status = 'done', closed_at = '2026-12-01T00:00:00Z'
              WHERE id = {d};
             UPDATE items SET claimed_by = 'session-old', claimed_at = '2026-12-01T00:00:00Z'
              WHERE id = {a};
             DELETE FROM meta WHERE key = 'restoring';"
        ))
        .unwrap();

    on(&mut s, "feat");
    s.set_status(d, Status::Open, None).unwrap();
    s.update_item(
        a,
        ItemPatch {
            title: Some("Renamed on the branch".into()),
            ..Default::default()
        },
    )
    .unwrap();

    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.conflicts.len(), 1, "{:?}", done.conflicts);
    assert!(
        done.conflicts[0].contains(&format!("#{d}")) && done.conflicts[0].contains("decision done"),
        "{:?}",
        done.conflicts
    );
    assert_eq!(s.get_item(d).unwrap().status, Status::Open);
    let a = s.get_item(a).unwrap();
    assert_eq!(a.title, "Claimed under v17", "the title goes back");
    assert_eq!(a.claimed_by.as_deref(), Some("session-old"), "untouched");
}

#[test]
fn merge_keeps_everything() {
    let mut s = store();
    on(&mut s, "feat");
    let c = task(&mut s, Kind::Task, "Branch task");
    on(&mut s, "main");
    s.merge_branch("feat").unwrap();
    assert_eq!(s.get_item(c).unwrap().status, Status::Open);
    assert_eq!(s.list_branches().unwrap()[0].state, "merged");
    assert!(s.discard_branch("feat").is_err());
    assert!(s.merge_branch("main").is_err(), "base");
    assert!(s.merge_branch("nope").is_err());
}

/// #288: the resolution a discard puts back is the one searched.
#[test]
fn a_resolution_put_back_is_the_one_searched() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Busca");
    let finish = |s: &mut Store, summary: &str| {
        s.set_status(a, Status::InProgress, None).unwrap();
        s.finish_item(
            a,
            Some(summary),
            Some(&nomd_core::Kept::Nothing("nada a guardar".into())),
        )
        .unwrap();
    };
    finish(&mut s, "commit afb8b30");

    on(&mut s, "feat");
    finish(&mut s, "commit cf07733");
    assert_eq!(s.search("cf07733", 5).unwrap()[0].id, a);

    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let r = s.get_item(a).unwrap().resolution.unwrap();
    assert!(r.starts_with("commit afb8b30"), "{r}");
    assert!(s.search("cf07733", 5).unwrap().is_empty());
    assert_eq!(s.search("afb8b30", 5).unwrap()[0].id, a);
}

/// #270: a discard run from a worktree of another branch (verify asks at
/// the start of any session) writes its undo on `discard:<name>`, not on
/// that branch: it is not that branch's pending work, so discarding it
/// later does not undo the first discard.
#[test]
fn a_discard_run_from_another_branch_is_not_that_branchs_work() {
    let mut s = store();
    on(&mut s, "feat-a");
    let y = task(&mut s, Kind::Task, "Work of feat-a");
    on(&mut s, "feat-c");
    let c = task(&mut s, Kind::Task, "Work of feat-c");
    let events_of = |s: &Store, b: &str| {
        s.list_branches()
            .unwrap()
            .into_iter()
            .find(|i| i.name == b)
            .unwrap()
            .events
    };
    let before = events_of(&s, "feat-c");

    let done = s.discard_branch("feat-a").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let item = s.get_item(y).unwrap();
    assert_eq!(item.status, Status::Discarded);
    assert!(item.pending_on.is_empty(), "{:?}", item.pending_on);
    assert_eq!(events_of(&s, "feat-c"), before, "nothing written on feat-c");
    let last = s.item_events(y).unwrap().pop().unwrap();
    assert_eq!(last.branch.as_deref(), Some("discard:feat-a"));

    let plan = s.discard_plan("feat-c").unwrap();
    assert!(plan.restore.is_empty(), "{:?}", plan.restore);
    assert_eq!(plan.discard.iter().map(|i| i.id).collect::<Vec<_>>(), [c]);
    s.discard_branch("feat-c").unwrap();
    assert_eq!(
        s.get_item(y).unwrap().status,
        Status::Discarded,
        "the first discard stands"
    );
}

/// #270: what one discard put back is no change elsewhere for the next.
/// Two branches changed the same field one after the other: discarding the
/// later puts back the earlier one's value, and discarding the earlier one
/// then puts back the value from before both, with no conflict. An item
/// created on a branch and touched by another one discarded before is
/// discarded with it.
#[test]
fn an_undone_change_is_not_a_change_elsewhere_for_the_next_discard() {
    let mut s = store();
    let x = task(&mut s, Kind::Task, "Shared");
    let priority = |s: &mut Store, id, p| {
        s.update_item(
            id,
            ItemPatch {
                priority: Some(p),
                ..Default::default()
            },
        )
        .unwrap();
    };
    on(&mut s, "feat-a");
    priority(&mut s, x, 1);
    let z = task(&mut s, Kind::Task, "Made on feat-a");
    on(&mut s, "feat-b");
    priority(&mut s, x, 0);
    s.set_status(z, Status::InProgress, None).unwrap();

    on(&mut s, "main");
    let done = s.discard_branch("feat-b").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    assert_eq!(s.get_item(x).unwrap().priority, 1, "feat-a's value");
    assert_eq!(s.get_item(z).unwrap().status, Status::Open);

    let done = s.discard_branch("feat-a").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    assert_eq!(s.get_item(x).unwrap().priority, 2, "before both");
    assert_eq!(s.get_item(z).unwrap().status, Status::Discarded);
}

/// #867: a discard leaves no open item in the archive. One the branch closed
/// and main archived leaves it as it reopens, and the plan says so; one the
/// branch unarchived and main reopened stays out of it; one still closed goes
/// back into it.
#[test]
fn a_discard_leaves_no_open_item_archived() {
    let mut s = store();
    let closed_there = task(&mut s, Kind::Task, "Closed on the branch");
    let reopened = task(&mut s, Kind::Task, "Reopened on main");
    let closed = task(&mut s, Kind::Task, "Closed all along");
    let both = task(
        &mut s,
        Kind::Task,
        "Closed there, archived here, unarchived there",
    );
    for id in [reopened, closed] {
        done(&mut s, id).unwrap();
        s.archive(id).unwrap();
    }

    on(&mut s, "feat");
    done(&mut s, closed_there).unwrap();
    done(&mut s, both).unwrap();
    s.unarchive(reopened).unwrap();
    s.unarchive(closed).unwrap();

    on(&mut s, "main");
    s.archive(closed_there).unwrap();
    s.archive(both).unwrap();
    s.set_status(reopened, Status::Open, None).unwrap();
    on(&mut s, "feat");
    s.unarchive(both).unwrap();
    on(&mut s, "main");
    let plan = s.discard_plan("feat").unwrap();
    let archive: Vec<(i64, Option<&str>)> = plan
        .restore
        .iter()
        .filter(|c| c.field == "archived")
        .map(|c| (c.item, c.to.as_deref()))
        .collect();
    assert_eq!(archive, [(closed_there, Some("0")), (closed, Some("1"))]);
    let undone = s.discard_branch("feat").unwrap();
    assert_eq!(undone.conflicts.len(), 1, "{:?}", undone.conflicts);
    assert!(
        undone.conflicts[0].starts_with(&format!("#{reopened} archived: its status was changed")),
        "{:?}",
        undone.conflicts
    );
    let now = |id: i64| {
        let i = s.get_item(id).unwrap();
        (i.status, i.archived)
    };
    assert_eq!(now(closed_there), (Status::Open, false));
    assert_eq!(now(reopened), (Status::Open, false));
    assert_eq!(now(closed), (Status::Done, true));
    assert_eq!(now(both), (Status::Open, false));
    // Taken out of the archive with the status: in the history too.
    let events = s.show(closed_there).unwrap().events;
    let last = events
        .iter()
        .filter(|e| e.field.as_deref() == Some("archived"))
        .max_by_key(|e| e.id)
        .unwrap();
    assert_eq!(last.new_value.as_deref(), Some("0"), "{events:?}");
}

/// Review of 58231a1 (#867): an item closed anew on main is not archived by the
/// discard, whether the branch reopened it or only took it out of the archive:
/// what main finished stays in the lists, and the conflict says so.
#[test]
fn a_discard_does_not_archive_an_item_closed_anew() {
    let mut s = store();
    let reopened = task(&mut s, Kind::Task, "Reopened there, finished here");
    let unarchived = task(&mut s, Kind::Task, "Unarchived there, redone here");
    for id in [reopened, unarchived] {
        done(&mut s, id).unwrap();
        s.archive(id).unwrap();
    }
    on(&mut s, "feat");
    s.set_status(reopened, Status::Open, None).unwrap();
    s.unarchive(unarchived).unwrap();
    on(&mut s, "main");
    s.set_status(unarchived, Status::Open, None).unwrap();
    for id in [reopened, unarchived] {
        done(&mut s, id).unwrap();
    }
    let undone = s.discard_branch("feat").unwrap();
    for id in [reopened, unarchived] {
        let i = s.get_item(id).unwrap();
        assert_eq!((i.status, i.archived), (Status::Done, false), "#{id}");
        assert!(
            undone
                .conflicts
                .iter()
                .any(|c| c.starts_with(&format!("#{id} archived:"))),
            "#{id}: {:?}",
            undone.conflicts
        );
    }
}

/// How many events of `branch` still wait for it to be resolved.
fn pending(s: &Store, branch: &str) -> i64 {
    s.connection()
        .query_row(
            "SELECT count(*) FROM events WHERE branch = ?1 AND reverted_at IS NULL",
            [branch],
            |r| r.get(0),
        )
        .unwrap()
}

/// #868: closed there, archived here, reopened there. The status is as it was
/// already, and what the branch did to the archive is undone with nothing to
/// put back: no event of it is left over.
#[test]
fn an_archive_undone_with_no_status_to_put_back_leaves_no_event() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Closed and reopened there");
    on(&mut s, "feat");
    done(&mut s, a).unwrap();
    on(&mut s, "main");
    s.archive(a).unwrap();
    on(&mut s, "feat");
    s.set_status(a, Status::Open, None).unwrap();
    on(&mut s, "main");
    let undone = s.discard_branch("feat").unwrap();
    assert!(undone.conflicts.is_empty(), "{:?}", undone.conflicts);
    let i = s.get_item(a).unwrap();
    assert_eq!((i.status, i.archived), (Status::Open, false));
    assert_eq!(pending(&s, "feat"), 0);
}

/// #868: an archive changed elsewhere is not said to be kept when the item
/// reopens and leaves it; one still closed stays in it, and the conflict says
/// so.
#[test]
fn an_archive_that_goes_with_the_status_is_not_said_to_be_kept() {
    let mut s = store();
    let reopens = task(&mut s, Kind::Task, "Closed and archived there");
    let stays = task(&mut s, Kind::Task, "Closed before");
    done(&mut s, stays).unwrap();
    on(&mut s, "feat");
    done(&mut s, reopens).unwrap();
    for id in [reopens, stays] {
        s.archive(id).unwrap();
    }
    on(&mut s, "main");
    for id in [reopens, stays] {
        s.unarchive(id).unwrap();
        s.archive(id).unwrap();
    }
    let undone = s.discard_branch("feat").unwrap();
    assert_eq!(
        undone.conflicts,
        [format!(
            "#{stays} archived: changed elsewhere after feat (now 1); kept"
        )]
    );
    let now = |id: i64| {
        let i = s.get_item(id).unwrap();
        (i.status, i.archived)
    };
    assert_eq!(now(reopens), (Status::Open, false));
    assert_eq!(now(stays), (Status::Done, true));
    let left: Vec<String> = s
        .connection()
        .prepare("SELECT target_id FROM events WHERE branch = 'feat' AND reverted_at IS NULL")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(left, [stays.to_string()], "only what was kept");
}

/// #868: an item that cannot reopen, its parent closed elsewhere, stays in the
/// archive: the conflict of the archive is said too, whether the plan finds
/// the parent closed or, the branch having touched it, only applying it does.
#[test]
fn an_archive_kept_as_its_item_cannot_reopen_is_said() {
    for touched in [false, true] {
        let mut s = store();
        let parent = task(&mut s, Kind::Task, "Parent");
        let mut c = NewItem::new(Kind::Task, "Child");
        c.parent_id = Some(parent);
        let child = s.create_item(c).unwrap();

        on(&mut s, "feat");
        done(&mut s, child).unwrap();
        s.archive(child).unwrap();
        if touched {
            let patch = ItemPatch {
                title: Some("Renamed on the branch".into()),
                ..Default::default()
            };
            s.update_item(parent, patch).unwrap();
        }

        on(&mut s, "main");
        s.unarchive(child).unwrap();
        s.archive(child).unwrap();
        done(&mut s, parent).unwrap();

        let plan = s.discard_plan("feat").unwrap();
        let undone = s.discard_branch("feat").unwrap();
        if touched {
            assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        } else {
            assert_eq!(undone.conflicts, plan.conflicts);
        }
        let said = &undone.conflicts;
        assert_eq!(said.len(), 2, "{touched}: {said:?}");
        assert_eq!(
            said[0],
            format!("#{child} archived: changed elsewhere after feat (now 1); kept"),
            "{touched}"
        );
        assert!(
            said[1].starts_with(&format!("#{child}: not restored")),
            "{touched}: {said:?}"
        );
        assert!(undone.restore.iter().all(|c| c.item != child), "{touched}");
        let i = s.get_item(child).unwrap();
        assert_eq!((i.status, i.archived), (Status::Done, true), "{touched}");
        assert!(pending(&s, "feat") > 0, "{touched}: what was kept");
    }
}

/// #868: a field already as it was before the branch is no conflict, whether
/// another discard or a change elsewhere put it back.
#[test]
fn a_field_already_as_it_was_before_the_branch_is_no_conflict() {
    let mut s = store();
    let archived = task(&mut s, Kind::Task, "Closed there, archived elsewhere");
    let renamed = task(&mut s, Kind::Task, "Before");
    let rename = |s: &mut Store, to: &str| {
        let patch = ItemPatch {
            title: Some(to.into()),
            ..Default::default()
        };
        s.update_item(renamed, patch).unwrap();
    };
    on(&mut s, "feat");
    done(&mut s, archived).unwrap();
    on(&mut s, "other");
    s.archive(archived).unwrap();
    rename(&mut s, "After");
    on(&mut s, "main");
    rename(&mut s, "Before");
    for branch in ["feat", "other"] {
        let undone = s.discard_branch(branch).unwrap();
        assert!(
            undone.conflicts.is_empty(),
            "{branch}: {:?}",
            undone.conflicts
        );
        assert_eq!(pending(&s, branch), 0, "{branch}");
    }
    let i = s.get_item(archived).unwrap();
    assert_eq!((i.status, i.archived), (Status::Open, false));
    assert_eq!(s.get_item(renamed).unwrap().title, "Before");
}

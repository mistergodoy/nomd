use std::path::Path;
use std::process::Command;

use nomd_core::branch::Verdict;
use nomd_core::{Actor, ItemPatch, Kind, LinkKind, NewItem, Status, Store};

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

fn store() -> Store {
    let mut s = Store::open_in_memory(Actor {
        session_id: None,
        agent: None,
        branch: Some("main".into()),
        worktree: Some("/repo".into()),
    })
    .unwrap();
    s.set_base_branch("main").unwrap();
    s
}

fn on(s: &mut Store, branch: &str) {
    s.set_location(Some(branch.into()), Some(format!("/wt/{branch}")));
}

fn task(s: &mut Store, kind: Kind, title: &str) -> i64 {
    s.create_item(NewItem::new(kind, title)).unwrap()
}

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
    assert_eq!(s.search("existing task", 5).unwrap()[0].item.id, a.id);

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

/// #268: the parent put back is checked for a cycle, as `update_item`
/// checks it. The change that makes it one is on another item, so the
/// field's own history shows no conflict.
#[test]
fn a_parent_put_back_that_closes_a_cycle_is_a_conflict() {
    let mut s = store();
    let parent = task(&mut s, Kind::Task, "Parent");
    let mut c = NewItem::new(Kind::Task, "Child");
    c.parent_id = Some(parent);
    let child = s.create_item(c).unwrap();
    let set_parent = |s: &mut Store, id, p| {
        s.update_item(
            id,
            ItemPatch {
                parent_id: Some(p),
                ..Default::default()
            },
        )
    };

    on(&mut s, "feat");
    set_parent(&mut s, child, None).unwrap();

    on(&mut s, "main");
    // No cycle now: the child has no parent.
    set_parent(&mut s, parent, Some(child)).unwrap();

    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.conflicts.len(), 1, "{:?}", done.conflicts);
    assert!(
        done.conflicts[0].contains(&format!("#{child}"))
            && done.conflicts[0].contains("parent cycle"),
        "{:?}",
        done.conflicts
    );
    assert_eq!(s.get_item(child).unwrap().parent_id, None, "not put back");
    assert_eq!(s.get_item(parent).unwrap().parent_id, Some(child));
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

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(dir: &Path, file: &str) {
    std::fs::write(dir.join(file), file).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", file]);
}

/// What a hook records for the actor's session in `dir`: HEAD and the
/// branch it is on. Returns HEAD.
fn seen(s: &mut Store, dir: &Path) -> String {
    let (head, branch) = nomd_core::git::head_and_branch(dir).unwrap();
    s.note_activity(&nomd_core::draft::Activity {
        head: Some(&head),
        branch: branch.as_deref(),
        ..Default::default()
    })
    .unwrap();
    head
}

/// #266: a session that began on a branch and went to the base. HEAD is
/// on the base when its hooks read it, past the branch's start and inside
/// the base: it is not what the branch reached. Deleted unmerged, with or
/// without the base moving on, the branch is gone (verify asks), not
/// merged.
#[test]
fn a_session_that_left_its_branch_does_not_merge_it() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    std::fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "user.email", "t@example.invalid"]);
    commit(repo, "a");
    let wt = repo.display().to_string();
    let mut s = Store::open(
        &tmp.path().join("state.db"),
        Actor {
            branch: Some("main".into()),
            worktree: Some(wt.clone()),
            ..Actor::default()
        },
    )
    .unwrap();
    s.set_base_branch("main").unwrap();

    let drop_branch = |s: &mut Store, b: &str, base_moves: bool| -> String {
        git(repo, &["switch", "-q", "-c", b]);
        commit(repo, &format!("{b}-1"));
        s.set_location(Some(b.into()), Some(wt.clone()));
        s.start_session(Some(b)).unwrap();
        let on_branch = seen(s, repo);
        // Tracking starts at the branch's commit.
        s.create_item(NewItem::new(Kind::Task, b)).unwrap();
        git(repo, &["switch", "-q", "main"]);
        git(repo, &["branch", "-q", "-D", b]);
        s.set_location(Some("main".into()), Some(wt.clone()));
        if base_moves {
            commit(repo, &format!("main-after-{b}"));
        }
        seen(s, repo);
        s.end_session(nomd_core::git::head_commit(repo).as_deref())
            .unwrap();
        on_branch
    };
    let feat = drop_branch(&mut s, "feat", false);
    let spike = drop_branch(&mut s, "spike", true);

    let review = s.review_branches(repo).unwrap();
    let verdict = |name: &str| {
        review
            .iter()
            .find(|(b, _)| b.name == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(
        verdict("feat"),
        Verdict::Gone {
            last_commit: Some(feat)
        }
    );
    assert_eq!(
        verdict("spike"),
        Verdict::Gone {
            last_commit: Some(spike)
        }
    );
}

#[test]
fn review_reads_the_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    std::fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "user.email", "t@example.invalid"]);
    commit(repo, "a");

    let db = tmp.path().join("state.db");
    let wt = repo.display().to_string();
    let mut s = Store::open(
        &db,
        Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: Some(wt.clone()),
        },
    )
    .unwrap();
    s.set_base_branch("main").unwrap();
    let write_on = |s: &mut Store, b: &str| {
        git(repo, &["checkout", "-q", "-b", b]);
        s.set_location(Some(b.into()), Some(wt.clone()));
        s.create_item(NewItem::new(Kind::Task, b)).unwrap();
    };

    // Fresh branch, no commits: contained in main but not merged.
    write_on(&mut s, "fresh");
    git(repo, &["checkout", "-q", "main"]);

    // Committed and merged.
    write_on(&mut s, "done");
    commit(repo, "b");
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "merge", "done"]);

    // Committed, then deleted without merging; its last session recorded
    // where it was.
    write_on(&mut s, "gone");
    s.start_session(None).unwrap();
    commit(repo, "c");
    let last = seen(&mut s, repo);
    s.end_session(Some(&last)).unwrap();
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["branch", "-q", "-D", "gone"]);

    // Merged, then deleted: found through its last session.
    write_on(&mut s, "merged-deleted");
    s.start_session(None).unwrap();
    commit(repo, "d");
    let tip = seen(&mut s, repo);
    s.end_session(Some(&tip)).unwrap();
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &["merge", "-q", "--no-ff", "-m", "merge", "merged-deleted"],
    );
    git(repo, &["branch", "-q", "-d", "merged-deleted"]);
    // Only the sessions tell, not where HEAD left the branches.
    git(repo, &["reflog", "expire", "--expire=now", "--all"]);

    let review = s.review_branches(repo).unwrap();
    let verdict = |name: &str| {
        review
            .iter()
            .find(|(b, _)| b.name == name)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(verdict("fresh"), Verdict::Pending);
    assert!(matches!(verdict("done"), Verdict::Merged { .. }));
    assert_eq!(
        verdict("gone"),
        Verdict::Gone {
            last_commit: Some(last)
        }
    );
    assert_eq!(verdict("merged-deleted"), Verdict::Merged { commit: tip });
}

/// What a branch not merged yet wrote shows marked with it everywhere an
/// item is listed or shown (#148): another branch's agent must not take it
/// as definitive. A merge or a discard takes the mark away.
#[test]
fn a_pending_branch_marks_what_it_changed() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "Made on main");
    let b = task(&mut s, Kind::Task, "Only referenced on the branch");
    let untouched = task(&mut s, Kind::Task, "Nobody touches it");
    on(&mut s, "feat-a");
    s.set_status(a, Status::InProgress, None).unwrap();
    let c = task(&mut s, Kind::Task, "Made on the branch");
    s.add_ref(b, nomd_core::RefKind::File, "src/parser.rs")
        .unwrap();
    on(&mut s, "feat-b");
    s.set_status(a, Status::Blocked, Some("waits on the API"))
        .unwrap();
    on(&mut s, "main");

    let item = |s: &Store, id: i64| s.get_item(id).unwrap();
    assert_eq!(item(&s, a).pending_on, ["feat-a", "feat-b"]);
    assert_eq!(item(&s, c).pending_on, ["feat-a"]);
    assert!(item(&s, untouched).pending_on.is_empty());
    assert_eq!(item(&s, b).pending_on, ["feat-a"], "a reference counts");
    let line = nomd_core::render::item_line(&item(&s, a));
    assert!(line.ends_with("[pending on feat-a, feat-b]"), "{line}");
    let shown = nomd_core::render::detail(&s.show(c).unwrap());
    assert!(shown.contains("pending on branch: feat-a"), "{shown}");
    // Listed the same way.
    let listed = s.list_items(&nomd_core::ItemFilter::default()).unwrap();
    let la = listed.iter().find(|i| i.id == a).unwrap();
    assert_eq!(la.pending_on, ["feat-a", "feat-b"]);

    s.merge_branch("feat-a").unwrap();
    assert_eq!(item(&s, a).pending_on, ["feat-b"]);
    assert!(item(&s, c).pending_on.is_empty());
    s.discard_branch("feat-b").unwrap();
    assert!(item(&s, a).pending_on.is_empty());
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
    assert_eq!(s.search("cf07733", 5).unwrap()[0].item.id, a);

    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    let r = s.get_item(a).unwrap().resolution.unwrap();
    assert!(r.starts_with("commit afb8b30"), "{r}");
    assert!(s.search("cf07733", 5).unwrap().is_empty());
    assert_eq!(s.search("afb8b30", 5).unwrap()[0].item.id, a);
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

/// #269: the base changed by another process (the start of a session's
/// verify, `nomd branch base`) counts at the next write of a store opened
/// before: the MCP server lives for the whole session, and it would go on
/// taking the new base for a branch and registering it as pending. A
/// branch named like the old base later does not take what the old base
/// wrote for its own pending work.
#[test]
fn a_store_opened_before_the_base_changed_writes_on_the_new_one() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("state.db");
    let on = |b: &str| Actor {
        branch: Some(b.into()),
        ..Actor::default()
    };
    let mut cli = Store::open(&db, on("master")).unwrap();
    cli.set_base_branch("master").unwrap();
    let old = task(&mut cli, Kind::Task, "Written on master, the base");
    let mut server = Store::open(&db, on("main")).unwrap();
    let early = task(&mut server, Kind::Task, "Written on main, a branch then");
    assert_eq!(server.get_item(early).unwrap().pending_on, ["main"]);

    cli.set_base_branch("main").unwrap();
    assert!(server.get_item(early).unwrap().pending_on.is_empty());
    let late = task(&mut server, Kind::Task, "Written on main, the base now");
    assert!(server.get_item(late).unwrap().pending_on.is_empty());
    assert_eq!(server.base_branch(), Some("main"));
    assert!(
        server.list_branches().unwrap().is_empty(),
        "main not registered"
    );

    // Written on a branch master now: only that is pending on it.
    cli.set_status(old, Status::InProgress, None).unwrap();
    assert_eq!(server.get_item(old).unwrap().pending_on, ["master"]);
    let plan = cli.discard_plan("master").unwrap();
    assert!(plan.discard.is_empty(), "{:?}", plan.discard);
    assert!(
        plan.restore
            .iter()
            .any(|c| c.item == old && c.field == "status"),
        "{:?}",
        plan.restore
    );
}

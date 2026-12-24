mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use nomd_core::branch::Verdict;
use nomd_core::{Actor, ItemPatch, Kind, LinkKind, NewItem, Status, Store, process};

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

/// How long a test that runs git or opens a database file may take (#542):
/// seconds alone, over a minute on a machine at 100% of CPU. Only a test
/// that will not end reaches it.
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// The last git command each running test asked for, by the test's name.
static LAST_GIT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The running test's name: libtest gives it to the test's thread (with
/// `--test-threads=1` that is the main thread, `main`).
fn test_name() -> String {
    std::thread::current().name().unwrap_or("?").to_owned()
}

fn note_git(args: &[&str]) {
    LAST_GIT
        .lock()
        .unwrap()
        .insert(test_name(), format!("git {}", args.join(" ")));
}

/// #542: this binary once ran for two hours with nothing saying where it
/// was. While what this returns lives, the test has `limit` to end; past
/// it, the binary exits with 101, saying which test and the last git
/// command it asked for. The whole binary: nothing ends a thread that
/// waits (on a git, a lock, a pipe). A git left waiting is not ended, so it
/// can still be looked at. Not covered: libtest itself waiting
/// to print a result to a stdout no one reads, after the test ended.
fn time_limit(limit: Duration) -> mpsc::Sender<()> {
    let (running, ended) = mpsc::channel();
    let test = test_name();
    std::thread::spawn(move || {
        // The sender dropped (the test ended, or panicked) is Disconnected.
        if ended.recv_timeout(limit) != Err(mpsc::RecvTimeoutError::Timeout) {
            return;
        }
        // Written apart: with stderr in a pipe no one reads, the write
        // would wait too. Not eprintln!, which libtest captures.
        let (said, wait) = mpsc::channel();
        std::thread::spawn(move || {
            let last = LAST_GIT
                .try_lock()
                .ok()
                .and_then(|l| l.get(&test).cloned())
                .unwrap_or_else(|| "none".into());
            let _ = writeln!(
                std::io::stderr(),
                "test {test} did not end in {limit:?} (#542); last git command: {last}"
            );
            let _ = said.send(());
        });
        let _ = wait.recv_timeout(Duration::from_secs(5));
        std::process::exit(101);
    });
    running
}

/// #542: a test that does not end takes the binary down at its limit, and
/// the output says which one and its last git command. Run again in a
/// child, where it waits for longer than the limit it gets.
#[test]
fn a_test_that_does_not_end_is_named_at_its_limit() {
    common::out_of_git_env!();
    const HANG: &str = "NOMD_TEST_BRANCH_HANG";
    const NAME: &str = "a_test_that_does_not_end_is_named_at_its_limit";
    if std::env::var_os(HANG).is_some() {
        let _limit = time_limit(Duration::from_millis(100));
        note_git(&["status", "-q"]);
        std::thread::sleep(Duration::from_secs(120));
        return;
    }
    let out = process::command(std::env::current_exe().unwrap())
        .args([NAME, "--exact", "--test-threads=2"])
        .env(HANG, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(101), "{stderr}");
    assert!(
        stderr.contains(&format!("test {NAME} did not end"))
            && stderr.contains("last git command: git status -q"),
        "{stderr}"
    );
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

fn reparent(s: &mut Store, id: i64, parent: Option<i64>) {
    s.update_item(
        id,
        ItemPatch {
            parent_id: Some(parent),
            ..Default::default()
        },
    )
    .unwrap();
}

/// The events of `branch` the discard left unreverted.
fn unreverted(s: &Store, branch: &str) -> i64 {
    s.connection()
        .query_row(
            "SELECT count(*) FROM events
              WHERE branch = ?1 AND target_type IN ('item', 'link') AND reverted_at IS NULL",
            [branch],
            |r| r.get(0),
        )
        .unwrap()
}

/// #339: two tasks of the branch, the older moved under the newer. In
/// decreasing id order the parent comes first, with its child still open:
/// it goes once the child has.
#[test]
fn a_parent_created_after_its_child_is_discarded() {
    let mut s = store();
    on(&mut s, "feat");
    let child = task(&mut s, Kind::Task, "Older, the child");
    let parent = task(&mut s, Kind::Task, "Newer, the parent");
    reparent(&mut s, child, Some(parent));

    on(&mut s, "main");
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    for id in [child, parent] {
        assert_eq!(s.get_item(id).unwrap().status, Status::Discarded, "#{id}");
    }
    assert_eq!(unreverted(&s, "feat"), 0);
}

/// #339, the scenario of the bug: a task created on the branch that took
/// an existing one as its child. The child leaves it only when its parent
/// goes back, which comes after the discards.
#[test]
fn a_parent_that_adopted_an_existing_task_is_discarded() {
    let mut s = store();
    let old = task(&mut s, Kind::Task, "Old parent");
    let mut c = NewItem::new(Kind::Task, "Existing task");
    c.parent_id = Some(old);
    let existing = s.create_item(c).unwrap();

    on(&mut s, "feat");
    let new = task(&mut s, Kind::Task, "Created on the branch");
    reparent(&mut s, existing, Some(new));

    on(&mut s, "main");
    assert!(s.discard_plan("feat").unwrap().conflicts.is_empty());
    let done = s.discard_branch("feat").unwrap();
    assert!(done.conflicts.is_empty(), "{:?}", done.conflicts);
    assert_eq!(s.get_item(new).unwrap().status, Status::Discarded);
    let existing = s.get_item(existing).unwrap();
    assert_eq!(
        (existing.parent_id, existing.status),
        (Some(old), Status::Open)
    );
    assert_eq!(unreverted(&s, "feat"), 0);
}

/// The other way round from #339: an existing task closed on main that the
/// branch reopened and gave a child. It closes again only once the child
/// is discarded, so restoring every field before discarding would not do.
#[test]
fn a_parent_reopened_on_the_branch_closes_after_its_new_child() {
    let mut s = store();
    let parent = task(&mut s, Kind::Task, "Closed on main");
    done(&mut s, parent).unwrap();

    on(&mut s, "feat");
    s.set_status(parent, Status::Open, None).unwrap();
    let mut c = NewItem::new(Kind::Task, "Child on the branch");
    c.parent_id = Some(parent);
    let child = s.create_item(c).unwrap();

    on(&mut s, "main");
    let d = s.discard_branch("feat").unwrap();
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(s.get_item(child).unwrap().status, Status::Discarded);
    assert_eq!(s.get_item(parent).unwrap().status, Status::Done);
}

/// #469: a child the branch closed goes back to open, but its parent was
/// closed on main meanwhile (it could be: the child was closed). The change
/// that closed the parent is on another item, and the trigger steps aside
/// under the `restoring` mark: a conflict. The plan shows it when the
/// branch did not touch the parent; when it did (renamed it), only applying
/// it can tell, and the parent's own fields still go back.
#[test]
fn a_child_is_not_put_back_open_under_a_parent_closed_elsewhere() {
    for touched in [false, true] {
        let mut s = store();
        let parent = task(&mut s, Kind::Task, "Parent");
        let mut c = NewItem::new(Kind::Task, "Child");
        c.parent_id = Some(parent);
        let child = s.create_item(c).unwrap();

        on(&mut s, "feat");
        done(&mut s, child).unwrap();
        if touched {
            s.update_item(
                parent,
                ItemPatch {
                    title: Some("Renamed on the branch".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        on(&mut s, "main");
        done(&mut s, parent).unwrap();

        let plan = s.discard_plan("feat").unwrap();
        let d = s.discard_branch("feat").unwrap();
        if touched {
            assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        } else {
            assert!(plan.restore.is_empty(), "{:?}", plan.restore);
            assert_eq!(d.conflicts, plan.conflicts);
        }
        assert_eq!(d.conflicts.len(), 1, "{touched}: {:?}", d.conflicts);
        assert!(
            d.conflicts[0].contains(&format!("#{child}: not restored"))
                && d.conflicts[0].contains(&format!("task open under #{parent}, which is done")),
            "{touched}: {:?}",
            d.conflicts
        );
        let (c, p) = (s.get_item(child).unwrap(), s.get_item(parent).unwrap());
        assert_eq!(
            (c.status, p.status),
            (Status::Done, Status::Done),
            "{touched}"
        );
        assert_eq!(p.title, "Parent", "{touched}");
    }
}

fn links(s: &Store) -> i64 {
    s.connection()
        .query_row("SELECT count(*) FROM links", [], |r| r.get(0))
        .unwrap()
}

/// #322: an item the branch discarded and linked as superseded is reopened
/// by the discard, once the link is off.
#[test]
fn an_item_superseded_on_the_branch_is_open_again_after_the_discard() {
    let mut s = store();
    let old = task(&mut s, Kind::Decision, "Use X");
    let new = task(&mut s, Kind::Decision, "Use Y");
    on(&mut s, "feat");
    s.set_status(old, Status::Discarded, None).unwrap();
    s.link(new, LinkKind::Supersedes, old).unwrap();

    on(&mut s, "main");
    assert!(s.discard_plan("feat").unwrap().conflicts.is_empty());
    let d = s.discard_branch("feat").unwrap();
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(s.get_item(old).unwrap().status, Status::Open);
    assert_eq!(links(&s), 0);
    assert_eq!(unreverted(&s, "feat"), 0);
}

/// #322, the other way round: the branch took the link off and reopened the
/// item. It is closed again, and then the link is back.
#[test]
fn an_item_reopened_on_the_branch_is_superseded_again_after_the_discard() {
    let mut s = store();
    let old = task(&mut s, Kind::Decision, "Use X");
    let new = task(&mut s, Kind::Decision, "Use Y");
    s.set_status(old, Status::Discarded, None).unwrap();
    s.link(new, LinkKind::Supersedes, old).unwrap();
    on(&mut s, "feat");
    s.unlink(new, LinkKind::Supersedes, old).unwrap();
    s.set_status(old, Status::Open, None).unwrap();

    on(&mut s, "main");
    let d = s.discard_branch("feat").unwrap();
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(s.get_item(old).unwrap().status, Status::Discarded);
    assert_eq!(links(&s), 1);
    assert_eq!(unreverted(&s, "feat"), 0);
}

/// #322: what main did meanwhile makes it a conflict, in the plan too. The
/// link made on main keeps closed the item the branch discarded; the item
/// reopened on main keeps off the link the branch removed.
#[test]
fn a_discard_leaves_nothing_open_that_another_item_replaces() {
    let mut s = store();
    let old = task(&mut s, Kind::Decision, "Use X");
    let new = task(&mut s, Kind::Decision, "Use Y");
    on(&mut s, "feat");
    s.set_status(old, Status::Discarded, None).unwrap();
    on(&mut s, "main");
    s.link(new, LinkKind::Supersedes, old).unwrap();
    let plan = s.discard_plan("feat").unwrap();
    let d = s.discard_branch("feat").unwrap();
    assert_eq!(d.conflicts, plan.conflicts);
    assert_eq!(d.conflicts.len(), 1, "{:?}", d.conflicts);
    assert!(
        d.conflicts[0].contains(&format!("#{new} supersedes #{old}")),
        "{:?}",
        d.conflicts
    );
    assert_eq!(s.get_item(old).unwrap().status, Status::Discarded);

    on(&mut s, "other");
    s.unlink(new, LinkKind::Supersedes, old).unwrap();
    on(&mut s, "main");
    s.set_status(old, Status::Open, None).unwrap();
    let plan = s.discard_plan("other").unwrap();
    let d = s.discard_branch("other").unwrap();
    assert_eq!(d.conflicts, plan.conflicts);
    assert_eq!(d.conflicts.len(), 1, "{:?}", d.conflicts);
    assert!(
        d.conflicts[0].contains(&format!("#{old} is still open")),
        "{:?}",
        d.conflicts
    );
    assert_eq!(links(&s), 0);
}

/// #469: a parent the same discard reopens is no conflict. With a greater
/// id its fields go back after the child's, which has to wait for it.
#[test]
fn a_child_goes_back_open_under_a_parent_the_discard_reopens() {
    let mut s = store();
    let child = task(&mut s, Kind::Task, "Older, the child");
    let parent = task(&mut s, Kind::Task, "Newer, the parent");
    reparent(&mut s, child, Some(parent));

    on(&mut s, "feat");
    done(&mut s, child).unwrap();
    done(&mut s, parent).unwrap();

    on(&mut s, "main");
    assert!(s.discard_plan("feat").unwrap().conflicts.is_empty());
    let d = s.discard_branch("feat").unwrap();
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    for id in [child, parent] {
        assert_eq!(s.get_item(id).unwrap().status, Status::Open, "#{id}");
    }
    assert_eq!(s.get_item(child).unwrap().parent_id, Some(parent));
    assert_eq!(unreverted(&s, "feat"), 0);
}

/// #469: the branch moved a child to another parent, and the old one was
/// closed on main since (it could be: the child was no longer under it).
/// Putting the old parent back would leave the child open under it.
#[test]
fn a_child_is_not_moved_back_under_a_parent_closed_since() {
    let mut s = store();
    let old = task(&mut s, Kind::Task, "Old parent");
    let new = task(&mut s, Kind::Task, "New parent");
    let mut c = NewItem::new(Kind::Task, "Child");
    c.parent_id = Some(old);
    let child = s.create_item(c).unwrap();

    on(&mut s, "feat");
    reparent(&mut s, child, Some(new));

    on(&mut s, "main");
    done(&mut s, old).unwrap();

    let plan = s.discard_plan("feat").unwrap();
    assert!(plan.restore.is_empty(), "{:?}", plan.restore);
    assert_eq!(plan.conflicts.len(), 1, "{:?}", plan.conflicts);
    assert!(
        plan.conflicts[0].contains(&format!("#{child}: not restored"))
            && plan.conflicts[0].contains(&format!("task open under #{old}, which is done")),
        "{:?}",
        plan.conflicts
    );
    let d = s.discard_branch("feat").unwrap();
    assert_eq!(d.conflicts, plan.conflicts);
    let c = s.get_item(child).unwrap();
    assert_eq!((c.parent_id, c.status), (Some(new), Status::Open));
    assert_eq!(s.get_item(old).unwrap().status, Status::Done);
}

/// Links wait on each other too: the branch turned `a blocks b` around.
/// Putting `a blocks b` back first would close a cycle with `b blocks a`,
/// which goes in the same discard.
#[test]
fn blocks_turned_around_on_the_branch_go_back() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "A");
    let b = task(&mut s, Kind::Task, "B");
    s.link(a, LinkKind::Blocks, b).unwrap();

    on(&mut s, "feat");
    s.unlink(a, LinkKind::Blocks, b).unwrap();
    s.link(b, LinkKind::Blocks, a).unwrap();

    on(&mut s, "main");
    let d = s.discard_branch("feat").unwrap();
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    let blocks: Vec<(i64, i64)> = s
        .connection()
        .prepare("SELECT src_id, dst_id FROM links WHERE kind = 'blocks'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(blocks, [(a, b)]);
    assert_eq!(unreverted(&s, "feat"), 0);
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
    note_git(args);
    let out = common::command("git")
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
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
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
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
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

/// A repository on `main` with one commit, and a store on it with `main`
/// as the base. Returns the folder, the store and the first commit.
fn repository(tmp: &tempfile::TempDir) -> (std::path::PathBuf, Store, String) {
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@example.invalid"]);
    commit(&repo, "a");
    let mut s = Store::open(
        &tmp.path().join("state.db"),
        Actor {
            branch: Some("main".into()),
            worktree: Some(repo.display().to_string()),
            ..Actor::default()
        },
    )
    .unwrap();
    s.set_base_branch("main").unwrap();
    let first = nomd_core::git::head_commit(&repo).unwrap();
    (repo, s, first)
}

/// #343: before the first commit a write belongs to the branch HEAD is on,
/// which no ref has yet. One other than the base is registered with no
/// start, its writes pending; no review judges it while the base has no
/// commit, and it is merged once the base has its commits.
#[test]
fn a_branch_before_the_first_commit_is_tracked_without_a_start() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    std::fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "user.email", "t@example.invalid"]);
    let write_branch = || {
        let info = nomd_core::git::read(repo).unwrap().unwrap();
        nomd_core::git::write_branch(repo, &info).unwrap()
    };
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.set_base_branch("main").unwrap();
    let wt = repo.display().to_string();

    assert_eq!(write_branch(), "main");
    s.set_location(Some(write_branch()), Some(wt.clone()));
    task(&mut s, Kind::Task, "On the base");
    assert!(s.list_branches().unwrap().is_empty());

    git(repo, &["switch", "-q", "-c", "feat"]);
    assert_eq!(write_branch(), "feat");
    s.set_location(Some(write_branch()), Some(wt));
    let id = task(&mut s, Kind::Task, "On the branch");
    let branches = s.list_branches().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].name, "feat");
    assert_eq!(branches[0].state, "active");
    assert_eq!(branches[0].start_commit, None);
    let plan = s.discard_plan("feat").unwrap();
    assert_eq!(plan.discard.iter().map(|i| i.id).collect::<Vec<_>>(), [id]);
    assert!(s.review_branches(repo).unwrap().is_empty());

    commit(repo, "a");
    assert!(s.review_branches(repo).unwrap().is_empty());
    git(repo, &["branch", "-q", "main"]);
    let commit = nomd_core::git::head_commit(repo).unwrap();
    assert_eq!(verdict(&s, repo, "feat"), Verdict::Merged { commit });
}

/// What `review_branches` says of branch `name`.
fn verdict(s: &Store, dir: &Path, name: &str) -> Verdict {
    s.review_branches(dir)
        .unwrap()
        .into_iter()
        .find(|(b, _)| b.name == name)
        .map(|(_, v)| v)
        .unwrap()
}

/// #413: where HEAD was when the worktree left a branch before its work (a
/// round trip before its first commit) is inside the base, but it is not
/// what the branch reached: deleted unmerged, it is gone, not merged. Nor
/// does a name used again after a merge take the old branch's commits,
/// from where HEAD left it or from a session that saw it, for its own.
#[test]
fn an_old_departure_does_not_merge_a_branch() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let (repo, mut s, _) = repository(&tmp);
    let repo = &repo;
    let wt = repo.display().to_string();
    let head = || nomd_core::git::head_commit(repo).unwrap();

    // There and back before the first commit: HEAD left feat on the
    // base's tip. Tracking starts at its first commit.
    git(repo, &["switch", "-q", "-c", "feat"]);
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["switch", "-q", "feat"]);
    commit(repo, "f1");
    s.set_location(Some("feat".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a cache"))
        .unwrap();
    commit(repo, "f2");
    let f2 = head();
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["branch", "-q", "-D", "feat"]);
    s.set_location(Some("main".into()), Some(wt.clone()));
    assert_eq!(
        verdict(&s, repo, "feat"),
        Verdict::Gone {
            last_commit: Some(f2)
        }
    );

    // spike: a session sees its commit, it is merged and deleted.
    git(repo, &["switch", "-q", "-c", "spike"]);
    s.set_location(Some("spike".into()), Some(wt.clone()));
    s.start_session(Some("spike")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Try a queue"))
        .unwrap();
    commit(repo, "s1");
    let s1 = seen(&mut s, repo);
    s.end_session(Some(&s1)).unwrap();
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "merge", "spike"]);
    git(repo, &["branch", "-q", "-d", "spike"]);
    s.set_location(Some("main".into()), Some(wt.clone()));
    assert!(matches!(verdict(&s, repo, "spike"), Verdict::Merged { .. }));
    s.merge_branch("spike").unwrap();
    // A new spike from the base, abandoned: the old one's commit is in
    // the base, but this one never had it past its start.
    git(repo, &["switch", "-q", "-c", "spike"]);
    s.set_location(Some("spike".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a queue again"))
        .unwrap();
    commit(repo, "s2");
    let s2 = head();
    git(repo, &["switch", "-q", "main"]);
    git(repo, &["branch", "-q", "-D", "spike"]);
    s.set_location(Some("main".into()), Some(wt.clone()));
    assert_eq!(
        verdict(&s, repo, "spike"),
        Verdict::Gone {
            last_commit: Some(s2)
        }
    );
}

/// `git` with its clock at `date`: the reflog's entries and the commits
/// are dated then.
fn git_at(dir: &Path, date: &str, args: &[&str]) {
    note_git(args);
    let out = common::command("git")
        .args(args)
        .env("GIT_COMMITTER_DATE", date)
        .env("GIT_AUTHOR_DATE", date)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #413: a branch is judged by what it did since its first write. Years
/// before, other branches had its name: one was left at a commit that was
/// merged, another renamed to a branch that was merged. Both commits are
/// in the base and past where the new branches started (they started
/// further back), but neither is theirs: deleted unmerged, in a worktree
/// since removed, they are gone with nothing known, not merged nor
/// following the rename.
#[test]
fn what_a_name_did_before_the_branch_was_written_on_does_not_count() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    let tmp = tempfile::tempdir().unwrap();
    let (repo, mut s, first) = repository(&tmp);
    let repo = &repo;
    let old = "2001-01-01T00:00:00Z";
    git_at(repo, old, &["switch", "-q", "-c", "feat"]);
    std::fs::write(repo.join("x"), "x").unwrap();
    git_at(repo, old, &["add", "-A"]);
    git_at(repo, old, &["commit", "-qm", "x"]);
    git_at(repo, old, &["switch", "-q", "main"]);
    git_at(
        repo,
        old,
        &["merge", "-q", "--no-ff", "-m", "merge", "feat"],
    );
    git_at(repo, old, &["branch", "-q", "-d", "feat"]);
    git_at(repo, old, &["switch", "-q", "-c", "spike"]);
    std::fs::write(repo.join("y"), "y").unwrap();
    git_at(repo, old, &["add", "-A"]);
    git_at(repo, old, &["commit", "-qm", "y"]);
    git_at(repo, old, &["switch", "-q", "main"]);
    git_at(
        repo,
        old,
        &["merge", "-q", "--no-ff", "-m", "merge", "spike"],
    );
    git_at(repo, old, &["branch", "-q", "-m", "spike", "kept"]);

    // Now: both names again, from the first commit, in another worktree.
    let other = tmp.path().join("other");
    let wt = other.display().to_string();
    git(repo, &["worktree", "add", "-q", "-b", "feat", &wt, &first]);
    s.set_location(Some("feat".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a cache"))
        .unwrap();
    commit(&other, "f");
    git(&other, &["switch", "-q", "-c", "spike", &first]);
    s.set_location(Some("spike".into()), Some(wt.clone()));
    s.create_item(NewItem::new(Kind::Task, "Try a queue"))
        .unwrap();
    commit(&other, "s");
    git(repo, &["worktree", "remove", "--force", &wt]);
    git(repo, &["branch", "-q", "-D", "feat", "spike"]);
    s.set_location(Some("main".into()), Some(repo.display().to_string()));

    for name in ["feat", "spike"] {
        assert_eq!(
            verdict(&s, repo, name),
            Verdict::Gone { last_commit: None },
            "{name}"
        );
    }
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
    let _limit = time_limit(LIMIT);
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

/// #330: a store opened while no base was set (a database made with a
/// detached HEAD and no origin/HEAD, then `nomd init` on main while the MCP
/// server lived) does not register the base set since at its next write
/// on it. A row of the base that an older binary left is never judged
/// (merged into itself on every run, by a merge that is refused), and
/// verify takes it out.
#[test]
fn the_base_is_never_a_branch_to_resolve() {
    common::out_of_git_env!();
    let _limit = time_limit(LIMIT);
    use nomd_core::verify::VerifyOptions;

    let tmp = tempfile::tempdir().unwrap();
    let repo = &tmp.path().join("repo");
    std::fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "user.email", "t@example.invalid"]);
    commit(repo, "a");
    let db = tmp.path().join("state.db");
    let actor = Actor {
        branch: Some("main".into()),
        worktree: Some(repo.display().to_string()),
        ..Actor::default()
    };
    let mut server = Store::open(&db, actor.clone()).unwrap();
    assert_eq!(server.base_branch(), None);
    let mut cli = Store::open(&db, actor).unwrap();
    cli.set_base_branch("main").unwrap();
    let item = task(&mut server, Kind::Task, "Written on main, the base now");
    assert_eq!(server.base_branch(), Some("main"));
    assert!(
        server.list_branches().unwrap().is_empty(),
        "main registered"
    );

    // What a binary from before #269 left: the base as an active branch,
    // tracked from the first commit, and the base moving past it.
    let first = nomd_core::git::head_commit(repo).unwrap();
    cli.connection()
        .execute(
            "INSERT INTO branches(name, worktree, start_commit) VALUES ('main', ?1, ?2)",
            [repo.display().to_string(), first],
        )
        .unwrap();
    server.set_status(item, Status::InProgress, None).unwrap();
    commit(repo, "b");
    assert!(server.get_item(item).unwrap().pending_on.is_empty());
    assert!(server.review_branches(repo).unwrap().is_empty(), "judged");
    assert!(server.merge_branch("main").is_err());

    let branches = |s: &mut Store, fix: bool| {
        s.verify(Some(repo), VerifyOptions { full: true, fix })
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "branches")
            .collect::<Vec<_>>()
    };
    let found = branches(&mut server, false);
    assert!(
        matches!(found.as_slice(), [f] if f.message.contains("base branch main was registered")
            && !f.fixed),
        "{found:?}"
    );
    let found = branches(&mut server, true);
    assert!(matches!(found.as_slice(), [f] if f.fixed), "{found:?}");
    assert!(server.list_branches().unwrap().is_empty());
    assert_eq!(branches(&mut server, false), []);
    let state: String = server
        .connection()
        .query_row(
            "SELECT old_value || ' -> ' || new_value FROM events
              WHERE target_type = 'branch' AND target_id = 'main' AND field = 'state'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "active -> base");
}

/// #331: a link the branch turned around goes back as it was.
#[test]
fn a_link_turned_around_on_the_branch_is_turned_back() {
    for kind in [LinkKind::Related, LinkKind::Supersedes] {
        let mut s = store();
        let a = task(&mut s, Kind::Decision, "Use X");
        let b = task(&mut s, Kind::Decision, "Use Y");
        for id in [a, b] {
            s.set_status(id, Status::Discarded, None).unwrap();
        }
        // The one to put back comes first in the discard's order.
        s.link(a, kind, b).unwrap();
        on(&mut s, "feat");
        s.unlink(a, kind, b).unwrap();
        s.link(b, kind, a).unwrap();

        on(&mut s, "main");
        let d = s.discard_branch("feat").unwrap();
        assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
        assert_eq!(links(&s), 1);
        s.unlink(a, kind, b).unwrap();
        assert_eq!(unreverted(&s, "feat"), 0);
    }
}

/// #331: a link the branch removed and main made the other way round is not
/// put back beside it: `related` is there already, the others conflict.
#[test]
fn a_link_is_not_put_back_beside_its_mirror() {
    for (kind, conflicts) in [(LinkKind::Related, 0), (LinkKind::Supersedes, 1)] {
        let mut s = store();
        let a = task(&mut s, Kind::Decision, "Use X");
        let b = task(&mut s, Kind::Decision, "Use Y");
        for id in [a, b] {
            s.set_status(id, Status::Discarded, None).unwrap();
        }
        s.link(a, kind, b).unwrap();
        on(&mut s, "feat");
        s.unlink(a, kind, b).unwrap();
        on(&mut s, "main");
        s.link(b, kind, a).unwrap();

        let plan = s.discard_plan("feat").unwrap();
        let d = s.discard_branch("feat").unwrap();
        assert_eq!(d.conflicts, plan.conflicts);
        assert_eq!(d.conflicts.len(), conflicts, "{:?}", d.conflicts);
        assert_eq!(links(&s), 1);
        s.unlink(b, kind, a).unwrap();
    }
}

/// #780: verify removing the later of two `related` links between the same
/// items (from before #331) is not the work of the branch it runs on: a
/// branch not known yet is not registered, one merged stays so. The removal
/// goes with the link that stays, or else with the one removed, if either is
/// a branch's pending work: discarding a branch never leaves the items
/// without the link another one made.
#[test]
fn removing_a_repeated_link_is_not_the_branchs_work() {
    // Where the later link and the one that stays were made, where the
    // removal is recorded, the branch then discarded and the links left.
    for (later, stays, recorded, discarded, left) in [
        ("main", "main", "main", "", "2-1"),
        ("feat", "main", "feat", "feat", "2-1"),
        ("main", "feat", "feat", "feat", "1-2"),
        ("feat", "feat", "feat", "feat", ""),
        ("other", "feat", "feat", "feat", "1-2"),
        // The link other made is gone already: no conflict (#803).
        ("other", "feat", "feat", "other", "2-1"),
    ] {
        let case = format!("{later}, {stays}, discarding {discarded:?}");
        let mut s = store();
        let a = task(&mut s, Kind::Decision, "Use X");
        let b = task(&mut s, Kind::Decision, "Use Y");
        assert_eq!((a, b), (1, 2));
        on(&mut s, "done");
        task(&mut s, Kind::Task, "Merged work");
        on(&mut s, "main");
        s.merge_branch("done").unwrap();
        // Made one at a time, and put side by side as before #331.
        on(&mut s, stays);
        s.link(b, LinkKind::Related, a).unwrap();
        s.connection().execute("DELETE FROM links", []).unwrap();
        on(&mut s, later);
        s.link(a, LinkKind::Related, b).unwrap();
        s.connection()
            .execute(
                "INSERT INTO links(src_id, dst_id, kind, created_at)
                 VALUES (2, 1, 'related', '2026-12-01T00:00:00Z')",
                [],
            )
            .unwrap();
        let states = |s: &Store| -> Vec<(String, String)> {
            let all = s.list_branches().unwrap().into_iter();
            all.map(|i| (i.name, i.state)).collect()
        };
        let before = states(&s);

        // The second run finds nothing to remove.
        for on_branch in ["new", "done"] {
            on(&mut s, on_branch);
            s.verify(
                None,
                nomd_core::verify::VerifyOptions {
                    full: false,
                    fix: true,
                },
            )
            .unwrap();
            assert_eq!(states(&s), before, "{case}: run on {on_branch}");
        }
        assert_eq!(related(&s), "2-1", "{case}");
        let removed: String = s
            .connection()
            .query_row(
                "SELECT group_concat(branch) FROM events
                  WHERE target_type = 'link' AND target_id = '1:2:related' AND action = 'delete'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(removed, recorded, "{case}");

        on(&mut s, "main");
        if !discarded.is_empty() {
            let d = s.discard_branch(discarded).unwrap();
            assert!(d.conflicts.is_empty(), "{case}: {:?}", d.conflicts);
        }
        assert_eq!(related(&s), left, "{case}");
    }
}

/// #803: a link already as it was before the branch, by a change made
/// elsewhere since, is nothing to undo: no conflict says it was kept. One
/// changed elsewhere that is not as it was still conflicts, and stays.
#[test]
fn a_link_already_as_it_was_before_the_branch_is_no_conflict() {
    // Whether the link was there before feat, how many times main turned it
    // over after feat did, and the conflicts of the discard.
    for (there, turns, conflicts) in [(false, 1, 0), (true, 1, 0), (false, 2, 1), (true, 2, 1)] {
        let case = format!("{there}, {turns}");
        let mut s = store();
        let a = task(&mut s, Kind::Task, "One");
        let b = task(&mut s, Kind::Task, "Two");
        let turn = |s: &mut Store| {
            if related(s).is_empty() {
                s.link(a, LinkKind::Related, b).unwrap();
            } else {
                s.unlink(a, LinkKind::Related, b).unwrap();
            }
        };
        if there {
            turn(&mut s);
        }
        on(&mut s, "feat");
        turn(&mut s);
        on(&mut s, "main");
        for _ in 0..turns {
            turn(&mut s);
        }
        let now = related(&s);

        let plan = s.discard_plan("feat").unwrap();
        let d = s.discard_branch("feat").unwrap();
        assert_eq!(d.conflicts, plan.conflicts, "{case}");
        assert_eq!(d.conflicts.len(), conflicts, "{case}: {:?}", d.conflicts);
        assert_eq!(related(&s), now, "{case}");
        if conflicts == 0 {
            assert_eq!(unreverted(&s, "feat"), 0, "{case}");
        }
    }
}

/// The `related` links, as `src-dst`.
fn related(s: &Store) -> String {
    s.connection()
        .query_row(
            "SELECT coalesce(group_concat(src_id || '-' || dst_id), '') FROM links
              WHERE kind = 'related'",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

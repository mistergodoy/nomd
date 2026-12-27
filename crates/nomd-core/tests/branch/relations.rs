//! A discard and what ties items: a parent and its children, and the links of
//! what blocks, replaces or relates to another.

use super::*;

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

/// #849: a step that only fails when applied is a conflict of the plan
/// returned, and no longer one of the things it says were done; the steps
/// that went through stay in it.
#[test]
fn what_failed_is_not_returned_as_done() {
    let mut s = store();
    let a = task(&mut s, Kind::Task, "A");
    let b = task(&mut s, Kind::Task, "B");
    let c = task(&mut s, Kind::Task, "C");
    let parent = task(&mut s, Kind::Task, "Parent");
    let child = task(&mut s, Kind::Task, "Child");
    reparent(&mut s, child, Some(parent));
    s.link(a, LinkKind::Blocks, b).unwrap();
    s.link(a, LinkKind::Blocks, c).unwrap();

    on(&mut s, "feat");
    s.unlink(a, LinkKind::Blocks, b).unwrap();
    s.unlink(a, LinkKind::Blocks, c).unwrap();
    reparent(&mut s, child, None);
    s.update_item(
        a,
        ItemPatch {
            title: Some("Renamed on the branch".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let kept_open = task(&mut s, Kind::Task, "With an open bug");
    let mut bug = NewItem::new(Kind::Bug, "Kept, and open");
    bug.parent_id = Some(kept_open);
    s.create_item(bug).unwrap();
    let dropped = task(&mut s, Kind::Task, "Dropped");

    on(&mut s, "main");
    s.link(b, LinkKind::Blocks, a).unwrap();
    reparent(&mut s, parent, Some(child));

    let plan = s.discard_plan("feat").unwrap();
    assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
    assert_eq!(
        (plan.discard.len(), plan.restore.len(), plan.links.len()),
        (2, 2, 2),
        "{plan:?}"
    );

    let d = s.discard_branch("feat").unwrap();
    assert_eq!(d.conflicts.len(), 3, "{:?}", d.conflicts);
    let discarded: Vec<_> = d.discard.iter().map(|i| i.id).collect();
    assert_eq!(discarded, [dropped]);
    let restored: Vec<_> = d.restore.iter().map(|c| (c.item, &*c.field)).collect();
    assert_eq!(restored, [(a, "title")]);
    let links: Vec<_> = d.links.iter().map(|l| (l.src, l.dst)).collect();
    assert_eq!(links, [(a, c)]);
    assert!(s.get_item(kept_open).unwrap().status == Status::Open);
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

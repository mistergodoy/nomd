//! Links between items: what may block, what is replaced, and no link twice.

use super::*;

#[test]
fn blocks_cycles_are_refused() {
    let mut s = store();
    let a = task(&mut s, "a");
    let b = task(&mut s, "b");
    let c = task(&mut s, "c");
    s.link(a, LinkKind::Blocks, b).unwrap();
    s.link(b, LinkKind::Blocks, c).unwrap();
    invalid(s.link(b, LinkKind::Blocks, a));
    invalid(s.link(c, LinkKind::Blocks, a));
    invalid(s.link(a, LinkKind::Blocks, a));
    invalid(s.link(a, LinkKind::Blocks, b));
    // Other kinds may point back.
    s.link(c, LinkKind::Related, a).unwrap();
}

/// #323: only work blocks work. A decision or note never finishes, so
/// `link` refuses a `blocks` from one, and one there already (a task that
/// became a note) keeps nothing out of the to-do list or from starting,
/// in the code and in the database.
#[test]
fn knowledge_blocks_nothing() {
    let mut s = store();
    let work = task(&mut s, "Implement it");
    for kind in [Kind::Decision, Kind::Note] {
        let k = s.create_item(NewItem::new(kind, "Holds")).unwrap();
        let e = invalid(s.link(k, LinkKind::Blocks, work));
        assert!(e.contains("blocks nothing") && e.contains("related"), "{e}");
        s.link(k, LinkKind::Related, work).unwrap();
    }

    let first = task(&mut s, "Find out first");
    s.link(first, LinkKind::Blocks, work).unwrap();
    assert!(!todo_ids(&s).contains(&work));
    let to_note = ItemPatch {
        kind: Some(Kind::Note),
        ..Default::default()
    };
    s.update_item(first, to_note).unwrap();
    assert!(todo_ids(&s).contains(&work));
    assert!(s.waiting_on_items().unwrap().is_empty());
    s.connection()
        .execute(
            "UPDATE items SET status = 'in_progress', claimed_by = 'x',
                    claimed_at = '2026-12-13T00:00:00Z' WHERE id = ?1",
            [work],
        )
        .unwrap();
    s.set_status(work, Status::Open, None).unwrap();
    s.start_item(work, "session-1").unwrap();
}

/// What is replaced is closed first: the superseded item, the duplicate.
#[test]
fn what_is_replaced_is_closed_first() {
    let mut s = store();
    let old = s
        .create_item(NewItem::new(Kind::Decision, "Use X"))
        .unwrap();
    let new = s
        .create_item(NewItem::new(Kind::Decision, "Use Y"))
        .unwrap();
    let e = invalid(s.link(new, LinkKind::Supersedes, old));
    assert!(
        e.contains("#1 is still open") && e.contains("superseded"),
        "{e}"
    );
    s.set_status(old, Status::Discarded, None).unwrap();
    s.link(new, LinkKind::Supersedes, old).unwrap();

    let dup = task(&mut s, "Fix it again");
    let orig = task(&mut s, "Fix it");
    assert!(invalid(s.link(dup, LinkKind::Duplicates, orig)).contains("a duplicate"));
    let e = s
        .connection()
        .execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, 'duplicates')",
            [dup, orig],
        )
        .unwrap_err();
    assert!(e.to_string().contains("replaced is closed first"), "{e}");
    s.set_status(dup, Status::Discarded, None).unwrap();
    s.link(dup, LinkKind::Duplicates, orig).unwrap();
}

/// #322: and stays closed. Reopening it is refused, in the code and in the
/// database, until the link is removed.
#[test]
fn what_is_replaced_is_not_reopened_while_the_link_stands() {
    let mut s = store();
    let old = s
        .create_item(NewItem::new(Kind::Decision, "Use X"))
        .unwrap();
    let new = s
        .create_item(NewItem::new(Kind::Decision, "Use Y"))
        .unwrap();
    s.set_status(old, Status::Discarded, None).unwrap();
    s.link(new, LinkKind::Supersedes, old).unwrap();
    let dup = task(&mut s, "Fix it again");
    let orig = task(&mut s, "Fix it");
    s.set_status(dup, Status::Discarded, None).unwrap();
    s.link(dup, LinkKind::Duplicates, orig).unwrap();

    let e = invalid(s.set_status(old, Status::Open, None));
    assert!(e.contains("#2 supersedes #1"), "{e}");
    for (status, reason) in [
        (Status::Open, None),
        (Status::InProgress, None),
        (Status::Blocked, Some("the supplier")),
    ] {
        let e = invalid(s.set_status(dup, status, reason));
        assert!(e.contains("#3 duplicates #4"), "{status}: {e}");
    }
    for id in [old, dup] {
        let e = s
            .connection()
            .execute(
                "UPDATE items SET status = 'open', closed_at = NULL WHERE id = ?1",
                [id],
            )
            .unwrap_err();
        assert!(e.to_string().contains("remove the link"), "{e}");
    }

    // The ones that replace move freely, and so does the replaced one
    // between closed statuses and once the link is gone.
    s.set_status(new, Status::Discarded, None).unwrap();
    s.set_status(new, Status::Open, None).unwrap();
    s.set_status(orig, Status::Discarded, None).unwrap();
    s.set_status(orig, Status::Open, None).unwrap();
    s.unlink(new, LinkKind::Supersedes, old).unwrap();
    s.set_status(old, Status::Open, None).unwrap();
    s.unlink(dup, LinkKind::Duplicates, orig).unwrap();
    s.set_status(dup, Status::Open, None).unwrap();
}

/// #331: a link already there the other way round is refused.
#[test]
fn a_link_is_not_made_again_the_other_way_round() {
    let mut s = store();
    let a = task(&mut s, "a");
    let b = task(&mut s, "b");
    s.link(a, LinkKind::Related, b).unwrap();
    let e = invalid(s.link(b, LinkKind::Related, a));
    assert!(e.contains("already linked (#1 related #2)"), "{e}");
    for id in [a, b] {
        s.set_status(id, Status::Discarded, None).unwrap();
    }
    for kind in [LinkKind::Supersedes, LinkKind::Duplicates] {
        s.link(a, kind, b).unwrap();
        let e = invalid(s.link(b, kind, a));
        assert!(e.contains(&format!("#1 {kind} #2 already")), "{e}");
        // Turned around once the first is off.
        s.unlink(a, kind, b).unwrap();
        s.link(b, kind, a).unwrap();
        s.unlink(b, kind, a).unwrap();
    }
    assert_eq!(s.show(a).unwrap().links.len(), 1);
}

/// #920: a discarded blocker holds nothing, so what it blocked no longer
/// waits on its own blockers; said only of an order that is lost, with only
/// the links that bring it back.
#[test]
fn a_discard_says_the_order_it_loses() {
    let mut s = store();
    let blocks = |s: &mut Store, a, b| s.link(a, LinkKind::Blocks, b).unwrap();
    // `first` and `second`, in this order, block `dropped`, which blocks
    // `next` and `last`, in this order too, and `started`.
    let [first, second, dropped, next, last, started] =
        ["First", "Second", "Dropped", "Next", "Last", "Started"].map(|t| task(&mut s, t));
    s.start_item(started, "session-1").unwrap();
    blocks(&mut s, first, second);
    for blocker in [first, second] {
        blocks(&mut s, blocker, dropped);
    }
    for blocked in [next, last, started] {
        blocks(&mut s, dropped, blocked);
    }
    blocks(&mut s, next, last);
    s.set_status(dropped, Status::Discarded, None).unwrap();
    assert_eq!(todo_ids(&s), [first, next]);
    assert_eq!(s.freed_by_discard(dropped).unwrap(), [(next, vec![second])]);

    // Waiting on it another way, through what it waits on or an item under
    // it, it lost nothing.
    let between = task(&mut s, "Between");
    blocks(&mut s, second, between);
    blocks(&mut s, between, next);
    assert!(s.freed_by_discard(dropped).unwrap().is_empty());
    s.unlink(between, LinkKind::Blocks, next).unwrap();
    assert!(!s.freed_by_discard(dropped).unwrap().is_empty());
    let under = ItemPatch {
        parent_id: Some(Some(next)),
        ..Default::default()
    };
    s.update_item(between, under).unwrap();
    assert!(s.freed_by_discard(dropped).unwrap().is_empty());
    s.set_status(between, Status::Discarded, None).unwrap();
    assert!(!s.freed_by_discard(dropped).unwrap().is_empty());

    // Nor once its blockers are closed.
    for id in [first, second] {
        s.set_status(id, Status::Discarded, None).unwrap();
    }
    assert!(s.freed_by_discard(dropped).unwrap().is_empty());
}

/// #931: each of two neighbours discarded, in either order, says what the
/// next one waited on, also past the other, already discarded.
#[test]
fn discarding_neighbours_says_the_order_they_lose() {
    for last_first in [false, true] {
        let mut s = store();
        let [before, first, second, next] =
            ["Before", "First", "Second", "Next"].map(|t| task(&mut s, t));
        for (a, b) in [(before, first), (first, second), (second, next)] {
            s.link(a, LinkKind::Blocks, b).unwrap();
        }
        let ([a, b], lost) = if last_first {
            ([second, first], (next, vec![first]))
        } else {
            ([first, second], (second, vec![before]))
        };
        s.set_status(a, Status::Discarded, None).unwrap();
        assert_eq!(s.freed_by_discard(a).unwrap(), [lost]);
        s.set_status(b, Status::Discarded, None).unwrap();
        assert_eq!(todo_ids(&s), [before, next]);
        assert_eq!(s.freed_by_discard(b).unwrap(), [(next, vec![before])]);

        // With the link that keeps the order made, nothing is lost.
        s.link(before, LinkKind::Blocks, next).unwrap();
        assert!(s.freed_by_discard(b).unwrap().is_empty());
    }
}

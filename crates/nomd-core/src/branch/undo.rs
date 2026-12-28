//! A discard applied: what its plan puts back, one step at a time.
//!
//! - An item's restored fields go in one `UPDATE`, with `closed_at`,
//!   `claimed_at` and the search columns recomputed. Each item, link and
//!   discard runs in a savepoint: what still fails once the others ran (a
//!   trigger, a cycle in `blocks` or in the parents; see the order below)
//!   becomes a conflict and the rest goes on. The parent put back is checked
//!   as `update_item` checks it: a change on another item, elsewhere, may have
//!   made it a child of this one.
//! - What is put back is not moving work (the `restoring` mark lets it past
//!   the rules on starting and finishing), but it must be a state the write
//!   path leaves (#271): a decision or note open or discarded, a claim only on
//!   a task, bug or debt in progress, in review or waiting. The kind is
//!   content, so a task the branch released and made a note stays a note, and
//!   its status and claim do not go back: a conflict, shown by the plan
//!   already, and the item stays as it is. Nor is a task, bug or debt put back
//!   open under a closed parent (#469): a child the branch closed, whose
//!   parent was closed elsewhere since, or one it moved, whose old parent was.
//!   A parent the same discard reopens is no conflict: the child waits for it
//!   (see the order below). The plan shows it when the branch did not touch
//!   the parent; otherwise only applying it can tell. Nor is an item reopened
//!   while another replaces it (`supersedes`, `duplicates`), or such a link
//!   put back over an item open again (#322): conflicts, unless the same
//!   discard undoes the link, or closes the item. Nor is a link put back
//!   beside its mirror (#331), made elsewhere since: a `related` one is there
//!   already, nothing to do; `supersedes` or `duplicates` the other way round
//!   is a conflict.
//! - Items are discarded in decreasing id order (children before parents,
//!   as they usually come), then fields are put back, then links. A step
//!   may wait on one after it (#339): a parent created after its child, one
//!   that took an existing task as its child (the child leaves when its
//!   parent goes back, a restore), a link the branch turned around (a
//!   `blocks` one put back closes a cycle, and another stands beside its
//!   mirror, #331, until the branch's own is undone), a child reopened under
//!   a parent of greater id that the discard reopens too (fields go back in
//!   increasing id order, #469), an item the branch closed and linked as
//!   replaced (reopened once the link is off, #322). So the steps that
//!   failed run again while a pass gets any through; only what still fails
//!   is a conflict.

use rusqlite::{Connection, OptionalExtension, params};

use super::{DiscardPlan, FieldChange, LinkChange, not_restored};
use crate::model::{Choice, Item, LinkKind, Status};
use crate::search::{search_body, search_text};
use crate::store::{
    NOW, Writer, blocks_cycle, check_reparent, closed_at_after, flag, get_item, refuse_mirrored,
    refuse_open_replaced, refuse_reopening_replaced, replacing_links,
};
use crate::{Error, Result, db};

/// `cur` with `changes` put back: the item [`restore_item`] writes.
///
/// The `restoring` mark lets the whole `UPDATE` past the triggers of migration
/// 0018, the rules on moving work (in progress with a claim, done with a
/// resolution, done from in progress, waiting work) and the rules on the state
/// an item stands in alike. Putting back is not moving work, but the state put
/// back must be one the write path leaves (#271, #464): `set_status` and
/// `update_item` keep a decision or note open or discarded, `claim` and
/// `set_status` hold a claim only on a task, bug or debt in progress or
/// waiting, or in review (#553). A branch that made a task in progress a note
/// (released, then `kind`) would otherwise get back its status and claim: the
/// kind is content, kept on what is knowledge now. Checked, as the triggers
/// do, when the changes touch the fields of the rule, so a claim left on an
/// open item before v18 (#295) does not stop a title from going back. The rule
/// that reads another item, the parent, is [`under_closed_parent`] (#469).
pub(super) fn put_back(cur: &Item, changes: &[FieldChange]) -> Result<Item> {
    let mut next = cur.clone();
    for c in changes {
        set_field(&mut next, &c.field, c.to.as_deref())?;
    }
    // The mark of the owner's wait (#664) holds only on the wait: a status
    // put back other than blocked takes it off, as the write path does,
    // even when no event of the mark is there to put it back (the schema
    // holds the mark to blocked).
    if next.status != Status::Blocked {
        next.owner_wait = false;
    }
    // Reopened, an item leaves the archive, as the write path does (#867),
    // wherever it was archived (the schema holds the archive to closed items).
    if !next.status.is_closed() {
        next.archived = false;
    }
    let (kind, status) = (next.kind, next.status);
    if touches(changes, &["status", "kind"])
        && !kind.is_work()
        && !matches!(status, Status::Open | Status::Discarded)
    {
        return Err(Error::invalid(format!(
            "it would be a {kind} {status}: a decision or note is open while it holds and \
             discarded when it no longer does"
        )));
    }
    if let Some(holder) = &next.claimed_by
        && touches(changes, &["claimed_by", "status", "kind"])
        && !(kind.is_work() && status.holds_claim())
    {
        return Err(Error::invalid(format!(
            "it would be a {kind} {status} claimed by {holder}: a claim is held only on a \
             task, bug or debt in progress or blocked, in review or waiting on the owner"
        )));
    }
    Ok(next)
}

/// Current value of an item's field, by the name events give it and encoded as
/// they encode it.
pub(super) fn field_value(i: &Item, field: &str) -> Option<String> {
    match field {
        "kind" => Some(i.kind.as_str().to_owned()),
        "title" => Some(i.title.clone()),
        "body" => i.body.clone(),
        "priority" => Some(i.priority.to_string()),
        "parent_id" => i.parent_id.map(|p| p.to_string()),
        "permanent" => Some(flag(i.permanent).to_owned()),
        "status" => Some(i.status.as_str().to_owned()),
        "blocked_reason" => i.blocked_reason.clone(),
        "claimed_by" => i.claimed_by.clone(),
        "archived" => Some(flag(i.archived).to_owned()),
        "due" => i.due.clone(),
        "every" => i.every.map(|n| n.to_string()),
        "resolution" => i.resolution.clone(),
        "review_note" => i.review_note.clone(),
        "choices" => Choice::stored(&i.choices),
        "owner_wait" => Some(flag(i.owner_wait).to_owned()),
        _ => None,
    }
}

/// Writes `to` in a field of `item`, as [`field_value`] reads it.
fn set_field(item: &mut Item, field: &str, to: Option<&str>) -> Result<()> {
    let id = item.id;
    let bad = || Error::invalid(format!("#{id} {field}: cannot restore {to:?}"));
    match field {
        "kind" => item.kind = to.ok_or_else(bad)?.parse()?,
        "title" => item.title = to.ok_or_else(bad)?.to_owned(),
        "body" => item.body = to.map(str::to_owned),
        "priority" => item.priority = to.ok_or_else(bad)?.parse().map_err(|_| bad())?,
        "parent_id" => item.parent_id = to.map(str::parse).transpose().map_err(|_| bad())?,
        "permanent" => item.permanent = to == Some("1"),
        "status" => item.status = to.ok_or_else(bad)?.parse()?,
        "blocked_reason" => item.blocked_reason = to.map(str::to_owned),
        "claimed_by" => item.claimed_by = to.map(str::to_owned),
        "archived" => item.archived = to == Some("1"),
        "due" => item.due = to.map(str::to_owned),
        "every" => item.every = to.map(str::parse).transpose().map_err(|_| bad())?,
        "resolution" => item.resolution = to.map(str::to_owned),
        "review_note" => item.review_note = to.map(str::to_owned),
        "choices" => item.choices = Choice::parse(to),
        "owner_wait" => item.owner_wait = to == Some("1"),
        _ => return Err(bad()),
    }
    Ok(())
}

/// Do `changes` touch any of the fields of `rule`? The rules on the state
/// put back are checked only then, as the triggers that hold them fire on
/// an `UPDATE OF` those fields.
fn touches(changes: &[FieldChange], rule: &[&str]) -> bool {
    changes.iter().any(|c| rule.contains(&c.field.as_str()))
}

/// `next`, the item [`put_back`] makes, must not be work still open under
/// a closed parent (#469). The write path never leaves it so (the trigger
/// `items_open_under_closed_parent`, rule of #230), but the trigger steps
/// aside under the `restoring` mark of migration 0018, which is published
/// and stays as it is: the rule is held here. The change that closed the
/// parent is on another item, so the field's own history shows no
/// conflict: a child the branch closed goes back to open under a parent
/// closed elsewhere in the meantime, or one the branch moved goes back
/// under its old parent, closed since. Checked, as the trigger is, when
/// the changes touch its fields (status, parent, kind), against the
/// parent as it stands: one that the same discard reopens, with a greater
/// id and so put back after, lets the child through on the next pass of
/// [`run_all`].
pub(super) fn under_closed_parent(
    conn: &Connection,
    next: &Item,
    changes: &[FieldChange],
) -> Result<()> {
    let Some(parent) = next.parent_id else {
        return Ok(());
    };
    if !touches(changes, &["status", "parent_id", "kind"])
        || !next.kind.is_work()
        || next.status.is_closed()
    {
        return Ok(());
    }
    let status: Option<Status> = conn
        .query_row("SELECT status FROM items WHERE id = ?1", [parent], |r| {
            r.get(0)
        })
        .optional()?;
    match status {
        Some(s) if s.is_closed() => Err(Error::invalid(format!(
            "it would be a {} {} under #{parent}, which is {s}: a task, bug or debt is not \
             left open under a closed parent",
            next.kind, next.status
        ))),
        _ => Ok(()),
    }
}

/// `next`, the item [`put_back`] makes of `cur`, must not be reopened while
/// a link says another item replaces it (#322), as `set_status` refuses and
/// the trigger `items_replaced_stays_closed` holds. Only the links whose id
/// `counts` accepts: the plan leaves out those the branch touched, which
/// the same discard may take off; [`run_all`] then runs the reopening again.
pub(super) fn reopened_while_replaced(
    conn: &Connection,
    cur: &Item,
    next: &Item,
    counts: impl Fn(&str) -> bool,
) -> Result<()> {
    if !cur.status.is_closed() || next.status.is_closed() {
        return Ok(());
    }
    let mut links = replacing_links(conn, cur.id)?;
    links.retain(|&(src, kind, dst)| counts(&crate::store::link_id(src, kind, dst)));
    refuse_reopening_replaced(cur.id, &links)
}

/// Writes the restored fields of one item in a single UPDATE, keeping
/// the derived columns (closed_at, claimed_at, search_*) consistent.
fn restore_item(w: &Writer<'_>, id: i64, changes: &[FieldChange]) -> Result<()> {
    let cur = get_item(w.conn, id)?;
    let next = put_back(&cur, changes)?;
    // The parent put back closes a cycle if a change elsewhere, on another
    // item, has made it a child of this one since (#268).
    if let Some(parent) = next.parent_id
        && next.parent_id != cur.parent_id
    {
        check_reparent(w.conn, id, parent)?;
    }
    under_closed_parent(w.conn, &next, changes)?;
    reopened_while_replaced(w.conn, &cur, &next, |_| true)?;
    let closed_at = closed_at_after(cur.status, next.status);
    let claimed_at = match (&cur.claimed_by, &next.claimed_by) {
        (_, None) => "NULL",
        (Some(a), Some(b)) if a == b => "claimed_at",
        _ => NOW,
    };
    // Putting back an earlier status is not starting or finishing work:
    // the rules of migration 0018 (in progress claimed, done with a
    // resolution, #225) step aside while `restoring` is in meta, and
    // `put_back` holds the ones on the state the item stands in (#271).
    // The savepoint around this function takes the mark back with a
    // failure.
    db::set_meta(w.conn, "restoring", Some("1"))?;
    w.conn.execute(
        &format!(
            "UPDATE items SET kind = ?1, title = ?2, body = ?3, priority = ?4, parent_id = ?5,
                    permanent = ?6, status = ?7, blocked_reason = ?8, claimed_by = ?9,
                    archived = ?10, search_title = ?11, search_body = ?12,
                    due = ?14, every = ?15, resolution = ?16, review_note = ?17,
                    choices = ?18, owner_wait = ?19, closed_at = {closed_at},
                    claimed_at = {claimed_at}, updated_at = {NOW}
              WHERE id = ?13"
        ),
        params![
            next.kind,
            next.title,
            next.body,
            next.priority,
            next.parent_id,
            next.permanent,
            next.status,
            next.blocked_reason,
            next.claimed_by,
            next.archived,
            search_text(&next.title),
            search_body(next.body.as_deref(), next.resolution.as_deref()),
            id,
            next.due,
            next.every,
            next.resolution,
            next.review_note,
            Choice::stored(&next.choices),
            next.owner_wait
        ],
    )?;
    db::set_meta(w.conn, "restoring", None)?;
    // The mark of the owner's wait and the archive are recorded as they were
    // written: `put_back` may take them off with the status.
    let with_status = [
        ("owner_wait", cur.owner_wait, next.owner_wait),
        ("archived", cur.archived, next.archived),
    ];
    for c in changes {
        if with_status.iter().all(|(field, ..)| c.field != *field) {
            w.changed("item", id, &c.field, c.from.as_deref(), c.to.as_deref())?;
        }
    }
    for (field, was, is) in with_status {
        if was != is {
            w.changed("item", id, field, Some(flag(was)), Some(flag(is)))?;
        }
    }
    Ok(())
}

fn discard_item(w: &Writer<'_>, item: &Item) -> Result<()> {
    let closed_at = closed_at_after(item.status, Status::Discarded);
    w.conn.execute(
        &format!(
            "UPDATE items SET status = 'discarded', blocked_reason = NULL, claimed_by = NULL,
                    claimed_at = NULL, choices = NULL, review_note = NULL, owner_wait = 0,
                    closed_at = {closed_at}, updated_at = {NOW}
              WHERE id = ?1"
        ),
        [item.id],
    )?;
    let id = item.id;
    w.changed(
        "item",
        id,
        "status",
        Some(item.status.as_str()),
        Some("discarded"),
    )?;
    if let Some(r) = &item.blocked_reason {
        w.changed("item", id, "blocked_reason", Some(r), None)?;
    }
    if let Some(c) = Choice::stored(&item.choices) {
        w.changed("item", id, "choices", Some(&c), None)?;
    }
    if item.owner_wait {
        w.changed("item", id, "owner_wait", Some("1"), Some("0"))?;
    }
    if let Some(c) = &item.claimed_by {
        w.changed("item", id, "claimed_by", Some(c), None)?;
    }
    if let Some(n) = &item.review_note {
        w.changed("item", id, "review_note", Some(n), None)?;
    }
    Ok(())
}

fn restore_link(w: &Writer<'_>, l: &LinkChange) -> Result<()> {
    let lid = crate::store::link_id(l.src, l.kind, l.dst);
    if l.recreate {
        if l.kind == LinkKind::Blocks && blocks_cycle(w.conn, l.src, l.dst)? {
            return Err(Error::invalid("would close a blocks cycle"));
        }
        refuse_mirrored(w.conn, l.src, l.kind, l.dst)?;
        // The replaced item may have been reopened since, once the branch
        // took the link off (#322).
        refuse_open_replaced(w.conn, l.src, l.kind, l.dst)?;
        w.conn.execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
            params![l.src, l.dst, l.kind],
        )?;
        w.event("link", &lid, "create", None, None, None)
    } else {
        w.conn.execute(
            "DELETE FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3",
            params![l.src, l.dst, l.kind],
        )?;
        w.event("link", &lid, "delete", None, None, None)
    }
}

/// Runs `f` inside a savepoint: on error its writes are undone and the
/// error is returned, the transaction goes on.
fn savepoint(w: &Writer<'_>, f: impl FnOnce() -> Result<()>) -> Result<()> {
    w.conn.execute_batch("SAVEPOINT nomd_step")?;
    match f() {
        Ok(()) => {
            w.conn.execute_batch("RELEASE nomd_step")?;
            Ok(())
        }
        Err(e) => {
            w.conn
                .execute_batch("ROLLBACK TO nomd_step; RELEASE nomd_step")?;
            Err(e)
        }
    }
}

/// One action of a discard: an item discarded, an item's fields put back,
/// a link put back.
enum Step<'p> {
    Discard(&'p Item),
    Restore(i64, &'p [FieldChange]),
    Link(&'p LinkChange),
}

impl Step<'_> {
    fn run(&self, w: &Writer<'_>) -> Result<()> {
        match self {
            Step::Discard(item) => discard_item(w, item),
            Step::Restore(id, changes) => restore_item(w, *id, changes),
            Step::Link(l) => restore_link(w, l),
        }
    }

    fn failure(&self, e: &Error) -> String {
        match self {
            Step::Discard(item) => {
                format!("#{} \"{}\": not discarded: {e}", item.id, item.title)
            }
            Step::Restore(id, _) => not_restored(*id, e),
            Step::Link(l) => l.not_restored(e),
        }
    }
}

/// Puts back what `plan` says and marks the events it reverts. What could not
/// be put back leaves the plan's lists and becomes a conflict of it, so the
/// plan ends up saying what was done (#849).
pub(super) fn apply(w: &Writer<'_>, plan: &mut DiscardPlan) -> Result<()> {
    // An item is either discarded or restored, never both: the plan restores
    // nothing of an item it discards.
    let events = |id: i64| plan.item_events.get(&id).map_or(&[][..], Vec::as_slice);
    let discarded = plan
        .discard
        .iter()
        .map(|item| (Step::Discard(item), events(item.id)));
    let restored = plan
        .restore
        .chunk_by(|a, b| a.item == b.item)
        .map(|changes| {
            let id = changes[0].item;
            (Step::Restore(id, changes), events(id))
        });
    let links = plan
        .links
        .iter()
        .map(|link| (Step::Link(link), link.events.as_slice()));
    let failed = run_all(w, discarded.chain(restored).chain(links).collect())?;
    mark_reverted(w, &plan.noop_events)?;
    for id in &plan.handoffs {
        w.pending_again(*id, None)?;
    }
    mark_reverted(w, &plan.handoff_events)?;

    let mut conflicts = Vec::new();
    let mut items = Vec::new();
    let mut links = Vec::new();
    for (step, e) in failed {
        // Not reopened, the item stays in the archive, changed elsewhere (#868).
        if let Step::Restore(id, _) = step {
            conflicts.extend(plan.archive_held.get(&id).cloned());
        }
        conflicts.push(step.failure(&e));
        match step {
            Step::Discard(item) => items.push(item.id),
            Step::Restore(id, _) => items.push(id),
            Step::Link(l) => links.push(l.clone()),
        }
    }
    plan.discard.retain(|i| !items.contains(&i.id));
    plan.restore.retain(|c| !items.contains(&c.item));
    plan.links.retain(|l| !links.contains(l));
    plan.conflicts.extend(conflicts);
    Ok(())
}

/// Runs each step in its savepoint and marks the events it reverts once it
/// went through. Those that failed run again, as long as a pass gets one
/// through: a step may have to wait for one that comes after it (module docs).
/// What still fails is returned, with the error of its last run.
fn run_all<'p>(
    w: &Writer<'_>,
    mut pending: Vec<(Step<'p>, &'p [i64])>,
) -> Result<Vec<(Step<'p>, Error)>> {
    loop {
        let before = pending.len();
        let mut failed = Vec::new();
        for (step, events) in pending {
            match savepoint(w, || step.run(w)) {
                Ok(()) => mark_reverted(w, events)?,
                Err(e) => failed.push((step, events, e)),
            }
        }
        if failed.is_empty() || failed.len() == before {
            return Ok(failed.into_iter().map(|(step, _, e)| (step, e)).collect());
        }
        pending = failed.into_iter().map(|(step, ev, _)| (step, ev)).collect();
    }
}

fn mark_reverted(w: &Writer<'_>, ids: &[i64]) -> Result<()> {
    let mut stmt = w.conn.prepare(&format!(
        "UPDATE events SET reverted_at = {NOW} WHERE id = ?1 AND reverted_at IS NULL"
    ))?;
    for id in ids {
        stmt.execute([id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, NewItem};
    use crate::{Actor, Store};

    /// The two sides of a field in the history: what [`field_value`] reads of
    /// an item, [`set_field`] writes in another.
    #[test]
    fn a_field_is_written_as_it_is_read() {
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        let id = s.create_item(NewItem::new(Kind::Task, "bare")).unwrap();
        let bare = get_item(s.connection(), id).unwrap();
        let full = Item {
            kind: Kind::Bug,
            title: "full".into(),
            body: Some("body".into()),
            priority: 0,
            parent_id: Some(7),
            permanent: true,
            status: Status::AwaitingOwner,
            blocked_reason: Some("which one?".into()),
            claimed_by: Some("agent".into()),
            archived: true,
            due: Some("2026-12-25".into()),
            every: Some(30),
            resolution: Some("done so".into()),
            review_note: Some("not yet".into()),
            choices: vec![
                Choice::new("this", Some("as it is".into())),
                Choice::new("later", None).waiting(),
            ],
            owner_wait: true,
            ..bare.clone()
        };
        for field in [
            "kind",
            "title",
            "body",
            "priority",
            "parent_id",
            "permanent",
            "status",
            "blocked_reason",
            "claimed_by",
            "archived",
            "due",
            "every",
            "resolution",
            "review_note",
            "choices",
            "owner_wait",
        ] {
            for (from, to) in [(&bare, &full), (&full, &bare)] {
                let value = field_value(to, field);
                assert_ne!(field_value(from, field), value, "{field}");
                let mut item = from.clone();
                set_field(&mut item, field, value.as_deref()).unwrap();
                assert_eq!(field_value(&item, field), value, "{field}");
            }
        }
        assert_eq!(field_value(&full, "updated_at"), None);
        assert!(set_field(&mut full.clone(), "updated_at", None).is_err());
    }
}

//! What discarding a branch does, worked out from the events it wrote before
//! anything is undone.
//!
//! - **Flow fields** (`status` and what goes with it, `claimed_by`,
//!   `archived`: `is_workflow`) go back on any item, kept ones included: a
//!   bug created on the branch still exists, but the "done" the branch gave
//!   it goes back to open. **Content fields** (the others: title, body,
//!   priority, kind, parent, `permanent`, …) go back only on non-permanent
//!   `task`/`debt` items.
//! - The restored value is the `old_value` of the branch's first event on that
//!   field. Conflict: an event from elsewhere on the same field after it (not
//!   a reverted one, nor another discard's undo), or a current value different
//!   from the last one the branch wrote (compared masked, as the history holds
//!   values, #176). An item created on the branch and changed outside it is a
//!   conflict too, and is not discarded. A link follows the same rule. What
//!   is already as it was before the branch is no conflict, whoever changed
//!   it since (a link it made that was removed elsewhere, #803; a field put
//!   back elsewhere, or by another discard, #868): there is nothing to undo.
//! - An `old_value` with a masked secret (`[secret: …]`) is a conflict
//!   too (#344): text from before #169, or that the detector learned to
//!   flag since, is in the history only masked, and the original is
//!   nowhere else. Put back, the item would hold a text it never had,
//!   with no word of it. A text that quotes the mark itself is taken as
//!   masked: a conflict, never a wrong value.
//! - Handoffs (#345): every handoff the discard puts back is pending
//!   again, whole, even when that takes the brief and the pending
//!   handoffs past [`START_BUDGET`](crate::context::START_BUDGET). The
//!   budget is a guide, held where someone chooses what to write
//!   (`set_brief`, `set_objective`, `record_session`, #172), not on a
//!   discard, which only undoes the closes of work it reverts (the
//!   owner's answer of 20/12/2026, over the refusal #345 had first).
//!   Nothing measures them here: the start of a session reads every
//!   pending handoff whole, and one past the harness's limit is left out
//!   whole and named (the first
//!   [`LEFT_OUT_IDS`](crate::context::LEFT_OUT_IDS), then how many more,
//!   if any), for `todo` to bring ([`context`](crate::context)).
//!   Until enough are closed or taken over, a `record_session` or
//!   `set_brief` that leaves the start past the budget is refused, as
//!   always, and names the pending handoffs to close. A handoff closed on
//!   the branch more than once (closed, written again by its session,
//!   #211, closed again) is put back once, with one event.
//! - The handoffs put back are those from elsewhere (#59, #149), every
//!   one of them: the owner's answer is about how many come back (all,
//!   not only those that fit), not about which. The branch's own, those
//!   of its sessions, stay as it left them, taken over or closed by hand
//!   on it, since they tell of the work the discard reverts and their
//!   next step goes with it: one taken over was carried on by the handoff
//!   of the session that took it (#59: a handoff takes what is left of
//!   those its session received), one closed by hand was a step of the
//!   branch, done or dropped, on work that is gone, and the last one, if
//!   still pending, stays so: what the branch said last (#149). Put back,
//!   they would bring to every start steps on reverted work. A handoff
//!   from elsewhere is a step of a line whose work goes on (the base's,
//!   another branch's): only what the branch did on it is undone.

use std::collections::BTreeMap;

use rusqlite::{Connection, params};

use super::undo::{field_value, put_back, reopened_while_replaced, under_closed_parent};
use super::{DISCARD, DiscardPlan, FieldChange, LinkChange, not_restored, resolved_mark};
use crate::model::{Event, EventTarget, Item, Kind, LinkKind, Status};
use crate::store::{
    EVENT_COLUMNS, event_from_row, get_item, link_exists, link_id, mirrored, refuse_mirrored,
    refuse_open_replaced, replaced_by_link,
};
use crate::{Result, db, secrets};

/// Whether `field` is of the flow of the work: the status, with its reason,
/// its alternatives and the mark of the owner's wait, the claim, the review
/// note and the archiving. It is reverted on any item; the others are content,
/// reverted only on an item that [goes with the branch](goes_with_branch).
fn is_workflow(field: &str) -> bool {
    matches!(
        field,
        "status"
            | "blocked_reason"
            | "claimed_by"
            | "archived"
            | "review_note"
            | "choices"
            | "owner_wait"
    )
}

/// A task or debt goes with the branch, unless it is permanent; the rest is
/// knowledge, kept.
fn goes_with_branch(item: &Item) -> bool {
    matches!(item.kind, Kind::Task | Kind::Debt) && !item.permanent
}

/// What discarding `branch` does now.
pub(super) fn of(conn: &Connection, branch: &str) -> Result<DiscardPlan> {
    let events = written(conn, branch)?;
    let mut by_item: BTreeMap<i64, Vec<&Event>> = BTreeMap::new();
    let mut by_link: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
    for e in &events {
        match e.target() {
            Some(EventTarget::Item(id)) => by_item.entry(id).or_default().push(e),
            Some(EventTarget::Link { .. }) => by_link.entry(&e.target_id).or_default().push(e),
            _ => {}
        }
    }
    let mut planner = Planner {
        conn,
        branch,
        events: &events,
        by_item: &by_item,
        plan: DiscardPlan {
            branch: branch.to_owned(),
            ..DiscardPlan::default()
        },
    };
    for (&id, evs) in &by_item {
        planner.item(id, evs)?;
    }
    // Children before parents, as they usually come: closing a parent with
    // open children fails. Not always (#339): applying the plan runs again
    // what had to wait.
    planner
        .plan
        .discard
        .sort_by_key(|i| std::cmp::Reverse(i.id));
    for (lid, evs) in by_link {
        planner.link(lid, &evs)?;
    }
    planner.rules();
    planner.handoffs()?;
    Ok(planner.plan)
}

/// The events `branch` wrote since it was last resolved (#219), not reverted.
fn written(conn: &Connection, branch: &str) -> Result<Vec<Event>> {
    db::rows(
        conn,
        &format!(
            "SELECT {EVENT_COLUMNS} FROM events
              WHERE branch = ?1 AND reverted_at IS NULL AND id > {}
              ORDER BY id",
            resolved_mark("?1")
        ),
        [branch],
        event_from_row,
    )
}

/// The ids of `evs`.
fn ids(evs: &[&Event]) -> Vec<i64> {
    evs.iter().map(|e| e.id).collect()
}

/// A [`DiscardPlan`] being made, one thing the branch changed at a time.
struct Planner<'a> {
    conn: &'a Connection,
    branch: &'a str,
    /// What the branch wrote ([`written`]).
    events: &'a [Event],
    /// Its events on items, by item.
    by_item: &'a BTreeMap<i64, Vec<&'a Event>>,
    plan: DiscardPlan,
}

/// What becomes of a field the branch changed.
enum Field {
    Back(FieldChange),
    /// Kept as it is now: a conflict, said so.
    Held(String),
    /// Already as it was before the branch.
    Same,
}

/// A field the branch changed that is kept as it is now.
struct Held<'a> {
    field: &'a str,
    /// The conflict, as the plan says it.
    why: String,
    /// What the branch wrote on it.
    events: Vec<i64>,
}

impl Planner<'_> {
    fn conflict(&mut self, why: String) {
        self.plan.conflicts.push(why);
    }

    /// Is there an unreverted event on the same target (and field) after
    /// `after`, written somewhere other than the branch? Another discard's
    /// undo does not count (#270): the events it undid are reverted, and with
    /// them it leaves the field as it was.
    fn touched_elsewhere(
        &self,
        target_type: &str,
        target_id: &str,
        field: Option<&str>,
        after: i64,
    ) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events
                             WHERE target_type = ?1 AND target_id = ?2
                               AND (?3 IS NULL OR field IS ?3)
                               AND id > ?4 AND reverted_at IS NULL
                               AND branch IS NOT ?5
                               AND coalesce(branch, '') NOT GLOB ?6)",
            params![
                target_type,
                target_id,
                field,
                after,
                self.branch,
                format!("{DISCARD}*")
            ],
            |r| r.get(0),
        )?)
    }

    /// Whether the branch made or removed the link of id `lid`.
    fn touched_link(&self, lid: &str) -> bool {
        self.events
            .iter()
            .any(|e| e.target_type == "link" && e.target_id == lid)
    }

    /// Item `id`, on which the branch wrote `evs`.
    fn item(&mut self, id: i64, evs: &[&Event]) -> Result<()> {
        let item = get_item(self.conn, id)?;
        if let Some(created) = evs.iter().find(|e| e.action == "create") {
            if goes_with_branch(&item) {
                return self.created_work(item, created, evs);
            }
            self.plan.kept_items.push(item.clone());
        }
        let (changes, reverts): (Vec<FieldChange>, Vec<Vec<i64>>) =
            self.fields(&item, evs)?.into_iter().unzip();
        if changes.is_empty() {
            return Ok(());
        }
        match self.fits(&item, &changes) {
            Ok(()) => {
                self.plan.restore.extend(changes);
                let events = self.plan.item_events.entry(id).or_default();
                events.extend(reverts.into_iter().flatten());
            }
            Err(e) => {
                let archive = self.plan.archive_held.remove(&id);
                self.plan.conflicts.extend(archive);
                self.conflict(not_restored(id, &e));
            }
        }
        Ok(())
    }

    /// A task or debt the branch `created`: discarded, unless it was changed
    /// elsewhere since.
    fn created_work(&mut self, item: Item, created: &Event, evs: &[&Event]) -> Result<()> {
        if self.touched_elsewhere("item", &created.target_id, None, created.id)? {
            self.conflict(format!(
                "#{} \"{}\" was created on {} and then changed elsewhere: not discarded",
                item.id, item.title, self.branch
            ));
        } else if item.status == Status::Discarded {
            self.plan.noop_events.extend(ids(evs));
        } else {
            self.plan.item_events.insert(item.id, ids(evs));
            self.plan.discard.push(item);
        }
        Ok(())
    }

    /// The fields of `item` that go back, each with the events that reverts.
    fn fields(&mut self, item: &Item, evs: &[&Event]) -> Result<Vec<(FieldChange, Vec<i64>)>> {
        let mut fields: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
        for e in evs.iter().filter(|e| e.action == "update") {
            if let Some(f) = e.field.as_deref() {
                fields.entry(f).or_default().push(e);
            }
        }
        let mut changes: Vec<(FieldChange, Vec<i64>)> = Vec::new();
        let mut held: Vec<Held> = Vec::new();
        for (field, evs) in fields {
            if !is_workflow(field) && !goes_with_branch(item) {
                continue; // knowledge: kept
            }
            match self.field(item, field, &evs)? {
                Field::Back(change) => changes.push((change, ids(&evs))),
                Field::Held(why) => held.push(Held {
                    field,
                    why,
                    events: ids(&evs),
                }),
                Field::Same => self.plan.noop_events.extend(ids(&evs)),
            }
        }
        // The mark of the owner's wait goes back only with the wait it
        // marked (#664): the status and its reason as the branch found
        // them. One changed elsewhere since the branch took the mark off
        // (main blocked the item on a supplier after the branch's release)
        // keeps it off: put back alone, it would let the owner release a
        // wait from outside.
        let mark = changes
            .iter()
            .position(|(c, _)| c.field == "owner_wait" && c.to.as_deref() == Some("1"));
        if let Some(mark) = mark {
            let id = item.id.to_string();
            let since = changes[mark].1[0];
            let changed = held
                .iter()
                .any(|f| matches!(f.field, "status" | "blocked_reason"))
                || self.touched_elsewhere("item", &id, Some("status"), since)?
                || self.touched_elsewhere("item", &id, Some("blocked_reason"), since)?;
            if changed {
                changes.remove(mark);
                self.conflict(format!(
                    "#{id} owner_wait: the wait it marked was changed elsewhere after {}; kept \
                     off (the mark goes back only with the owner's wait)",
                    self.branch
                ));
            }
        }
        self.archive(item, &mut changes, &mut held)?;
        self.plan.conflicts.extend(held.into_iter().map(|h| h.why));
        Ok(changes)
    }

    /// The archive of `item` as its status leaves it with `changes` put back
    /// (#867). Only what is closed is archived, and one closed anew is not
    /// archived again: an item the branch took out of the archive goes back
    /// into it only with the status as the branch left it, and one the
    /// changes reopen leaves it, wherever it was archived: an archive `held`
    /// as changed elsewhere is not kept then, and is no conflict (#868),
    /// unless the item cannot be put back (`DiscardPlan::archive_held`).
    fn archive(
        &mut self,
        item: &Item,
        changes: &mut Vec<(FieldChange, Vec<i64>)>,
        held: &mut Vec<Held>,
    ) -> Result<()> {
        let id = item.id;
        let into = changes
            .iter()
            .position(|(c, _)| c.field == "archived" && c.to.as_deref() == Some("1"));
        if let Some(into) = into {
            let since = changes[into].1[0];
            if self.touched_elsewhere("item", &id.to_string(), Some("status"), since)? {
                changes.remove(into);
                self.conflict(format!(
                    "#{id} archived: its status was changed elsewhere after {}; kept out of the \
                     archive",
                    self.branch
                ));
            }
        }
        let status = changes.iter().position(|(c, _)| c.field == "status");
        let left: Status = status
            .and_then(|s| changes[s].0.to.as_deref())
            .map_or(Ok(item.status), str::parse)?;
        if left.is_closed() {
            return Ok(());
        }
        let archive = changes.iter().position(|(c, _)| c.field == "archived");
        match archive {
            // It would stand open and archived: the branch's change is undone
            // with the status, and the item stays out. A status that does not
            // change (reopened there, as it was before) leaves nothing to undo.
            Some(a) if changes[a].0.to.as_deref() == Some("1") => {
                let events = std::mem::take(&mut changes[a].1);
                match status {
                    Some(s) => changes[s].1.extend(events),
                    None => self.plan.noop_events.extend(events),
                }
                changes.remove(a);
            }
            None if item.archived => {
                let mut events = Vec::new();
                if let Some(h) = held.iter().position(|h| h.field == "archived") {
                    let archive = held.remove(h);
                    events = archive.events;
                    self.plan.archive_held.insert(id, archive.why);
                }
                changes.push((
                    FieldChange {
                        item: id,
                        field: "archived".to_owned(),
                        from: Some("1".to_owned()),
                        to: Some("0".to_owned()),
                    },
                    events,
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// `field` of `item`, which the branch changed by `evs`.
    fn field(&self, item: &Item, field: &str, evs: &[&Event]) -> Result<Field> {
        let (id, branch) = (item.id, self.branch);
        let first = evs[0];
        let last = evs[evs.len() - 1];
        let current = field_value(item, field);
        // As it was before the branch already: nothing to keep or undo,
        // whoever else changed it since (#868), as for a link.
        if first.old_value == current {
            return Ok(Field::Same);
        }
        // The history holds values masked (#176): the current one is
        // compared, and shown, as the history would hold it.
        let masked = secrets::mask_opt(current.as_deref());
        if self.touched_elsewhere("item", &first.target_id, Some(field), first.id)?
            || masked.as_deref() != last.new_value.as_deref()
        {
            return Ok(Field::Held(format!(
                "#{id} {field}: changed elsewhere after {branch} (now {}); kept",
                masked.as_deref().unwrap_or("-")
            )));
        }
        // A secret in the value before the branch (text from before #169, or
        // one the detector learned since) is in the history only masked
        // (#344): that is not the value the item had, and the original is
        // nowhere else.
        if first
            .old_value
            .as_deref()
            .is_some_and(|v| v.contains(secrets::MASK_PREFIX))
        {
            return Ok(Field::Held(format!(
                "#{id} {field}: its value before {branch} is in the history only with a secret \
                 masked, not as it was; kept (to put it back by hand: show --full-history)"
            )));
        }
        Ok(Field::Back(FieldChange {
            item: id,
            field: field.to_owned(),
            from: masked.map(std::borrow::Cow::into_owned),
            to: first.old_value.clone(),
        }))
    }

    /// Whether `item` may stand with `changes` put back. An item the write
    /// path would not leave so (#271) is a conflict the plan already shows, as
    /// applying it would find. Open under a closed parent too (#469), when the
    /// branch did not touch the parent: nothing in this discard changes it
    /// then. One it touched may be reopened by it, and applying it checks the
    /// child once that ran. So is one reopened while another replaces it
    /// (#322), by a link the branch did not touch.
    fn fits(&self, item: &Item, changes: &[FieldChange]) -> Result<()> {
        let next = put_back(item, changes)?;
        if let Some(parent) = next.parent_id
            && !self.by_item.contains_key(&parent)
        {
            under_closed_parent(self.conn, &next, changes)?;
        }
        reopened_while_replaced(self.conn, item, &next, |lid| !self.touched_link(lid))
    }

    /// The link of id `lid`, which the branch made or removed by `evs`.
    fn link(&mut self, lid: &str, evs: &[&Event]) -> Result<()> {
        let Some(EventTarget::Link { src, dst, kind }) = EventTarget::parse("link", lid) else {
            return Ok(());
        };
        let change = LinkChange {
            src,
            kind,
            dst,
            recreate: evs[0].action == "delete",
            events: ids(evs),
        };
        // As it was before the branch already: nothing to keep or undo,
        // whoever else changed it since (#803).
        if link_exists(self.conn, src, kind, dst)? == change.recreate {
            self.plan.noop_events.extend(ids(evs));
            return Ok(());
        }
        if self.touched_elsewhere("link", lid, None, evs[0].id)? {
            self.conflict(format!(
                "link #{src} {kind} #{dst}: changed elsewhere after {}; kept",
                self.branch
            ));
            return Ok(());
        }
        // Made the other way round elsewhere since (#331); one the branch
        // made itself goes with this discard, which waits for it.
        if change.recreate
            && kind != LinkKind::Blocks
            && mirrored(self.conn, src, kind, dst)?
            && !self.touched_link(&link_id(dst, kind, src))
        {
            if kind == LinkKind::Related {
                self.plan.noop_events.extend(ids(evs));
                return Ok(());
            }
            if let Err(e) = refuse_mirrored(self.conn, src, kind, dst) {
                self.conflict(change.not_restored(&e));
                return Ok(());
            }
        }
        // Over an item reopened elsewhere since (#322): applying the plan
        // finds it too, and is what tells when the branch touched the item.
        if change.recreate
            && replaced_by_link(src, kind, dst).is_some_and(|r| !self.by_item.contains_key(&r))
            && let Err(e) = refuse_open_replaced(self.conn, src, kind, dst)
        {
            self.conflict(change.not_restored(&e));
            return Ok(());
        }
        self.plan.links.push(change);
        Ok(())
    }

    /// The rules the branch created: knowledge, kept.
    fn rules(&mut self) {
        for e in self.events {
            if e.target_type == "rule"
                && e.action == "create"
                && let Ok(id) = e.target_id.parse()
            {
                let text = e.new_value.clone().unwrap_or_default();
                self.plan.kept_rules.push((id, text));
            }
        }
    }

    /// The handoffs from elsewhere this branch took over or closed: the work
    /// that carried them on is undone, so they are pending again. Only while
    /// they still stand as this branch left them; the branch's own handoffs,
    /// taken over or closed here, stay as they are: their next step was on the
    /// work the discard reverts (module docs, #149). A handoff closed here,
    /// written again by its session (#211) and closed here again has one event
    /// each time, all reverted, but is put back once (#345). All of them, with
    /// no measure of the start's budget (#345, module docs).
    fn handoffs(&mut self) -> Result<()> {
        for e in self
            .events
            .iter()
            .filter(|e| e.target_type == "session" && e.field.as_deref() == Some("taken_over"))
        {
            let Ok(id) = e.target_id.parse::<i64>() else {
                continue;
            };
            let still: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sessions
                                 WHERE id = ?1 AND branch IS NOT ?2 AND taken_over_at IS NOT NULL
                                   AND coalesce(CAST(taken_over_by AS TEXT), 'closed') IS ?3)",
                params![id, self.branch, e.new_value],
                |r| r.get(0),
            )?;
            if still {
                if !self.plan.handoffs.contains(&id) {
                    self.plan.handoffs.push(id);
                }
                self.plan.handoff_events.push(e.id);
            }
        }
        Ok(())
    }
}

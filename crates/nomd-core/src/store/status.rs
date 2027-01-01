//! An item's status: what each change refuses and what goes with it, what
//! keeps an item waiting, and closing work with what was done.

use std::collections::BTreeSet;

use rusqlite::{Connection, ToSql};

use super::claims::{refuse_ended_holder, refuse_held_elsewhere};
use super::items::{clean_opt, get_item};
use super::links::{links_between, refuse_reopening_replaced, replacing_links};
use super::review::{ReturnPriority, priority_after, return_without_reason, review_kinds};
use super::{NOW, Store, Writer, flag};
use crate::model::{Choice, Item, Kind, LinkKind, PriorityBy, ReturnedPriority, Status};
use crate::search::search_body;
use crate::{Error, Result, db, secrets, text};

/// What closing a piece of work leaves to remember (#236), for
/// [`Store::finish_item`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// The notes recorded from the work: findings, measurements, how
    /// something was seen to behave, the cause of a defect.
    Notes(Vec<i64>),
    /// Why nothing in it is worth keeping once it is closed.
    Nothing(String),
}

const KEPT_NEEDED: &str = "done on a task, bug or debt also says what it leaves to remember: \
before closing, look at what this work found that is worth keeping once it is closed (a \
measurement, how something was seen to behave, the cause of a defect, a reference, a \
limit met). Record each as a note (create_item with kind note; a note already on the \
subject is complemented instead, with update_item, or nomd update --append in the CLI) and \
pass their ids in notes (--note in the CLI); or, if there is nothing, say why in no_notes \
(--no-notes)";

const DONE_NEEDS_SUMMARY: &str = "done on a task, bug or debt needs a summary: what was done, \
fixed or implemented, with commits and files";

impl Store {
    /// Changes the status. `blocked` requires a reason, of one line (#363),
    /// and so does `awaiting_owner`, whose reason is the question for the
    /// owner ([`Store::ask_owner`] gives the alternatives too). Returning work
    /// from review to in_progress or open requires one too: what the review
    /// found missing (#553); [`Store::return_review`] takes with it the
    /// priority of what is left (#659). `discarded` may take one, why (#711),
    /// also later, on an item already discarded; any other change refuses it.
    /// Closing releases a claim; reopening unarchives. A task, bug or debt
    /// moved to in_progress is claimed for the actor if no one holds it, and
    /// one closed as done goes through [`Store::finish_item`], with what was
    /// done (#225); one submitted for review, through
    /// [`Store::submit_review`].
    ///
    /// Work returned from review with in_progress goes back in progress to the
    /// main conversation that submitted it while that one is open and the work
    /// waits on no other item, and to open otherwise: when a subagent
    /// submitted it (#625), when that conversation is over, or when it waits
    /// on another item (a task, bug or debt, neither done nor discarded, that
    /// blocks it or is under it: [`Store::waiting_reason`]), the main
    /// conversation's work included. Returned with open, it is open whoever
    /// submitted it: the main conversation's work too, with its session open
    /// and nothing to wait on. Open, it is in the to-do list, which `todo` and
    /// `start` without an id read within the worktree's focus (one with a
    /// focus leaves out an item with none of its topics:
    /// [`Store::focus_leaving_out`]), or out of it while it waits: while any
    /// task, bug or debt, neither done nor discarded, blocks it or is under it
    /// ([`Store::waiting_reason`]). The list reads the links, parents, kinds
    /// and statuses as they are now, all at once: an item that both blocks it
    /// and is under it still holds it with one of the two relations left, but
    /// only while it is a task, bug or debt, neither done nor discarded; done,
    /// discarded, or made a decision or note, it no longer holds it, both
    /// relations intact.
    pub fn set_status(&mut self, id: i64, status: Status, reason: Option<&str>) -> Result<()> {
        self.set_status_with(id, status, reason, false)
    }

    /// [`Store::set_status`] for a change [`Store::return_check`] found is
    /// no return from review (#691): refused, nothing changed, when the
    /// write finds the item in review, submitted after the check. Taken as
    /// a return, it would go back without the judge's pick for the
    /// priority of what is left and without a word on why; checked again,
    /// it goes to the judge.
    pub fn set_status_not_returning(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
    ) -> Result<()> {
        self.set_status_with(id, status, reason, true)
    }

    /// [`Store::set_status`], or [`Store::set_status_not_returning`] with
    /// `not_returning`.
    fn set_status_with(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
        not_returning: bool,
    ) -> Result<()> {
        let cur = get_item(&self.conn, id)?;
        if status == Status::Done && cur.kind.is_work() {
            return Err(Error::invalid(DONE_NEEDS_SUMMARY));
        }
        if status == Status::AwaitingOwner {
            // The alternatives go with the question: refused without them.
            return self.ask_owner(id, reason.unwrap_or_default(), &[]);
        }
        if status == Status::Review && cur.status != Status::Review {
            return Err(Error::invalid(
                "review on a task, bug or debt needs a summary, as done does: what was done, \
                 fixed or implemented, with commits and files, and the notes it leaves (or why \
                 none)",
            ));
        }
        self.change_status(
            id,
            status,
            StatusChange {
                reason,
                not_returning,
                ..StatusChange::default()
            },
        )
        .map(drop)
    }

    /// Changes the status with what goes with it, in one write: see
    /// [`StatusChange`]. Returns the status the item is left in, which is
    /// not the one asked for work returned from review to a subagent or a
    /// conversation that is over (see [`Store::set_status`]), and what it
    /// did to the priority, as the write found and left it (who decided it
    /// only for a return).
    pub(super) fn change_status(
        &mut self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<(Status, ReturnedPriority)> {
        self.write(|w| w.change_status(id, status, ch))
    }

    /// Closes an item as done with what was done (#215): `summary` (what
    /// was implemented or fixed, commits, files) becomes its resolution
    /// (#225), so the item says how it ended. Required on a task, bug or
    /// debt (the database refuses one without it), which must be in
    /// progress (#229: started first). A decision or note is refused, with
    /// or without one: it is never done (#228).
    ///
    /// Work also says what it leaves to remember (#236): `kept`, the notes
    /// recorded from it (linked to it as `related`), or why there is
    /// nothing. The item closes, and a finding written only in it no
    /// longer reaches later work. Both go into the resolution.
    ///
    /// Work of a kind whose review is required ([`Store::review_kinds`]) is
    /// not done from in progress: it is submitted ([`Store::submit_review`]).
    /// Work in review is approved here (#553): by another conversation than
    /// the one that submitted it, or by a person (no session). `summary` is
    /// then what the review checked, added to the resolution with who
    /// reviewed; `kept` is optional, the notes the review itself recorded.
    /// Without a session, who reviewed is the owner and where from (#593): an
    /// agent's `nomd` run without its session's variable passes for them, so
    /// the item says it came from a terminal
    /// ([`Event::AT_TERMINAL`](crate::model::Event::AT_TERMINAL)) and not from
    /// the web page.
    pub fn finish_item(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        self.finish(id, summary, kept, false)
    }

    /// [`Store::finish_item`]; `unreviewed`, for an import closing what a
    /// file checks as done, skips the review its kind may require.
    ///
    /// The way it goes (approved, done, or refused for the review it
    /// needs) is chosen from the item as it is under the write lock, in
    /// one transaction with the write (review of 63415ea): read before
    /// the lock, another connection could submit the item for review in
    /// between, and done closed it over the submission, without the
    /// approval.
    pub(crate) fn finish(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
        unreviewed: bool,
    ) -> Result<()> {
        self.atomically(|s| s.finish_locked(id, summary, kept, unreviewed))
    }

    /// [`Store::finish`], inside [`Store::atomically`].
    fn finish_locked(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
        unreviewed: bool,
    ) -> Result<()> {
        let summary = clean_opt(summary);
        let cur = get_item(&self.conn, id)?;
        secrets::refuse_opt("the summary", summary)?;
        if !cur.kind.is_work() {
            // Refused there: a decision or note is never done.
            return self
                .change_status(id, Status::Done, StatusChange::default())
                .map(drop);
        }
        let Some(summary) = summary else {
            return Err(Error::invalid(if cur.status == Status::Review {
                "approving work in review needs a summary: what the review checked"
            } else {
                DONE_NEEDS_SUMMARY
            }));
        };
        if cur.status == Status::Review {
            return self.approve(id, summary, kept);
        }
        // Step by step (#229): work is done from in_progress, which says
        // who did it and since when. The database refuses it too.
        if !matches!(cur.status, Status::InProgress | Status::Done) {
            return Err(Error::invalid(format!(
                "item {id} is {}: a task, bug or debt is done only from in_progress. \
                 Start it first (start {id}), then close it",
                cur.status
            )));
        }
        if cur.status == Status::InProgress
            && !unreviewed
            && review_kinds(&self.conn)?.contains(&cur.kind)
        {
            return Err(Error::invalid(format!(
                "review is required for a {kind} in this project (nomd review): #{id} goes \
                 to review with this summary and its notes (set_status review; nomd status \
                 {id} review in the CLI), and another conversation approves it (start with \
                 review), or the owner",
                kind = cur.kind
            )));
        }
        // The status and the links to the notes in one write: a refusal of
        // either leaves the item as it was.
        self.write(|w| {
            let (resolution, notes) = kept_resolution(w.conn, id, summary, kept)?;
            w.change_status(
                id,
                Status::Done,
                StatusChange {
                    resolution: Some(&resolution),
                    unreviewed,
                    ..StatusChange::default()
                },
            )?;
            w.link_notes(id, &notes)
        })
    }

    /// What keeps item `id` out of the to-do list, and from starting: any
    /// task, bug or debt, neither done nor discarded (open, in progress,
    /// in review, blocked or waiting on the owner), that blocks it or is
    /// under it, said as `start` refuses it (`it waits on #3; open work
    /// under it: #8`). `None` when nothing does.
    pub fn waiting_reason(&self, id: i64) -> Result<Option<String>> {
        waiting_reason(&self.conn, id)
    }

    /// What discarding item `id` let go of (#920): each item it blocked that
    /// is still to start, with the blockers of `id`, neither done nor
    /// discarded, that it waited on only through `id`. A discarded blocker
    /// holds nothing, so the order they had is gone unless each of these
    /// blocks it. Those on the other side of an item discarded before count
    /// too: of two neighbours discarded, the second says it (#931). Only the
    /// links that order needs: one that others among them bring is left out.
    pub fn freed_by_discard(&self, id: i64) -> Result<Vec<(i64, Vec<i64>)>> {
        // Not work, it blocked nothing (#323).
        if !self.get_item(id)?.kind.is_work() {
            return Ok(Vec::new());
        }
        let blockers = past_discarded(
            &self.conn,
            id,
            ("dst_id", "src_id"),
            "NOT IN ('done','discarded')",
        )?;
        if blockers.is_empty() {
            return Ok(Vec::new());
        }
        let blocked = past_discarded(
            &self.conn,
            id,
            ("src_id", "dst_id"),
            "IN ('open','blocked','awaiting_owner')",
        )?;
        let below = |ids: Vec<i64>| -> Result<Vec<(i64, BTreeSet<i64>)>> {
            ids.into_iter()
                .map(|i| Ok((i, all_it_waits_on(&self.conn, i)?)))
                .collect()
        };
        let (blockers, blocked) = (below(blockers)?, below(blocked)?);
        let last = |b: &i64| !blockers.iter().any(|(_, below)| below.contains(b));
        let mut freed = Vec::new();
        for (i, below) in &blocked {
            // It waits on another of them, which brings the order to it.
            if blocked.iter().any(|(other, _)| below.contains(other)) {
                continue;
            }
            let lost: Vec<i64> = blockers
                .iter()
                .map(|(b, _)| *b)
                .filter(|b| last(b) && !below.contains(b))
                .collect();
            if !lost.is_empty() {
                freed.push((*i, lost));
            }
        }
        Ok(freed)
    }
}

/// The work with a status in `status` that `blocks` links join to item `id`,
/// through other discarded work or not, each link followed from its column
/// `from` to its column `to`. `CROSS JOIN` keeps SQLite to that order: with
/// the statistics of a database that was small it read every link at every
/// step, for minutes (#933).
fn past_discarded(
    conn: &Connection,
    id: i64,
    (from, to): (&str, &str),
    status: &str,
) -> Result<Vec<i64>> {
    let next = format!(
        "SELECT i.id FROM gone g
           CROSS JOIN links l ON l.{from} = g.id AND l.kind = 'blocks'
           CROSS JOIN items i ON i.id = l.{to} AND i.kind IN ('task','bug','debt')"
    );
    db::rows(
        conn,
        &format!(
            "WITH RECURSIVE gone(id) AS (
                 SELECT ?1 UNION {next} WHERE i.status = 'discarded')
             SELECT DISTINCT * FROM ({next} WHERE i.status {status}) ORDER BY id"
        ),
        [id],
        |r| r.get(0),
    )
}

/// Every item that has to end before item `id` starts: what it waits on
/// ([`waits_on`]), what that waits on, and so on.
fn all_it_waits_on(conn: &Connection, id: i64) -> Result<BTreeSet<i64>> {
    let mut all = BTreeSet::new();
    let mut next = vec![id];
    while let Some(i) = next.pop() {
        let (blockers, children) = waits_on(conn, i)?;
        next.extend(
            blockers
                .into_iter()
                .chain(children)
                .filter(|w| all.insert(*w)),
        );
    }
    Ok(all)
}

/// What item `id` waits on: the tasks, bugs and debts, neither done nor
/// discarded, that block it and the ones under it (#230, #323: a decision
/// or note holds, it does not pend, so it neither blocks nor keeps open
/// what it is under).
pub(super) fn waits_on(conn: &Connection, id: i64) -> Result<(Vec<i64>, Vec<i64>)> {
    let ids = |sql: &str| -> Result<Vec<i64>> {
        let mut stmt = conn.prepare_cached(sql)?;
        Ok(stmt
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    };
    Ok((
        ids("SELECT b.id FROM links l JOIN items b ON b.id = l.src_id
              WHERE l.dst_id = ?1 AND l.kind = 'blocks'
                AND b.kind IN ('task','bug','debt')
                AND b.status NOT IN ('done','discarded')
              ORDER BY b.id")?,
        ids("SELECT id FROM items
              WHERE parent_id = ?1 AND kind IN ('task','bug','debt')
                AND status NOT IN ('done','discarded')
              ORDER BY id")?,
    ))
}

/// What keeps item `id` from starting, said as `start` refuses it (`it
/// waits on #3; open work under it: #8`), or `None` when nothing does.
pub(crate) fn waiting_reason(conn: &Connection, id: i64) -> Result<Option<String>> {
    let (blockers, children) = waits_on(conn, id)?;
    if blockers.is_empty() && children.is_empty() {
        return Ok(None);
    }
    let mut parts = Vec::new();
    if !blockers.is_empty() {
        parts.push(format!("it waits on {}", text::ids("#", &blockers)));
    }
    if !children.is_empty() {
        parts.push(format!("open work under it: {}", text::ids("#", &children)));
    }
    Ok(Some(parts.join("; ")))
}

/// Refuses to start work that waits on another item (audit of
/// 10/12/2026): the same test as the to-do list.
pub(super) fn refuse_waiting(conn: &Connection, id: i64) -> Result<()> {
    match waiting_reason(conn, id)? {
        None => Ok(()),
        Some(why) => Err(Error::invalid(format!(
            "item {id} cannot start: {why}. Those come first"
        ))),
    }
}

/// A reason (of a wait, a discard or a return from review) is refused with
/// a line break inside (#363), as a title is: a wait's is shown after the
/// title, on the item's line, and the others are one line in the history.
pub(super) fn check_reason(reason: &str) -> Result<()> {
    if reason.contains(crate::render::is_line_break) {
        return Err(Error::invalid(
            "the reason has a line break: the reason of a wait is one line, shown after the \
             title on its item's line in the lists",
        ));
    }
    Ok(())
}

impl Writer<'_> {
    /// Links the notes a piece of work recorded to it, as related, in the
    /// write that closes it or submits it for review: a refusal leaves the
    /// status as it was too.
    pub(super) fn link_notes(&self, id: i64, notes: &[i64]) -> Result<()> {
        for n in notes {
            if !links_between(self.conn, id, *n)? {
                self.link(id, LinkKind::Related, *n)?;
            }
        }
        Ok(())
    }

    /// Refuses to move `cur` to `status` when what it is, or the status it
    /// is in, does not allow it.
    fn check_move(&self, cur: &Item, status: Status) -> Result<()> {
        let id = cur.id;
        // Knowledge holds or not (audit of 10/12/2026): never worked on.
        if !cur.kind.is_work() && !matches!(status, Status::Open | Status::Discarded) {
            return Err(Error::invalid(format!(
                "item {id} is a {}: a decision or note is open while it holds and \
                 discarded when it no longer does (it is never {status})",
                cur.kind
            )));
        }
        if cur.status.is_closed() && !status.is_closed() {
            refuse_reopening_replaced(id, &replacing_links(self.conn, id)?)?;
        }
        // Out of review: approved, returned, put to the owner or
        // discarded (#553).
        if cur.status == Status::Review
            && !matches!(
                status,
                Status::Done
                    | Status::InProgress
                    | Status::Open
                    | Status::AwaitingOwner
                    | Status::Discarded
            )
        {
            return Err(Error::invalid(format!(
                "#{id} is in review: approve it (done, with what was checked), return it \
                 (in_progress or open, with what is missing in reason), put a question to \
                 the owner (awaiting_owner) or discard it"
            )));
        }
        Ok(())
    }

    /// [`Store::change_status`] in the write's transaction: the item is
    /// read under its lock, as the write finds it. Of several refusals, the
    /// first in the order here is the one told.
    pub(super) fn change_status(
        &self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<(Status, ReturnedPriority)> {
        let reason = clean_opt(ch.reason);
        secrets::refuse_opt("the reason", reason)?;
        let cur = get_item(self.conn, id)?;
        // Out of review, back to the work: the reason is what the
        // review found missing (#553), kept apart from a wait's.
        let returning =
            cur.status == Status::Review && matches!(status, Status::InProgress | Status::Open);
        self.check_return(&cur, &ch, returning)?;
        let wait = wait_of(id, status, reason, returning)?;
        let choices = if status == Status::AwaitingOwner {
            ch.choices
        } else {
            None
        };
        if cur.status == status
            && cur.blocked_reason.as_deref() == wait
            && Choice::stored(&cur.choices) == choices
            && ch.body.is_none()
            && (status != Status::Discarded
                || reason.is_none()
                || cur.review_note.as_deref() == reason)
        {
            return Err(Error::invalid(format!("item {id} is already {status}")));
        }
        self.check_move(&cur, status)?;
        // From here on, the status the item is left in.
        let (status, claim) = if returning {
            self.lands(id, status, ch.claim)?
        } else {
            (status, ch.claim)
        };
        if status == Status::InProgress && cur.status != Status::InProgress {
            refuse_waiting(self.conn, id)?;
        }
        if !ch.over_claim {
            refuse_held_elsewhere(self.actor, &cur)?;
        }
        let (claimed_by, claimed_at) = self.claim_after(&cur, status, claim)?;
        let (priority, by) = priority_after(&cur, ch.priority);
        let body = ch.body.as_deref().or(cur.body.as_deref());
        let resolution = ch.resolution.or(cur.resolution.as_deref());
        let next = Next {
            status,
            wait,
            choices,
            claimed_by,
            claimed_at,
            closed_at: closed_at_after(cur.status, status),
            archived: cur.archived && status.is_closed(),
            resolution,
            review_note: review_note_after(&cur, status, reason, returning),
            body,
            priority,
            by: returning.then_some(by),
            // The mark of the owner's wait (#664) goes with the wait the
            // answer leaves, and off with any other change.
            owner_wait: ch.owner_wait && status == Status::Blocked,
            // The resolution is searched with the body (#288).
            indexed: (ch.body.is_some() || ch.resolution.is_some())
                .then(|| search_body(body, resolution)),
        };
        // Done without the review its kind requires: an import closing
        // what a file checks as done is not work done now.
        if ch.unreviewed {
            db::set_meta(self.conn, "unreviewed", Some("1"))?;
        }
        self.write_status(id, &next)?;
        if ch.unreviewed {
            db::set_meta(self.conn, "unreviewed", None)?;
        }
        self.record_status(&cur, &next)?;
        Ok((
            next.status,
            ReturnedPriority {
                before: cur.priority,
                after: next.priority,
                by: next.by,
            },
        ))
    }

    /// Who holds `cur` once it is left in `status`, its claim going to
    /// `claim`, and what `claimed_at` becomes, in SQL. Refused for a holder
    /// whose session is over.
    fn claim_after(
        &self,
        cur: &Item,
        status: Status,
        claim: ClaimTo,
    ) -> Result<(Option<String>, &'static str)> {
        let holder = match claim {
            ClaimTo::To(holder) => Some(holder),
            ClaimTo::Release => None,
            // A claim is held on started work only: in progress, waiting,
            // in review (the reviewer's) or waiting on the owner.
            ClaimTo::Default if !cur.kind.is_work() || !status.holds_claim() => None,
            // Work in progress has someone working on it (#225): whoever
            // moves it there, when no one holds it.
            ClaimTo::Default if status == Status::InProgress && cur.claimed_by.is_none() => {
                Some(self.actor.holder())
            }
            ClaimTo::Default => cur.claimed_by.clone(),
        };
        let claimed_at = match &holder {
            None => "NULL",
            Some(_) if holder == cur.claimed_by => "claimed_at",
            Some(holder) => {
                refuse_ended_holder(self.conn, cur.id, holder)?;
                NOW
            }
        };
        Ok((holder, claimed_at))
    }

    /// Writes what item `id` becomes.
    fn write_status(&self, id: i64, next: &Next<'_>) -> Result<()> {
        // Named in the SET, a column is indexed again for the search, even
        // with the text it had (the trigger `items_fts_au`): only with a
        // new one.
        let indexed = if next.indexed.is_some() {
            ", search_body = ?12"
        } else {
            ""
        };
        let sql = format!(
            "UPDATE items SET status = ?1, blocked_reason = ?2, closed_at = {}, \
             updated_at = {NOW}, claimed_by = ?3, claimed_at = {}, archived = ?4, \
             resolution = ?5, review_note = ?6, choices = ?7, body = ?8, \
             priority = ?9, owner_wait = ?10{indexed} WHERE id = ?11",
            next.closed_at, next.claimed_at
        );
        let mut values: Vec<&dyn ToSql> = vec![
            &next.status,
            &next.wait,
            &next.claimed_by,
            &next.archived,
            &next.resolution,
            &next.review_note,
            &next.choices,
            &next.body,
            &next.priority,
            &next.owner_wait,
            &id,
        ];
        if let Some(text) = &next.indexed {
            values.push(text);
        }
        self.conn.execute(&sql, &values[..])?;
        Ok(())
    }

    /// Records what changed from `cur` to `next`, an event for each value,
    /// the status first.
    fn record_status(&self, cur: &Item, next: &Next<'_>) -> Result<()> {
        let field = |name: &str, old: Option<&str>, new: Option<&str>| -> Result<()> {
            if old != new {
                self.changed("item", cur.id, name, old, new)?;
            }
            Ok(())
        };
        field(
            "status",
            Some(cur.status.as_str()),
            Some(next.status.as_str()),
        )?;
        // Right after the event of the status, which it is kept with (a
        // return always changes the status).
        if let Some(by) = &next.by {
            self.record_return(cur.priority, next.priority, by)?;
        }
        field(
            "priority",
            Some(&cur.priority.to_string()),
            Some(&next.priority.to_string()),
        )?;
        field("blocked_reason", cur.blocked_reason.as_deref(), next.wait)?;
        field(
            "choices",
            Choice::stored(&cur.choices).as_deref(),
            next.choices.as_deref(),
        )?;
        field(
            "owner_wait",
            Some(flag(cur.owner_wait)),
            Some(flag(next.owner_wait)),
        )?;
        field(
            "claimed_by",
            cur.claimed_by.as_deref(),
            next.claimed_by.as_deref(),
        )?;
        field(
            "archived",
            Some(flag(cur.archived)),
            Some(flag(next.archived)),
        )?;
        field("resolution", cur.resolution.as_deref(), next.resolution)?;
        field("review_note", cur.review_note.as_deref(), next.review_note)?;
        field("body", cur.body.as_deref(), next.body)
    }
}

/// What an item becomes with a change of status, once nothing refuses it.
struct Next<'a> {
    status: Status,
    /// `blocked_reason`.
    wait: Option<&'a str>,
    choices: Option<String>,
    claimed_by: Option<String>,
    /// In SQL, as `closed_at` is.
    claimed_at: &'static str,
    closed_at: &'static str,
    archived: bool,
    resolution: Option<&'a str>,
    review_note: Option<&'a str>,
    body: Option<&'a str>,
    priority: u8,
    /// Who decided the priority; `None` for a change that is not a return
    /// from review.
    by: Option<PriorityBy>,
    owner_wait: bool,
    /// `search_body`, when the body or the resolution is a new one.
    indexed: Option<Option<String>>,
}

/// The item's `review_note` once it is left in `status`. What the review
/// found missing stays until the work is submitted again, or closed. Why an
/// item was discarded (#711) stays, in the same field, until it is something
/// else; discarded again with no reason keeps it.
fn review_note_after<'a>(
    cur: &'a Item,
    status: Status,
    reason: Option<&'a str>,
    returning: bool,
) -> Option<&'a str> {
    if returning || (status == Status::Discarded && reason.is_some()) {
        reason
    } else if status != cur.status
        && (cur.status == Status::Discarded
            || matches!(status, Status::Review | Status::Done | Status::Discarded))
    {
        None
    } else {
        cur.review_note.as_deref()
    }
}

/// What goes in `blocked_reason` with `status`: what the item waits on, or
/// the question for the owner. Refuses a reason that is missing, out of
/// place or of more than one line.
fn wait_of(id: i64, status: Status, reason: Option<&str>, returning: bool) -> Result<Option<&str>> {
    let wait = match (status.has_reason(), reason) {
        (true, Some(r)) => Some(r),
        (true, None) if status == Status::Blocked => {
            return Err(Error::invalid(
                "status blocked requires a reason (what it is waiting on); \
                 blocking by another item is a `blocks` link",
            ));
        }
        (true, None) => {
            return Err(Error::invalid(
                "status awaiting_owner requires a reason: the question for the owner, \
                 in one line (the alternatives go in choices)",
            ));
        }
        (false, None) => None,
        (false, Some(_)) if returning || status == Status::Discarded => None,
        (false, Some(_)) => {
            return Err(Error::invalid(
                "a reason is only accepted with status blocked, awaiting_owner or \
                 discarded, or to return work from review to in_progress or open",
            ));
        }
    };
    // A reason out of place is told as such, line break or not.
    if let Some(r) = reason {
        check_reason(r)?;
    }
    if returning && reason.is_none() {
        return Err(return_without_reason(id));
    }
    Ok(wait)
}

/// What goes with a change of status, written with it
/// ([`Writer::change_status`]).
#[derive(Debug, Default)]
pub(super) struct StatusChange<'a> {
    /// The reason: of a wait (`blocked`), the question for the owner
    /// (`awaiting_owner`), why it is discarded (`discarded`, #711), or what
    /// a review found missing (returning work from `review`).
    pub(super) reason: Option<&'a str>,
    /// The new resolution; the item's stays without one.
    pub(super) resolution: Option<&'a str>,
    /// `items.choices` with `awaiting_owner` ([`Choice::stored`]).
    pub(super) choices: Option<String>,
    /// The new body; the item's stays without one.
    pub(super) body: Option<String>,
    /// What a return from review leaves to the priority (#659, #691):
    /// only returning work; without it, a return keeps the item's, no one
    /// having decided ([`ReturnPriority::Kept`] with no reason).
    pub(super) priority: Option<ReturnPriority>,
    /// The submission a return was checked on ([`Store::return_checked`],
    /// #691): refused for an item submitted again since.
    pub(super) submission: Option<i64>,
    /// Checked as no return from review ([`Store::set_status_not_returning`],
    /// #691): refused for an item that is in review now.
    pub(super) not_returning: bool,
    pub(super) claim: ClaimTo,
    /// The owner's answer: the claim of another session does not stop it.
    pub(super) over_claim: bool,
    /// Left blocked by the owner's choice to wait (#664,
    /// [`Item::owner_wait`](crate::model::Item::owner_wait)): only the answer
    /// that picked an alternative deferring the item. Any other change takes
    /// the mark off.
    pub(super) owner_wait: bool,
    /// Done without the review the kind requires (an import).
    pub(super) unreviewed: bool,
}

/// What `closed_at` becomes with the status, in SQL: kept while the item
/// stays closed, now as it closes, nothing while it is not closed.
pub(crate) fn closed_at_after(old: Status, new: Status) -> &'static str {
    match (old.is_closed(), new.is_closed()) {
        (true, true) => "closed_at",
        (false, true) => NOW,
        (_, false) => "NULL",
    }
}

/// Where the claim goes with a change of status.
#[derive(Debug, Default, Clone)]
pub(super) enum ClaimTo {
    /// Kept while the status holds one; whoever moves work to in progress
    /// takes it when no one holds it.
    #[default]
    Default,
    /// Let go.
    Release,
    /// To this holder.
    To(String),
}

/// The resolution of finished work (#236): the summary and the notes it
/// leaves (`Notes: #..`), or why none (`No notes: ..`); and the notes.
pub(super) fn kept_resolution(
    conn: &Connection,
    id: i64,
    summary: &str,
    kept: Option<&Kept>,
) -> Result<(String, Vec<i64>)> {
    match kept {
        None => Err(Error::invalid(KEPT_NEEDED)),
        Some(Kept::Nothing(why)) => {
            let Some(why) = clean_opt(Some(why)) else {
                return Err(Error::invalid(KEPT_NEEDED));
            };
            secrets::refuse("no_notes", why)?;
            Ok((format!("{summary}\n\nNo notes: {why}"), Vec::new()))
        }
        Some(Kept::Notes(ids)) => {
            let ids = checked_notes(conn, id, ids)?;
            if ids.is_empty() {
                return Err(Error::invalid(KEPT_NEEDED));
            }
            Ok((format!("{summary}\n\nNotes: {}", text::ids("#", &ids)), ids))
        }
    }
}

/// `ids`, sorted and without repeats, refused unless each is a note other
/// than item `id`.
pub(super) fn checked_notes(conn: &Connection, id: i64, ids: &[i64]) -> Result<Vec<i64>> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    for n in &ids {
        let note = get_item(conn, *n)?;
        if note.kind != Kind::Note || *n == id {
            return Err(Error::invalid(format!(
                "#{n} is a {}, not a note: notes lists the notes recorded from this work \
                 (create_item with kind note)",
                note.kind
            )));
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NewItem;
    use crate::store::Actor;

    /// #933: what a discard says costs goes with the links it follows, also
    /// when SQLite's statistics are those of a database that was small.
    /// Counted in its steps, not in time, so a loaded machine changes nothing.
    #[test]
    fn a_chain_of_discarded_items_is_followed_by_its_links() {
        const CHAIN: usize = 300;
        let mut s = Store::open_in_memory(Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: Some("/repo".into()),
        })
        .unwrap();
        let mut ids: Vec<i64> = Vec::new();
        for n in 0..CHAIN {
            let id = s
                .create_item(NewItem::new(Kind::Task, format!("Step {n}")))
                .unwrap();
            if let Some(&before) = ids.last() {
                s.link(before, LinkKind::Blocks, id).unwrap();
            }
            ids.push(id);
            if n == 4 {
                s.conn.execute_batch("ANALYZE").unwrap();
            }
        }
        let (first, last) = (ids[0], ids[CHAIN - 1]);
        for &id in &ids[1..CHAIN - 1] {
            s.set_status(id, Status::Discarded, None).unwrap();
        }
        // Interrupted, it is an error.
        s.conn.progress_handler(200_000, Some(|| true)).unwrap();
        let freed = s.freed_by_discard(ids[CHAIN / 2]);
        assert_eq!(freed.unwrap(), [(last, vec![first])]);
    }
}

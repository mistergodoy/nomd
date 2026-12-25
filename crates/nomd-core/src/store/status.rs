//! An item's status: what each change refuses and what goes with it, what
//! keeps an item waiting, and closing work with what was done.

use rusqlite::{Connection, params};

use super::claims::{held_elsewhere, refuse_ended_holder};
use super::items::{check_priority, clean_opt, get_item};
use super::links::{links_between, replacing_links, stays_replaced};
use super::review::{
    CHANGED_WHILE_READ, ReturnPriority, kept_why, return_without_reason, returned_to, review_kinds,
    submission, submitter,
};
use super::{NOW, Store, Writer, flag};
use crate::model::{Choice, Kind, LinkKind, PriorityBy, ReturnedPriority, Status};
use crate::search::search_body;
use crate::{Error, Result, secrets};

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

impl Store {
    /// Changes the status. `blocked` requires a reason, of one line (#363),
    /// and so does `awaiting_owner`, whose reason is the question for the
    /// owner ([`Store::ask_owner`] gives the alternatives too). Returning
    /// work from review to in_progress or open requires one too: what the
    /// review found missing (#553); [`Store::return_review`] takes with it
    /// the priority of what is left (#659). `discarded` may take one, why
    /// (#711), also later, on an item already discarded; any other change
    /// refuses it.
    /// Closing releases a claim; reopening unarchives.
    /// A task, bug or debt moved to in_progress is claimed for the actor
    /// if no one holds it, and one closed as done goes through
    /// [`Store::finish_item`], with what was done (#225); one submitted for
    /// review, through [`Store::submit_review`].
    ///
    /// Work returned from review with in_progress goes back in progress to
    /// the main conversation that submitted it while that one is open and
    /// the work waits on no other item, and to open otherwise: when a
    /// subagent submitted it (#625), when that conversation is over, or
    /// when it waits on another item (a task, bug or debt, neither done
    /// nor discarded, that blocks it or is under it:
    /// [`Store::waiting_reason`]), the main conversation's work included.
    /// Returned with open, it is open whoever submitted it: the main
    /// conversation's work too, with its session open and nothing to wait
    /// on. Open, it is in the to-do list, which `todo` and `start` without
    /// an id read within the worktree's focus (one with a focus leaves out
    /// an item with none of its topics: [`Store::focus_leaving_out`]), or
    /// out of it while it waits:
    /// while any task, bug or debt, neither done nor discarded, blocks it
    /// or is under it ([`Store::waiting_reason`]). The list reads the
    /// links, parents, kinds and statuses as they are now, all at once: an
    /// item that both blocks it and is under it still holds it with one of
    /// the two relations left, but only while it is a task, bug or debt,
    /// neither done nor discarded; done, discarded, or made a decision or
    /// note, it no longer holds it, both relations intact.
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
            return Err(Error::invalid(
                "done on a task, bug or debt needs a summary: what was done, fixed or \
                 implemented, with commits and files",
            ));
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
        self.apply_status(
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
    /// conversation that is over (see [`Store::set_status`]).
    pub(crate) fn apply_status(
        &mut self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<Status> {
        self.change_status(id, status, ch).map(|(s, _)| s)
    }

    /// [`Store::apply_status`], with what it did to the priority too, as
    /// the write found and left it (who decided it only for a return).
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
    /// Work of a kind whose review is required ([`Store::review_kinds`])
    /// is not done from in progress: it is submitted
    /// ([`Store::submit_review`]). Work in review is approved here (#553):
    /// by another conversation than the one that submitted it, or by a
    /// person (no session). `summary` is then what the review checked,
    /// added to the resolution with who reviewed; `kept` is optional, the
    /// notes the review itself recorded. Without a session, who reviewed
    /// is the owner and where from (#593): an agent's `nomd` run without
    /// its session's variable passes for them, so the item says it came
    /// from a terminal ([`Event::AT_TERMINAL`](crate::model::Event::AT_TERMINAL)) and not from the web page.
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
        let Some(summary) = summary else {
            if cur.kind.is_work() {
                return Err(Error::invalid(if cur.status == Status::Review {
                    "approving work in review needs a summary: what the review checked"
                } else {
                    "done on a task, bug or debt needs a summary: what was done, fixed or \
                     implemented, with commits and files"
                }));
            }
            return self
                .apply_status(id, Status::Done, StatusChange::default())
                .map(drop);
        };
        secrets::refuse("the summary", summary)?;
        if !cur.kind.is_work() {
            // Refused there: a decision or note is never done.
            return self
                .apply_status(
                    id,
                    Status::Done,
                    StatusChange {
                        resolution: Some(summary),
                        ..StatusChange::default()
                    },
                )
                .map(drop);
        }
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
    let list = |v: &[i64]| {
        v.iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if !blockers.is_empty() {
        parts.push(format!("it waits on {}", list(&blockers)));
    }
    if !children.is_empty() {
        parts.push(format!("open work under it: {}", list(&children)));
    }
    Ok(Some(parts.join("; ")))
}

/// Refuses to start work that waits on another item (audit of
/// 10/12/2026): the same test as the to-do list.
pub(super) fn waiting_error(conn: &Connection, id: i64) -> Result<()> {
    match waiting_reason(conn, id)? {
        None => Ok(()),
        Some(why) => Err(Error::invalid(format!(
            "item {id} cannot start: {why}. Those come first"
        ))),
    }
}

/// The reason of a wait is refused with a line break inside (#363), as a
/// title is: it is shown after the title, on the item's line.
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

    /// [`Store::change_status`] in the write's transaction: the item is
    /// read under its lock, as the write finds it.
    pub(crate) fn change_status(
        &self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<(Status, ReturnedPriority)> {
        let w = self;
        let reason = clean_opt(ch.reason);
        secrets::refuse_opt("the reason", reason)?;
        let cur = get_item(w.conn, id)?;
        // Out of review, back to the work: the reason is what the
        // review found missing (#553), kept apart from a wait's.
        let returning =
            cur.status == Status::Review && matches!(status, Status::InProgress | Status::Open);
        // The priority of what is left goes with a return (#659), read
        // here, under the write lock: the item may have left review.
        match &ch.priority {
            Some(ReturnPriority::Given(_)) if !returning => {
                return Err(Error::invalid(format!(
                    "#{id} is {}, not in review: a priority goes with a status change only \
                     returning work from review (in_progress or open, with what is missing in \
                     reason); to change it otherwise, update_item with priority (nomd update \
                     {id} --priority N)",
                    cur.status
                )));
            }
            // Checked in review, it left review meanwhile (#691): while
            // Jev read it, or before the write.
            Some(p) if !returning => {
                let when = match p {
                    ReturnPriority::Judged(_) => {
                        "while the judge read it for the priority of what is left"
                    }
                    _ => "before the return was written",
                };
                return Err(Error::invalid(format!(
                    "#{id} is {} now, not in review: it left review {when}; nothing changed",
                    cur.status
                )));
            }
            _ => {}
        }
        // In review again, but not in the submission the return was
        // checked on (#691): returned by someone else and submitted again
        // while the judge read it.
        if let Some(checked) = ch.submission
            && returning
            && submission(w.conn, id)? != checked
        {
            return Err(Error::invalid(format!(
                "#{id} left review and was submitted again after this return was checked (while \
                 the judge read it for the priority of what is left): what this review found \
                 missing is of the submission before; nothing changed. Review the new one, and \
                 return it if something is still missing"
            )));
        }
        // Checked as no return, it is one now (#691): submitted after the
        // check, it would go back without the judge.
        if ch.not_returning && returning {
            return Err(Error::invalid(format!(
                "#{id} was submitted for review after this change was checked: it would return \
                 it from review without the judge's pick for the priority of what is left; \
                 nothing changed. Try again: returning it from review takes what the review \
                 found missing in reason"
            )));
        }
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
        let choices = if status == Status::AwaitingOwner {
            ch.choices.clone()
        } else {
            None
        };
        let stored_choices = Choice::stored(&cur.choices);
        if cur.status == status
            && cur.blocked_reason.as_deref() == wait
            && stored_choices == choices
            && ch.body.is_none()
            && (status != Status::Discarded
                || reason.is_none()
                || cur.review_note.as_deref() == reason)
        {
            return Err(Error::invalid(format!("item {id} is already {status}")));
        }
        // Knowledge holds or not (audit of 10/12/2026): never worked on.
        if !cur.kind.is_work() && !matches!(status, Status::Open | Status::Discarded) {
            return Err(Error::invalid(format!(
                "item {id} is a {}: a decision or note is open while it holds and \
                 discarded when it no longer does (it is never {status})",
                cur.kind
            )));
        }
        if cur.status.is_closed() && !status.is_closed() {
            stays_replaced(id, &replacing_links(w.conn, id)?)?;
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
        // Returned with in_progress, work goes back to the main
        // conversation that submitted it while that one is open;
        // otherwise (a subagent's work, #625), when it waits on another
        // item, and whenever it is returned with open, to open.
        let mut status = status;
        let mut claim = ch.claim.clone();
        if returning {
            let back = submitter(w.conn, id)?
                .and_then(|s| returned_to(w.conn, &s).transpose())
                .transpose()?;
            match back {
                Some(holder)
                    if status == Status::InProgress && waiting_reason(w.conn, id)?.is_none() =>
                {
                    claim = ClaimTo::To(holder);
                }
                _ => status = Status::Open,
            }
        }
        if status == Status::InProgress && cur.status != Status::InProgress {
            waiting_error(w.conn, id)?;
        }
        if !ch.over_claim {
            held_elsewhere(w.actor, &cur)?;
        }
        let closed_at = match (cur.status.is_closed(), status.is_closed()) {
            (true, true) => "closed_at",
            (false, true) => NOW,
            (_, false) => "NULL",
        };
        // A claim is held on started work only: in progress, waiting,
        // in review (the reviewer's) or waiting on the owner.
        let holds = cur.kind.is_work() && status.holds_claim();
        let (release, take) = match &claim {
            ClaimTo::Default => (
                cur.claimed_by.is_some() && !holds,
                // Work in progress has someone working on it (#225):
                // whoever moves it there, when no one holds it.
                (status == Status::InProgress && cur.kind.is_work() && cur.claimed_by.is_none())
                    .then(|| w.actor.holder()),
            ),
            ClaimTo::Release => (cur.claimed_by.is_some(), None),
            ClaimTo::To(h) if cur.claimed_by.as_deref() == Some(h.as_str()) => (false, None),
            ClaimTo::To(h) => (cur.claimed_by.is_some(), Some(h.clone())),
        };
        if let Some(h) = &take {
            refuse_ended_holder(w.conn, id, h)?;
        }
        let claimed_by = match (&take, release) {
            (Some(h), _) => Some(h.clone()),
            (None, true) => None,
            (None, false) => cur.claimed_by.clone(),
        };
        let claimed_at = match (&take, &claimed_by) {
            (Some(_), _) => NOW,
            (None, None) => "NULL",
            (None, Some(_)) => "claimed_at",
        };
        let unarchive = !status.is_closed() && cur.archived;
        let resolution = ch.resolution.or(cur.resolution.as_deref());
        // What the review found missing stays until the work is
        // submitted again, or closed. Why an item was discarded (#711)
        // stays, in the same field, until it is something else; discarded
        // again with no reason keeps it.
        let review_note = if returning || (status == Status::Discarded && reason.is_some()) {
            reason
        } else if status != cur.status
            && (cur.status == Status::Discarded
                || matches!(status, Status::Review | Status::Done | Status::Discarded))
        {
            None
        } else {
            cur.review_note.as_deref()
        };
        let body = ch.body.as_deref().or(cur.body.as_deref());
        // The priority of what is left, and who decided it (#691): given
        // with the return, Jev's pick of the item as it is now, or kept.
        let (priority, by) = match ch.priority {
            Some(ReturnPriority::Given(p)) => (p, PriorityBy::Given),
            Some(ReturnPriority::Judged(j)) if j.read_as(&cur) => {
                (j.priority, PriorityBy::Jev(j.probability))
            }
            Some(ReturnPriority::Judged(_)) => (
                cur.priority,
                PriorityBy::Kept(Some(CHANGED_WHILE_READ.to_owned())),
            ),
            // Why, as the history keeps it: one line, its secrets masked
            // (it may quote a judge's error, and the judge's answer).
            Some(ReturnPriority::Kept(why)) => (
                cur.priority,
                PriorityBy::Kept(why.as_deref().and_then(kept_why)),
            ),
            None => (cur.priority, PriorityBy::Kept(None)),
        };
        check_priority(priority)?;
        // The mark of the owner's wait (#664) goes with the wait the
        // answer leaves, and off with any other change.
        let owner_wait = ch.owner_wait && status == Status::Blocked;
        // The resolution is searched with the body (#288).
        let indexed =
            (ch.body.is_some() || ch.resolution.is_some()).then(|| search_body(body, resolution));
        // Done without the review its kind requires: an import closing
        // what a file checks as done is not work done now.
        if ch.unreviewed {
            w.conn.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('unreviewed', '1')",
                [],
            )?;
        }
        let indexed_sql = if indexed.is_some() {
            ", search_body = ?11"
        } else {
            ""
        };
        let sql = format!(
            "UPDATE items SET status = ?1, blocked_reason = ?2, closed_at = {closed_at}, \
             updated_at = {NOW}, claimed_by = ?3, claimed_at = {claimed_at}, archived = ?4, \
             resolution = ?5, review_note = ?6, choices = ?7, body = ?8, \
             priority = ?9, owner_wait = {}{indexed_sql} WHERE id = ?10",
            u8::from(owner_wait)
        );
        let archived = cur.archived && !unarchive;
        match &indexed {
            Some(b) => w.conn.execute(
                &sql,
                params![
                    status,
                    wait,
                    claimed_by,
                    archived,
                    resolution,
                    review_note,
                    choices,
                    body,
                    priority,
                    id,
                    b
                ],
            )?,
            None => w.conn.execute(
                &sql,
                params![
                    status,
                    wait,
                    claimed_by,
                    archived,
                    resolution,
                    review_note,
                    choices,
                    body,
                    priority,
                    id
                ],
            )?,
        };
        if ch.unreviewed {
            w.conn
                .execute("DELETE FROM meta WHERE key = 'unreviewed'", [])?;
        }

        let sid = id.to_string();
        let field = |name: &str, old: Option<&str>, new: Option<&str>| -> Result<()> {
            if old != new {
                w.event("item", &sid, "update", Some(name), old, new)?;
            }
            Ok(())
        };
        field("status", Some(cur.status.as_str()), Some(status.as_str()))?;
        // What a return did to the priority (#659), the one it found and
        // the one it left, recorded by the return itself under its status
        // event (a return always changes the status, from review): the
        // history cannot tell its own change of the priority from one the
        // same actor makes right after it, and `returned_priority` reads
        // it here.
        // Who decided it too (#691), with Jev's probability or why no one
        // did.
        if returning {
            let (decided_by, probability, why) = match &by {
                PriorityBy::Given => ("given", None, None),
                PriorityBy::Jev(p) => ("jev", Some(*p), None),
                PriorityBy::Kept(why) => ("kept", None, why.as_deref()),
            };
            w.conn.execute(
                "INSERT INTO review_returns(event, priority_before, priority_given, decided_by,
                                            probability, why)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    w.conn.last_insert_rowid(),
                    cur.priority,
                    priority,
                    decided_by,
                    probability,
                    why
                ],
            )?;
        }
        // The priority a return gives right after its status, in the
        // same write.
        field(
            "priority",
            Some(&cur.priority.to_string()),
            Some(&priority.to_string()),
        )?;
        field("blocked_reason", cur.blocked_reason.as_deref(), wait)?;
        field("choices", stored_choices.as_deref(), choices.as_deref())?;
        field(
            "owner_wait",
            Some(flag(cur.owner_wait)),
            Some(flag(owner_wait)),
        )?;
        field(
            "claimed_by",
            cur.claimed_by.as_deref(),
            claimed_by.as_deref(),
        )?;
        if unarchive {
            field("archived", Some("1"), Some("0"))?;
        }
        field("resolution", cur.resolution.as_deref(), resolution)?;
        field("review_note", cur.review_note.as_deref(), review_note)?;
        field("body", cur.body.as_deref(), body)?;
        Ok((
            status,
            ReturnedPriority {
                before: cur.priority,
                given: priority,
                by: returning.then_some(by),
            },
        ))
    }
}

/// What goes with a change of status, written with it
/// ([`Store::apply_status`]).
#[derive(Debug, Default)]
pub(crate) struct StatusChange<'a> {
    /// The reason: of a wait (`blocked`), the question for the owner
    /// (`awaiting_owner`), or what a review found missing (returning work
    /// from `review`).
    pub(crate) reason: Option<&'a str>,
    /// The new resolution; the item's stays without one.
    pub(crate) resolution: Option<&'a str>,
    /// `items.choices` with `awaiting_owner` ([`Choice::stored`]).
    pub(crate) choices: Option<String>,
    /// The new body; the item's stays without one.
    pub(crate) body: Option<String>,
    /// What a return from review leaves to the priority (#659, #691):
    /// only returning work; without it, a return keeps the item's, no one
    /// having decided ([`ReturnPriority::Kept`] with no reason).
    pub(crate) priority: Option<ReturnPriority>,
    /// The submission a return was checked on ([`Store::return_checked`],
    /// #691): refused for an item submitted again since.
    pub(crate) submission: Option<i64>,
    /// Checked as no return from review ([`Store::set_status_not_returning`],
    /// #691): refused for an item that is in review now.
    pub(crate) not_returning: bool,
    pub(crate) claim: ClaimTo,
    /// The owner's answer: the claim of another session does not stop it.
    pub(crate) over_claim: bool,
    /// Left blocked by the owner's choice to wait (#664,
    /// [`Item::owner_wait`](crate::model::Item::owner_wait)): only the answer that picked an alternative
    /// deferring the item. Any other change takes the mark off.
    pub(crate) owner_wait: bool,
    /// Done without the review the kind requires (an import).
    pub(crate) unreviewed: bool,
}

/// Where the claim goes with a change of status.
#[derive(Debug, Default, Clone)]
pub(crate) enum ClaimTo {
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
            let list: Vec<String> = ids.iter().map(|n| format!("#{n}")).collect();
            Ok((format!("{summary}\n\nNotes: {}", list.join(", ")), ids))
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

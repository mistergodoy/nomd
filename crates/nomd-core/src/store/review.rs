//! Review (#553): work a session finished, which another conversation approves
//! or returns with what is missing, and the priority of what is left.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::claims::{
    conversation_holder, holder_session, refuse_ended_holder, refuse_held_elsewhere, session_holder,
};
use super::items::{ITEM_COLUMNS, check_priority, clean_opt, get_item, item_from_row};
use super::lists::{ORDER, in_topics, with_topics};
use super::sessions::session_open;
use super::status::{
    ClaimTo, Kept, StatusChange, check_reason, checked_notes, kept_resolution, waiting_reason,
};
use super::{NOW, Store, Writer};
use crate::model::{Event, Item, Kind, PriorityBy, ReturnedPriority, Status};
use crate::text::ids;
use crate::{Error, Result, db, secrets};

impl Store {
    /// Returns work from review (#553) to `status`, in_progress or open,
    /// with what the review found missing in `reason`, as
    /// [`Store::set_status`] does, and with `priority`, what it leaves to
    /// the priority of what is left (#659): the urgent part is often what
    /// was fixed, and what the review found missing may be worth less (or
    /// more). Since the owner's change of 20/12/2026 (#691) Jev, the
    /// judge, picks it ([`ReturnPriority::Judged`]), unless whoever returns
    /// the work gives one ([`ReturnPriority::Given`]); with neither
    /// ([`ReturnPriority::Kept`]: no judge, its failure), the item keeps
    /// the one it has. Jev's pick of an item another write changed while
    /// it read ([`JudgedPriority::read_as`]) is not taken: the priority
    /// stays, and the return says why ([`CHANGED_WHILE_READ`]).
    ///
    /// A new priority is written in the same write as the return, its
    /// change recorded in the history right after the status. Either way
    /// the return records the one it found, the one it left and who
    /// decided it, for [`Store::returned_priority`] and the history
    /// (`review_returns`). Returns them as this write found and wrote
    /// them, not read again after it: another write may have changed the
    /// priority since. Refused for an item not in review: the priority
    /// otherwise changes with [`Store::update_item`].
    ///
    /// For a return decided outside the write lock (the judge's read),
    /// [`Store::return_checked`], which also refuses it for a submission
    /// other than the one checked.
    pub fn return_review(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
        priority: ReturnPriority,
    ) -> Result<ReturnedPriority> {
        self.return_of(id, status, reason, priority, None)
    }

    /// [`Store::return_review`] of the return `check` read
    /// ([`Store::return_check`]) before the judge picked the priority of
    /// what is left (#691), outside the write lock: refused, nothing
    /// changed, when the item is not in the submission it read any more.
    /// While the judge read it, another reviewer may have returned it and
    /// its author submitted it again, with the same text and priority:
    /// what this review found missing is of the submission before, and
    /// would return the new one with it.
    pub fn return_checked(
        &mut self,
        check: &ReturnCheck,
        status: Status,
        reason: Option<&str>,
        priority: ReturnPriority,
    ) -> Result<ReturnedPriority> {
        self.return_of(
            check.item.id,
            status,
            reason,
            priority,
            Some(check.submission),
        )
    }

    /// [`Store::return_review`], of `submission` when it is given
    /// ([`Store::return_checked`]).
    fn return_of(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
        priority: ReturnPriority,
        submission: Option<i64>,
    ) -> Result<ReturnedPriority> {
        if !matches!(status, Status::InProgress | Status::Open) {
            return Err(Error::invalid(format!(
                "work returns from review to in_progress or open, not {status}"
            )));
        }
        match &priority {
            ReturnPriority::Given(p) => check_priority(*p)?,
            ReturnPriority::Judged(j) => check_priority(j.priority)?,
            ReturnPriority::Kept(_) => {}
        }
        let (_, returned) = self.change_status(
            id,
            status,
            StatusChange {
                reason,
                priority: Some(priority),
                submission,
                ..StatusChange::default()
            },
        )?;
        Ok(returned)
    }

    /// The return changing item `id` to `status` with `reason` makes of
    /// work in review (#691): the item as it is, what the judge reads for
    /// the priority of what is left, and the submission it returns, for
    /// [`Store::return_checked`] to write after the judge, outside the
    /// write lock. `None` when it is not a return (the item is not in
    /// review, or `status` is neither in_progress nor open): the change is
    /// any other, made with [`Store::set_status_not_returning`]. Refused,
    /// as the return would be, without what the review found missing, with
    /// a reason of more than one line or with a secret in it, and for an
    /// item another session holds: nothing goes to the judge for a return
    /// that would not be written.
    pub fn return_check(
        &self,
        id: i64,
        status: Status,
        reason: Option<&str>,
    ) -> Result<Option<ReturnCheck>> {
        // The submission before the item, outside a transaction: a
        // submission made between the two reads leaves the older one,
        // which the write refuses, never the newer one with the item
        // before it.
        let submission = submission(&self.conn, id)?;
        let cur = get_item(&self.conn, id)?;
        if cur.status != Status::Review || !matches!(status, Status::InProgress | Status::Open) {
            return Ok(None);
        }
        let reason = clean_opt(reason);
        secrets::refuse_opt("the reason", reason)?;
        match reason {
            Some(r) => check_reason(r)?,
            None => return Err(return_without_reason(id)),
        }
        refuse_held_elsewhere(&self.actor, &cur)?;
        Ok(Some(ReturnCheck {
            submission,
            item: cur,
        }))
    }

    /// The priority of item `id` around its last return from review
    /// (#659): the one it had then and the one the return left it with
    /// ([`Store::return_review`]), whatever it is now. `None` for work never
    /// returned. A return undone, or the status a discard puts back
    /// ([`crate::branch::DISCARD`]), is not a return.
    ///
    /// Both as the return recorded them, in its own write
    /// (`review_returns`, keyed by its status event): nothing is inferred
    /// from the events around it, which keep no id of the write that
    /// recorded them (a change of the priority the same actor made right
    /// after the return, in the same second, reads in the history as the
    /// return's own).
    ///
    /// A return recorded before that record existed (schema 31) reads as
    /// having kept the priority it found, the one in force at the return:
    /// the `old_value` of the first change to the priority after it,
    /// undone or not (a discarded branch's change was in force until the
    /// discard, whose own change puts it back: the `old_value` of neither
    /// is what the priority was at the return), and the current one when
    /// nothing changed it since. No released nomd gave a priority with a
    /// return: the one some builds gave (16418dc to 28f5eb9, in the
    /// databases they were tested on) is that first change, and reads as
    /// a change made after the return. Who decided it (#691) comes from
    /// schema 36 on; before, `by` is `None`.
    pub fn returned_priority(&self, id: i64) -> Result<Option<ReturnedPriority>> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT {RETURN_COLUMNS},
                            (SELECT e.old_value FROM events e
                              WHERE e.target_type = 'item' AND e.target_id = r.target_id
                                AND e.field = 'priority' AND e.id > r.id
                              ORDER BY e.id LIMIT 1)
                       FROM events r LEFT JOIN review_returns x ON x.event = r.id
                      WHERE r.target_type = 'item' AND r.target_id = ?1 AND r.field = 'status'
                        AND r.old_value = 'review' AND r.new_value IN ('open', 'in_progress')
                        AND r.reverted_at IS NULL AND coalesce(r.branch, '') NOT GLOB ?2
                      ORDER BY r.id DESC LIMIT 1"
                ),
                params![id.to_string(), format!("{}*", crate::branch::DISCARD)],
                |r| Ok((returned_from_row(r)?, r.get::<_, Option<String>>(5)?)),
            )
            .optional()?;
        let Some((recorded, was)) = row else {
            return Ok(None);
        };
        if recorded.is_some() {
            return Ok(recorded);
        }
        let before = match was.and_then(|p| p.parse::<u8>().ok()) {
            Some(p) => p,
            None => get_item(&self.conn, id)?.priority,
        };
        Ok(Some(ReturnedPriority {
            before,
            after: before,
            by: None,
        }))
    }

    /// What each return of item `id` from review recorded of the priority
    /// (`review_returns`, #659, #691), by the id of its status event,
    /// oldest first: the history says it with that event. Undone returns
    /// too, as the history shows their events.
    pub(super) fn return_records(&self, id: i64) -> Result<Vec<(i64, ReturnedPriority)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RETURN_COLUMNS}, r.id
               FROM events r JOIN review_returns x ON x.event = r.id
              WHERE r.target_type = 'item' AND r.target_id = ?1 AND r.field = 'status'
              ORDER BY r.id"
        ))?;
        let rows = stmt.query_map([id.to_string()], |r| {
            Ok((r.get::<_, i64>(5)?, returned_from_row(r)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            if let (event, Some(returned)) = row? {
                out.push((event, returned));
            }
        }
        Ok(out)
    }

    /// Approves work in review (#553): see [`Store::finish_item`]. All in
    /// one write: the item is read again under its lock (refused if it
    /// left review since), and its status and the links to the notes go
    /// together, so a refusal of either leaves it in review.
    pub(super) fn approve(&mut self, id: i64, summary: &str, kept: Option<&Kept>) -> Result<()> {
        let from = if self.on_web {
            "web"
        } else {
            Event::AT_TERMINAL
        };
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            if cur.status != Status::Review {
                return Err(Error::invalid(format!(
                    "#{id} is {} now, no longer in review: someone moved it in the meantime",
                    cur.status
                )));
            }
            let by = w.actor.holder();
            if submitted_by(w.conn, id, &by)? {
                return Err(Error::invalid(format!(
                    "#{id} was submitted for review by this conversation: another one approves \
                     it (start with review, in another conversation or a reviewer subagent), or \
                     the owner (nomd status {id} done in a terminal)"
                )));
            }
            let notes = match kept {
                Some(Kept::Notes(ids)) => checked_notes(w.conn, id, ids)?,
                _ => Vec::new(),
            };
            let reviewed = if w.actor.session_id.is_some() {
                format!("Reviewed by {by}")
            } else {
                format!("{}{from})", Event::REVIEWED)
            };
            let mut resolution = cur.resolution.clone().unwrap_or_default();
            resolution.push_str(&format!("\n\n{reviewed}: {summary}"));
            if !notes.is_empty() {
                resolution.push_str(&format!("\nReview notes: {}", ids("#", &notes)));
            }
            w.change_status(
                id,
                Status::Done,
                StatusChange {
                    resolution: Some(resolution.trim()),
                    ..StatusChange::default()
                },
            )?;
            w.link_notes(id, &notes)
        })
    }

    /// Submits work in progress for review (#553): it goes to `review`
    /// with `summary` and `kept` as its proposed resolution, as done takes
    /// them, and the submitter lets go of it. Another conversation
    /// approves it ([`Store::finish_item`]) or returns it with what is
    /// missing ([`Store::set_status`] with a reason), and the owner may
    /// do either. Open for any task, bug or debt, required for the kinds
    /// in [`Store::review_kinds`]. The item is read under the write lock,
    /// in one transaction with the write, as [`Store::finish_item`] reads
    /// it: work closed by another connection meanwhile is not sent to
    /// review.
    pub fn submit_review(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        self.atomically(|s| s.submit_review_locked(id, summary, kept))
    }

    /// [`Store::submit_review`], inside [`Store::atomically`].
    fn submit_review_locked(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        let cur = get_item(&self.conn, id)?;
        if !cur.kind.is_work() {
            return Err(Error::invalid(format!(
                "item {id} is a {}: only a task, bug or debt is reviewed (a decision or note \
                 is never done)",
                cur.kind
            )));
        }
        match cur.status {
            Status::InProgress => {}
            Status::Review => {
                return Err(Error::invalid(format!("item {id} is already in review")));
            }
            s => {
                return Err(Error::invalid(format!(
                    "item {id} is {s}: work goes to review from in_progress. Start it first \
                     (start {id})"
                )));
            }
        }
        let Some(summary) = clean_opt(summary) else {
            return Err(Error::invalid(
                "review on a task, bug or debt needs a summary, as done does: what was done, \
                 fixed or implemented, with commits and files",
            ));
        };
        secrets::refuse("the summary", summary)?;
        // The status and the links to the notes in one write, as done.
        self.write(|w| {
            let (resolution, notes) = kept_resolution(w.conn, id, summary, kept)?;
            w.change_status(
                id,
                Status::Review,
                StatusChange {
                    resolution: Some(&resolution),
                    claim: ClaimTo::Release,
                    ..StatusChange::default()
                },
            )?;
            w.link_notes(id, &notes)
        })
    }

    /// Takes item `id`, in review, to review it (#553): claims it for `by`,
    /// so two reviewers do not take the same. Returns its id, as
    /// [`Store::start_next_review`], which takes the first one, does.
    pub fn start_review(&mut self, id: i64, by: &str) -> Result<i64> {
        let by = by.trim();
        self.write(|w| w.take_review(id, by))?;
        Ok(id)
    }

    /// Takes the first work in review that no one holds and that `by` did
    /// not submit, to review it, as [`Store::start_review`] does (#635):
    /// first as the "awaiting review" section of `todo` lists it
    /// ([`Store::work_sections`]: most urgent first, then bugs, debts and
    /// tasks, then the oldest); with `tags`, of any of those topics (every
    /// one with `all_tags`), each read as `todo` reads it
    /// ([`Store::filter_tag`]). The worktree's focus does not apply: what
    /// waits for review is taken wherever it is, as `todo` shows it.
    /// Returns its id.
    ///
    /// Read and claimed in one write transaction, as [`Store::start_next`]:
    /// two reviewers do not pick the same one, and the one that loses
    /// takes the next.
    pub fn start_next_review(&mut self, by: &str, tags: &[String], all_tags: bool) -> Result<i64> {
        let by = by.trim();
        self.write(|w| {
            // The section's query (`list_items` with the review status),
            // less what someone holds.
            let sql = format!(
                "SELECT {ITEM_COLUMNS} FROM items i
                  WHERE i.status = 'review' AND i.claimed_by IS NULL AND i.archived = 0 {ORDER}"
            );
            let waiting: Vec<Item> = db::rows(w.conn, &sql, [], item_from_row)?;
            let mut next = None;
            for item in with_topics(w.conn, waiting, tags, all_tags)? {
                if !submitted_by(w.conn, item.id, by)? {
                    next = Some(item.id);
                    break;
                }
            }
            let Some(id) = next else {
                let given = in_topics(tags, all_tags);
                let there = if tags.is_empty() { "" } else { " of them" };
                return Err(Error::invalid(format!(
                    "nothing to review{given}: no work{there} is in review, or other \
                     conversations hold it, or this conversation submitted it"
                )));
            };
            w.take_review(id, by)?;
            Ok(id)
        })
    }

    /// Who submitted work now in review (#553): the conversation's claim
    /// holder (`session-N`, `session-N/<agent>`), `None` for a person.
    pub fn review_submitter(&self, id: i64) -> Result<Option<String>> {
        submitter(&self.conn, id)
    }

    /// The kinds whose done needs review in this project (#553): none
    /// unless turned on ([`Store::set_review_kinds`]), as `nomd init` does
    /// for every kind of work in a database it creates (#903,
    /// [`Store::start_with_review`]).
    pub fn review_kinds(&self) -> Result<Vec<Kind>> {
        review_kinds(&self.conn)
    }

    /// Requires review before done for `kinds` (tasks, bugs, debts), or
    /// for none (#553, `nomd review`). Returns the kinds it is required
    /// for now.
    pub fn set_review_kinds(&mut self, kinds: &[Kind]) -> Result<Vec<Kind>> {
        self.write_review_kinds(kinds, true)
    }

    /// Requires review before done for every kind of work, as a new project
    /// starts (#903). Not a write of the current branch, as the base set
    /// with it is not ([`Store::set_base_branch`]): it would leave a branch
    /// where nothing was recorded pending, to ask about once it is deleted
    /// (#917).
    pub fn start_with_review(&mut self) -> Result<()> {
        self.write_review_kinds(&Kind::WORK, false)?;
        Ok(())
    }

    /// [`Store::set_review_kinds`], with `register_branch` as
    /// [`Store::write_with`] takes it.
    fn write_review_kinds(&mut self, kinds: &[Kind], register_branch: bool) -> Result<Vec<Kind>> {
        if let Some(k) = kinds.iter().find(|k| !k.is_work()) {
            return Err(Error::invalid(format!(
                "a {k} is never done, so it has no review: only a task, bug or debt"
            )));
        }
        let kinds: Vec<Kind> = Kind::WORK
            .into_iter()
            .filter(|k| kinds.contains(k))
            .collect();
        let new = (!kinds.is_empty()).then(|| {
            kinds
                .iter()
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join(",")
        });
        if db::meta(&self.conn, REVIEW_KINDS)? != new {
            self.write_with(register_branch, |w| {
                w.set_project("review", REVIEW_KINDS, new.as_deref())
            })?;
        }
        Ok(kinds)
    }
}

impl Writer<'_> {
    /// [`Store::start_review`] of item `id` in the write's transaction:
    /// claims work in review for `by` (trimmed) to review it, unless `by`
    /// submitted it or another conversation holds it.
    fn take_review(&self, id: i64, by: &str) -> Result<()> {
        let cur = get_item(self.conn, id)?;
        if cur.status != Status::Review {
            return Err(Error::invalid(format!(
                "item {id} is {}, not in review: start it without review to work on it",
                cur.status
            )));
        }
        if submitted_by(self.conn, id, by)? {
            return Err(Error::invalid(format!(
                "#{id} was submitted for review by this conversation: another one \
                 reviews it (a reviewer subagent, or another session), or the owner"
            )));
        }
        refuse_ended_holder(self.conn, id, by)?;
        let n = self.conn.execute(
            &format!(
                "UPDATE items SET claimed_by = ?1, claimed_at = {NOW}, updated_at = {NOW}
                  WHERE id = ?2 AND status = 'review' AND claimed_by IS NULL"
            ),
            params![by, id],
        )?;
        if n == 1 {
            return self.changed("item", id, "claimed_by", None, Some(by));
        }
        match get_item(self.conn, id)?.claimed_by.as_deref() {
            Some(h) if h == by => Ok(()),
            Some(h) => Err(Error::invalid(format!(
                "item {id} is claimed by {h}: another conversation is reviewing it"
            ))),
            None => Err(Error::invalid(format!("item {id} is no longer in review"))),
        }
    }
}

impl Writer<'_> {
    /// Refuses a change of status whose `ch` says of a return from review
    /// what is not so of `cur`, read under the write lock: the item may have
    /// left review, or been submitted (again), since the change was checked.
    pub(super) fn check_return(
        &self,
        cur: &Item,
        ch: &StatusChange<'_>,
        returning: bool,
    ) -> Result<()> {
        let id = cur.id;
        if !returning {
            // The priority of what is left goes with a return (#659).
            let when = match &ch.priority {
                None => return Ok(()),
                Some(ReturnPriority::Given(_)) => {
                    return Err(Error::invalid(format!(
                        "#{id} is {}, not in review: a priority goes with a status change only \
                         returning work from review (in_progress or open, with what is missing \
                         in reason); to change it otherwise, update_item with priority (nomd \
                         update {id} --priority N)",
                        cur.status
                    )));
                }
                // Checked in review, it left review meanwhile (#691): while
                // Jev read it, or before the write.
                Some(ReturnPriority::Judged(_)) => {
                    "while the judge read it for the priority of what is left"
                }
                Some(ReturnPriority::Kept(_)) => "before the return was written",
            };
            return Err(Error::invalid(format!(
                "#{id} is {} now, not in review: it left review {when}; nothing changed",
                cur.status
            )));
        }
        // In review again, but not in the submission the return was checked
        // on (#691): returned by someone else and submitted again while the
        // judge read it.
        if let Some(checked) = ch.submission
            && submission(self.conn, id)? != checked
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
        if ch.not_returning {
            return Err(Error::invalid(format!(
                "#{id} was submitted for review after this change was checked: it would return \
                 it from review without the judge's pick for the priority of what is left; \
                 nothing changed. Try again: returning it from review takes what the review \
                 found missing in reason"
            )));
        }
        Ok(())
    }

    /// The status item `id`, returned from review with `status`, is left
    /// in, and where its claim goes. Returned with in_progress, work goes
    /// back to the main conversation that submitted it while that one is
    /// open; otherwise (a subagent's work, #625), when it waits on another
    /// item, and whenever it is returned with open, to open.
    pub(super) fn lands(
        &self,
        id: i64,
        status: Status,
        claim: ClaimTo,
    ) -> Result<(Status, ClaimTo)> {
        let back = submitter(self.conn, id)?
            .and_then(|s| returned_to(self.conn, &s).transpose())
            .transpose()?;
        match back {
            Some(holder)
                if status == Status::InProgress && waiting_reason(self.conn, id)?.is_none() =>
            {
                Ok((status, ClaimTo::To(holder)))
            }
            _ => Ok((Status::Open, claim)),
        }
    }

    /// Records what a return from review did to the priority (#659): the one
    /// it found, the one it left, and who decided it (#691), with Jev's
    /// probability or why no one did. Kept with the event of the return's
    /// status, the last row written: the history cannot tell the return's
    /// own change of the priority from one the same actor makes right after
    /// it, and [`Store::returned_priority`] reads it here.
    pub(super) fn record_return(&self, before: u8, after: u8, by: &PriorityBy) -> Result<()> {
        let (decided_by, probability, why) = match by {
            PriorityBy::Given => ("given", None, None),
            PriorityBy::Jev(p) => ("jev", Some(*p), None),
            PriorityBy::Kept(why) => ("kept", None, why.as_deref()),
        };
        self.conn.execute(
            "INSERT INTO review_returns(event, priority_before, priority_given, decided_by,
                                        probability, why)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                self.conn.last_insert_rowid(),
                before,
                after,
                decided_by,
                probability,
                why
            ],
        )?;
        Ok(())
    }
}

/// The priority a change of status leaves `cur` with, and who decided it
/// (#691): given with the return, Jev's pick of the item as it is now, or
/// kept.
pub(super) fn priority_after(cur: &Item, given: Option<ReturnPriority>) -> (u8, PriorityBy) {
    match given {
        Some(ReturnPriority::Given(p)) => (p, PriorityBy::Given),
        Some(ReturnPriority::Judged(j)) if j.read_as(cur) => {
            (j.priority, PriorityBy::Jev(j.probability))
        }
        Some(ReturnPriority::Judged(_)) => (
            cur.priority,
            PriorityBy::Kept(Some(CHANGED_WHILE_READ.to_owned())),
        ),
        // Why, as the history keeps it: one line, its secrets masked (it may
        // quote a judge's error, and the judge's answer).
        Some(ReturnPriority::Kept(why)) => (
            cur.priority,
            PriorityBy::Kept(why.as_deref().and_then(priority_kept_why)),
        ),
        None => (cur.priority, PriorityBy::Kept(None)),
    }
}

/// The message refusing a return from review without what is missing.
pub(super) fn return_without_reason(id: i64) -> Error {
    Error::invalid(format!(
        "#{id} is in review: to return it, say in reason what the review found missing; to \
         approve it, set it done with a summary of what was checked"
    ))
}

/// The priority a return from review leaves to what is left
/// ([`Store::return_review`], #691).
#[derive(Debug, Clone, PartialEq)]
pub enum ReturnPriority {
    /// Given with the return by whoever returns it: the reviewer
    /// (`priority`, `--priority`) or the owner (`nomd web`).
    Given(u8),
    /// Jev's pick, of the item as it read it (boxed: it holds the item).
    Judged(Box<JudgedPriority>),
    /// None: the item keeps the one it has, and why no one decided when
    /// that is known (no judge, Jev's failure). Recorded in one line, its
    /// secrets masked: it may quote what the judge answered.
    Kept(Option<String>),
}

/// A return from review checked before the judge reads it
/// ([`Store::return_check`], #691).
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnCheck {
    /// The item as the check read it, in review: what the judge reads.
    pub item: Item,
    /// The submission it returns: the event of the item's last change of
    /// status, the one that put it in review ([`submission`]).
    submission: i64,
}

/// Jev's pick of the priority of what is left (#691), and what it read.
#[derive(Debug, Clone, PartialEq)]
pub struct JudgedPriority {
    pub priority: u8,
    /// The probability Jev gave it.
    pub probability: f64,
    /// The item as the judge read it, before the return: a write that
    /// changed its kind, title, body, resolution or priority while it read
    /// makes the pick one of another item, and the return keeps the
    /// priority ([`JudgedPriority::read_as`]).
    pub read: Item,
}

impl JudgedPriority {
    /// Whether the judge read `item` as it is now: its kind, title, body,
    /// what was submitted (the resolution) and priority. A priority another
    /// write gave it meanwhile is someone's decision the pick would undo.
    pub fn read_as(&self, item: &Item) -> bool {
        let r = &self.read;
        (r.kind, &r.title, &r.body, &r.resolution, r.priority)
            == (
                item.kind,
                &item.title,
                &item.body,
                &item.resolution,
                item.priority,
            )
    }
}

/// The columns of `review_returns x` that [`returned_from_row`] reads,
/// first in its query.
const RETURN_COLUMNS: &str =
    "x.priority_before, x.priority_given, x.decided_by, x.probability, x.why";

/// A return's record ([`RETURN_COLUMNS`]); `None` without one (a `LEFT
/// JOIN` that found no row). Who decided it is `None` in a row recorded
/// before schema 36.
fn returned_from_row(r: &Row<'_>) -> rusqlite::Result<Option<ReturnedPriority>> {
    let (Some(before), Some(after)) = (r.get::<_, Option<u8>>(0)?, r.get::<_, Option<u8>>(1)?)
    else {
        return Ok(None);
    };
    let by = match r.get::<_, Option<String>>(2)?.as_deref() {
        Some("given") => Some(PriorityBy::Given),
        // Jev's pick always has its probability (the CHECK of schema 36).
        Some("jev") => Some(PriorityBy::Jev(r.get::<_, f64>(3)?)),
        Some("kept") => Some(PriorityBy::Kept(r.get(4)?)),
        _ => None,
    };
    Ok(Some(ReturnedPriority { before, after, by }))
}

/// Why a return keeps the priority Jev picked: the item it read changed
/// before the write ([`JudgedPriority::read_as`]).
pub const CHANGED_WHILE_READ: &str =
    "Jev's pick was of the item as it was before another write changed it";

/// The submission item `id` is in (#691, [`ReturnCheck`]): the event of
/// its last change of status, the one that put it in review while it is
/// there; 0 with none. Any status change makes another: returned and
/// submitted again, the same text and priority are another submission.
fn submission(conn: &Connection, id: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(id), 0) FROM events
          WHERE target_type = 'item' AND target_id = ?1 AND field = 'status'",
        [id.to_string()],
        |r| r.get(0),
    )?)
}

/// The most characters [`priority_kept_why`] keeps.
const PRIORITY_KEPT_WHY_CHARS: usize = 500;

/// Why a return kept the priority, as the record keeps it (#691): one
/// line, with its secrets masked (it may quote what the judge answered,
/// or an error with a key in it), cut, and only its start read (the
/// review of 7c6645a: masking a text of any size takes longer than the
/// text); `None` when nothing is left.
fn priority_kept_why(why: &str) -> Option<String> {
    let why = secrets::mask_cut(why, PRIORITY_KEPT_WHY_CHARS);
    (!why.is_empty()).then_some(why)
}

/// Who put item `id` in review the last time (#553): the conversation's
/// claim holder, `None` for a person (no session) or work never
/// submitted. A change a branch discard reverted does not count.
fn submitter(conn: &Connection, id: i64) -> Result<Option<String>> {
    let found: Option<(Option<i64>, Option<String>)> = conn
        .query_row(
            "SELECT session_id, agent FROM events
              WHERE target_type = 'item' AND target_id = ?1 AND field = 'status'
                AND new_value = 'review' AND reverted_at IS NULL
              ORDER BY id DESC LIMIT 1",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(found.and_then(|(sid, agent)| sid.map(|s| conversation_holder(s, agent.as_deref()))))
}

/// Whether `by` (a claim holder) put item `id` in review, so it does not
/// review it (#553). The CLI out of a session (`cli`) is a person: never.
fn submitted_by(conn: &Connection, id: i64, by: &str) -> Result<bool> {
    Ok(by != "cli" && submitter(conn, id)?.as_deref() == Some(by))
}

/// Where work returned from review goes back to (#553): the main
/// conversation that submitted it (`session-N`, the `submitter`) while its
/// session is open. Work a subagent submitted (`session-N/<agent>`) goes to
/// the to-do list instead (#625, the owner's choice): its subagent is over,
/// and the main conversation that ran it takes work from the list (start
/// without an id), never what it holds in progress.
fn returned_to(conn: &Connection, submitter: &str) -> Result<Option<String>> {
    if submitter.contains('/') {
        return Ok(None);
    }
    let Some(sid) = holder_session(submitter) else {
        return Ok(None);
    };
    let open = session_open(conn, sid)? == Some(true);
    Ok(open.then(|| session_holder(sid)))
}

/// The key of `meta` with the kinds whose done needs review:
/// `task,bug,debt` or part of it.
const REVIEW_KINDS: &str = "review_kinds";

/// The kinds whose done needs review (#553).
pub(super) fn review_kinds(conn: &Connection) -> Result<Vec<Kind>> {
    Ok(db::meta(conn, REVIEW_KINDS)?
        .unwrap_or_default()
        .split(',')
        .filter_map(|k| k.trim().parse().ok())
        .collect())
}

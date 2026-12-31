//! An item moved from one status to another: its work started, closed or
//! returned from review, and the owner's answer.

use nomd_core::text::ids;
use nomd_core::{
    Answered, Choice, Error, Event, Item, Kept, OwnerAnswer, PriorityBy, ReturnCheck,
    ReturnPriority, ReturnedPriority, Status, Store,
};

use super::OnStore;
use crate::priority_judge;
use crate::similar::citation_note;
use crate::via::Via;

/// What closing a piece of work leaves to remember (#236): notes or why
/// there are none, never both.
pub fn kept(notes: Vec<i64>, no_notes: Option<String>) -> nomd_core::Result<Option<Kept>> {
    match (notes.is_empty(), no_notes) {
        (true, None) => Ok(None),
        (false, None) => Ok(Some(Kept::Notes(notes))),
        (true, Some(why)) => Ok(Some(Kept::Nothing(why))),
        (false, Some(_)) => Err(Error::Invalid(
            "notes or no_notes, not both: with notes recorded, there is something to keep".into(),
        )),
    }
}

/// Closes the work of item `before`: `to` is done, which approves it when it
/// was in review, or review. `summary` says what was done (#215, required on
/// work) and `kept` what it leaves to remember. Returns what the change says,
/// and the note on what the summary cites with no link (#239).
pub fn close(
    s: &mut Store,
    before: &Item,
    to: Status,
    summary: Option<&str>,
    kept: Option<&Kept>,
    via: Via,
) -> nomd_core::Result<(String, String)> {
    let id = before.id;
    let done = if to == Status::Done {
        s.finish_item(id, summary, kept)?;
        match (before.status, s.actor().session_id) {
            (Status::Review, Some(_)) => format!("#{id} -> done: approved"),
            (Status::Review, None) => format!(
                "#{id} -> done: approved by the owner ({})",
                Event::AT_TERMINAL
            ),
            _ => format!("#{id} -> done"),
        }
    } else {
        s.submit_review(id, summary, kept)?;
        let how = match via {
            Via::Mcp => "start with review; a reviewer subagent counts",
            Via::Cli => "nomd start --review",
        };
        format!("#{id} -> review: another conversation approves it ({how}), or the owner")
    };
    let cited = s.unlinked_citations(id, summary.unwrap_or(""), &before.whole_text())?;
    Ok((done, citation_note(id, &cited, &[], via)))
}

/// The return from review a change is, with the priority of what is left
/// settled ([`return_of`]).
pub enum Return {
    /// The one whoever returns the work gave.
    Given(u8),
    /// Jev's pick (#691), or why there is none, for the submission it read.
    Read(Box<ReturnCheck>, ReturnPriority),
}

/// The return from review that moving item `id` to `to` with `reason` is, if
/// it is one: with the `priority` given, or else the one Jev picks for what is
/// left (#691). The return is checked first, so that nothing goes to the judge
/// for one the write would refuse, and the write is of the submission checked.
pub fn return_of<S: OnStore>(
    mut on: S,
    id: i64,
    to: Status,
    priority: Option<u8>,
    reason: Option<&str>,
) -> Result<Option<Return>, S::Error> {
    if !matches!(to, Status::InProgress | Status::Open) {
        return Ok(None);
    }
    if let Some(p) = priority {
        return Ok(Some(Return::Given(p)));
    }
    let check = on.on(false, |s| s.return_check(id, to, reason))?;
    Ok(check.map(|check| {
        let missing = reason.unwrap_or_default();
        let how = priority_judge::decide_from_env(check.item.clone(), missing);
        Return::Read(Box::new(check), how)
    }))
}

/// Moves item `before` to `to` with `reason`, in a change that neither closes
/// its work nor asks the owner: a return from review, `back`, or any other.
/// Returns what it says, a discard with what it let go of ([`freed_note`]).
pub fn moved(
    s: &mut Store,
    before: &Item,
    to: Status,
    reason: Option<&str>,
    back: Option<&Return>,
    via: Via,
) -> nomd_core::Result<String> {
    let id = before.id;
    let priority = match back {
        // Only out of review (#659): the store refuses it for an item that is
        // not there, under its write lock.
        Some(Return::Given(p)) => s.return_review(id, to, reason, ReturnPriority::Given(*p))?,
        Some(Return::Read(check, how)) => s.return_checked(check, to, reason, how.clone())?,
        // Checked as no return (#691): submitted for review since, it is
        // refused, not returned without Jev.
        None => {
            s.set_status_not_returning(id, to, reason)?;
            let mut done = if before.status == Status::Review {
                returned_line(s, id, to)?
            } else {
                format!("#{id} -> {to}")
            };
            // Closed before, it held nothing.
            if to == Status::Discarded && !before.status.is_closed() {
                done.push_str(&freed_note(s, id, via)?);
            }
            return Ok(done);
        }
    };
    Ok(returned_line(s, id, to)? + &priority_line(&priority, id, via))
}

/// The items that no longer wait because item `id` was discarded, while its
/// own blockers are not done ([`Store::freed_by_discard`], #920): a line for
/// each, with the links that keep the order; empty when there is none.
fn freed_note(s: &Store, id: i64, via: Via) -> nomd_core::Result<String> {
    let line = |(freed, blockers): (i64, Vec<i64>)| {
        let links = blockers.iter().map(|b| via.link(*b, "blocks", freed));
        format!(
            "\nnote: #{freed} no longer waits on {}, as it did through #{id}. To keep that \
             order: {}",
            ids("#", &blockers),
            links.collect::<Vec<_>>().join(" and ")
        )
    };
    Ok(s.freed_by_discard(id)?.into_iter().map(line).collect())
}

/// What became of item `id`, in review, after a status change to `to` other
/// than done or awaiting_owner (#553). Returned (in_progress or open), where
/// it went: back in progress to the conversation that submitted it, or open,
/// in the to-do list, or out of it while it waits on another item: while any
/// task, bug or debt, neither done nor discarded, blocks it or is under it, as
/// the to-do list reads it. Said that way, not as the ways the wait ends: the
/// list reads the links, parents, kinds and statuses as they are now, all at
/// once, so an item that both blocks it and is under it still holds it with
/// one of the two relations left, but only while it is a task, bug or debt,
/// neither done nor discarded; done, discarded, or made a decision or note, it
/// no longer holds it, both relations intact. Only where it went: never that
/// start takes it, which start without an id does only as the first of the
/// list, within the worktree's focus. Open, waiting or not, it says the focus
/// of each worktree that leaves it out, this one first
/// ([`Store::focus_leaving_out`]): `todo` and `start` without an id there do
/// not see it. Waiting, also that they leave it out even once the wait ends,
/// and that `todo` with all topics, which only lifts the focus, lists it in
/// the to-do list only then. Discarded, only that: it is not returned, and
/// nothing takes it again (#625).
fn returned_line(s: &Store, id: i64, to: Status) -> nomd_core::Result<String> {
    let i = s.get_item(id)?;
    if !matches!(to, Status::InProgress | Status::Open) {
        return Ok(format!("#{id} -> {}", i.status));
    }
    if let (Status::InProgress, Some(h)) = (&i.status, &i.claimed_by) {
        return Ok(format!(
            "#{id} returned from review -> in_progress, claimed by {h}"
        ));
    }
    // Out of the to-do list while the list sees it waiting: the condition
    // the list reads, not the ways it ends (#625).
    if let Some(why) = s.waiting_reason(id)? {
        return Ok(format!(
            "#{id} returned from review -> {}: {why}, so it stays out of the to-do list while \
             any task, bug or debt, neither done nor discarded, blocks it or is under it{}",
            i.status,
            out_of_focus(s, id, true)?
        ));
    }
    let who = if to == Status::Open {
        String::new()
    } else {
        match s.review_submitter(id)?.as_deref() {
            // A subagent's work goes to the list, not to its session (#625).
            Some(b) if b.contains('/') => format!(" (a subagent submitted it, {b})"),
            Some(_) => " (the conversation that submitted it is over)".to_owned(),
            None => " (submitted outside a conversation)".to_owned(),
        }
    };
    Ok(format!(
        "#{id} returned from review -> {}: in the to-do list{who}{}",
        i.status,
        out_of_focus(s, id, false)?
    ))
}

/// The priority work just returned from review has (#659), said after
/// [`returned_line`]: `\npriority P1 -> P3, that of what is left`, or
/// `\npriority P2 kept for what is left` when it stayed, and who decided
/// it (#691): nothing more when it was given with the return, `: Jev's
/// pick (0.72)` for Jev's, and why when no one decided (no judge, its
/// failure), with the call that changes it, item `id`'s, as `via` makes
/// it. From the values the return wrote, `p`: read again, the item may
/// have a priority another write gave it since.
fn priority_line(p: &ReturnedPriority, id: i64, via: Via) -> String {
    let said = if p.before == p.after {
        format!("\npriority P{} kept for what is left", p.after)
    } else {
        format!(
            "\npriority P{} -> P{}, that of what is left",
            p.before, p.after
        )
    };
    match &p.by {
        None | Some(PriorityBy::Given) | Some(PriorityBy::Kept(None)) => said,
        Some(PriorityBy::Jev(probability)) => format!("{said}: Jev's pick ({probability:.2})"),
        Some(PriorityBy::Kept(Some(why))) => {
            format!(
                "{said}: {why}; if what is left calls for another, {}",
                priority_call(id, via)
            )
        }
    }
}

/// The call that changes item `id`'s priority, as `via` makes it.
fn priority_call(id: i64, via: Via) -> String {
    match via {
        Via::Mcp => "update_item with priority".to_owned(),
        Via::Cli => format!("nomd update {id} --priority N"),
    }
}

/// What `start` says first of item `id`, which this conversation just took: in
/// progress, claimed by it, and, for work returned from review, its priority
/// ([`returned_start_line`]).
pub fn started_line(s: &Store, id: i64, via: Via) -> nomd_core::Result<String> {
    let returned = returned_start_line(s, id, via)?;
    let holder = s.actor().holder();
    Ok(format!(
        "#{id} -> in_progress, claimed by {holder}\n{returned}"
    ))
}

/// What `start` with review says first of item `id`, which this conversation
/// just took to review: who submitted it.
pub fn review_taken_line(s: &Store, id: i64) -> nomd_core::Result<String> {
    let by = s
        .review_submitter(id)?
        .unwrap_or_else(|| "the owner".to_owned());
    let holder = s.actor().holder();
    Ok(format!(
        "#{id} in review (submitted by {by}), taken by {holder} to review it"
    ))
}

/// What `start` says of work returned from review (#659), after its first
/// line: the priority the return left, the one before it when the review
/// changed it, the one now when it changed since, and to reassess it,
/// since what was urgent is often what was fixed. Jev's pick (#691) is
/// said as such, with no reminder: the owner asked for Jev to decide it
/// because agents did not act on the reminder. Empty for work not returned
/// (no `review_note`).
fn returned_start_line(s: &Store, id: i64, via: Via) -> nomd_core::Result<String> {
    let i = s.get_item(id)?;
    if i.review_note.is_none() {
        return Ok(String::new());
    }
    let set = priority_call(id, via);
    let now = i.priority;
    let p = s.returned_priority(id)?.unwrap_or(ReturnedPriority {
        before: now,
        after: now,
        by: None,
    });
    let after = p.after;
    let since = if now == after {
        String::new()
    } else {
        format!(", P{now} now")
    };
    let before = if p.before == after {
        "its priority before the review".to_owned()
    } else {
        format!("P{} before the review", p.before)
    };
    if let Some(PriorityBy::Jev(probability)) = p.by {
        return Ok(format!(
            "returned from review at P{after}, Jev's pick for what is left ({probability:.2}), \
             {before}{since}\n"
        ));
    }
    if p.before == after && now == after {
        return Ok(format!(
            "returned from review at P{after}, {before}: what was urgent may be what was fixed, \
             and what is left worth less. Reassess it ({set})\n"
        ));
    }
    Ok(format!(
        "returned from review at P{after}, {before}{since}: reassess it if what is left calls \
         for another ({set})\n"
    ))
}

/// Where the to-do list leaves item `id` out (#625): `, but outside the
/// focus of this worktree (cli) and of worktree <root> (web), where ...`,
/// the worktrees whose focus has none of its topics; empty when none.
/// For an item that `waits` (`, and outside ...`), that the focus leaves
/// it out even once the wait ends, and that without it (`todo` with all
/// topics) it is in the list only then: lifting the focus does not lift
/// the wait.
fn out_of_focus(s: &Store, id: i64, waits: bool) -> nomd_core::Result<String> {
    let out = s.focus_leaving_out(id)?;
    if out.is_empty() {
        return Ok(String::new());
    }
    let each: Vec<String> = out
        .iter()
        .map(|(root, topics)| match root {
            None => format!("this worktree ({})", topics.join(", ")),
            Some(r) => format!("worktree {r} ({})", topics.join(", ")),
        })
        .collect();
    let each = each.join(" and of ");
    Ok(if waits {
        format!(
            ", and outside the focus of {each}, where todo and start without an id leave it out \
             even once the wait ends (todo with all topics lists it in the to-do list only once \
             the wait ends)"
        )
    } else {
        format!(
            ", but outside the focus of {each}, where todo and start without an id leave it out \
             (todo with all topics lists it)"
        )
    })
}

/// One alternative for the owner from `label: what it means` (#554): the
/// label is what comes before the first `: `, or the whole line.
pub fn choice_from_line(line: &str) -> Choice {
    let line = line.trim();
    match line.split_once(": ") {
        Some((label, text)) if !label.trim().is_empty() && !text.trim().is_empty() => {
            Choice::new(label.trim(), Some(text.trim().to_owned()))
        }
        _ => Choice::new(line.trim_end_matches(':').trim(), None),
    }
}

/// The owner's answer from `choice` (a letter) and `answer` (their
/// words), as set_status and `nomd answer` take them.
pub fn owner_answer(
    choice: Option<&str>,
    answer: Option<String>,
) -> nomd_core::Result<OwnerAnswer> {
    match (choice, answer) {
        (Some(c), more) => match Choice::index(c) {
            Some(i) => Ok(OwnerAnswer::Choice(i, more)),
            None => Err(Error::Invalid(format!(
                "choice is the letter of an alternative (a, b, ...), not {c:?}"
            ))),
        },
        (None, Some(text)) => Ok(OwnerAnswer::Other(text)),
        (None, None) => Err(Error::Invalid(
            "the owner's answer is a choice (a letter) or their words in answer".into(),
        )),
    }
}

/// Records the owner's answer `given` to item `id`, whose work goes on in this
/// conversation (`start`) or back to the to-do list, and says what it did.
/// Recorded in an agent's conversation, the owner answered in its chat.
pub fn answer(
    s: &mut Store,
    id: i64,
    given: &OwnerAnswer,
    start: bool,
) -> nomd_core::Result<String> {
    let via = match s.actor().session_id {
        Some(_) => "chat",
        None => Event::AT_TERMINAL,
    };
    let r = s.answer_owner(id, given, via, start)?;
    Ok(answered_line(id, given, &r))
}

/// What recording the owner's answer did, in one or two lines.
fn answered_line(id: i64, given: &OwnerAnswer, r: &Answered) -> String {
    let mut line = match given {
        OwnerAnswer::Choice(i, _) if r.status == Status::Blocked => format!(
            "#{id} -> blocked: the owner chose {}, to wait; it stays out of the to-do list until \
             they release it (their go-ahead: answer alone, nomd answer --release or nomd web)",
            Choice::letter(*i)
        ),
        OwnerAnswer::Choice(i, _) => format!(
            "#{id} -> {}: the owner chose {}",
            r.status,
            Choice::letter(*i)
        ),
        OwnerAnswer::Other(_) => format!(
            "#{id} -> {}: the owner wants something else (in its body); make the proposal \
             again with it",
            r.status
        ),
        OwnerAnswer::Release(_) => format!(
            "#{id} -> {}: released by the owner, who had told it to wait (the release is in its \
             body)",
            r.status
        ),
    };
    if !r.waiting.is_empty() {
        line.push_str(&format!(
            "\nwaiting on it: {} (they start once #{id} is done)",
            ids("#", &r.waiting)
        ));
    }
    line
}

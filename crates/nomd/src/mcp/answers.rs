//! What the server and the CLI both do of a change, and say of it.

use nomd_core::{ItemPatch, Kept, PriorityBy, ReturnedPriority, Status, Store};

use crate::similar::Via;

/// What an item already said before a write: title, body and resolution,
/// so that only new citations get a note (#239).
pub fn before_text(i: &nomd_core::Item) -> String {
    format!(
        "{}\n{}\n{}",
        i.title,
        i.body.as_deref().unwrap_or(""),
        i.resolution.as_deref().unwrap_or("")
    )
}

/// Applies `patch` to item `id` in one write (#253: a tag refused leaves
/// the fields as they were), and says what it did, as `via` names the
/// calls: `update_item` and `nomd update` (#378) answer alike. `updated
/// #N`, with the next due date when reviewed, or `#N: nothing changed`;
/// then, for an item the patch makes a decision, the note that an unknown
/// `NOMD_KIND_JUDGE` left it with no judge (#782) and the one on its question
/// to the owner, if it went to them, and the note on what a new title or
/// body cites with no link (#239). An item made a decision is checked
/// against the project objective as a new one is (#668, review of
/// aff91a9): `check` is what [`crate::similar::retype_check`] made of it,
/// `own` the agent's reading ([`crate::similar::retype`]). `edit` is what
/// the judge read of a decision whose title or body the patch changes
/// (#515, [`crate::similar::edited`]): what it contradicts comes in a note.
pub fn update(
    s: &mut Store,
    id: i64,
    patch: ItemPatch,
    check: Option<&crate::similar::Retype>,
    edit: Option<&crate::similar::Contradicted>,
    own: Option<&crate::similar::AgentReading>,
    via: Via,
) -> nomd_core::Result<String> {
    let text_changed = patch.title.is_some() || patch.body.is_some();
    let reviewed = patch.reviewed;
    let old = s.get_item(id)?;
    let before = format!("{}\n{}", old.title, old.body.unwrap_or_default());
    let (changed, asked) = crate::similar::retype(s, id, patch, check, own, via)?;
    if !changed {
        return Ok(format!("#{id}: nothing changed"));
    }
    let new = s.get_item(id)?;
    let head = match new.due.as_deref().filter(|_| reviewed) {
        Some(next) => format!("updated #{id}: reviewed, next due {next}"),
        None => format!("updated #{id}"),
    };
    let asked = crate::similar::Created { id, asked }.objective_note(via);
    let unchecked = check
        .map(crate::similar::Retype::unknown_judge)
        .unwrap_or_default();
    // A text that now cites #N with no link (#239).
    let note = if text_changed {
        let after = format!("{}\n{}", new.title, new.body.as_deref().unwrap_or_default());
        let named = edit
            .map(crate::similar::Contradicted::named)
            .unwrap_or_default();
        crate::similar::citation_note(id, &s.unlinked_citations(id, &after, &before)?, &named, via)
    } else {
        String::new()
    };
    let conflicts = edit
        .map(|e| e.notes(id, (&new.title, new.body.as_deref()), via))
        .unwrap_or_default();
    Ok(format!("{head}\n{unchecked}{asked}{conflicts}{note}")
        .trim_end()
        .to_owned())
}

/// An optional text left empty is not given (#315): models fill optional
/// fields with "", and the store reads an empty text as none. Checked
/// before deciding what a status change carries, so that an empty
/// `reason` does not send done down the wrong path.
pub fn given(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}

/// What `set_status` awaiting_owner says to do next (#554).
pub(super) const OWNER_NEXT: &str = "Show the owner the question and the alternatives (in Claude Code, \
AskUserQuestion, with one option per alternative), then record the answer: set_status in_progress \
(or open) with choice, the letter they picked, and answer for what they added; answer alone for \
something else. One marked wait leaves the item blocked until their go-ahead (answer alone). They \
may also answer on nomd web, or with nomd answer.";

/// The owner's answer from `choice` (a letter) and `answer` (their
/// words), as set_status and `nomd answer` take them.
pub fn owner_answer(
    choice: Option<&str>,
    answer: Option<String>,
) -> nomd_core::Result<nomd_core::OwnerAnswer> {
    match (choice, answer) {
        (Some(c), more) => match nomd_core::Choice::index(c) {
            Some(i) => Ok(nomd_core::OwnerAnswer::Choice(i, more)),
            None => Err(nomd_core::Error::Invalid(format!(
                "choice is the letter of an alternative (a, b, ...), not {c:?}"
            ))),
        },
        (None, Some(text)) => Ok(nomd_core::OwnerAnswer::Other(text)),
        (None, None) => Err(nomd_core::Error::Invalid(
            "the owner's answer is a choice (a letter) or their words in answer".into(),
        )),
    }
}

/// What recording the owner's answer did, in one or two lines.
pub fn answered_line(id: i64, given: &nomd_core::OwnerAnswer, r: &nomd_core::Answered) -> String {
    let mut line = match given {
        nomd_core::OwnerAnswer::Choice(i, _) if r.status == Status::Blocked => format!(
            "#{id} -> blocked: the owner chose {}, to wait; it stays out of the to-do list until \
             they release it (their go-ahead: answer alone, nomd answer --release or nomd web)",
            nomd_core::Choice::letter(*i)
        ),
        nomd_core::OwnerAnswer::Choice(i, _) => format!(
            "#{id} -> {}: the owner chose {}",
            r.status,
            nomd_core::Choice::letter(*i)
        ),
        nomd_core::OwnerAnswer::Other(_) => format!(
            "#{id} -> {}: the owner wants something else (in its body); make the proposal \
             again with it",
            r.status
        ),
        nomd_core::OwnerAnswer::Release(_) => format!(
            "#{id} -> {}: released by the owner, who had told it to wait (the release is in its \
             body)",
            r.status
        ),
    };
    if !r.waiting.is_empty() {
        let ids: Vec<String> = r.waiting.iter().map(|n| format!("#{n}")).collect();
        line.push_str(&format!(
            "\nwaiting on it: {} (they start once #{id} is done)",
            ids.join(", ")
        ));
    }
    line
}

/// What became of item `id`, in review, after a status change to `to`
/// other than done or awaiting_owner (#553). Returned (in_progress or
/// open), where it went: back in progress to the conversation that
/// submitted it, or open, in the to-do list, or out of it while it waits
/// on another item: while any task, bug or debt, neither done nor
/// discarded, blocks it or is under it, as the to-do list reads it. Said
/// that way, not as the ways the wait ends: the list reads the links,
/// parents, kinds and statuses as they are now, all at once, so an item
/// that both blocks it and is under it still holds it with one of the
/// two relations left, but only while it is a task, bug or debt, neither
/// done nor discarded; done, discarded, or made a decision or note, it no
/// longer holds it, both relations intact.
/// Only where it went: never that start takes it, which start without an
/// id does only as the first of the list, within the worktree's focus.
/// Open, waiting or not, it says the focus of each worktree that leaves
/// it out, this one first ([`Store::focus_leaving_out`]): `todo` and
/// `start` without an id there do not see it. Waiting, also that they
/// leave it out even once the wait ends, and that `todo` with all topics,
/// which only lifts the focus, lists it in the to-do list only then.
/// Discarded, only that: it is not returned, and nothing takes it again
/// (#625).
pub fn returned_line(s: &Store, id: i64, to: Status) -> nomd_core::Result<String> {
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
pub fn priority_line(p: &ReturnedPriority, id: i64, via: Via) -> String {
    let said = if p.before == p.given {
        format!("\npriority P{} kept for what is left", p.given)
    } else {
        format!(
            "\npriority P{} -> P{}, that of what is left",
            p.before, p.given
        )
    };
    match &p.by {
        None | Some(PriorityBy::Given) | Some(PriorityBy::Kept(None)) => said,
        Some(PriorityBy::Jev(probability)) => format!("{said}: Jev's pick ({probability:.2})"),
        Some(PriorityBy::Kept(Some(why))) => {
            format!(
                "{said}: {why}; if what is left calls for another, {}",
                set_priority(id, via)
            )
        }
    }
}

/// The call that changes item `id`'s priority, as `via` makes it.
fn set_priority(id: i64, via: Via) -> String {
    match via {
        Via::Mcp => "update_item with priority".to_owned(),
        Via::Cli => format!("nomd update {id} --priority N"),
    }
}

/// What `start` says of work returned from review (#659), after its first
/// line: the priority the return left, the one before it when the review
/// changed it, the one now when it changed since, and to reassess it,
/// since what was urgent is often what was fixed. Jev's pick (#691) is
/// said as such, with no reminder: the owner asked for Jev to decide it
/// because agents did not act on the reminder. Empty for work not returned
/// (no `review_note`).
pub fn returned_start_line(s: &Store, id: i64, via: Via) -> nomd_core::Result<String> {
    let i = s.get_item(id)?;
    if i.review_note.is_none() {
        return Ok(String::new());
    }
    let set = set_priority(id, via);
    let now = i.priority;
    let p = s.returned_priority(id)?.unwrap_or(ReturnedPriority {
        before: now,
        given: now,
        by: None,
    });
    let given = p.given;
    let since = if now == given {
        String::new()
    } else {
        format!(", P{now} now")
    };
    if let Some(PriorityBy::Jev(probability)) = p.by {
        let before = if p.before == given {
            "its priority before the review".to_owned()
        } else {
            format!("P{} before the review", p.before)
        };
        return Ok(format!(
            "returned from review at P{given}, Jev's pick for what is left ({probability:.2}), \
             {before}{since}\n"
        ));
    }
    if p.before == given && now == given {
        return Ok(format!(
            "returned from review at P{given}, its priority before the review: what was urgent \
             may be what was fixed, and what is left worth less. Reassess it ({set})\n"
        ));
    }
    let before = if p.before == given {
        "its priority before the review".to_owned()
    } else {
        format!("P{} before the review", p.before)
    };
    Ok(format!(
        "returned from review at P{given}, {before}{since}: reassess it if what is left calls \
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

/// What closing a piece of work leaves to remember (#236): notes or why
/// there are none, never both.
pub fn kept(notes: Vec<i64>, no_notes: Option<String>) -> nomd_core::Result<Option<Kept>> {
    match (notes.is_empty(), no_notes) {
        (true, None) => Ok(None),
        (false, None) => Ok(Some(Kept::Notes(notes))),
        (true, Some(why)) => Ok(Some(Kept::Nothing(why))),
        (false, Some(_)) => Err(nomd_core::Error::Invalid(
            "notes or no_notes, not both: with notes recorded, there is something to keep".into(),
        )),
    }
}

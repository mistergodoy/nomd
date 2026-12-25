//! The write of a new item, or of a review round's candidate, once its check is
//! over.

use nomd_core::render::one_line;
use nomd_core::{Item, Kind, NewItem, Store};

use super::found::Found;
use super::objective::{Act, AgentReading, Asker, below_min, decide};
use super::via::Via;

/// How many times Jev reads one new item, when others close to it in words
/// keep being created while it reads (#617): after that the creation is
/// refused, to be tried again.
pub const READINGS: usize = 3;

/// An item [`create`] wrote.
pub struct Created {
    pub id: i64,
    /// The task that puts it to the owner (#668), and who read it as
    /// diverging from the objective.
    pub asked: Option<(i64, Asker)>,
}

impl Created {
    /// What the creation of the decision says when it went to the owner
    /// (#668). Empty when it did not.
    pub fn objective_note(&self, via: Via) -> String {
        let (id, Some((task, by))) = (self.id, self.asked) else {
            return String::new();
        };
        let answer = match via {
            Via::Mcp => "set_status with choice".to_owned(),
            Via::Cli => format!("nomd answer {task} <letter>"),
        };
        let read = match by {
            Asker::Jev(p) => format!(
                "Jev reads decision #{id} as diverging from the project objective ({p:.2}): the \
                 owner settles it."
            ),
            Asker::Agent(None) => format!(
                "you read decision #{id} as diverging from the project objective: the owner \
                 settles it."
            ),
            Asker::Agent(Some(p)) => format!(
                "you read decision #{id} as diverging from the project objective, though Jev did \
                 not ({}): the owner settles it.",
                below_min(p)
            ),
            Asker::Import | Asker::Round => format!(
                "decision #{id} was not checked against the project objective: the owner \
                 settles it."
            ),
        };
        format!(
            "note: {read} Task #{task} waits on them (awaiting_owner): keep the decision, \
             discard it, or change the objective. Put the question to the owner as any other \
             (nomd web shows it too) and record the answer on #{task} ({answer}).\n"
        )
    }
}

/// Creates `new` once its check is over (#668). `read` is, for a decision
/// the judge was asked about, the project objective as the judge was
/// given it (`Some(None)`: there was none); `None` for any other item, and
/// for a decision no judge was asked about. `own` is the agent's reading
/// of a decision against the objective ([`AgentReading`]; anything else
/// leaves it aside, and so does a project with no objective). A decision
/// is written by [`Store::create_decision_with`], against the objective
/// read in the transaction that writes it (review of 64f7f76), as
/// [`decide`] makes of it: checked by the judge, refused if the objective
/// changed meanwhile, the refusal with the objective as it is when the
/// agent's reading is not of it (review of aff91a9); not checked, refused
/// without the agent's reading (`undeclared`); either, refused with a
/// reading of another version of the objective than the one it is
/// written against (review of fab0c21), and with its question to the
/// owner when the judge read it as diverging, or the agent did.
pub(super) fn create(
    store: &mut Store,
    new: NewItem,
    found: &Found,
    read: Option<Option<&str>>,
    own: Option<&AgentReading>,
    via: Via,
) -> nomd_core::Result<Created> {
    if new.kind != Kind::Decision {
        return Ok(Created {
            id: store.create_item(new)?,
            asked: None,
        });
    }
    let title = new.title.clone();
    let mut by = None;
    let (id, task) = store.create_decision_with(new, |now| {
        let ask = decide(&title, found, read, own, now, None, Act::Create, via)?;
        by = ask.as_ref().map(|(_, by)| *by);
        Ok(ask.map(|(ask, _)| ask))
    })?;
    Ok(Created {
        id,
        asked: task.zip(by),
    })
}

/// What [`create_checked`] did.
pub enum Checked {
    Created(Created),
    /// Nothing was written: these items, close to the new one in words,
    /// were created while the judge read it.
    Missed(Vec<Item>),
}

/// [`create`], unless an item the check would have asked about was created
/// while the judge read the new one ([`Found::missed`], #617), looked for
/// in the transaction that writes: the caller then has the judge read it
/// again, with candidates read again.
pub fn create_checked(
    store: &mut Store,
    new: NewItem,
    found: &Found,
    read: Option<Option<&str>>,
    own: Option<&AgentReading>,
    via: Via,
) -> nomd_core::Result<Checked> {
    store.atomically(|s| {
        let missed = found.missed(s, &new)?;
        if !missed.is_empty() {
            return Ok(Checked::Missed(missed));
        }
        create(s, new, found, read, own, via).map(Checked::Created)
    })
}

/// Why an item is not created when others close to it, `missed` the last,
/// were created each of the [`READINGS`] times the judge read it (#617).
pub fn missed_each_time(missed: &[Item]) -> String {
    let lines: String = missed
        .iter()
        .map(|i| format!("\n#{} {}: {}", i.id, i.kind, one_line(&i.title)))
        .collect();
    format!(
        "not created: each of the {READINGS} times Jev read it, another item close to it in words \
         was recorded meanwhile. Look at the last, and if it is something else, create it \
         again:{lines}"
    )
}

/// Promotes review round candidate `read` as `item` once its check is over
/// (#668: a decision that diverges from the objective is the owner's to
/// settle, a promoted one too), as [`create`] writes a new decision:
/// `found` is what the judge read of it, and `read_by_judge` the objective
/// the judge was given (`Some(None)`: there was none; `None`: no judge was
/// asked), written by [`Store::promote_candidate_with`] with [`decide`]
/// against the objective read in the transaction. Refused if the objective
/// changed while the judge read it; with no judge, every decision goes to
/// the owner ([`Asker::Round`]), as an import's does. A judge that did not
/// answer while it was given an objective is the caller's to refuse
/// ([`objective_not_run`](super::objective::objective_not_run)), by that objective, not one read again after
/// (review of 39a57ad). Another kind is promoted as it always was. Refused
/// when an item the check would have asked about was created while the
/// judge read it ([`Found::missed`], #617). Returns
/// what was made and, when the decision went to the owner, the task and
/// who asked.
pub fn promote(
    store: &mut Store,
    read: &nomd_core::rounds::Candidate,
    item: NewItem,
    found: &Found,
    read_by_judge: Option<Option<&str>>,
) -> nomd_core::Result<(nomd_core::rounds::Promoted, Option<(i64, Asker)>)> {
    let title = item.title.clone();
    let mut by = None;
    let (made, task) = store.atomically(|s| {
        if let Some(i) = found.missed(s, &item)?.first() {
            return Err(nomd_core::Error::Invalid(format!(
                "not promoted: #{} ({}: {}), close to it in words, was recorded while Jev read \
                 it. Promote again: it is checked against that one too",
                i.id,
                i.kind,
                one_line(&i.title)
            )));
        }
        s.promote_candidate_with(read, item, |now| {
            let ask = decide(
                &title,
                found,
                read_by_judge,
                None,
                now,
                None,
                Act::Promote,
                Via::Cli,
            )?;
            by = ask.as_ref().map(|(_, by)| *by);
            Ok(ask.map(|(ask, _)| ask))
        })
    })?;
    Ok((made, task.zip(by)))
}

#[cfg(test)]
mod tests;

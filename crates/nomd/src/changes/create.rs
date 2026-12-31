//! A new item: read by the judges, then written.

use nomd_core::{Item, Kind, NewItem, Store};

use super::OnStore;
use crate::kind_judge;
use crate::similar::{self, Act, AgentReading, Checked, Created, Found};
use crate::via::Via;

/// An item just created, and what the judges read of it.
pub struct CreatedItem<T> {
    created: Created,
    kind: Kind,
    parent: Option<i64>,
    found: Found,
    /// That the check for the same item did not run, and why.
    warn: String,
    second: kind_judge::Reading,
    /// What the step that wrote it read of it.
    pub read: T,
}

/// Creates the item `new` makes, once the judges read it: is it already
/// recorded, what it bears on and contradicts (#237, #238, #494), and a second
/// opinion on its kind and topic (#231). Both at once, before the item exists
/// (#314, the owner's answer of 14/12/2026): a call cancelled while they read
/// creates nothing, and the creation waits for the slower, not for both. The
/// item is checked first (#245): the judges get its title and its body, and a
/// secret in them is refused before it leaves the machine, as invalid input is
/// before a call.
///
/// `own` is the agent's reading of a decision against the project objective,
/// and `not_same_as` the items it looked at and says are something else.
/// `read` is what the caller reads of the item in the step that writes it.
pub fn create_item<S: OnStore, T>(
    mut on: S,
    new: impl FnOnce(&Store) -> NewItem,
    own: Option<&AgentReading>,
    not_same_as: &[i64],
    via: Via,
    read: impl Fn(&Store, i64) -> nomd_core::Result<T>,
) -> Result<CreatedItem<T>, S::Error> {
    let judge = similar::from_env();
    let (new, candidates, topics) = on.on(false, |s| {
        let new = new(s);
        s.check_new_item(&new)?;
        let candidates = judge
            .as_ref()
            .map(|_| similar::candidates(s, &similar::New::of(&new), None))
            .transpose()?;
        Ok((new, candidates, kind_judge::topics(s)?))
    })?;
    let (kind, parent) = (new.kind, new.parent_id);
    let ask = similar::New::of(&new);
    let mut objective = candidates.as_ref().and_then(|c| c.objective_given(kind));
    let judged = |c| {
        judge
            .as_deref()
            .zip(c)
            .map(|(judge, c)| similar::judge(judge, &ask, c))
    };
    let (mut checked, second) = kind_judge::alongside(
        kind_judge::from_env().as_deref(),
        &kind_judge::Ask {
            kind,
            title: ask.title,
            body: ask.body,
            topics: &topics,
        },
        || judged(candidates),
    );
    let mut readings = 1;
    loop {
        let against = matches!(objective, Some(Some(_)));
        let (found, warn) =
            verdict(checked, against, kind, not_same_as, via).map_err(S::refused)?;
        // A decision that diverges from the objective goes to the owner in the
        // same write (#668); with no judge, the agent's reading decides.
        let written = on.on(true, |s| {
            let objective = objective.as_ref().map(|o| o.as_deref());
            match similar::create_checked(s, new.clone(), &found, objective, own, via)? {
                Checked::Created(created) => {
                    let read = read(s, created.id)?;
                    Ok(Ok((created, read)))
                }
                Checked::Missed(items) => Ok(Err(items)),
            }
        })?;
        match written {
            Ok((created, read)) => {
                return Ok(CreatedItem {
                    created,
                    kind,
                    parent,
                    found,
                    warn,
                    second,
                    read,
                });
            }
            Err(items) if readings == similar::READINGS => {
                return Err(S::refused(similar::missed_each_time(&items)));
            }
            // Recorded while the judge read this one, by another call or
            // another process (#617): read again, with it.
            Err(_) => {
                let c = on.on(false, |s| similar::candidates(s, &ask, None))?;
                objective = c.objective_given(kind);
                checked = judged(Some(c));
                readings += 1;
            }
        }
    }
}

/// What the judge read of a new item, and that it did not read it, for the
/// answer to say. `Err`, why the item is not created: the judge reads it as
/// one already recorded, or could not read it when it was given the objective
/// to read it against (`objective`), and a decision that diverges from the
/// objective is the owner's to settle (#668).
fn verdict(
    checked: Option<Result<Found, String>>,
    objective: bool,
    kind: Kind,
    not_same_as: &[i64],
    via: Via,
) -> Result<(Found, String), String> {
    match checked {
        Some(Ok(found)) => match found.refusal(not_same_as, via) {
            Some(no) => Err(no),
            None => Ok((found, String::new())),
        },
        Some(Err(e)) if objective => Err(similar::objective_not_run(&e, Act::Create)),
        Some(Err(e)) => Ok((Found::default(), similar::not_run(kind, &e))),
        None => Ok((Found::default(), similar::unknown_judge(kind))),
    }
}

impl<T> CreatedItem<T> {
    pub fn id(&self) -> i64 {
        self.created.id
    }

    /// What the answer says under `created #N`: that the check did not run,
    /// the question to the owner (#668), what a decision contradicts (#494),
    /// what the item bears on, what it cites with no link (`cited`), then what
    /// the second opinion read. `tags`: the topics it was created with.
    pub fn notes(&self, tags: &[String], cited: &[Item], via: Via) -> String {
        let id = self.id();
        let mut notes = self.warn.clone();
        notes.push_str(&self.created.objective_note(via));
        notes.push_str(&self.found.conflicts(id, via));
        notes.push_str(&self.found.links(id, self.parent.as_slice(), via));
        notes.push_str(&similar::citation_note(
            id,
            cited,
            &self.found.suggested(),
            via,
        ));
        notes.push_str(&kind_judge::second_opinion(
            &self.second,
            id,
            self.kind,
            tags,
            via,
        ));
        notes
    }
}

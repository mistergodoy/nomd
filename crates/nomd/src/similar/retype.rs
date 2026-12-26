//! An update that makes an item a decision (#668): checked against the
//! objective before it is written.

use nomd_core::{Kind, Store};

use super::SimilarJudge;
use super::conflicts::{ConflictCheck, edited};
use super::found::Found;
use super::objective::{
    Act, AgentReading, Asker, HOLDS, Stance, Text, decide, objective_not_run, objective_reading,
    objective_unknown_judge,
};
use crate::via::Via;

/// An update that makes an item a decision (#668, review of aff91a9): the
/// item as the patch leaves it, which its check against the objective
/// reads, and the objective as it was when the update began.
pub struct Retype {
    pub title: String,
    pub body: Option<String>,
    pub objective: Option<String>,
    /// The item was discarded when the update began: the judge is not
    /// asked about it ([`retype_check`]), since the write refuses to make
    /// a discarded item a decision (review of 39a57ad; review of fc18780:
    /// with no objective too), and refuses one reopened meanwhile
    /// ([`retype`]: the judge was not asked about it).
    pub discarded: bool,
}

/// What `patch` makes of item `id`, when it makes it a decision: its kind
/// another, as [`Store::update_decision_with`] reads it in the write, a
/// discarded item's included ([`Retype::discarded`]). `None` for any
/// other update. Read under the lock, before the judge.
pub(super) fn retype_of(
    store: &Store,
    id: i64,
    patch: &nomd_core::ItemPatch,
) -> nomd_core::Result<Option<Retype>> {
    if patch.kind != Some(Kind::Decision) {
        return Ok(None);
    }
    let cur = store.get_item(id)?;
    if cur.kind == Kind::Decision {
        return Ok(None);
    }
    Ok(Some(Retype {
        title: patch.title.clone().unwrap_or(cur.title),
        body: patch.body.clone().unwrap_or(cur.body),
        objective: store.objective()?,
        discarded: cur.status == nomd_core::Status::Discarded,
    }))
}

/// What an update has the judge read before it is written: the item it makes
/// a decision ([`retype_of`]) or the edit of one ([`edited`]). With a judge
/// (`judged`) and something to ask it, a patch the write would refuse is
/// refused here, before its text goes out (#809).
pub fn before_update(
    store: &mut Store,
    id: i64,
    patch: &nomd_core::ItemPatch,
    judged: bool,
) -> nomd_core::Result<(Option<Retype>, Option<ConflictCheck>)> {
    let retyped = retype_of(store, id, patch)?;
    let edited = edited(store, id, patch, judged)?;
    let asks = edited.is_some()
        || retyped
            .as_ref()
            .is_some_and(|r| !r.discarded && r.objective.is_some());
    if judged && asks {
        store.check_update(id, patch)?;
    }
    Ok((retyped, edited))
}

/// What [`retype_check`] made of an item an update makes a decision.
pub struct CheckedRetype {
    /// The item as the update leaves it.
    pub retype: Retype,
    /// The objective the judge was given
    /// ([`Candidates::objective_given`](super::candidates::Candidates::objective_given)):
    /// with none, the judge was not asked; `None` for a discarded item too.
    pub given: Option<Option<String>>,
    /// What the judge read.
    pub found: Found,
}

impl CheckedRetype {
    /// [`objective_unknown_judge`], when there was an objective to read the
    /// item against and no judge was asked.
    pub fn unknown_judge(&self) -> String {
        if self.given.is_none() && self.retype.objective.is_some() {
            objective_unknown_judge()
        } else {
            String::new()
        }
    }
}

/// The judge's check of an item an update makes a decision ([`retype_of`]),
/// outside the lock, for [`retype`]. A check that did not run while the
/// project has an objective refuses the update ([`objective_not_run`]): a
/// decision that diverges from it is the owner's to settle, and one not
/// read against it is not made. Only the objective is asked about: the
/// item is already recorded. A discarded item is not asked about
/// ([`Retype::discarded`]).
pub fn retype_check(
    judge: Option<&dyn SimilarJudge>,
    retype: Retype,
) -> Result<CheckedRetype, String> {
    let (given, found) = match (judge, &retype.objective) {
        _ if retype.discarded => (None, Found::default()),
        (None, _) => (None, Found::default()),
        (Some(_), None) => (Some(None), Found::default()),
        (Some(judge), Some(objective)) => (
            Some(Some(objective.clone())),
            objective_reading(judge, objective, &retype.title, retype.body.as_deref())
                .map_err(|e| objective_not_run(&e, Act::Retype))?,
        ),
    };
    Ok(CheckedRetype {
        retype,
        given,
        found,
    })
}

/// Why an update that says it makes item `id` a decision (kind decision)
/// is refused when the item is one already as the update begins (#668,
/// review of fc18780): another write may have made it one since the
/// caller read it, checked with the text it had then, and the update,
/// which would be an edit of that decision (not checked against the
/// objective, #673), would write what it gives over it with no check, and
/// with no word that the conversion it asked for did not happen: the
/// agent's reading of it as becoming one (`own`) counted for nothing, its
/// versions not looked at and its divergence not asked about. An edit of
/// a decision does not give the kind: the refusal says so, but not to an
/// agent that read what the update makes of the item as diverging from the
/// objective ([`owner_first`], review of 4455366: the edit would write it
/// with no question to the owner).
fn already_a_decision(id: i64, own: Option<Stance>, via: Via) -> String {
    let head = format!(
        "not changed: item {id} is a decision already, and the update says it makes it one \
         (#668): another write may have made it one since you read it, and what the update gives \
         would be written over that decision with no check against the project objective."
    );
    if own == Some(Stance::Diverges) {
        return format!("{head} {}", owner_first(id, "You", via));
    }
    let with_reading = own.is_some();
    let without = match (via, with_reading) {
        (Via::Mcp, false) => "kind",
        (Via::Mcp, true) => "kind, objective, objective_version and item_version",
        (Via::Cli, false) => "--kind",
        (Via::Cli, true) => "--kind, --objective, --objective-version and --item-version",
    };
    let (reading, unread) = if with_reading {
        (
            " Your reading of it against the project objective counts only on an update that \
             makes an item a decision: here it would count for nothing.",
            String::new(),
        )
    } else {
        ("", format!(" {EDIT_UNCHECKED}"))
    };
    format!(
        "{head}{reading} Look at the decision as it is now; to change it, update it without \
         {without}.{unread}"
    )
}

/// What a refusal that sends an update to an edit of a decision adds when
/// the agent gave no reading of what it changes (#668, review of 4455366):
/// the edit is not checked against the objective (#673), and a change the
/// agent reads as diverging from it goes to the owner first
/// ([`owner_first`]), not to the edit.
const EDIT_UNCHECKED: &str = "An edit is not checked against the project objective: a change you \
                              read as diverging from it goes to the owner first, as a task linked \
                              to the decision waiting on them.";

/// What a refusal of an update says when the item is a decision another
/// write made, and `who` (the agent, Jev with its probability, or both)
/// read what the update makes of it as diverging from the project
/// objective (#668, review of 4455366): the update without the kind would
/// be an edit of that decision, which is neither checked against the
/// objective nor put to the owner (#673), so a divergence the update was
/// to put to them would be written with no question. The refusal does not
/// send it there, as it does an update read otherwise
/// ([`already_a_decision`]): the decision is looked at as it is, and what
/// diverges goes to the owner before it is changed, as a task linked to
/// it, waiting on them.
///
/// Review of 1c9799a: a task linked to the decision that already waits on
/// the owner spares the question only when it asks about that same change;
/// one about another change (the conversion another write put to them, an
/// earlier proposal), or only related, leaves the new divergence with no
/// question of its own. And the decision is looked at whole
/// ([`Via::show_full`]): a show of an item the conversation already got
/// brings only what changed since, not the tasks it was linked to before,
/// the question there may already be among them.
///
/// Review of 1d18ed2: the decision's links show each task by its title and
/// status only, and two tasks with one title (the question Jev or an agent
/// puts is titled for the decision, not for the change) may ask opposite
/// things: a question about another change would be taken for the one
/// about this change, and the divergence written with none of its own. So
/// whether a linked task asks about this same change is read in its
/// question, each one opened whole before deciding, not in its title.
///
/// Review of a8bebc8: the question the project itself puts when a decision is
/// recorded or made one ([`owner_question`](super::objective::owner_question))
/// asks only whether decision N holds, with alternatives about the decision as
/// it was then, and names neither its body nor any change after; read as if it
/// asked about a change of the body, it spared the question, and the diverging
/// edit went in with none about it. So the task's body is read too, the
/// project's own question is said to ask about the decision as it was, and a
/// task that cannot be confirmed to ask about this change does not spare it:
/// the change is put to the owner.
fn owner_first(id: i64, who: &str, via: Via) -> String {
    let (edit, wait) = match via {
        Via::Mcp => (
            "an update without kind",
            "set_status awaiting_owner, the question in reason and the alternatives in choices",
        ),
        Via::Cli => (
            "nomd update without --kind",
            "nomd status <that task> awaiting_owner --reason <the question> --choice <each \
             alternative>",
        ),
    };
    format!(
        "{who} read what the update makes of it as diverging from the objective: that is the \
         owner's to settle, and an edit of the decision ({edit}) is neither checked against the \
         objective nor put to them, so do not change it with one. Look at the decision as it is \
         now, whole, with its links ({}). If it diverges, or would with your change, put it to \
         them before you change it, unless a task linked to it already waits on them about this \
         same change. What such a task asks is in its question, not in the title and status the \
         decision's links show: two tasks with one title may ask opposite things. Open each task \
         linked to it that waits on them whole ({}) and read its question (asks the owner), its \
         alternatives and its body before you decide: such a task asks about your change only if \
         they say that change, what you meant to write. The question the project puts when a \
         decision is recorded or made one (Decision #{id} ...: {HOLDS}) asks whether the \
         decision as it was then holds, not about a change of it made after; nor does one about \
         another change, or one not waiting on them, ask \
         about yours. Unless you can confirm that one asks about your change, put yours to them: \
         a task ({}) that says what diverges and the change you meant, linked to the decision \
         ({}) and moved to awaiting_owner ({wait}), with the alternatives: keep the decision as \
         it is, change it so, or change the objective. Change the decision as they answer.",
        via.show_full(id),
        via.show_full("<that task>"),
        via.create(Kind::Task),
        via.link(id, "related", "<that task>"),
    )
}

/// Applies `patch` to item `id` once the check of what it makes a
/// decision is over (#668, review of aff91a9: `nomd update --kind
/// decision` and `update_item` made an open note a decision with no check,
/// one that diverges from the objective included), as [`create`](super::create::create) writes a
/// new decision: `check` is what [`retype_check`] made of it (`None`: the
/// update does not make it a decision), `own` the agent's reading. Written
/// by [`Store::update_decision_with`], with [`decide`] against the
/// objective read in the transaction. An item that became another kind
/// meanwhile, so that the update now makes it a decision unchecked, is
/// refused: try again. So is one whose title or body, as the update
/// leaves it, another write changed while the check read it (review of
/// 39a57ad: the decision would be written with a text the check did not
/// read, a divergence in it unasked), and one discarded when the check
/// began and reopened since (the judge was not asked about it). So is one
/// another write made a decision while the check read it (review of
/// abed461: the update no longer made it one, and what it gives, its text
/// included, was written over that decision with no word of the check),
/// and one that was a decision already as the update began
/// ([`already_a_decision`], review of fc18780: another write may have
/// made it one before, and the update was an edit, the agent's reading
/// taken by nothing). Neither refusal sends to an edit what the agent or
/// Jev read as diverging from the objective ([`owner_first`], review of
/// 4455366: the edit would write it with no question to the owner). The
/// agent's reading names the version of the text the update leaves
/// ([`Text`]). Returns whether anything changed and, when the decision
/// went to the owner, the task and who asked.
pub fn retype(
    store: &mut Store,
    id: i64,
    patch: nomd_core::ItemPatch,
    check: Option<&CheckedRetype>,
    own: Option<&AgentReading>,
    via: Via,
) -> nomd_core::Result<(bool, Option<(i64, Asker)>)> {
    let mut by = None;
    let (title, body) = (patch.title.clone(), patch.body.clone());
    let (changed, task) = store.update_decision_with(id, patch, |cur, now| {
        let check = match (check, cur.kind == Kind::Decision) {
            // A decision when the update began, which says it makes it
            // one (review of fc18780).
            (None, true) => {
                return Err(nomd_core::Error::Invalid(already_a_decision(
                    id,
                    own.map(|o| o.stance),
                    via,
                )));
            }
            (None, false) => {
                return Err(nomd_core::Error::Invalid(format!(
                    "not changed: item {id} changed while it was being updated, and the update \
                     now makes it a decision, which is checked against the project objective \
                     (#668). Try again."
                )));
            }
            (Some(check), true) => {
                // Read as diverging, by Jev or the agent: not to an edit,
                // which would write it unasked (review of 4455366).
                let who = match (check.found.diverges(), own.map(|o| o.stance)) {
                    (Some(p), Some(Stance::Diverges)) => Some(format!("You and Jev ({p:.2})")),
                    (Some(p), _) => Some(format!("Jev ({p:.2})")),
                    (None, Some(Stance::Diverges)) => Some("You".to_owned()),
                    (None, _) => None,
                };
                let then = match (who, own) {
                    (Some(who), _) => owner_first(id, &who, via),
                    (None, Some(_)) => {
                        "Look at the decision as it is now before you change it.".to_owned()
                    }
                    (None, None) => format!(
                        "Look at the decision as it is now before you change it. \
                         {EDIT_UNCHECKED}"
                    ),
                };
                return Err(nomd_core::Error::Invalid(format!(
                    "not changed: another write made item {id} a decision while this update was \
                     checking it against the project objective as one (#668), and what the \
                     update gives would be written over that decision with no word of the check. \
                     {then}"
                )));
            }
            (Some(check), false) => check,
        };
        if check.retype.discarded && cur.status != nomd_core::Status::Discarded {
            return Err(nomd_core::Error::Invalid(format!(
                "not changed: item {id} was reopened while it was being updated, and the update \
                 makes it a decision, which is checked against the project objective (#668). Try \
                 again."
            )));
        }
        // The text the decision is written with, as this write reads it:
        // the check's, or it was not checked.
        let leaves = (
            title.as_ref().unwrap_or(&cur.title),
            body.as_ref().unwrap_or(&cur.body),
        );
        if leaves != (&check.retype.title, &check.retype.body) {
            return Err(nomd_core::Error::Invalid(format!(
                "not changed: another write changed the title or body of item {id} while it was \
                 being checked against the project objective as a decision (#668): the check \
                 read another text than the decision would have. Try again: it is checked as it \
                 is now."
            )));
        }
        let given = check.given.as_ref().map(|o| o.as_deref());
        let text = Text {
            title: &check.retype.title,
            body: check.retype.body.as_deref(),
        };
        let ask = decide(
            &check.retype.title,
            &check.found,
            given,
            own,
            now,
            Some(text),
            Act::Retype,
            via,
        )?;
        by = ask.as_ref().map(|(_, by)| *by);
        Ok(ask.map(|(ask, _)| ask))
    })?;
    Ok((changed, task.zip(by)))
}

#[cfg(test)]
mod tests;

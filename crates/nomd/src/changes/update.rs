//! The fields of an item changed.

use nomd_core::{ItemPatch, Store};

use super::OnStore;
use crate::similar::{self, AgentReading, CheckedRetype, ConflictsRead, Created};
use crate::via::Via;

/// Applies the patch `patch` makes to item `id`, and says what it did, as
/// `via` names the calls. An item it makes a decision is checked against the
/// project objective as a new one is (#668, review of aff91a9), with the
/// agent's reading `own` ([`similar::retype`]), and a decision whose title or
/// body it changes is asked what it contradicts (#515, [`similar::edited`]).
pub fn update_item<S: OnStore>(
    mut on: S,
    id: i64,
    patch: impl FnOnce(&Store) -> nomd_core::Result<ItemPatch>,
    own: Option<&AgentReading>,
    via: Via,
) -> Result<String, S::Error> {
    let judge = similar::from_env();
    let (patch, retyped, edited) = on.on(false, |s| {
        let patch = patch(s)?;
        let (retyped, edited) = similar::before_update(s, id, &patch, judge.is_some())?;
        Ok((patch, retyped, edited))
    })?;
    let check = retyped
        .map(|r| similar::retype_check(judge.as_deref(), r))
        .transpose()
        .map_err(S::refused)?;
    let edit = edited.map(|e| e.read(judge.as_deref()));
    on.on(true, |s| {
        write(s, id, patch, check.as_ref(), edit.as_ref(), own, via)
    })
}

/// Writes `patch` to item `id` at once (#253: a tag refused leaves the fields
/// as they were), and says so: `updated #N`, with the next due date when
/// reviewed, or `#N: nothing changed`; then, for an item the patch makes a
/// decision, the note that an unknown `NOMD_KIND_JUDGE` left it with no judge
/// (#782) and the one on its question to the owner, if it went to them, what
/// an edited decision contradicts, and what a new title or body cites with no
/// link (#239). `check` and `edit` are what the judge read of the two.
fn write(
    s: &mut Store,
    id: i64,
    patch: ItemPatch,
    check: Option<&CheckedRetype>,
    edit: Option<&ConflictsRead>,
    own: Option<&AgentReading>,
    via: Via,
) -> nomd_core::Result<String> {
    let text_changed = patch.title.is_some() || patch.body.is_some();
    let reviewed = patch.reviewed;
    let before = s.get_item(id)?.text();
    let (changed, asked) = similar::retype(s, id, patch, check, own, via)?;
    if !changed {
        return Ok(format!("#{id}: nothing changed"));
    }
    let new = s.get_item(id)?;
    let head = match new.due.as_deref().filter(|_| reviewed) {
        Some(next) => format!("updated #{id}: reviewed, next due {next}"),
        None => format!("updated #{id}"),
    };
    let asked = Created { id, asked }.objective_note(via);
    let unchecked = check.map(CheckedRetype::unknown_judge).unwrap_or_default();
    let note = if text_changed {
        let cited = s.unlinked_citations(id, &new.text(), &before)?;
        let named = edit.map(ConflictsRead::named).unwrap_or_default();
        similar::citation_note(id, &cited, &named, via)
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

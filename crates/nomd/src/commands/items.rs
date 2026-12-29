//! Writing items: one created, a plan with its steps, one changed, given an image or moved from one
//! status to another.

use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use nomd_core::file_refs::file_ref;
use nomd_core::{Choice, ItemPatch, NewItem, Status, Store};

use super::{json_text, text_file};
use crate::changes::{self, PlanInput, file_refs, given, period};
use crate::cli::{AddArgs, StatusArgs, UpdateArgs};
use crate::output::{out, outln};
use crate::similar::AgentReading;
use crate::via::Via;

/// `nomd add`: the item the MCP tool create_item would make of the same
/// fields, checked and answered as that tool does ([`changes::create_item`]).
pub(super) fn add(store: &mut Store, a: AddArgs, root: &Path, cwd: &Path) -> Result<()> {
    let own = a.objective.map(|stance| AgentReading {
        stance,
        version: a.objective_version,
        item: None,
    });
    let mut new = NewItem::new(a.kind, a.title);
    new.due = a.due;
    new.every = a.every;
    new.priority = a.priority;
    new.body = match a.body_file {
        Some(path) => Some(text_file(&path)?),
        None => a.body,
    };
    new.parent_id = a.parent;
    new.permanent = a.permanent;
    new.refs = file_refs(a.files.iter().map(|f| file_ref(root, Some(cwd), f)));
    new.tags = a.tags;
    let text = new.text();
    let created = changes::create_item(
        &mut *store,
        |_| new,
        own.as_ref(),
        &a.not_same_as,
        Via::Cli,
        |_, _| Ok(()),
    )?;
    let id = created.id();
    outln!("created #{id}");
    let cited = store.unlinked_citations(id, &text, "")?;
    let tags = store.show(id)?.tags;
    out!("{}", created.notes(&tags, &cited, Via::Cli));
    Ok(())
}

/// `nomd plan` (#905): the plan the MCP tool create_plan would record of the
/// same JSON ([`changes::create_plan`]), its files too: from the root, as the
/// fields say, wherever the command runs.
pub(super) fn plan(store: &mut Store, input: Option<&Path>, root: &Path) -> Result<()> {
    let text = json_text(input, "the plan")?;
    let plan: PlanInput = serde_json::from_str(&text)
        .context("the plan is one JSON object: title, body and steps (nomd plan --help)")?;
    let file = |_: &Store, f: &str| file_ref(root, None, f);
    outln!("{}", changes::create_plan(store, plan, file, Via::Cli)?);
    Ok(())
}

/// `nomd update` (#378): the patch the MCP tool update_item would make of
/// the same fields, applied and answered as that tool does
/// ([`changes::update_item`]).
pub(super) fn update(store: &mut Store, mut a: UpdateArgs, root: &Path, cwd: &Path) -> Result<()> {
    let mut patch = ItemPatch {
        body: new_body(store, &mut a)?,
        kind: a.kind,
        title: a.title,
        priority: a.priority,
        parent_id: if a.clear_parent {
            Some(None)
        } else {
            a.parent.map(Some)
        },
        permanent: a.permanent,
        due: if a.clear_due {
            Some(None)
        } else {
            a.due.map(Some)
        },
        every: period(a.every),
        reviewed: a.reviewed,
        remove_refs: file_refs(a.remove_files),
        add_refs: file_refs(a.add_files),
        remove_tags: a.remove_tags,
        add_tags: a.add_tags,
    };
    if patch.is_empty() {
        bail!("give what changes: `nomd update --help` lists the options");
    }
    let own = a.objective.map(|stance| AgentReading {
        stance,
        version: a.objective_version,
        item: a.item_version,
    });
    let placed = |s: &Store| {
        s.place_files(a.id, &mut patch, root, Some(cwd))?;
        Ok(patch)
    };
    let done = changes::update_item(store, a.id, placed, own.as_ref(), Via::Cli)?;
    outln!("{done}");
    Ok(())
}

/// What `nomd update` does to the body, as [`ItemPatch::body`]: the text
/// given, or added after the one there with `--append`; `--clear-body` leaves
/// none.
fn new_body(store: &Store, a: &mut UpdateArgs) -> Result<Option<Option<String>>> {
    let text = match (a.body.take(), a.body_file.take()) {
        // An empty --body would clear the body by mistake (an empty
        // variable); and Windows PowerShell 5.1 drops an empty argument.
        (Some(t), _) if t.trim().is_empty() => {
            bail!("--body is empty: to remove the body, use --clear-body")
        }
        (Some(t), _) => t,
        (None, Some(path)) => text_file(&path)?,
        (None, None) => return Ok(a.clear_body.then_some(None)),
    };
    if !a.append {
        return Ok(Some(Some(text)));
    }
    // The body read, then written whole, as an agent of the MCP tool does: a
    // body changed in between is replaced (its history keeps it).
    let cur = store.get_item(a.id)?.body.unwrap_or_default();
    let (cur, text) = (cur.trim_end(), text.trim());
    Ok(Some(Some(if cur.is_empty() {
        text.to_owned()
    } else {
        format!("{cur}\n\n{text}")
    })))
}

/// Applies `patch` to item `id`, and says whether it changed anything.
fn patched(store: &mut Store, id: i64, patch: ItemPatch) -> Result<()> {
    if store.update_item(id, patch)? {
        outln!("updated #{id}");
    } else {
        outln!("#{id}: nothing changed");
    }
    Ok(())
}

/// `nomd tag`: in one write (#253), so that a tag refused keeps the ones
/// `--remove` named.
pub(super) fn tag(store: &mut Store, id: i64, add: Vec<String>, remove: Vec<String>) -> Result<()> {
    let patch = ItemPatch {
        remove_tags: remove,
        add_tags: add,
        ..Default::default()
    };
    patched(store, id, patch)
}

/// `nomd file`, in one write.
pub(super) fn file(
    store: &mut Store,
    id: i64,
    add: Vec<String>,
    remove: Vec<String>,
    root: &Path,
    cwd: &Path,
) -> Result<()> {
    let mut patch = ItemPatch {
        remove_refs: file_refs(remove),
        add_refs: file_refs(add),
        ..Default::default()
    };
    store.place_files(id, &mut patch, root, Some(cwd))?;
    patched(store, id, patch)
}

/// `nomd due`: the due date set, cleared, or moved on by a review.
pub(super) fn due(
    store: &mut Store,
    id: i64,
    date: Option<String>,
    every: Option<i64>,
    clear: bool,
    reviewed: bool,
) -> Result<()> {
    if reviewed {
        let next = store.recurring_reviewed(id)?;
        outln!("#{id}: reviewed, next due {next}");
        return Ok(());
    }
    if !clear && date.is_none() && every.is_none() {
        bail!("give a date, --every, --clear or --reviewed");
    }
    let patch = ItemPatch {
        due: if clear { Some(None) } else { date.map(Some) },
        every: period(every),
        ..Default::default()
    };
    if !store.update_item(id, patch)? {
        outln!("#{id}: nothing changed");
        return Ok(());
    }
    let i = store.get_item(id)?;
    match &i.due {
        Some(d) => {
            let period = i.every.map(|n| format!(", every {n} days"));
            outln!("#{id}: due {d}{}", period.unwrap_or_default());
        }
        None => outln!("#{id}: no due date"),
    }
    Ok(())
}

/// `nomd attach`: an image copied beside the database, and how a body names
/// it.
pub(super) fn attach(store: &mut Store, id: i64, file: &Path) -> Result<()> {
    let name = store.attach_image(id, file)?;
    outln!("#{id}: image {name}");
    let alt = file.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    outln!("in the body: ![{alt}]({name})");
    Ok(())
}

/// `nomd status`: the move the MCP tool set_status would make with the same
/// options, answered as that tool does. An option left empty is not given,
/// and one given with a status it does not go with is refused by name
/// (#315).
pub(super) fn status(store: &mut Store, a: StatusArgs) -> Result<()> {
    let (id, to) = (a.id, a.status);
    let (reason, summary) = (given(a.reason), given(a.summary));
    let (reason, summary) = (reason.as_deref(), summary.as_deref());
    let no_notes = given(a.no_notes);
    let closing = matches!(to, Status::Done | Status::Review);
    if reason.is_some() && closing {
        bail!(
            "--reason is only accepted with blocked, awaiting_owner or discarded (or \
             in_progress or open, returning work from review), not {to}"
        );
    }
    if !a.choices.is_empty() && to != Status::AwaitingOwner {
        bail!("--choice is only accepted with awaiting_owner, not {to}");
    }
    if !a.waits.is_empty() && to != Status::AwaitingOwner {
        bail!("--wait is only accepted with awaiting_owner, not {to}");
    }
    if a.priority.is_some() && !matches!(to, Status::InProgress | Status::Open) {
        bail!(
            "--priority is only accepted returning work from review (in_progress or open, \
             with --reason), not {to}; to change it otherwise, nomd update {id} --priority N"
        );
    }
    let before = store.get_item(id)?;
    if closing {
        let kept = changes::kept(a.notes, no_notes)?;
        let (done, note) = changes::close(store, &before, to, summary, kept.as_ref(), Via::Cli)?;
        outln!("{done}");
        out!("{note}");
    } else if summary.is_some() || !a.notes.is_empty() || no_notes.is_some() {
        bail!("--summary, --note and --no-notes are only accepted with done or review");
    } else if to == Status::AwaitingOwner {
        let choices = a.choices.iter().map(|c| changes::choice_from_line(c));
        let choices = with_waits(choices, &a.waits)?;
        store.ask_owner(id, reason.unwrap_or(""), &choices)?;
        outln!("#{id} -> {to}");
    } else {
        let back = changes::return_of(&mut *store, id, to, a.priority, reason)?;
        let done = changes::moved(store, &before, to, reason, back.as_ref(), Via::Cli)?;
        outln!("{done}");
    }
    Ok(())
}

/// The alternatives of `nomd status awaiting_owner`, those whose letters
/// `--wait` gives marked as deferring the item (#595).
fn with_waits(choices: impl Iterator<Item = Choice>, waits: &[String]) -> Result<Vec<Choice>> {
    let mut choices: Vec<Choice> = choices.collect();
    let last = Choice::letter(choices.len().clamp(1, 26) - 1);
    for w in waits {
        let c = Choice::index(w)
            .and_then(|i| choices.get_mut(i))
            .ok_or_else(|| {
                anyhow!(
                    "--wait takes the letter of one of the alternatives given with --choice \
                     (a to {last}), not {w:?}"
                )
            })?;
        c.wait = true;
    }
    Ok(choices)
}

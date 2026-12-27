//! `nomd branch`: the branches with writes in the database, and what becomes
//! of them.

use std::path::Path;

use anyhow::{Result, bail};
use nomd_core::branch::{DiscardPlan, Verdict};
use nomd_core::{Store, git, render};

use crate::cli::BranchCommand;
use crate::output::outln;

/// `nomd branch`, for the repository that `dir` is in.
pub(super) fn run(store: &mut Store, command: BranchCommand, dir: &Path) -> Result<()> {
    match command {
        BranchCommand::Ls => list(store, dir)?,
        BranchCommand::Merged { name } => {
            store.merge_branch(&name)?;
            outln!("{name}: merged; its writes are definitive");
        }
        BranchCommand::Discard { name, yes } => discard(store, &name, yes)?,
        BranchCommand::Base { name } => base(store, dir, name.as_deref())?,
    }
    Ok(())
}

/// `nomd branch ls`: the branches with writes, and what became of each in the
/// repository that `dir` is in.
fn list(store: &Store, dir: &Path) -> Result<()> {
    let list = store.list_branches()?;
    if list.is_empty() {
        outln!(
            "(no branches with writes; base: {})",
            store.base_branch().unwrap_or("-")
        );
        return Ok(());
    }
    outln!("base: {}", store.base_branch().unwrap_or("-"));
    let review = match git::info(dir) {
        Some(g) => store.review_branches(&g.toplevel)?,
        None => Vec::new(),
    };
    for b in list {
        let verdict = review
            .iter()
            .find(|(r, _)| r.name == b.name)
            .map(|(_, v)| match v {
                Verdict::Merged { .. } => {
                    "  → merged in the repository: nomd verify --fix marks it".to_owned()
                }
                Verdict::Landed { .. } => {
                    "  → squash- or rebase-merged: nomd verify --fix marks it".to_owned()
                }
                Verdict::Pending => String::new(),
                Verdict::Renamed { to } => format!("  → renamed to {to}: follows it"),
                Verdict::Gone { .. } => {
                    "  → gone and not merged: squash-merged or abandoned? merged | discard"
                        .to_owned()
                }
            })
            .unwrap_or_default();
        let when = b
            .resolved_at
            .as_deref()
            .map(|r| format!(" {}", render::time(r)))
            .unwrap_or_default();
        // Nothing is pending on a branch already merged or discarded (#850).
        let pending = if b.state == "active" { "pending " } else { "" };
        outln!(
            "{:<24} {:<9}{when}  {} {pending}event(s){verdict}",
            b.name,
            b.state,
            b.events
        );
    }
    Ok(())
}

/// `nomd branch discard`: what would be undone, and with `yes` undoes it.
fn discard(store: &mut Store, name: &str, yes: bool) -> Result<()> {
    if !yes {
        let plan = store.discard_plan(name)?;
        say_plan(&plan);
        outln!("\nnothing changed yet: nomd branch discard {name} --yes applies it");
        return Ok(());
    }
    let done = store.discard_branch(name)?;
    say_plan(&done);
    outln!("\n{name}: discarded");
    Ok(())
}

/// What is undone with a branch, and what is kept.
fn say_plan(p: &DiscardPlan) {
    if p.is_empty() {
        outln!("nothing to revert on {}", p.branch);
        return;
    }
    if !p.discard.is_empty() {
        outln!("discarded (created on {}):", p.branch);
        for i in &p.discard {
            outln!("  {}", render::item_line(i));
        }
    }
    if !p.restore.is_empty() {
        outln!("restored:");
        for c in &p.restore {
            outln!(
                "  #{} {}: {} -> {}",
                c.item,
                c.field,
                c.from.as_deref().unwrap_or("-"),
                c.to.as_deref().unwrap_or("-")
            );
        }
    }
    if !p.links.is_empty() {
        outln!("links:");
        for l in &p.links {
            let what = if l.recreate { "recreate" } else { "remove" };
            outln!("  {what} #{} {} #{}", l.src, l.kind, l.dst);
        }
    }
    if !p.kept_items.is_empty() || !p.kept_rules.is_empty() {
        outln!("kept (came from {}; review them):", p.branch);
        for i in &p.kept_items {
            outln!("  {}", render::item_line(i));
        }
        for (id, text) in &p.kept_rules {
            outln!("  R{id}: {text}");
        }
    }
    if !p.handoffs.is_empty() {
        outln!(
            "handoffs pending again (taken over or closed on {}):",
            p.branch
        );
        for id in &p.handoffs {
            outln!("  session {id}");
        }
    }
    if !p.conflicts.is_empty() {
        outln!("conflicts (left as they are):");
        for c in &p.conflicts {
            outln!("  {c}");
        }
    }
}

/// `nomd branch base`: the base, or with `name` set it (#269). In a
/// repository, a name that is no branch of it (local or of a remote) is
/// refused: a typo would leave every write pending.
fn base(store: &mut Store, dir: &Path, name: Option<&str>) -> Result<()> {
    let Some(name) = name.map(str::trim) else {
        outln!("base branch: {}", store.base_branch().unwrap_or("-"));
        return Ok(());
    };
    if store.base_branch() == Some(name) {
        outln!("base branch: {name} (unchanged)");
        return Ok(());
    }
    if let Some(g) = git::info(dir)
        && git::head_commit(&g.toplevel).is_some()
        && !git::branch_exists(&g.toplevel, name)
    {
        bail!("{name} is not a branch of this repository (local or of a remote)");
    }
    let pending = store
        .list_branches()?
        .into_iter()
        .find(|b| b.name == name && b.state == "active")
        .map_or(0, |b| b.events);
    let old = store.base_branch().map(str::to_owned);
    store.set_base_branch(name)?;
    match old {
        Some(old) => outln!("base branch: {name} (was {old})"),
        None => outln!("base branch: {name}"),
    }
    if pending > 0 {
        outln!("{pending} pending event(s) written on {name} are definitive now");
    }
    Ok(())
}

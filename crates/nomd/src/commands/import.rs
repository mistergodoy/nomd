//! `nomd import-md`: the entries of markdown files, recorded as items.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use nomd_core::Store;
use nomd_core::context::START_BUDGET;
use nomd_core::file_refs::source_path;
use nomd_core::import::{Entry, ImportReport, classify, describe, parse};

use super::read_whole;
use crate::output::{out, outln};
use crate::similar::{self, SimilarJudge};

/// `nomd import-md`. Each file is recorded by its path from `root`, the
/// project's (`location::root`; the database's, #455), however it was
/// given from `cwd` (#352).
pub(super) fn run(
    store: &mut Store,
    root: &Path,
    cwd: &Path,
    paths: &[PathBuf],
    apply: bool,
) -> Result<()> {
    let files = files_to_import(paths)?;
    if files.is_empty() {
        outln!("(no markdown files)");
        return Ok(());
    }
    let judge = similar::from_env();
    let mut unchecked = false;
    for file in files {
        let text = read_whole(&file)?;
        let source = source_path(root, cwd, &file);
        let path = Path::new(&source);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or(name);
        let class = classify(&source);
        let entries = parse(class, stem, &text);
        outln!("{source} ({class:?}): {} entr(ies)", entries.len());
        out!("{}", describe(&entries));
        if apply {
            let r = import(store, judge.as_deref(), &source, &entries)?;
            unchecked |= judge.is_none() && !r.asked.is_empty();
            say_imported(&r, judge.is_some());
        }
    }
    // Once for the whole import (#782).
    if unchecked {
        out!("{}", similar::objective_unknown_judge());
    }
    if !apply {
        outln!("\nnothing written yet: add --apply. The .md files are never changed or deleted.");
    }
    Ok(())
}

/// Files to import: the paths given, and the `*.md` of directories given
/// (without README, CHANGELOG, LICENSE, CONTRIBUTING).
fn files_to_import(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(p)
                .with_context(|| format!("reading {}", p.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| {
                    let name = f
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_lowercase();
                    f.is_file()
                        && name.ends_with(".md")
                        && !["readme", "changelog", "license", "contributing"]
                            .iter()
                            .any(|s| name.starts_with(s))
                })
                .collect();
            found.sort();
            out.extend(found);
        } else if p.is_file() {
            out.push(p.clone());
        } else {
            bail!("{} does not exist", p.display());
        }
    }
    Ok(out)
}

/// Imports the entries of one file. While the project has an objective, the judge
/// of a creation reads each decision against it before it is written, as a new one
/// (#668); with no judge, nothing reads it: it is written with a question to the
/// owner, who reads it after (#782).
fn import(
    store: &mut Store,
    judge: Option<&dyn SimilarJudge>,
    source: &str,
    entries: &[Entry],
) -> nomd_core::Result<ImportReport> {
    let mut check = |objective: &str, title: &str, body: Option<&str>| match judge {
        Some(j) => similar::objective_check(j, objective, title, body),
        None => Ok(Some(similar::import_question(objective, title))),
    };
    store.import_entries(source, entries, Some(&mut check))
}

/// What the import of one file recorded, and what it left to the owner; `judged`
/// tells whether a judge read its decisions.
fn say_imported(r: &ImportReport, judged: bool) {
    let brief = if r.brief { ", the brief" } else { "" };
    outln!(
        "  imported: {} item(s), {} rule(s), {} handoff(s){brief}; {} already there; \
         {} closed as checked",
        r.items,
        r.rules,
        r.handoffs,
        r.skipped,
        r.closed
    );
    if !r.left_open.is_empty() {
        outln!(
            "  checked but left open (work closes after what it waits on; import \
             again once that is closed):"
        );
        for l in &r.left_open {
            outln!("    #{} {}: {}", l.id, l.title, l.waits_on);
        }
    }
    for n in &r.as_notes {
        outln!(
            "  the {} is kept as note #{}: with the brief and the pending handoffs it \
             would pass the {} tokens the start of every session reads whole",
            n.what,
            n.id,
            START_BUDGET
        );
    }
    for (decision, task) in &r.asked {
        let read = if judged {
            format!("Jev reads decision #{decision} as diverging from the project objective")
        } else {
            format!(
                "decision #{decision} was not checked against the project objective: no judge \
                 runs here (Jev, with TYPESAFE_API_KEY, and NOMD_KIND_JUDGE unset or jev), and \
                 with none every imported decision goes to the owner"
            )
        };
        outln!(
            "  {read}: the owner settles it. Task #{task} waits on them (awaiting_owner): \
             keep the decision, discard it, or change the objective (nomd answer {task} \
             <letter>)"
        );
    }
}

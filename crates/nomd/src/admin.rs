//! Maintenance commands: `verify`, `branch`, `backup`, `export`, `md scan`
//! (with the note on Claude Code's auto memory `init --hooks` ends with),
//! `import-md` and `stats`, and how the CLI and the web page show time.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local};
use nomd_core::branch::{DiscardPlan, Verdict};
use nomd_core::import::{classify, describe, parse, source_path};
use nomd_core::metrics::JudgeStats;
use nomd_core::session_log::JudgeOutcome;
use nomd_core::verify::{Severity, VerifyOptions};
use nomd_core::{Store, db, git, render};

use crate::output::{out, outln};

/// `2026-12-05T21:04:00Z` → `2026-12-05 18:04` in the local time zone.
pub fn local_time(t: &str) -> String {
    DateTime::parse_from_rfc3339(t).map_or_else(
        |_| t.to_owned(),
        |d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string(),
    )
}

pub fn verify(store: &mut Store, cwd: &Path, fix: bool, quick: bool) -> Result<()> {
    let repo = git::info(cwd).map(|g| g.toplevel);
    let findings = store.verify(repo.as_deref(), VerifyOptions { full: !quick, fix })?;
    if findings.is_empty() {
        outln!("ok: no problems found");
        return Ok(());
    }
    // What --fix does about each finding (#383): made the repair, failed
    // at it (and why, #585), or would make it. A finding with no repair
    // has no mark.
    for f in &findings {
        let mark = match (&f.repair_error, f.fixed, f.fixable) {
            (Some(why), ..) => format!("  (repair failed: {why})"),
            (None, true, _) => "  (fixed)".to_owned(),
            (None, false, true) => "  (fixable)".to_owned(),
            (None, false, false) => String::new(),
        };
        outln!("{:<7} [{}] {}{mark}", f.severity, f.check, f.message);
    }
    if !fix && findings.iter().any(|f| f.fixable) {
        outln!("\n--fix makes the safe repairs: the findings marked (fixable)");
    }
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error && !f.fixed)
        .count();
    let failed = findings.iter().filter(|f| f.repair_error.is_some()).count();
    match (errors, failed) {
        (0, 0) => Ok(()),
        (e, 0) => bail!("{e} error(s) found"),
        (0, n) => bail!("{n} repair(s) failed"),
        (e, n) => bail!("{e} error(s) found; {n} repair(s) failed"),
    }
}

/// `nomd branch base`: the base, or with `name` set it (#269). In a
/// repository, a name that is no branch of it (local or of a remote) is
/// refused: a typo would leave every write pending.
pub fn base(store: &mut Store, cwd: &Path, name: Option<&str>) -> Result<()> {
    let Some(name) = name.map(str::trim) else {
        outln!("base branch: {}", store.base_branch().unwrap_or("-"));
        return Ok(());
    };
    if store.base_branch() == Some(name) {
        outln!("base branch: {name} (unchanged)");
        return Ok(());
    }
    if let Some(g) = git::info(cwd)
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

pub fn branches(store: &Store, cwd: &Path) -> Result<()> {
    let list = store.list_branches()?;
    if list.is_empty() {
        outln!(
            "(no branches with writes; base: {})",
            store.base_branch().unwrap_or("-")
        );
        return Ok(());
    }
    outln!("base: {}", store.base_branch().unwrap_or("-"));
    let review = match git::info(cwd) {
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
        outln!(
            "{:<24} {:<9}{when}  {} pending event(s){verdict}",
            b.name,
            b.state,
            b.events
        );
    }
    Ok(())
}

fn print_plan(p: &DiscardPlan) {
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

pub fn discard(store: &mut Store, name: &str, yes: bool) -> Result<()> {
    if !yes {
        let plan = store.discard_plan(name)?;
        print_plan(&plan);
        outln!("\nnothing changed yet: nomd branch discard {name} --yes applies it");
        return Ok(());
    }
    let done = store.discard_branch(name)?;
    print_plan(&done);
    outln!("\n{name}: discarded");
    Ok(())
}

/// `nomd export`: the whole database as text, into file `out`.
pub fn export(store: &Store, out: Option<&Path>) -> Result<()> {
    let text = nomd_core::export::export(store)?;
    match out {
        Some(path) => {
            std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
            outln!("exported to {}", path.display());
        }
        None => out!("{text}"),
    }
    Ok(())
}

pub fn backup(store: &Store, list: bool, keep: usize) -> Result<()> {
    let conn = store.connection();
    let dir = db::backup_dir(conn).context("this database has no file")?;
    if list {
        let mut files: Vec<PathBuf> = if dir.is_dir() {
            std::fs::read_dir(&dir)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "db"))
                .collect()
        } else {
            Vec::new()
        };
        files.sort();
        if files.is_empty() {
            outln!("(no backups in {})", dir.display());
        }
        for f in files {
            let size = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            outln!("{}  {} KB", f.display(), size.div_ceil(1024));
        }
        return Ok(());
    }
    let file = db::backup(conn, "manual", keep)?;
    outln!("backup: {}", file.display());
    Ok(())
}

/// Files to import: the paths given, and the `*.md` of directories given
/// (without README, CHANGELOG, LICENSE, CONTRIBUTING).
fn md_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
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

/// Claude Code's folder: `CLAUDE_CONFIG_DIR`, or `~/.claude`.
fn claude_config_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    var("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| {
        var("USERPROFILE")
            .or_else(|| var("HOME"))
            .map(|h| PathBuf::from(h).join(".claude"))
    })
}

/// For the end of `nomd init --hooks`, which turns Claude Code's auto
/// memory off: what it already wrote for the project at `root` and is not
/// in the archive yet, and how to convert it (#702). `None` with nothing.
pub fn memory_note(store: &Store, root: &Path) -> Result<Option<String>> {
    use nomd_core::mdarchive::{self, Action};
    let Some(config) = claude_config_dir() else {
        return Ok(None);
    };
    let mut found = Vec::new();
    mdarchive::scan_memory(store, &config, root, &[], &mut found)?;
    let left: Vec<_> = found
        .iter()
        .filter(|f| !matches!(f.action, Action::Keep(_) | Action::Empty))
        .collect();
    let Some(dir) = left
        .first()
        .and_then(|f| f.path.rfind("/memory/").map(|at| &f.path[..at + 7]))
    else {
        return Ok(None);
    };
    Ok(Some(format!(
        "Claude Code's auto memory of this project has {} markdown file(s) that sessions no longer \
         load ({dir}): `nomd md scan` lists them with the project's own, and `nomd md scan \
         --apply` archives them all for the agent to convert (the memory is copied, its files \
         stay where they are)",
        left.len()
    )))
}

/// `nomd md scan`: the inventory of the worktree's markdown files and of
/// Claude Code's auto memory of the project (#702), and with `apply` the
/// archive of those to convert (#133).
pub fn md_scan(
    store: &mut Store,
    root: &Path,
    archive: &Path,
    exclude: &[String],
    apply: bool,
) -> Result<()> {
    use nomd_core::mdarchive::{self, Action};
    use nomd_core::mdrefs;
    let mut found = mdarchive::scan(store, root, exclude)?;
    if let Some(config) = claude_config_dir() {
        mdarchive::scan_memory(store, &config, root, exclude, &mut found)?;
    }
    if found.is_empty() {
        outln!("(no markdown files in {})", root.display());
        return Ok(());
    }
    let shown: Vec<String> = found
        .iter()
        .map(|f| match &f.link {
            Some(to) => format!("{} -> {to}", f.path),
            None => f.path.clone(),
        })
        .collect();
    let width = shown.iter().map(String::len).max().unwrap_or(4).max(4);
    outln!(
        "{:<width$}  {:>6}  {:>5}  {:<12}  action",
        "path",
        "lines",
        "parts",
        "sha256"
    );
    for (f, path) in found.iter().zip(&shown) {
        let action = match &f.action {
            Action::Archive => "archive, to convert".to_owned(),
            Action::Duplicate(of) => format!("archive, duplicate of {of}"),
            Action::Empty => "archive, empty: nothing to convert".to_owned(),
            Action::Keep(why) => format!("keep: {why}"),
        };
        let action = match (&f.memory, &f.action) {
            (Some(_), Action::Keep(_)) | (None, _) => action,
            (Some(_), _) => format!("{action} (a copy)"),
        };
        outln!(
            "{path:<width$}  {:>6}  {:>5}  {:<12}  {action}",
            f.lines,
            f.parts,
            &f.sha256[..12]
        );
    }
    let to_archive = |f: &&mdarchive::Found| !matches!(f.action, Action::Keep(_));
    let copying = found
        .iter()
        .filter(to_archive)
        .filter(|f| f.memory.is_some())
        .count();
    let moving = found.iter().filter(to_archive).count() - copying;
    if moving + copying == 0 {
        outln!("\nnothing to archive.");
        return Ok(());
    }
    if found
        .iter()
        .any(|f| f.link.is_some() && !matches!(f.action, Action::Keep(_)))
    {
        outln!(
            "\na symbolic link (->) is archived by the content it points to: the link leaves \
             the worktree, and what it points to stays unless it is archived on its own line."
        );
    }
    if copying > 0 {
        outln!(
            "\n{copying} file(s) of Claude Code's auto memory of this project (~/.claude/projects/) \
             are copied, and stay where they are; leave them out with --exclude \"~/**\"."
        );
    }
    // Before anything moves (#701).
    let refs = mdrefs::of_scan(root, &found);
    out!("{}", mdrefs::text(refs.as_ref()));
    if !apply {
        outln!(
            "\nnothing moved yet: add --apply to move {moving} file(s){} to {}. \
             Keep one where it is with --exclude GLOB.",
            and_copies(copying),
            archive.display()
        );
        return Ok(());
    }
    let rows = mdarchive::archive_files(store, root, archive, &found)?;
    let pending = rows.iter().filter(|a| a.row.status == "pending").count();
    let moved = rows
        .iter()
        .filter(|a| a.left.is_none() && !a.row.is_memory())
        .count();
    outln!(
        "\nmoved {moved} file(s){} to {} (each checked against its checksum); {pending} to convert.\n\
         The next session is told and converts them, reading each in parts; `nomd md ls` \
         follows it. Tracked files now show as deleted in `git status`: commit that once \
         converted; `nomd md restore ID` puts one back.",
        and_copies(copying),
        archive.display()
    );
    let changed = changed_since_scan(&found, &rows);
    if !changed.is_empty() {
        outln!("\nnot as the scan said (the database changed meanwhile):");
        for line in changed {
            outln!("  {line}");
        }
    }
    Ok(())
}

/// ` and copy N` for the auto memory (#702), or nothing.
fn and_copies(copying: usize) -> String {
    match copying {
        0 => String::new(),
        n => format!(" and copy {n}"),
    }
}

/// The files archived otherwise than the scan said (#474), one line each:
/// each row is decided again as it is written (a duplicate of another row,
/// or to convert), and a file may be put back meanwhile, by its row or by
/// another of its path and content, and left in the worktree. `rows` are
/// what `archive_files` returned, each as it stood under the database's
/// lock, in the order of the files of `found` it archived.
fn changed_since_scan(
    found: &[nomd_core::mdarchive::Found],
    rows: &[nomd_core::mdarchive::Archived],
) -> Vec<String> {
    use nomd_core::mdarchive::{Action, EMPTY_NOTE};
    let archived = found
        .iter()
        .filter(|f| !matches!(f.action, Action::Keep(_)));
    let id_of = |path: &str| rows.iter().find(|a| a.row.path == path).map(|a| a.row.id);
    let mut out = Vec::new();
    for (f, a) in archived.zip(rows) {
        let r = &a.row;
        let said = match &f.action {
            Action::Archive => "to convert".to_owned(),
            Action::Empty => "empty: nothing to convert".to_owned(),
            // A file archived before it by this scan, or a row already there.
            Action::Duplicate(of) => match id_of(of) {
                Some(id) => format!("duplicate of md #{id}"),
                None => format!("duplicate of {of}"),
            },
            Action::Keep(_) => continue,
        };
        let now = match (r.status.as_str(), r.duplicate_of) {
            ("restored", _) => {
                "put back meanwhile (`nomd md restore`), so left in the worktree".to_owned()
            }
            ("converted", Some(of)) => format!("duplicate of md #{of}"),
            ("converted", None) if r.note.as_deref() == Some(EMPTY_NOTE) => {
                "empty: nothing to convert".to_owned()
            }
            _ => "to convert".to_owned(),
        };
        // Put back by another row of its path and content: this one stays
        // archived with its copy, the file in the worktree.
        let now = match a.left {
            Some(by) if by != r.id => {
                format!("{now}, its file left in the worktree: put back meanwhile as md #{by}")
            }
            _ => now,
        };
        if now != said {
            out.push(format!(
                "md #{} {}: {now} (the scan said {said})",
                r.id, r.path
            ));
        }
    }
    out
}

/// `nomd import-md`. Each file is recorded by its path from `root`, the
/// project's (`location::root`; the database's, #455), however it was
/// given from `cwd` (#352).
pub fn import_md(
    store: &mut Store,
    root: &Path,
    cwd: &Path,
    paths: &[PathBuf],
    apply: bool,
) -> Result<()> {
    let files = md_files(paths)?;
    if files.is_empty() {
        outln!("(no markdown files)");
        return Ok(());
    }
    // While the project has an objective, the judge of a creation reads
    // each decision against it before it is written, as a new one (#668);
    // with no judge, nothing reads it: each one is written with a question
    // to the owner, who reads it after (the owner's answer of 20/12/2026;
    // review of abed461: not that each one is checked before it is
    // written).
    let judge = crate::similar::from_env();
    let mut unchecked = false;
    for file in files {
        let raw = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        // UTF-16 read as text; what does not read whole is refused, never
        // imported with letters lost (#351).
        let nomd_core::mdarchive::Text { text, lost } = nomd_core::mdarchive::decode(&raw);
        if let Some(why) = lost {
            bail!("{}: {why}; save it as UTF-8", file.display());
        }
        let source = source_path(root, cwd, &file);
        let path = Path::new(&source);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or(name);
        let class = classify(&source);
        let entries = parse(class, stem, &text);
        outln!("{source} ({class:?}): {} entr(ies)", entries.len());
        out!("{}", describe(&entries));
        if apply {
            let r = match &judge {
                Some(j) => {
                    let mut check = |objective: &str, title: &str, body: Option<&str>| {
                        crate::similar::objective_check(j.as_ref(), objective, title, body)
                    };
                    store.import_entries(&source, &entries, Some(&mut check))?
                }
                None => {
                    let mut ask = |objective: &str, title: &str, _: Option<&str>| {
                        Ok::<_, String>(Some(crate::similar::import_question(objective, title)))
                    };
                    store.import_entries(&source, &entries, Some(&mut ask))?
                }
            };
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
                    nomd_core::context::START_BUDGET
                );
            }
            let read = |d: i64| match &judge {
                Some(_) => {
                    format!("Jev reads decision #{d} as diverging from the project objective")
                }
                None => format!(
                    "decision #{d} was not checked against the project objective: no judge runs \
                     here (Jev, with TYPESAFE_API_KEY, and NOMD_KIND_JUDGE unset or jev), and \
                     with none every imported decision goes to the owner"
                ),
            };
            unchecked |= judge.is_none() && !r.asked.is_empty();
            for (decision, task) in &r.asked {
                outln!(
                    "  {}: the owner settles it. Task #{task} waits on them (awaiting_owner): \
                     keep the decision, discard it, or change the objective (nomd answer {task} \
                     <letter>)",
                    read(*decision)
                );
            }
        }
    }
    // Once for the whole import (#782).
    if unchecked {
        out!("{}", crate::similar::objective_unknown_judge());
    }
    if !apply {
        outln!("\nnothing written yet: add --apply. The .md files are never changed or deleted.");
    }
    Ok(())
}

pub fn stats(store: &Store, limit: usize, baseline: &[PathBuf]) -> Result<()> {
    use nomd_core::context::{DEFAULT_COUNTER, TokenCounter};

    let sessions = store.session_stats(limit)?;
    if sessions.is_empty() {
        outln!("(no sessions with context yet)");
    } else {
        outln!(
            "{:>7}  {:<16}  {:>6} {:>6} {:>6} {:>5}  {:>7}  {:>5} {:>4} {:>4} {:>5} {:>4}",
            "session",
            "started",
            "start",
            "prompt",
            "pulled",
            "other",
            "prompts",
            "items",
            "hit",
            "read",
            "noise",
            "miss"
        );
        for s in &sessions {
            outln!(
                "{:>7}  {:<16}  {:>6} {:>6} {:>6} {:>5}  {:>7}  {:>5} {:>4} {:>4} {:>5} {:>4}",
                s.session_id,
                render::time(&s.started_at),
                s.start_tokens,
                s.prompt_tokens,
                s.pulled_tokens,
                s.other_tokens,
                s.prompts_with_context,
                s.injected,
                s.hits,
                s.read,
                s.noise,
                s.misses
            );
        }
        let n = sessions.len() as f64;
        let sum = |f: fn(&nomd_core::metrics::SessionStats) -> i64| -> i64 {
            sessions.iter().map(f).sum()
        };
        let (injected, hits, read, noise, misses) = (
            sum(|s| s.injected),
            sum(|s| s.hits),
            sum(|s| s.read),
            sum(|s| s.noise),
            sum(|s| s.misses),
        );
        let pct = |a: i64| {
            if injected == 0 {
                "-".to_owned()
            } else {
                format!("{:.0}%", 100.0 * a as f64 / injected as f64)
            }
        };
        outln!(
            "\n{} session(s): ~{:.0} tokens of context per session; of {injected} items given, \
             {} changed ({}), {} read ({}), {} noise ({}); {misses} looked up without being given",
            sessions.len(),
            sum(|s| s.tokens()) as f64 / n,
            hits,
            pct(hits),
            read,
            pct(read),
            noise,
            pct(noise),
        );
        // The judge's failures count apart from what it filtered (#291).
        let failed = sum(|s| s.prompts_judge_failed);
        if failed > 0 {
            outln!(
                "relevance judge: failed on {failed} of {} message(s) with context; what it was \
                 to decide on went in unfiltered (signal judge_failed)",
                sum(|s| s.prompts_with_context),
            );
        }
        // What it did on every message, by the hook's calls (#503).
        let mut judge = JudgeStats::default();
        for s in &sessions {
            judge.merge(&s.judge);
        }
        if let Some(line) = judge_line(judge) {
            outln!("{line}");
        }
        // Subagents get no context: their share stays apart (#150).
        let subagents = sum(|s| s.subagents);
        if subagents > 0 {
            outln!(
                "subagents: {subagents} (not in the numbers above), ~{} tokens, {} item(s) pulled",
                sum(|s| s.subagent_tokens),
                sum(|s| s.subagent_pulls),
            );
        }

        // By signal: an item brought by two signals counts under both.
        let mut by_signal: std::collections::BTreeMap<_, nomd_core::metrics::SignalCounts> =
            Default::default();
        for s in &sessions {
            for (signal, o) in &s.by_signal {
                let t = by_signal.entry(*signal).or_default();
                t.given += o.given;
                t.hits += o.hits;
                t.read += o.read;
                t.noise += o.noise;
            }
        }
        if !by_signal.is_empty() {
            outln!(
                "\n{:<15} {:>5} {:>4} {:>4} {:>5} {:>6}",
                "signal",
                "items",
                "hit",
                "read",
                "noise",
                "noise%"
            );
            for (signal, o) in &by_signal {
                let name = signal.map_or("(not recorded)", |s| s.as_str());
                outln!(
                    "{:<15} {:>5} {:>4} {:>4} {:>5} {:>5.0}%",
                    name,
                    o.given,
                    o.hits,
                    o.read,
                    o.noise,
                    100.0 * o.noise as f64 / o.given as f64
                );
            }
            outln!("(an item brought by more than one signal counts under each)");
        }
    }
    if !baseline.is_empty() {
        let mut total = 0;
        for f in baseline {
            let text =
                std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?;
            let t = DEFAULT_COUNTER.tokens(&text);
            outln!("baseline {}: ~{t} tokens", f.display());
            total += t;
        }
        outln!("baseline: ~{total} tokens loaded every session (and every message, if re-read)");
    }
    Ok(())
}

/// The relevance judge over the messages recorded with what it did on them
/// (#503); `None` when there is none.
fn judge_line(mut judge: JudgeStats) -> Option<String> {
    let total: i64 = judge.messages.values().sum();
    if total == 0 {
        return None;
    }
    let n = |o| judge.count(o);
    let mut line = format!(
        "relevance judge by message ({total} recorded): answered {} (kept {} of {} entries), \
         failed {}, no time left {}, nothing to ask {}, no judge {}",
        n(JudgeOutcome::Answered),
        judge.kept,
        judge.asked,
        n(JudgeOutcome::Failed),
        n(JudgeOutcome::Declined),
        n(JudgeOutcome::Idle),
        n(JudgeOutcome::NoJudge),
    );
    judge.waits.sort_unstable();
    if let Some(longest) = judge.waits.last() {
        let secs = |ms: i64| ms as f64 / 1000.0;
        line.push_str(&format!(
            "; waited for it: median {:.1} s, longest {:.1} s",
            secs(judge.waits[judge.waits.len() / 2]),
            secs(*longest)
        ));
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::changed_since_scan;
    use nomd_core::mdarchive::{Action, Archived, EMPTY_NOTE, Found, MdFile};

    fn found(path: &str, action: Action) -> Found {
        Found {
            path: path.to_owned(),
            bytes: 1,
            lines: 1,
            sha256: "0".repeat(64),
            parts: 1,
            action,
            link: None,
            memory: None,
        }
    }

    fn row(id: i64, path: &str, status: &str, duplicate_of: Option<i64>) -> MdFile {
        MdFile {
            id,
            path: path.to_owned(),
            sha256: "0".repeat(64),
            bytes: 1,
            lines: 1,
            parts: 1,
            archive_path: String::new(),
            archived_at: String::new(),
            status: status.to_owned(),
            parts_read: Vec::new(),
            duplicate_of,
            done_at: None,
            note: (status == "converted" && duplicate_of.is_none()).then(|| EMPTY_NOTE.to_owned()),
            category: None,
            summary: None,
            worktree: None,
            held_by: None,
        }
    }

    /// What the archive returned for `row`, its file taken out of the
    /// worktree, or left there, put back as `left`.
    fn out(row: MdFile, left: Option<i64>) -> Archived {
        Archived { row, left }
    }

    /// #474: the scan's output says which files were archived otherwise
    /// than it said, as the database stood when each row was written and
    /// its file taken out, or left in the worktree.
    #[test]
    fn the_scan_says_what_was_archived_otherwise() {
        let found = [
            found("AGENTS.md", Action::Archive),
            found("CLAUDE.md", Action::Duplicate("AGENTS.md".into())),
            found(
                ".claude/skills/x/SKILL.md",
                Action::Keep("Claude Code configuration".into()),
            ),
            found("TODO.md", Action::Empty),
            found("docs/a.md", Action::Duplicate("md #3".into())),
            found("docs/b.md", Action::Duplicate("md #3".into())),
            found("notes.md", Action::Archive),
            found("todo.md", Action::Duplicate("md #5".into())),
            found("ideas.md", Action::Archive),
        ];
        let rows = [
            out(row(10, "AGENTS.md", "pending", None), None),
            out(row(11, "CLAUDE.md", "converted", Some(10)), None),
            out(row(12, "TODO.md", "converted", None), None),
            // The first copy was put back meanwhile: the heir.
            out(row(13, "docs/a.md", "converted", Some(4)), None),
            // None left archived on its own: to convert.
            out(row(14, "docs/b.md", "pending", None), None),
            out(row(15, "notes.md", "restored", None), Some(15)),
            // Recorded by another scan too, as md #5, put back meanwhile,
            // which handed this one the conversion.
            out(row(16, "todo.md", "pending", None), Some(5)),
            // Recorded by another scan too, as md #6, put back before this
            // row was written: to convert, as the scan said, but left.
            out(row(17, "ideas.md", "pending", None), Some(6)),
        ];
        assert_eq!(
            changed_since_scan(&found, &rows),
            [
                "md #13 docs/a.md: duplicate of md #4 (the scan said duplicate of md #3)",
                "md #14 docs/b.md: to convert (the scan said duplicate of md #3)",
                "md #15 notes.md: put back meanwhile (`nomd md restore`), so left in the \
                 worktree (the scan said to convert)",
                "md #16 todo.md: to convert, its file left in the worktree: put back \
                 meanwhile as md #5 (the scan said duplicate of md #5)",
                "md #17 ideas.md: to convert, its file left in the worktree: put back \
                 meanwhile as md #6 (the scan said to convert)",
            ]
        );
    }
}

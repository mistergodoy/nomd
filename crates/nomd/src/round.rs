//! `nomd round`: review rounds by agents (#431, decision #434), on the
//! command line only. The subagents of a round already run the CLI by
//! their shell, and a tool more in the MCP server would weigh on every
//! session's fixed cost (#397): none is added.
//!
//! How a round goes, and what each command writes, is in
//! `nomd_core::rounds`. Here: the arguments and the lists, one line per
//! candidate. The candidates read as JSON are in `input`, and those made
//! items in `promotion`; the script of a refactoring round (#904) in `guide`.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Subcommand;
use nomd_core::file_refs::file_ref;
use nomd_core::render::{one_line, time};
use nomd_core::rounds::{
    Batch, Candidate, Next, Round, RoundKind, Severity, Verdict, VerdictGiven,
};
use nomd_core::text::ids;
use nomd_core::{Kind, Store};

use crate::cli::at_least_one;
use crate::output::{out, outln};

mod guide;
mod input;
mod promotion;

/// Candidates [`RoundCommand::Similar`] lists by default.
const SIMILAR_MAX: usize = 5;
/// Close candidates a new one or a promotion warns of, at most.
const WARN_MAX: usize = 3;

#[derive(Subcommand)]
pub enum RoundCommand {
    /// Open a round for the work it is part of (the review task).
    ///
    /// A review round looks for findings about the code; a refactoring round
    /// (`--kind refactor`), for what to refactor in it with no change of
    /// behavior: it prints the script its agents follow (`guide`), a candidate
    /// is a debt unless it says otherwise, and the tasks and debts it promotes
    /// go under the item it is for.
    Open {
        /// The item the round is for.
        #[arg(long = "for", value_name = "ITEM")]
        item: i64,
        /// Its title; default: the item's.
        #[arg(long)]
        title: Option<String>,
        /// What it looks for: review or refactor.
        #[arg(long, default_value_t = RoundKind::Review)]
        kind: RoundKind,
    },
    /// The script of a refactoring round: what to look for, how the round
    /// goes, and how to show that a refactoring changed nothing.
    Guide { round: i64 },
    /// The rounds; with a round, its candidates, one line each.
    Ls {
        round: Option<i64>,
        /// Only candidates with this verdict, or `pending` (none yet).
        #[arg(long, requires = "round", value_parser = verdict_filter)]
        verdict: Option<VerdictFilter>,
        /// Only the candidates of this batch.
        #[arg(long, requires = "round", value_parser = batch_id)]
        batch: Option<i64>,
    },
    /// Add candidates (findings, or leads) to a round, as JSON: one object,
    /// or a list of them, all added or none.
    ///
    /// Fields: `title` (required); `body`; `kind` (task, debt, decision,
    /// note or bug, the default; in a
    /// refactoring round the default is debt); `lead` (true: something to look into);
    /// `severity` (critical, high, medium (default), low, info: the
    /// item's priority, P0 to P4); `category`; `confidence` (high, medium,
    /// low); `evidence`; `scenario`; `unit` (what batches group by: a
    /// module, a file; default: the first of its files by name); `files`; `tags` (topics,
    /// one to three); `cites` (items, `#12` or 12: linked once promoted); `related`
    /// (candidates of the round it bears on, `C12` or 12). A secret in any
    /// text is refused here: write it without the value.
    Add {
        round: i64,
        /// The JSON from this file (UTF-8, or UTF-16 with its byte order
        /// mark); default: the standard input.
        #[arg(long, value_name = "PATH")]
        input: Option<PathBuf>,
        /// Who found it (default: this conversation).
        #[arg(long = "as", value_name = "NAME")]
        by: Option<String>,
    },
    /// A candidate whole: its text, what it points at, its verdict.
    Show {
        #[arg(value_parser = candidate_id)]
        candidate: i64,
    },
    /// Group the round's candidates with no verdict and no batch in
    /// batches to check, each taken by one reviewer (`next`).
    Batch {
        round: i64,
        /// Candidates per batch, at most.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u16).range(1..))]
        size: u16,
        /// `unit`: a unit's candidates together; `none`: in order.
        #[arg(
            long = "by",
            value_name = "BY",
            default_value = "unit",
            value_parser = ["unit", "none"]
        )]
        group_by: String,
    },
    /// Take a batch to check: the one this reviewer holds with candidates
    /// still to check (after a cut, the same name takes it back), or the
    /// first free one; lists its candidates without a verdict.
    Next {
        round: i64,
        /// The reviewer's name, the same in every call: two reviewers
        /// never get the same batch.
        #[arg(long = "as", value_name = "NAME")]
        by: String,
        /// Take this batch, from whoever holds it.
        #[arg(long, value_parser = batch_id)]
        batch: Option<i64>,
    },
    /// Record the verdict on a candidate: confirmed, refuted, uncertain or
    /// duplicate (of a candidate, --of, or of an item, --item). The last
    /// one given counts. A duplicate names the candidate that is kept, never
    /// one that is itself a duplicate of another.
    Verdict {
        #[arg(value_parser = candidate_id)]
        candidate: i64,
        verdict: Verdict,
        /// What the check found.
        #[arg(long)]
        note: Option<String>,
        /// A duplicate: the candidate it repeats.
        #[arg(long, value_parser = candidate_id, conflicts_with = "item")]
        of: Option<i64>,
        /// A duplicate: the item already recorded it repeats.
        #[arg(long)]
        item: Option<i64>,
        /// The severity, corrected.
        #[arg(long)]
        severity: Option<Severity>,
        /// What it becomes, corrected (where a lead goes).
        #[arg(long)]
        kind: Option<Kind>,
        /// An item the judge may read as the same thing that is not, for
        /// the promotion (repeatable).
        #[arg(long = "not-same-as", value_name = "ITEM")]
        not_same_as: Vec<i64>,
        /// Who checked it (default: this conversation).
        #[arg(long = "as", value_name = "NAME")]
        by: Option<String>,
    },
    /// The candidates of the same round closest in words to this one: the
    /// same finding written twice is found here, not by reading every
    /// title.
    Similar {
        #[arg(value_parser = candidate_id)]
        candidate: i64,
        /// At most this many.
        #[arg(long, default_value_t = SIMILAR_MAX, value_parser = at_least_one)]
        limit: usize,
    },
    /// Where a round stands: candidates by verdict, what is promoted, the
    /// batches and who holds them.
    Status { round: i64 },
    /// Make items of the confirmed candidates not promoted yet. A
    /// promotion run again makes no item twice.
    ///
    /// Each is checked as its creation would check it, then Jev is asked
    /// whether an item already recorded is the same thing (the items
    /// promoted from the round are not counted); one it reads so is left
    /// out, with what to do. One whose verdict was given again while it
    /// was promoted is left out too, and the next promote makes it as it
    /// is then. A decision, while the project has an objective, is checked
    /// against it as a new one is: Jev reading a divergence puts it to the
    /// owner (a task awaiting_owner), Jev not answering leaves it out, and
    /// with no judge every decision goes to the owner, as an import's does.
    /// With --dry-run, nothing is written and no one is asked:
    /// what each would become, what its creation would refuse, and the
    /// candidates close to it in words.
    Promote {
        round: i64,
        #[arg(long)]
        dry_run: bool,
    },
    /// The text of a note summing the round up, to record as a note.
    Summary { round: i64 },
    /// Close a round: nothing more is written to it, and it is kept.
    Close {
        round: i64,
        /// Close with confirmed candidates not promoted, or with candidates
        /// that are duplicates of each other.
        #[arg(long)]
        force: bool,
    },
}

/// A candidate's id: `C12`, `c12` or 12.
fn candidate_id(s: &str) -> Result<i64, String> {
    let n = s.trim().trim_start_matches(['C', 'c']);
    n.parse()
        .map_err(|_| format!("{s:?} is not a candidate (C12, or 12)"))
}

/// A batch's id: `B3`, `b3` or 3.
fn batch_id(s: &str) -> Result<i64, String> {
    let n = s.trim().trim_start_matches(['B', 'b']);
    n.parse()
        .map_err(|_| format!("{s:?} is not a batch (B3, or 3)"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerdictFilter {
    Pending,
    Is(Verdict),
}

fn verdict_filter(s: &str) -> Result<VerdictFilter, String> {
    if s == "pending" {
        return Ok(VerdictFilter::Pending);
    }
    s.parse::<Verdict>()
        .map(VerdictFilter::Is)
        .map_err(|e| format!("{e}, or pending"))
}

/// One line for a candidate: id, severity, kind, title, unit, where its
/// check stands.
pub fn line(c: &Candidate) -> String {
    let lead = if c.lead { " lead" } else { "" };
    let unit = match c.unit_key() {
        "" => String::new(),
        u => format!(" [{}]", one_line(u)),
    };
    let state = match (c.verdict, c.item_id) {
        (_, Some(item)) => format!("promoted as #{item}"),
        (Some(Verdict::Duplicate), _) => match (c.duplicate_of, c.duplicate_item) {
            (Some(of), _) => format!("duplicate of C{of}"),
            (_, Some(item)) => format!("duplicate of #{item}"),
            _ => "duplicate".to_owned(),
        },
        (Some(v), _) => v.to_string(),
        (None, _) => "to check".to_owned(),
    };
    format!(
        "C{} {} {}{lead}: {}{unit} — {state}",
        c.id,
        c.severity,
        c.kind,
        one_line(&c.title)
    )
}

/// Whether a round is open, and that it is a refactoring one.
fn state(r: &Round) -> String {
    let state = match &r.closed_at {
        Some(at) => format!("closed {}", time(at)),
        None => "open".to_owned(),
    };
    match r.kind {
        RoundKind::Review => state,
        RoundKind::Refactor => format!("refactoring, {state}"),
    }
}

fn batch_line(b: &Batch) -> String {
    let state = match (b.pending, &b.holder) {
        (0, _) => "done".to_owned(),
        (n, Some(h)) => format!(
            "{n} to check, held by {h} since {}",
            b.taken_at.as_deref().map_or_else(|| "?".to_owned(), time)
        ),
        (n, None) => format!("{n} to check, free"),
    };
    format!(
        "B{} {}: {} candidate(s), {state}",
        b.id,
        one_line(&b.label),
        b.candidates
    )
}

/// Runs a `nomd round` command.
pub fn run(store: &mut Store, command: RoundCommand, root: impl FnOnce() -> PathBuf) -> Result<()> {
    let me = store.actor().holder();
    match command {
        RoundCommand::Open { item, title, kind } => {
            let id = store.open_round_of(kind, item, title.as_deref(), &me)?;
            let name = kind.round_name();
            match guide::guide(&store.round(id)?) {
                Some(script) => out!("opened {name} {id} for #{item}\n\n{script}"),
                None => outln!(
                    "opened {name} {id} for #{item}: add what the reviewers find with `nomd \
                     round add {id}` (JSON on the standard input; `nomd round add --help`)"
                ),
            }
        }
        RoundCommand::Guide { round } => match guide::guide(&store.round(round)?) {
            Some(script) => out!("{script}"),
            None => bail!(
                "round {round} is a review round, which has no script: how it goes is in `nomd \
                 round --help`"
            ),
        },
        RoundCommand::Ls {
            round: None,
            verdict: _,
            batch: _,
        } => say_rounds(store)?,
        RoundCommand::Ls {
            round: Some(round),
            verdict,
            batch,
        } => say_candidates(store, round, verdict, batch)?,
        RoundCommand::Add { round, input, by } => {
            add(store, round, input.as_deref(), &by.unwrap_or(me), root)?;
        }
        RoundCommand::Show { candidate } => out!("{}", show(store, candidate)?),
        RoundCommand::Batch {
            round,
            size,
            group_by,
        } => make_batches(store, round, usize::from(size), group_by == "unit")?,
        RoundCommand::Next { round, by, batch } => next(store, round, &by, batch)?,
        RoundCommand::Verdict {
            candidate,
            verdict,
            note,
            of,
            item,
            severity,
            kind,
            not_same_as,
            by,
        } => {
            let given = VerdictGiven {
                verdict,
                note,
                by: by.unwrap_or(me),
                duplicate_of: of,
                duplicate_item: item,
                severity,
                kind,
                not_same_as,
            };
            store.give_verdict(candidate, &given)?;
            outln!("{}", line(&store.candidate(candidate)?));
        }
        RoundCommand::Similar { candidate, limit } => say_similar(store, candidate, limit)?,
        RoundCommand::Status { round } => out!("{}", status(store, round)?),
        RoundCommand::Promote { round, dry_run } => promotion::promote(store, round, dry_run)?,
        RoundCommand::Summary { round } => out!("{}", store.round_summary(round)?),
        RoundCommand::Close { round, force } => {
            store.close_round(round, force)?;
            let name = store.round(round)?.kind.round_name();
            outln!("closed {name} {round}: it is kept (nomd round ls {round})");
        }
    }
    Ok(())
}

/// The rounds, one line each.
fn say_rounds(store: &Store) -> Result<()> {
    let rounds = store.rounds(false)?;
    if rounds.is_empty() {
        outln!("(no review round)");
    }
    for r in rounds {
        let st = store.round_status(r.id)?;
        outln!(
            "round {} for #{} ({}): {} — {} candidate(s), {} to check, {} promoted",
            r.id,
            r.item_id,
            state(&r),
            one_line(&r.title),
            st.candidates,
            st.pending,
            st.promoted
        );
    }
    Ok(())
}

/// The candidates of a round, one line each: all, or the ones with `verdict`
/// and in `batch`.
fn say_candidates(
    store: &Store,
    round: i64,
    verdict: Option<VerdictFilter>,
    batch: Option<i64>,
) -> Result<()> {
    let mut shown = store.candidates(round, batch)?;
    shown.retain(|c| match verdict {
        None => true,
        Some(VerdictFilter::Pending) => c.is_pending(),
        Some(VerdictFilter::Is(v)) => c.verdict == Some(v),
    });
    if shown.is_empty() {
        outln!("(no candidate)");
    }
    for c in &shown {
        outln!("{}", line(c));
    }
    Ok(())
}

/// Adds the candidates of `input`, or of the standard input, found by `by`,
/// and says which are close to others of the round.
fn add(
    store: &mut Store,
    round: i64,
    input: Option<&Path>,
    by: &str,
    root: impl FnOnce() -> PathBuf,
) -> Result<()> {
    let mut new = input::candidates(input)?;
    // As `nomd add` records them (#722), from the root: they become
    // the item's at the promotion, and group the candidates before.
    if new.iter().any(|c| !c.files.is_empty()) {
        let root = root();
        for f in new.iter_mut().flat_map(|c| &mut c.files) {
            *f = file_ref(&root, None, f);
        }
    }
    let added = store.add_candidates(round, &new, by)?;
    outln!("added {} to round {round}", ids("C", &added));
    for id in added {
        let mut close = store.similar_candidates(id, WARN_MAX)?;
        close.retain(|c| c.alike);
        if close.is_empty() {
            continue;
        }
        outln!(
            "C{id} is close in words to (if it is the same finding, keep one: nomd \
             round verdict {id} duplicate --of <the other>):"
        );
        for c in close {
            outln!("  {}", line(&c.candidate));
        }
    }
    Ok(())
}

/// Groups the candidates still to check in batches of at most `size`, one
/// line each.
fn make_batches(store: &mut Store, round: i64, size: usize, by_unit: bool) -> Result<()> {
    let made = store.make_batches(round, size, by_unit)?;
    if made.is_empty() {
        outln!("no candidate to check is out of a batch in round {round}");
        return Ok(());
    }
    outln!("made {} batch(es) in round {round}:", made.len());
    for b in &made {
        outln!("  {}", batch_line(b));
    }
    outln!("each reviewer takes one with `nomd round next {round} --as <its name>`");
    Ok(())
}

/// The candidates of the same round closest in words to `candidate`, at most
/// `limit`, one line each.
fn say_similar(store: &Store, candidate: i64, limit: usize) -> Result<()> {
    let close = store.similar_candidates(candidate, limit)?;
    if close.is_empty() {
        outln!("(no candidate of the round shares three terms with C{candidate})");
    }
    for c in close {
        let mark = if c.alike { "  close" } else { "" };
        outln!(
            "{} ({} title term(s), {} in all){mark}",
            line(&c.candidate),
            c.title_terms,
            c.terms
        );
    }
    Ok(())
}

/// Gives the reviewer `by` a batch to check, and says how.
fn next(store: &mut Store, round: i64, by: &str, batch: Option<i64>) -> Result<()> {
    match store.next_batch(round, by, batch)? {
        Next::Taken {
            batch,
            from,
            again,
            pending,
        } => {
            let how = match (again, from) {
                (true, _) => " (it held it already)".to_owned(),
                (false, Some(f)) => format!(" (taken from {f})"),
                (false, None) => String::new(),
            };
            outln!(
                "B{} for {by}{how}: {}, {} of {} candidate(s) to check",
                batch.id,
                one_line(&batch.label),
                batch.pending,
                batch.candidates
            );
            for c in &pending {
                outln!("  {}", line(c));
            }
            outln!(
                "each whole: nomd round show <C>; its verdict: nomd round verdict <C> \
                 confirmed|refuted|uncertain --note \"...\" --as {by}, or nomd round verdict <C> \
                 duplicate --of <C>|--item <item> --note \"...\" --as {by}; then nomd round next \
                 {round} --as {by}"
            );
        }
        Next::Nothing { held } => {
            outln!("no batch with candidates to check is free in round {round}");
            for b in held {
                outln!("  {}", batch_line(&b));
            }
        }
    }
    Ok(())
}

/// A candidate whole.
fn show(store: &Store, id: i64) -> Result<String> {
    let c = store.candidate(id)?;
    let mut out = format!(
        "C{} (round {}{}): {}\n",
        c.id,
        c.round_id,
        c.batch_id
            .map(|b| format!(", batch B{b}"))
            .unwrap_or_default(),
        c.title
    );
    let mut meta = format!(
        "kind: {}{}   severity: {}",
        c.kind,
        if c.lead { " (a lead)" } else { "" },
        c.severity
    );
    if let Some(cat) = &c.category {
        meta.push_str(&format!("   category: {cat}"));
    }
    if let Some(conf) = c.confidence {
        meta.push_str(&format!("   confidence: {conf}"));
    }
    out.push_str(&meta);
    out.push('\n');
    if let Some(u) = &c.unit {
        out.push_str(&format!("unit: {u}\n"));
    }

    for (label, value) in [
        ("files", c.files.join(", ")),
        ("topics", c.tags.join(", ")),
        ("cites", ids("#", &c.cites)),
        ("bears on", ids("C", &c.related)),
        ("not the same as", ids("#", &c.not_same_as)),
    ] {
        if !value.is_empty() {
            out.push_str(&format!("{label}: {value}\n"));
        }
    }
    out.push_str(&format!(
        "found by {} at {}\n",
        c.added_by,
        time(&c.added_at)
    ));
    match (c.verdict, &c.verdict_by, &c.verdict_at) {
        (Some(v), Some(by), Some(at)) => {
            out.push_str(&format!("verdict: {v} by {by} at {}", time(at)));
            match (c.duplicate_of, c.duplicate_item) {
                (Some(of), _) => out.push_str(&format!(", of C{of}")),
                (_, Some(item)) => out.push_str(&format!(", of #{item}")),
                _ => {}
            }
            if let Some(n) = &c.verdict_note {
                out.push_str(&format!(": {n}"));
            }
            out.push('\n');
        }
        _ => out.push_str("verdict: none yet\n"),
    }
    if let Some(item) = c.item_id {
        out.push_str(&format!("promoted as #{item}\n"));
    }
    for (label, text) in [
        ("", c.body.as_deref()),
        ("Evidence:\n", c.evidence.as_deref()),
        ("Scenario:\n", c.scenario.as_deref()),
    ] {
        if let Some(t) = text {
            out.push_str(&format!("\n{label}{}\n", t.trim_end()));
        }
    }
    Ok(out)
}

/// Where a round stands.
fn status(store: &Store, round: i64) -> Result<String> {
    let st = store.round_status(round)?;
    let r = &st.round;
    let mut out = format!(
        "round {} for #{}: {} ({}; opened {} by {})\n",
        r.id,
        r.item_id,
        one_line(&r.title),
        state(r),
        time(&r.opened_at),
        r.opened_by
    );
    let verdicts: Vec<String> = st
        .verdicts
        .iter()
        .map(|(v, n)| format!("{n} {v}"))
        .chain((st.pending > 0).then(|| format!("{} to check", st.pending)))
        .collect();
    out.push_str(&format!(
        "candidates: {} ({} lead(s)){}{}\n",
        st.candidates,
        st.leads,
        if verdicts.is_empty() { "" } else { ": " },
        verdicts.join(", ")
    ));
    out.push_str(&format!(
        "promoted: {}, confirmed to promote: {}\n",
        st.promoted, st.to_promote
    ));
    if !st.batches.is_empty() {
        out.push_str(&format!("batches: {}\n", st.batches.len()));
        for b in &st.batches {
            out.push_str(&format!("  {}\n", batch_line(b)));
        }
    }
    if st.unbatched > 0 {
        out.push_str(&format!(
            "not in a batch: {} to check (nomd round batch {round})\n",
            st.unbatched
        ));
    }
    Ok(out)
}

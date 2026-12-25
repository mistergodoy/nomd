//! `nomd round`: review rounds by agents (#431, decision #434), on the
//! command line only. The subagents of a round already run the CLI by
//! their shell, and a tool more in the MCP server would weigh on every
//! session's fixed cost (#397): none is added.
//!
//! How a round goes, and what each command writes, is in
//! `nomd_core::rounds`. Here: the candidates read as JSON (from the
//! standard input, or a file: UTF-8, or UTF-16 with its byte order mark,
//! which Windows PowerShell 5.1 writes), one line per candidate in the
//! lists, and the promotion with the judge of what is already recorded
//! (`similar`), which only it calls: a dry run asks no one, and checks
//! each item as its creation would (a secret above all) and how close the
//! candidates are to each other, without writing.

use std::io::{IsTerminal as _, Read as _};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use nomd_core::import::file_ref;
use nomd_core::render::one_line;
use nomd_core::rounds::{
    Batch, Candidate, Confidence, NewCandidate, Next, Severity, Verdict, VerdictGiven,
};
use nomd_core::{Kind, Store};
use serde::Deserialize;
use serde_json::Value;

use crate::output::{out, outln};
use crate::similar::{self, Via};

/// Candidates [`RoundCommand::Similar`] lists by default.
const SIMILAR_MAX: usize = 5;
/// Close candidates a new one or a promotion warns of, at most.
const WARN_MAX: usize = 3;

#[derive(Subcommand)]
pub enum RoundCommand {
    /// Open a review round for the work it is part of (the review task).
    Open {
        /// The item the round is for.
        #[arg(long = "for", value_name = "ITEM")]
        item: i64,
        /// Its title; default: the item's.
        #[arg(long)]
        title: Option<String>,
    },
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
    /// note or bug, the default); `lead` (true: something to look into);
    /// `severity` (critical, high, medium (default), low, info: the
    /// item's priority, P0 to P4); `category`; `confidence` (high, medium,
    /// low); `evidence`; `scenario`; `unit` (what batches group by: a
    /// module, a file; default: the first of its files by name); `files`; `tags` (topics,
    /// one to three); `cites` (items: linked once promoted); `related`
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
        #[arg(long, default_value = "unit", value_parser = ["unit", "none"])]
        by: String,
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
    /// one given counts.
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
        #[arg(long, default_value_t = SIMILAR_MAX)]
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
        /// Close with confirmed candidates not promoted.
        #[arg(long)]
        force: bool,
    },
}

/// A candidate's id: `C12`, `c12` or 12.
pub fn candidate_id(s: &str) -> Result<i64, String> {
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

/// A candidate as JSON (`nomd round add`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateJson {
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    lead: bool,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    confidence: Option<String>,
    #[serde(default)]
    evidence: Option<String>,
    #[serde(default)]
    scenario: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    cites: Vec<IdJson>,
    #[serde(default)]
    related: Vec<IdJson>,
}

/// An id as a number, or as text (`#12`, `C12`).
#[derive(Deserialize)]
#[serde(untagged)]
enum IdJson {
    Number(i64),
    Text(String),
}

impl IdJson {
    fn get(&self, field: &str) -> Result<i64> {
        match self {
            IdJson::Number(n) => Ok(*n),
            IdJson::Text(t) => t
                .trim()
                .trim_start_matches(['#', 'C', 'c'])
                .parse()
                .with_context(|| format!("{field}: {t:?} is not an id")),
        }
    }
}

/// A value given as text, the spaces around it taken off; none when blank.
fn given(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

impl CandidateJson {
    fn into_new(self) -> Result<NewCandidate> {
        Ok(NewCandidate {
            kind: given(self.kind).map(|k| k.parse::<Kind>()).transpose()?,
            lead: self.lead,
            title: self.title,
            body: self.body,
            severity: given(self.severity)
                .map(|s| s.parse::<Severity>())
                .transpose()?,
            category: self.category,
            confidence: given(self.confidence)
                .map(|s| s.parse::<Confidence>())
                .transpose()?,
            evidence: self.evidence,
            scenario: self.scenario,
            unit: self.unit,
            files: self.files,
            tags: self.tags,
            cites: self
                .cites
                .iter()
                .map(|i| i.get("cites"))
                .collect::<Result<_>>()?,
            related: self
                .related
                .iter()
                .map(|i| i.get("related"))
                .collect::<Result<_>>()?,
        })
    }
}

/// The candidates in `text`: one JSON object, or a list of them.
fn parse_candidates(text: &str) -> Result<Vec<NewCandidate>> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .context("the candidates are not JSON: one object, or a list of objects")?;
    let list = match value {
        Value::Array(list) => list,
        one @ Value::Object(_) => vec![one],
        _ => bail!("the candidates are one JSON object, or a list of objects"),
    };
    if list.is_empty() {
        bail!("the list of candidates is empty");
    }
    let many = list.len() > 1;
    let total = list.len();
    list.into_iter()
        .enumerate()
        .map(|(n, v)| {
            let c = serde_json::from_value::<CandidateJson>(v)
                .map_err(anyhow::Error::from)
                .and_then(CandidateJson::into_new);
            c.map_err(|e| {
                if many {
                    e.context(format!("candidate {} of {total}", n + 1))
                } else {
                    e
                }
            })
        })
        .collect()
}

/// The JSON of `round add`: from `input`, or the standard input.
fn read_input(input: Option<&std::path::Path>) -> Result<String> {
    if let Some(path) = input {
        return crate::text_file(path);
    }
    // A terminal would wait for what no one types.
    if std::io::stdin().is_terminal() {
        bail!("give the candidates as JSON on the standard input, or in a file with --input");
    }
    let mut raw = Vec::new();
    std::io::stdin()
        .read_to_end(&mut raw)
        .context("reading the candidates from the standard input")?;
    let nomd_core::mdarchive::Text { text, lost } = nomd_core::mdarchive::decode(&raw);
    if let Some(why) = lost {
        bail!("the standard input: {why}; send it as UTF-8");
    }
    if text.trim().is_empty() {
        bail!("no candidate on the standard input: give the JSON there, or in a file with --input");
    }
    Ok(text.replace("\r\n", "\n"))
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

fn batch_line(b: &Batch) -> String {
    let state = match (b.pending, &b.holder) {
        (0, _) => "done".to_owned(),
        (n, Some(h)) => format!(
            "{n} to check, held by {h} since {}",
            b.taken_at.as_deref().unwrap_or("?")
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
        RoundCommand::Open { item, title } => {
            let id = store.open_round(item, title.as_deref(), &me)?;
            outln!(
                "opened review round {id} for #{item}: add what the reviewers find with `nomd \
                 round add {id}` (JSON on the standard input; `nomd round add --help`)"
            );
        }
        RoundCommand::Ls {
            round: None,
            verdict: _,
            batch: _,
        } => {
            let rounds = store.rounds(false)?;
            if rounds.is_empty() {
                outln!("(no review round)");
            }
            for r in rounds {
                let st = store.round_status(r.id)?;
                let state = match &r.closed_at {
                    Some(at) => format!("closed {at}"),
                    None => "open".to_owned(),
                };
                outln!(
                    "round {} for #{} ({state}): {} — {} candidate(s), {} to check, {} promoted",
                    r.id,
                    r.item_id,
                    one_line(&r.title),
                    st.candidates,
                    st.pending,
                    st.promoted
                );
            }
        }
        RoundCommand::Ls {
            round: Some(round),
            verdict,
            batch,
        } => {
            let all = store.candidates(round, batch)?;
            let shown: Vec<&Candidate> = all
                .iter()
                .filter(|c| match verdict {
                    None => true,
                    Some(VerdictFilter::Pending) => c.is_pending(),
                    Some(VerdictFilter::Is(v)) => c.verdict == Some(v),
                })
                .collect();
            if shown.is_empty() {
                outln!("(no candidate)");
            }
            for c in shown {
                outln!("{}", line(c));
            }
        }
        RoundCommand::Add { round, input, by } => {
            let text = read_input(input.as_deref())?;
            let mut new = parse_candidates(&text)?;
            // As `nomd add` records them (#722), from the root: they become
            // the item's at the promotion, and group the candidates before.
            if new.iter().any(|c| !c.files.is_empty()) {
                let root = root();
                for f in new.iter_mut().flat_map(|c| &mut c.files) {
                    *f = file_ref(&root, None, f);
                }
            }
            let by = by.unwrap_or(me);
            let ids = store.add_candidates(round, &new, &by)?;
            let names: Vec<String> = ids.iter().map(|i| format!("C{i}")).collect();
            outln!("added {} to round {round}", names.join(", "));
            for id in ids {
                let close: Vec<_> = store
                    .similar_candidates(id, WARN_MAX)?
                    .into_iter()
                    .filter(|c| c.alike)
                    .collect();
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
        }
        RoundCommand::Show { candidate } => out!("{}", show(store, candidate)?),
        RoundCommand::Batch { round, size, by } => {
            let made = store.make_batches(round, usize::from(size), by == "unit")?;
            if made.is_empty() {
                outln!("no candidate to check is out of a batch in round {round}");
            } else {
                outln!("made {} batch(es) in round {round}:", made.len());
                for b in &made {
                    outln!("  {}", batch_line(b));
                }
                outln!("each reviewer takes one with `nomd round next {round} --as <its name>`");
            }
        }
        RoundCommand::Next { round, by, batch } => match store.next_batch(round, &by, batch)? {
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
                     confirmed|refuted|uncertain|duplicate --note \"...\" --as {by}; then nomd \
                     round next {round} --as {by}"
                );
            }
            Next::Nothing { held } => {
                outln!("no batch with candidates to check is free in round {round}");
                for b in held {
                    outln!("  {}", batch_line(&b));
                }
            }
        },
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
            let mut v = VerdictGiven::new(verdict, by.unwrap_or(me));
            v.note = note;
            v.duplicate_of = of;
            v.duplicate_item = item;
            v.severity = severity;
            v.kind = kind;
            v.not_same_as = not_same_as;
            store.give_verdict(candidate, &v)?;
            outln!("{}", line(&store.candidate(candidate)?));
        }
        RoundCommand::Similar { candidate, limit } => {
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
        }
        RoundCommand::Status { round } => out!("{}", status(store, round)?),
        RoundCommand::Promote { round, dry_run } => promote(store, round, dry_run)?,
        RoundCommand::Summary { round } => out!("{}", store.round_summary(round)?),
        RoundCommand::Close { round, force } => {
            store.close_round(round, force)?;
            outln!("closed review round {round}: it is kept (nomd round ls {round})");
        }
    }
    Ok(())
}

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
    let ids = |prefix: &str, ids: &[i64]| -> String {
        ids.iter()
            .map(|i| format!("{prefix}{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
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
    out.push_str(&format!("found by {} at {}\n", c.added_by, c.added_at));
    match (c.verdict, &c.verdict_by, &c.verdict_at) {
        (Some(v), Some(by), Some(at)) => {
            out.push_str(&format!("verdict: {v} by {by} at {at}"));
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

fn status(store: &Store, round: i64) -> Result<String> {
    let st = store.round_status(round)?;
    let r = &st.round;
    let state = match &r.closed_at {
        Some(at) => format!("closed {at}"),
        None => "open".to_owned(),
    };
    let mut out = format!(
        "round {} for #{}: {} ({state}; opened {} by {})\n",
        r.id,
        r.item_id,
        one_line(&r.title),
        r.opened_at,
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

/// `nomd round promote`: see [`RoundCommand::Promote`].
fn promote(store: &mut Store, round: i64, dry_run: bool) -> Result<()> {
    let r = store.round(round)?;
    if r.closed_at.is_some() {
        bail!("review round {round} is closed: nothing more is promoted from it");
    }
    let all = store.candidates(round, None)?;
    // The items the round already made: the judge reading one as the same
    // thing as another of the round is no reason to leave it out (the
    // closeness of siblings is the triage's, before the verdicts).
    let mut siblings: Vec<i64> = all.iter().filter_map(|c| c.item_id).collect();
    let to: Vec<&Candidate> = all
        .iter()
        .filter(|c| c.verdict == Some(Verdict::Confirmed) && c.item_id.is_none())
        .collect();
    if to.is_empty() {
        outln!(
            "nothing to promote in round {round}: {} promoted already, no confirmed candidate \
             left",
            siblings.len()
        );
        return Ok(());
    }
    let judge = if dry_run { None } else { similar::from_env() };
    if !dry_run {
        out!("{}", similar::unknown_judge(Kind::Task));
    }
    let (mut made, mut left) = (0, 0);
    for c in to {
        let item = store.promotion_item(c)?;
        if let Err(e) = store.check_new_item(&item) {
            outln!("C{} not promoted: {e}", c.id);
            left += 1;
            continue;
        }
        let tags = if item.tags.is_empty() {
            "no topic".to_owned()
        } else {
            item.tags.join(", ")
        };
        if dry_run {
            let mut to = c.cites.iter().map(|i| format!("#{i}")).collect::<Vec<_>>();
            to.extend(c.related.iter().map(|i| format!("C{i}")));
            outln!(
                "C{} -> {} P{} [{tags}]: {}{}",
                c.id,
                item.kind,
                item.priority,
                one_line(&item.title),
                if to.is_empty() {
                    String::new()
                } else {
                    format!(" (related: {})", to.join(", "))
                }
            );
            for close in store.similar_candidates(c.id, WARN_MAX)? {
                let gone = matches!(
                    close.candidate.verdict,
                    Some(Verdict::Refuted | Verdict::Duplicate)
                ) || c.related.contains(&close.candidate.id);
                if close.alike && !gone {
                    outln!(
                        "  close in words to {} (the same finding? nomd round verdict {} \
                         duplicate --of {})",
                        line(&close.candidate),
                        c.id,
                        close.candidate.id
                    );
                }
            }
            made += 1;
            continue;
        }
        let ask = similar::New {
            kind: item.kind,
            title: &item.title,
            body: item.body.as_deref(),
        };
        // A search that fails is this candidate's check failing, not the
        // promote's (review of abed461: it stopped the whole promote,
        // where before the check of each one failed and the candidates
        // that are no decision went on).
        let candidates = judge
            .as_ref()
            .map(|_| similar::candidates(&*store, &ask, None).map_err(|e| e.to_string()));
        // For a decision the judge is asked about, the objective it is
        // given (#668): what a check that fails is refused by, and what the
        // write compares with the objective it reads (review of 39a57ad:
        // not one read again after the judge, which may have been cleared
        // meanwhile and let the decision through unchecked).
        let read: Option<Option<String>> = match &candidates {
            Some(Ok(c)) if item.kind == Kind::Decision => Some(c.objective.clone()),
            _ => None,
        };
        let searched = matches!(candidates, Some(Ok(_)));
        let mut found = similar::Found::default();
        match judge
            .as_deref()
            .zip(candidates)
            .map(|(j, c)| c.and_then(|c| similar::judge(j, &ask, c)))
        {
            Some(Ok(f)) => {
                let mut not_same = c.not_same_as.clone();
                not_same.extend(&siblings);
                let same: Vec<String> = f
                    .same(&not_same)
                    .flat_map(|(i, p)| {
                        similar::recorded(i, *p, Via::Cli)
                            .lines()
                            .map(|l| format!("  {l}"))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                if !same.is_empty() {
                    let first = f.same(&not_same).next().map_or(0, |(i, _)| i.id);
                    outln!(
                        "C{} not promoted: Jev reads it as the same thing as what is already \
                         recorded in\n{}\n  If it is, it belongs there: nomd round verdict {} \
                         duplicate --item {first}, and what is new goes into #{first} (nomd \
                         update {first} --append --body \"...\"). If it is something else: \
                         nomd round verdict {} confirmed --not-same-as {first}, then promote \
                         again.",
                        c.id,
                        same.join("\n"),
                        c.id,
                        c.id
                    );
                    left += 1;
                    continue;
                }
                found = f;
            }
            // A decision that diverges from the objective is the owner's
            // to settle (#668), a promoted one too: one the judge could not
            // read against the objective it was given waits, confirmed, for
            // the next promote.
            Some(Err(e)) if matches!(read, Some(Some(_))) => {
                outln!(
                    "C{} {}",
                    c.id,
                    similar::objective_not_run(&e, similar::Act::Promote)
                );
                left += 1;
                continue;
            }
            // The search failed before the judge was given an objective: a
            // decision waits, confirmed, while the project has one, as one
            // the judge could not read does; with none, it goes as another
            // kind does, and the write, which reads the objective again,
            // puts it to the owner if one was set meanwhile (no judge read
            // it).
            Some(Err(e)) if !searched && item.kind == Kind::Decision => match store.objective() {
                Ok(Some(_)) => {
                    outln!(
                        "C{} {}",
                        c.id,
                        similar::objective_not_run(&e, similar::Act::Promote)
                    );
                    left += 1;
                    continue;
                }
                Ok(None) => out!("{}", similar::not_run(item.kind, &e)),
                Err(why) => {
                    outln!("C{} not promoted: {why}", c.id);
                    left += 1;
                    continue;
                }
            },
            Some(Err(e)) => out!("{}", similar::not_run(item.kind, &e)),
            None => {}
        }
        let (kind, priority, title) = (item.kind, item.priority, item.title.clone());
        // The candidate as read when its item was made and judged: changed
        // since (a verdict given again meanwhile), it is refused, and the
        // next promote makes it from what it is then. A decision is checked
        // against the objective in the same write (#668).
        let read = read.as_ref().map(|r| r.as_deref());
        match similar::promote(store, c, item, &found, read) {
            Ok((p, asked)) => {
                let linked = if p.linked.is_empty() {
                    String::new()
                } else {
                    let l: Vec<String> = p.linked.iter().map(|i| format!("#{i}")).collect();
                    format!(", related to {}", l.join(", "))
                };
                outln!(
                    "C{} -> #{} {kind} P{priority} [{tags}]: {}{linked}",
                    c.id,
                    p.item,
                    one_line(&title)
                );
                let asked = similar::Created { id: p.item, asked };
                out!("{}", asked.objective_note(Via::Cli));
                // What a decision or a note contradicts, asked in the same
                // request (#494, #515): the links leave it out.
                out!("{}", found.conflicts(p.item, Via::Cli));
                out!("{}", found.links(p.item, Via::Cli));
                siblings.push(p.item);
                made += 1;
            }
            Err(e) => {
                // The objective's refusal names itself: not twice.
                let e = e.to_string();
                let why = e.strip_prefix("not promoted: ").unwrap_or(&e);
                outln!("C{} not promoted: {why}", c.id);
                left += 1;
            }
        }
    }
    if dry_run {
        outln!(
            "dry run: {made} would be promoted, {left} would not; nothing was written and no \
             judge was asked"
        );
    } else {
        outln!(
            "promoted {made}{}",
            if left > 0 {
                format!(
                    "; {left} not (above): settle them and promote again, what is promoted is \
                     not promoted twice"
                )
            } else {
                String::new()
            }
        );
    }
    Ok(())
}

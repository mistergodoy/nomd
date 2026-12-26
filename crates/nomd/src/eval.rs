//! `nomd eval` (#220): whether the context selection brings what matters,
//! measured against a synthetic project with an answer key, both frozen in
//! the repository (`crates/nomd/eval/`) and built into the binary.
//!
//! # The project
//!
//! `corpus.json` is a fictional clinic's booking system, written for this
//! (the owner's choice: synthetic data, no personal data, versioned with
//! the code): the brief, the topics, a dozen rules (`always`, path-scoped,
//! with words and command triggers) and about a hundred items of every kind
//! and status, with file references, tags, links, a parent and a pending
//! handoff. It is built through the store, as an agent would write it, into
//! a database in memory; each item and rule gets the id the file gives it,
//! or the build fails. `nomd eval --out FILE` writes that database to a
//! file, to look at it with `nomd --db FILE`.
//!
//! # The answer key
//!
//! `cases.json` holds the cases: a tool and its input, what the agent needs
//! for it (`want`) and what may come without counting as noise (`ok`);
//! anything else that comes is noise. Each case runs in a session of its
//! own, after the start of the session, as the hooks run it:
//! - `start`: the start of a session ([`Store::context_start`]). Its
//!   title lines list the open work rather than choose it, so only what
//!   goes in whole counts as noise there;
//! - `prompt`: a message, with the files changed in the worktree
//!   ([`Store::context_prompt_with`], the message hook's selection);
//! - `claim` and `show`: the decisions and notes `claim` and the first
//!   `show` of the item list ([`Store::context_related`]);
//! - `search`: the MCP tool `search`, with its default limit.
//!
//! An entry is the item or rule a context names, in full or as a title
//! line, read from what it recorded (`injections`), with its signals and
//! tokens.
//!
//! # The measures and the verdict
//!
//! Per tool: recall (the `want` entries that came), precision (of what came
//! and is not `ok`, what was wanted) and tokens per case. Per signal, for
//! messages: the entries each signal brought, how many were wanted, `ok`
//! or noise, and their tokens. The thresholds in `cases.json` give, per
//! tool, the least recall and precision and the most tokens per case, one
//! set with no judge (`mechanical`) and one with a judge (`judged`); a run
//! is `healthy` when every tool passes, `regressed` otherwise, and the
//! command then fails.
//!
//! # The judge
//!
//! The relevance judge runs over the network. So that the measure runs
//! without it, in the tests and in CI, `eval/jev.json` holds Jev's answers
//! for the candidates the cases sent it, recorded with `nomd eval --judge
//! jev --record crates/nomd/eval/jev.json`, and `--judge recorded` replays
//! them. A candidate with no recorded answer (the selection, the corpus
//! or a case changed since) fails the judge, as a network failure would,
//! and a judge that failed makes the verdict `regressed`: the answers have
//! to be recorded again. Without `--judge`, both the mechanical selection
//! and the recorded judge are measured.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use nomd_core::context::{
    DEFAULT_COUNTER, PROMPT_BUDGET, RelevanceAsk, RelevanceJudge, START_BUDGET, TokenCounter,
};
use nomd_core::topics::{NewTopic, NoJudge};
use nomd_core::{Actor, Kept, Kind, LinkKind, NewItem, RuleTrigger, Status, Store, render};
use serde::{Deserialize, Serialize};

use crate::changes::file_refs;
use crate::judge::Which;
use crate::output::{out, outln};
use crate::relevance;

const CORPUS: &str = include_str!("../eval/corpus.json");
const CASES: &str = include_str!("../eval/cases.json");
/// Jev's recorded answers (see the module).
const ANSWERS: &str = include_str!("../eval/jev.json");

/// What a done task of the corpus leaves to remember.
const NOTHING_KEPT: &str = "synthetic item of the evaluation corpus";

// ------------------------------------------------------------- the files

#[derive(Deserialize)]
struct Corpus {
    brief: String,
    topics: Vec<TopicDef>,
    rules: Vec<RuleDef>,
    items: Vec<ItemDef>,
    handoff: HandoffDef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TopicDef {
    name: String,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDef {
    id: i64,
    scope: String,
    #[serde(default)]
    always: bool,
    text: String,
    #[serde(default)]
    words: Vec<String>,
    #[serde(default)]
    commands: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemDef {
    id: i64,
    kind: String,
    #[serde(default = "open")]
    status: String,
    #[serde(default = "two")]
    priority: u8,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    parent: Option<i64>,
    /// `[kind, dst]`: this item `kind` dst.
    #[serde(default)]
    links: Vec<(String, i64)>,
    title: String,
    #[serde(default)]
    body: Option<String>,
    /// What a done item was closed with.
    #[serde(default)]
    resolution: Option<String>,
    /// What a blocked item waits on.
    #[serde(default)]
    reason: Option<String>,
}

fn open() -> String {
    "open".to_owned()
}

fn two() -> u8 {
    2
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffDef {
    summary: String,
    next: String,
}

#[derive(Deserialize)]
struct Cases {
    /// Mode (`mechanical`, `judged`), then tool.
    thresholds: BTreeMap<String, BTreeMap<Tool, Threshold>>,
    cases: Vec<Case>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Threshold {
    recall: f64,
    #[serde(default)]
    precision: Option<f64>,
    /// The most tokens per case, on average.
    tokens: f64,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
enum Tool {
    Start,
    Prompt,
    Claim,
    Show,
    Search,
}

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Tool::Start => "start",
            Tool::Prompt => "prompt",
            Tool::Claim => "claim",
            Tool::Show => "show",
            Tool::Search => "search",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    tool: Tool,
    /// The message (prompt) or the query (search).
    #[serde(default)]
    input: Option<String>,
    /// The item claimed or shown.
    #[serde(default)]
    item: Option<i64>,
    /// Files changed in the worktree (prompt).
    #[serde(default)]
    changed: Vec<String>,
    want: Vec<String>,
    #[serde(default)]
    ok: Vec<String>,
    /// Why the key is what it is, for whoever reads the file.
    #[serde(default, rename = "why")]
    _why: Option<String>,
}

/// A judge's answers, by message, then candidate: kept or not.
#[derive(Serialize, Deserialize, Default)]
struct Recorded {
    judge: String,
    answers: BTreeMap<String, BTreeMap<String, bool>>,
}

// ------------------------------------------------------------- the judges

/// Which judge a run uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Judge {
    /// None: the mechanical selection.
    Off,
    /// Jev's answers recorded in `eval/jev.json`.
    Recorded,
    /// That judge, over the network.
    Live(Which),
}

impl Judge {
    fn label(self) -> &'static str {
        match self {
            Judge::Off => "mechanical selection (no judge)",
            Judge::Recorded => "Jev, recorded answers (eval/jev.json)",
            Judge::Live(Which::Jev) => "Jev, live",
            Judge::Live(Which::Claude) => "Claude (Haiku), live",
        }
    }

    fn thresholds(self) -> &'static str {
        match self {
            Judge::Off => "mechanical",
            _ => "judged",
        }
    }
}

/// Replays recorded answers; a candidate never answered fails it.
struct Replay(Recorded);

impl RelevanceJudge for Replay {
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> std::result::Result<Vec<String>, String> {
        let known = self.0.answers.get(ask.message);
        let mut keep = Vec::new();
        for c in ask.candidates {
            match known.and_then(|k| k.get(&c.key)) {
                Some(true) => keep.push(c.key.clone()),
                Some(false) => {}
                None => {
                    return Err(format!(
                        "no recorded answer for {} in {:?}: record them again",
                        c.key, ask.message
                    ));
                }
            }
        }
        Ok(keep)
    }
}

/// A live judge whose answers are kept, to write them with `--record`.
struct Recorder {
    inner: Box<dyn RelevanceJudge>,
    answers: RefCell<BTreeMap<String, BTreeMap<String, bool>>>,
}

impl RelevanceJudge for Recorder {
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> std::result::Result<Vec<String>, String> {
        let keep = self.inner.relevant(ask)?;
        let mut answers = self.answers.borrow_mut();
        let known = answers.entry(ask.message.to_owned()).or_default();
        for c in ask.candidates {
            known.insert(c.key.clone(), keep.contains(&c.key));
        }
        Ok(keep)
    }
}

// ------------------------------------------------------------- the build

fn actor() -> Actor {
    // No worktree: nothing reads git (the files of unpushed commits).
    Actor {
        session_id: None,
        agent: None,
        branch: Some("main".into()),
        worktree: None,
    }
}

fn corpus() -> Result<Corpus> {
    serde_json::from_str(CORPUS).context("reading eval/corpus.json")
}

fn cases() -> Result<Cases> {
    serde_json::from_str(CASES).context("reading eval/cases.json")
}

/// Writes the synthetic project into `store`, a database just created.
fn build(store: &mut Store, corpus: &Corpus) -> Result<()> {
    store.start_session(Some("eval-build"))?;
    for t in &corpus.topics {
        let (version, _) = store.list_topics()?;
        store
            .create_topic(
                NewTopic {
                    name: t.name.clone(),
                    description: t.description.clone(),
                    aliases: Vec::new(),
                    distinct_from: Vec::new(),
                    seen_version: Some(version),
                },
                &NoJudge,
            )
            .with_context(|| format!("topic {}", t.name))?;
    }
    store.set_brief(&corpus.brief)?;
    for r in &corpus.rules {
        let triggers = RuleTrigger::list(&r.words, &r.commands);
        let id = store
            .create_rule_with(&r.scope, &r.text, r.always, &triggers)
            .with_context(|| format!("rule R{}", r.id))?;
        ensure!(
            id == r.id,
            "rule R{} was created as R{id}: list the rules in order",
            r.id
        );
    }
    for i in &corpus.items {
        let mut new = NewItem::new(i.kind.parse::<Kind>()?, &i.title);
        new.body = i.body.clone();
        new.priority = i.priority;
        new.parent_id = i.parent;
        new.tags = i.tags.clone();
        new.refs = file_refs(i.files.iter().cloned());
        let id = store
            .create_item(new)
            .with_context(|| format!("item #{}", i.id))?;
        ensure!(
            id == i.id,
            "item #{} was created as #{id}: list the items in order",
            i.id
        );
    }
    for i in &corpus.items {
        for (kind, dst) in &i.links {
            store
                .link(i.id, kind.parse::<LinkKind>()?, *dst)
                .with_context(|| format!("link #{} {kind} #{dst}", i.id))?;
        }
    }
    for i in &corpus.items {
        let status: Status = i.status.parse()?;
        let set = |store: &mut Store, s: Status, reason: Option<&str>| {
            store
                .set_status(i.id, s, reason)
                .with_context(|| format!("#{} to {s}", i.id))
        };
        match status {
            Status::Open => {}
            Status::InProgress => set(store, status, None)?,
            Status::Blocked => set(store, status, i.reason.as_deref())?,
            Status::Discarded => set(store, status, None)?,
            Status::Done => {
                set(store, Status::InProgress, None)?;
                store
                    .finish_item(
                        i.id,
                        i.resolution.as_deref(),
                        Some(&Kept::Nothing(NOTHING_KEPT.into())),
                    )
                    .with_context(|| format!("#{} to done", i.id))?;
            }
            other => bail!("item #{}: the corpus has no {other} items", i.id),
        }
    }
    store.record_session(&corpus.handoff.summary, &corpus.handoff.next)?;
    store.end_session(None)?;
    Ok(())
}

/// Every key of the cases names an entry of the corpus, and the tools have
/// what they read.
fn check(corpus: &Corpus, cases: &Cases) -> Result<()> {
    let mut keys: BTreeSet<String> = corpus.items.iter().map(|i| format!("#{}", i.id)).collect();
    keys.extend(corpus.rules.iter().map(|r| format!("R{}", r.id)));
    let mut ids = BTreeSet::new();
    for c in &cases.cases {
        ensure!(ids.insert(&c.id), "case {} is there twice", c.id);
        for k in c.want.iter().chain(&c.ok) {
            ensure!(keys.contains(k), "case {}: {k} is not in the corpus", c.id);
        }
        for k in &c.want {
            ensure!(!c.ok.contains(k), "case {}: {k} is both want and ok", c.id);
        }
        match c.tool {
            Tool::Prompt | Tool::Search => {
                ensure!(c.input.is_some(), "case {}: input is missing", c.id);
            }
            Tool::Claim | Tool::Show => {
                let item = c
                    .item
                    .with_context(|| format!("case {}: item is missing", c.id))?;
                ensure!(
                    keys.contains(&format!("#{item}")),
                    "case {}: #{item} is not in the corpus",
                    c.id
                );
            }
            Tool::Start => {}
        }
    }
    for (mode, tools) in &cases.thresholds {
        ensure!(
            matches!(mode.as_str(), "mechanical" | "judged"),
            "thresholds: {mode} is neither mechanical nor judged"
        );
        for tool in [
            Tool::Start,
            Tool::Prompt,
            Tool::Claim,
            Tool::Show,
            Tool::Search,
        ] {
            ensure!(
                tools.contains_key(&tool),
                "thresholds: {mode} has none for {}",
                tool.name()
            );
        }
    }
    Ok(())
}

/// The synthetic project, in a database at `path` (which must not exist).
fn write_database(path: &Path) -> Result<()> {
    ensure!(
        !path.exists(),
        "{} already exists: give a new file",
        path.display()
    );
    let mut store = Store::open(path, actor())?;
    build(&mut store, &corpus()?)
}

// ------------------------------------------------------------- one run

/// An item or rule a context named.
struct Entry {
    key: String,
    signals: BTreeSet<String>,
    tokens: usize,
    /// In full, not only a title line.
    full: bool,
}

/// What one case brought and what it costs.
struct Outcome {
    entries: Vec<Entry>,
    tokens: usize,
    judge_error: Option<String>,
}

fn last_injection(store: &Store) -> Result<i64> {
    Ok(store
        .connection()
        .query_row("SELECT coalesce(max(id), 0) FROM injections", [], |r| {
            r.get(0)
        })?)
}

/// The items and rules recorded after injection `after`, one entry each.
fn entries_since(store: &Store, after: i64) -> Result<Vec<Entry>> {
    let mut stmt = store.connection().prepare(
        "SELECT target_type, target_id, coalesce(signals, ''), coalesce(tokens, 0), title_only
           FROM injections
          WHERE id > ?1 AND target_type IN ('item', 'rule')
          ORDER BY id",
    )?;
    let rows = stmt.query_map([after], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, bool>(4)?,
        ))
    })?;
    let mut out: Vec<Entry> = Vec::new();
    for row in rows {
        let (kind, id, signals, tokens, title_only) = row?;
        let key = match kind.as_str() {
            "item" => format!("#{id}"),
            _ => format!("R{id}"),
        };
        let at = match out.iter().position(|e| e.key == key) {
            Some(at) => at,
            None => {
                out.push(Entry {
                    key,
                    signals: BTreeSet::new(),
                    tokens: 0,
                    full: false,
                });
                out.len() - 1
            }
        };
        let e = &mut out[at];
        e.signals.extend(
            signals
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        );
        e.tokens += usize::try_from(tokens).unwrap_or(0);
        e.full |= !title_only;
    }
    Ok(out)
}

fn run_case(store: &mut Store, case: &Case, judge: Option<&dyn RelevanceJudge>) -> Result<Outcome> {
    store.start_session(Some(&format!("eval-{}", case.id)))?;
    let before = last_injection(store)?;
    let start = store.context_start(START_BUDGET, &DEFAULT_COUNTER)?;
    let input = case.input.as_deref().unwrap_or_default();
    let outcome = match case.tool {
        Tool::Start => Outcome {
            entries: entries_since(store, before)?,
            tokens: start.tokens,
            judge_error: None,
        },
        Tool::Prompt => {
            let mark = last_injection(store)?;
            let ctx = store.context_prompt_with(
                input,
                &case.changed,
                PROMPT_BUDGET,
                &DEFAULT_COUNTER,
                judge,
            )?;
            Outcome {
                entries: entries_since(store, mark)?,
                tokens: ctx.tokens,
                judge_error: ctx.judge_error,
            }
        }
        Tool::Claim | Tool::Show => {
            let via = match case.tool {
                Tool::Claim => "MCP claim",
                _ => "MCP show",
            };
            let mark = last_injection(store)?;
            let item = case.item.unwrap_or_default();
            let ctx = store.context_related(item, via, &DEFAULT_COUNTER, judge)?;
            Outcome {
                entries: entries_since(store, mark)?,
                tokens: ctx.tokens,
                judge_error: ctx.judge_error,
            }
        }
        Tool::Search => {
            let hits = store.search(input, crate::mcp::SEARCH_LIMIT)?;
            let text: String = hits.iter().map(|i| render::item_line(i) + "\n").collect();
            Outcome {
                entries: hits
                    .iter()
                    .map(|i| {
                        let line = render::item_line(i);
                        Entry {
                            key: format!("#{}", i.id),
                            signals: BTreeSet::new(),
                            tokens: DEFAULT_COUNTER.tokens(&line),
                            full: true,
                        }
                    })
                    .collect(),
                tokens: DEFAULT_COUNTER.tokens(&text),
                judge_error: None,
            }
        }
    };
    store.end_session(None)?;
    Ok(outcome)
}

// ------------------------------------------------------------- the measures

#[derive(Default, Clone, Copy)]
struct Tally {
    cases: usize,
    want: usize,
    hits: usize,
    ok: usize,
    noise: usize,
    tokens: usize,
}

impl Tally {
    fn add(&mut self, other: &Self) {
        self.cases += other.cases;
        self.want += other.want;
        self.hits += other.hits;
        self.ok += other.ok;
        self.noise += other.noise;
        self.tokens += other.tokens;
    }

    fn recall(&self) -> f64 {
        if self.want == 0 {
            1.0
        } else {
            self.hits as f64 / self.want as f64
        }
    }

    /// `None` when nothing counted came.
    fn precision(&self) -> Option<f64> {
        let counted = self.hits + self.noise;
        (counted > 0).then_some(self.hits as f64 / counted as f64)
    }

    fn mean_tokens(&self) -> f64 {
        if self.cases == 0 {
            0.0
        } else {
            self.tokens as f64 / self.cases as f64
        }
    }
}

/// What the messages' entries brought by one signal (an entry counts
/// under each of its signals).
#[derive(Default)]
struct SignalTally {
    entries: usize,
    hits: usize,
    ok: usize,
    noise: usize,
    tokens: usize,
}

/// What an entry was for its case.
#[derive(Clone, Copy)]
enum Class {
    Hit,
    Ok,
    Noise,
}

/// One case, scored.
struct Scored<'a> {
    case: &'a Case,
    misses: Vec<String>,
    noise: Vec<String>,
    tally: Tally,
    judge_error: Option<String>,
}

fn score<'a>(
    case: &'a Case,
    outcome: &Outcome,
    signals: &mut BTreeMap<String, SignalTally>,
) -> Scored<'a> {
    let mut tally = Tally {
        cases: 1,
        want: case.want.len(),
        tokens: outcome.tokens,
        ..Tally::default()
    };
    let mut noise = Vec::new();
    for e in &outcome.entries {
        let class = if case.want.contains(&e.key) {
            tally.hits += 1;
            Class::Hit
        } else if case.ok.contains(&e.key) {
            tally.ok += 1;
            Class::Ok
        } else if case.tool == Tool::Start && !e.full {
            // The start's listing of the open work, not a choice.
            continue;
        } else {
            tally.noise += 1;
            noise.push(e.key.clone());
            Class::Noise
        };
        if case.tool == Tool::Prompt {
            for s in &e.signals {
                let t = signals.entry(s.clone()).or_default();
                t.entries += 1;
                t.tokens += e.tokens;
                match class {
                    Class::Hit => t.hits += 1,
                    Class::Ok => t.ok += 1,
                    Class::Noise => t.noise += 1,
                }
            }
        }
    }
    let misses = case
        .want
        .iter()
        .filter(|k| !outcome.entries.iter().any(|e| &e.key == *k))
        .cloned()
        .collect();
    Scored {
        case,
        misses,
        noise,
        tally,
        judge_error: outcome.judge_error.clone(),
    }
}

/// One run's measures, as the command prints them, and its verdict.
struct Report {
    text: String,
    /// What did not pass; empty: healthy.
    failures: Vec<String>,
    /// The cases the judge failed on.
    judge_failed: usize,
}

fn percent(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

/// The cases with a miss, noise or a judge that failed, or `all` of them: one
/// line each, under a heading and before a blank line. Empty with none to show.
fn cases_table(scored: &[Scored<'_>], all: bool) -> String {
    let shown: Vec<&Scored> = scored
        .iter()
        .filter(|s| all || !s.misses.is_empty() || !s.noise.is_empty() || s.judge_error.is_some())
        .collect();
    if shown.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "{:<6} {:<7} {:>5} {:>6}  missed / noise\n",
        "case", "tool", "hits", "tokens"
    );
    for s in shown {
        let mut line = format!(
            "{:<6} {:<7} {:>5} {:>6}",
            s.case.id,
            s.case.tool.name(),
            format!("{}/{}", s.tally.hits, s.tally.want),
            s.tally.tokens
        );
        if !s.misses.is_empty() {
            let _ = write!(line, "  missed {}", s.misses.join(" "));
        }
        if !s.noise.is_empty() {
            let _ = write!(line, "  noise {}", s.noise.join(" "));
        }
        if let Some(e) = &s.judge_error {
            let _ = write!(line, "  judge failed: {e}");
        }
        let _ = writeln!(out, "{}", line.trim_end());
    }
    out.push('\n');
    out
}

/// What the cases of each tool add up to.
fn by_tool(scored: &[Scored<'_>]) -> BTreeMap<Tool, Tally> {
    let mut out: BTreeMap<Tool, Tally> = BTreeMap::new();
    for s in scored {
        out.entry(s.case.tool).or_default().add(&s.tally);
    }
    out
}

/// One line per tool, under a heading.
fn tools_table(tools: &BTreeMap<Tool, Tally>) -> String {
    let mut out = format!(
        "{:<7} {:>5} {:>13} {:>13} {:>4} {:>11}\n",
        "tool", "cases", "recall", "precision", "ok", "tokens/case"
    );
    for (tool, t) in tools {
        let precision = match t.precision() {
            Some(p) => format!("{}/{} {}", t.hits, t.hits + t.noise, percent(p)),
            None => "-".to_owned(),
        };
        let _ = writeln!(
            out,
            "{:<7} {:>5} {:>13} {:>13} {:>4} {:>11.0}",
            tool.name(),
            t.cases,
            format!("{}/{} {}", t.hits, t.want, percent(t.recall())),
            precision,
            t.ok,
            t.mean_tokens()
        );
    }
    out
}

/// One line per signal, after a blank line and a heading; empty with none.
fn signals_table(signals: &BTreeMap<String, SignalTally>) -> String {
    if signals.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "\n{:<14} {:>7} {:>5} {:>4} {:>6} {:>7}\n",
        "signal (msgs)", "entries", "hits", "ok", "noise", "tokens"
    );
    for (signal, t) in signals {
        let _ = writeln!(
            out,
            "{:<14} {:>7} {:>5} {:>4} {:>6} {:>7}",
            signal, t.entries, t.hits, t.ok, t.noise, t.tokens
        );
    }
    out
}

/// What of `tools` does not pass its thresholds.
fn regressions(
    tools: &BTreeMap<Tool, Tally>,
    thresholds: &BTreeMap<Tool, Threshold>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (tool, t) in tools {
        let Some(asked) = thresholds.get(tool) else {
            continue;
        };
        let name = tool.name();
        let less = |what: &str, got: f64, least: f64| {
            format!("{name} {what} {} < {}", percent(got), percent(least))
        };
        if t.recall() < asked.recall {
            out.push(less("recall", t.recall(), asked.recall));
        }
        if let (Some(p), Some(least)) = (t.precision(), asked.precision)
            && p < least
        {
            out.push(less("precision", p, least));
        }
        if t.mean_tokens() > asked.tokens {
            out.push(format!(
                "{name} tokens/case {:.0} > {:.0}",
                t.mean_tokens(),
                asked.tokens
            ));
        }
    }
    out
}

/// Runs every case with `judge` over a new database of the project.
/// `all` prints every case, not only those with a miss or noise.
fn measure(
    judge: Option<&dyn RelevanceJudge>,
    mode: Judge,
    corpus: &Corpus,
    cases: &Cases,
    all: bool,
) -> Result<Report> {
    let mut store = Store::open_in_memory(actor())?;
    build(&mut store, corpus)?;
    let mut scored = Vec::new();
    let mut signals: BTreeMap<String, SignalTally> = BTreeMap::new();
    for case in &cases.cases {
        let outcome =
            run_case(&mut store, case, judge).with_context(|| format!("case {}", case.id))?;
        scored.push(score(case, &outcome, &mut signals));
    }
    let tools = by_tool(&scored);
    let thresholds = mode.thresholds();
    let mut failures = regressions(&tools, &cases.thresholds[thresholds]);
    let judge_failed = scored.iter().filter(|s| s.judge_error.is_some()).count();
    if judge_failed > 0 {
        failures.push(format!(
            "the judge failed on {judge_failed} case(s): not a measure of the judge"
        ));
    }
    let verdict = if failures.is_empty() {
        format!("healthy (thresholds: {thresholds})")
    } else {
        format!(
            "regressed (thresholds: {thresholds}): {}",
            failures.join("; ")
        )
    };
    let text = format!(
        "== {}\n{}{}{}\nverdict: {verdict}\n",
        mode.label(),
        cases_table(&scored, all),
        tools_table(&tools),
        signals_table(&signals)
    );
    Ok(Report {
        text,
        failures,
        judge_failed,
    })
}

/// One report for each of `judges`, in order, each over a new database of the
/// project. `record`: where the live judge's answers are written, once it
/// answered every case.
fn evaluate(judges: &[Judge], record: Option<&Path>, all: bool) -> Result<Vec<Report>> {
    let corpus = corpus()?;
    let cases = cases()?;
    check(&corpus, &cases)?;
    let mut reports = Vec::new();
    for &mode in judges {
        let report = match mode {
            Judge::Off => measure(None, mode, &corpus, &cases, all)?,
            Judge::Recorded => {
                let recorded: Recorded =
                    serde_json::from_str(ANSWERS).context("reading eval/jev.json")?;
                measure(Some(&Replay(recorded)), mode, &corpus, &cases, all)?
            }
            Judge::Live(which) => {
                let inner = relevance::named(which).map_err(anyhow::Error::msg)?;
                let recorder = Recorder {
                    inner,
                    answers: RefCell::new(BTreeMap::new()),
                };
                let report = measure(Some(&recorder), mode, &corpus, &cases, all)?;
                if let Some(path) = record {
                    // Partial answers would fail the replay on the cases
                    // left without them: better the recording there was.
                    ensure!(
                        report.judge_failed == 0,
                        "{}\nthe judge failed on {} case(s): {} was left as it was",
                        report.text,
                        report.judge_failed,
                        path.display()
                    );
                    let recorded = Recorded {
                        judge: match which {
                            Which::Jev => "jev",
                            Which::Claude => "claude",
                        }
                        .to_owned(),
                        answers: recorder.answers.into_inner(),
                    };
                    let json = serde_json::to_string_pretty(&recorded)? + "\n";
                    std::fs::write(path, json)
                        .with_context(|| format!("writing {}", path.display()))?;
                }
                report
            }
        };
        reports.push(report);
    }
    Ok(reports)
}

/// The line the command opens with.
fn heading() -> Result<String> {
    let corpus = corpus()?;
    let cases = cases()?;
    Ok(format!(
        "nomd eval: synthetic project, {} items, {} rules, {} cases",
        corpus.items.len(),
        corpus.rules.len(),
        cases.cases.len()
    ))
}

/// `nomd eval`: the reports, then the verdict as the exit status. `out` only
/// writes the synthetic project's database there.
pub fn run(
    judge: Option<&str>,
    record: Option<&Path>,
    all: bool,
    out: Option<&Path>,
) -> Result<()> {
    if let Some(path) = out {
        write_database(path)?;
        outln!(
            "wrote the synthetic project to {}: nomd --db {} ...",
            path.display(),
            path.display()
        );
        return Ok(());
    }
    let judges = match judge {
        None => vec![Judge::Off, Judge::Recorded],
        Some("off") => vec![Judge::Off],
        Some("recorded") => vec![Judge::Recorded],
        Some("jev") => vec![Judge::Live(Which::Jev)],
        Some("claude") => vec![Judge::Live(Which::Claude)],
        Some(other) => bail!("--judge {other}: off, recorded, jev or claude"),
    };
    if record.is_some() && !matches!(judges[..], [Judge::Live(_)]) {
        bail!("--record writes a live judge's answers: give --judge jev or claude");
    }
    outln!("{}", heading()?);
    let reports = evaluate(&judges, record, all)?;
    for r in &reports {
        outln!();
        out!("{}", r.text);
    }
    if let Some(path) = record {
        outln!("\nrecorded the judge's answers in {}", path.display());
    }
    if reports.iter().any(|r| !r.failures.is_empty()) {
        bail!("the context selection regressed (see the verdicts above)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The measure CI runs (#220): the synthetic project, with no judge
    /// and with Jev's recorded answers, passes its thresholds.
    #[test]
    fn the_synthetic_project_is_healthy() {
        let reports = evaluate(&[Judge::Off, Judge::Recorded], None, true).unwrap();
        for r in &reports {
            assert!(r.failures.is_empty(), "{}", r.text);
        }
    }

    #[test]
    fn a_candidate_never_recorded_fails_the_replay() {
        let mut known = BTreeMap::new();
        known.insert("#1".to_owned(), true);
        let mut answers = BTreeMap::new();
        answers.insert("msg".to_owned(), known);
        let replay = Replay(Recorded {
            judge: "jev".into(),
            answers,
        });
        let candidate = |key: &str| nomd_core::context::Candidate {
            key: key.into(),
            kind: "note".into(),
            title: "t".into(),
            text: String::new(),
        };
        let one = [candidate("#1")];
        let ask = |candidates| RelevanceAsk {
            message: "msg",
            handoff: None,
            candidates,
        };
        assert_eq!(replay.relevant(&ask(&one)).unwrap(), vec!["#1".to_owned()]);
        let two = [candidate("#1"), candidate("#2")];
        assert!(replay.relevant(&ask(&two)).unwrap_err().contains("#2"));
    }

    #[test]
    fn the_database_written_has_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("eval.db");
        write_database(&path).unwrap();
        let store = Store::open_read_only(&path).unwrap();
        assert_eq!(
            store.get_item(4).unwrap().title,
            "Remarcar uma sessão deixa o horário antigo ocupado"
        );
        assert!(
            write_database(&path)
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
    }
}

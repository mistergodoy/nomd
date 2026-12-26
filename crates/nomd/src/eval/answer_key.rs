//! The cases of the answer key, each run in a session of its own.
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

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use nomd_core::context::{
    DEFAULT_COUNTER, PROMPT_BUDGET, RelevanceJudge, START_BUDGET, TokenCounter,
};
use nomd_core::{Store, render};
use serde::Deserialize;

use super::CASES;
use super::project::Corpus;

#[derive(Deserialize)]
pub(super) struct Cases {
    /// Mode (`mechanical`, `judged`), then tool.
    pub(super) thresholds: BTreeMap<String, BTreeMap<Tool, Threshold>>,
    pub(super) cases: Vec<Case>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub(super) struct Threshold {
    pub(super) recall: f64,
    #[serde(default)]
    pub(super) precision: Option<f64>,
    /// The most tokens per case, on average.
    pub(super) tokens: f64,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
pub(super) enum Tool {
    Start,
    Prompt,
    Claim,
    Show,
    Search,
}

impl Tool {
    pub(super) fn name(self) -> &'static str {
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
pub(super) struct Case {
    pub(super) id: String,
    pub(super) tool: Tool,
    /// The message (prompt) or the query (search).
    #[serde(default)]
    input: Option<String>,
    /// The item claimed or shown.
    #[serde(default)]
    item: Option<i64>,
    /// Files changed in the worktree (prompt).
    #[serde(default)]
    changed: Vec<String>,
    pub(super) want: Vec<String>,
    #[serde(default)]
    pub(super) ok: Vec<String>,
    /// Why the key is what it is, for whoever reads the file.
    #[serde(default, rename = "why")]
    _why: Option<String>,
}

pub(super) fn cases() -> Result<Cases> {
    serde_json::from_str(CASES).context("reading eval/cases.json")
}

/// Every key of the cases names an entry of the corpus, and the tools have
/// what they read.
pub(super) fn check(corpus: &Corpus, cases: &Cases) -> Result<()> {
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

// ------------------------------------------------------------- one run

/// An item or rule a context named.
pub(super) struct Entry {
    pub(super) key: String,
    pub(super) signals: BTreeSet<String>,
    pub(super) tokens: usize,
    /// In full, not only a title line.
    pub(super) full: bool,
}

/// What one case brought and what it costs.
pub(super) struct Outcome {
    pub(super) entries: Vec<Entry>,
    pub(super) tokens: usize,
    pub(super) judge_error: Option<String>,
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

pub(super) fn run_case(
    store: &mut Store,
    case: &Case,
    judge: Option<&dyn RelevanceJudge>,
) -> Result<Outcome> {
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

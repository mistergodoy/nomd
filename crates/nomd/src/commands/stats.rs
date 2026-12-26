//! `nomd stats`: what the sessions were given, and what became of it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use nomd_core::context::{DEFAULT_COUNTER, TokenCounter};
use nomd_core::metrics::{JudgeStats, SessionStats, SignalCounts};
use nomd_core::session_log::JudgeOutcome;
use nomd_core::{Store, render};

use crate::output::outln;

/// `nomd stats`: what the last `limit` sessions were given and what became of
/// it, and the tokens of the `baseline` files, what a session would read
/// without nomd.
pub(super) fn run(store: &Store, limit: usize, baseline: &[PathBuf]) -> Result<()> {
    let sessions = store.session_stats(limit)?;
    if sessions.is_empty() {
        outln!("(no sessions with context yet)");
    } else {
        say_sessions(&sessions);
        say_totals(&sessions);
        say_signals(&sessions);
    }
    if !baseline.is_empty() {
        say_baseline(baseline)?;
    }
    Ok(())
}

/// A line for each session.
fn say_sessions(sessions: &[SessionStats]) {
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
    for s in sessions {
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
}

/// All of them together, and what the relevance judge and the subagents did.
fn say_totals(sessions: &[SessionStats]) {
    let sum = |f: fn(&SessionStats) -> i64| -> i64 { sessions.iter().map(f).sum() };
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
        sum(|s| s.tokens()) as f64 / sessions.len() as f64,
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
    for s in sessions {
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

/// What each signal brought: an item brought by two counts under both.
fn say_signals(sessions: &[SessionStats]) {
    let mut by_signal: BTreeMap<_, SignalCounts> = BTreeMap::new();
    for s in sessions {
        for (signal, o) in &s.by_signal {
            by_signal.entry(*signal).or_default().merge(o);
        }
    }
    if by_signal.is_empty() {
        return;
    }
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

/// The tokens of each file of `baseline`, and of all.
fn say_baseline(baseline: &[PathBuf]) -> Result<()> {
    let mut total = 0;
    for f in baseline {
        let text =
            std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?;
        let t = DEFAULT_COUNTER.tokens(&text);
        outln!("baseline {}: ~{t} tokens", f.display());
        total += t;
    }
    outln!("baseline: ~{total} tokens loaded every session (and every message, if re-read)");
    Ok(())
}

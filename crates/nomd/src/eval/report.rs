//! Per tool: recall (the `want` entries that came), precision (of what came
//! and is not `ok`, what was wanted) and tokens per case. Per signal, for
//! messages: the entries each signal brought, how many were wanted, `ok`
//! or noise, and their tokens. The thresholds in `cases.json` give, per
//! tool, the least recall and precision and the most tokens per case, one
//! set with no judge (`mechanical`) and one with a judge (`judged`); a run
//! is `healthy` when every tool passes, `regressed` otherwise, and the
//! command then fails.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::answer_key::{Case, Outcome, Threshold, Tool};

// ------------------------------------------------------------- the measures

#[derive(Default, Clone, Copy)]
pub(super) struct Tally {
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
pub(super) struct SignalTally {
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
pub(super) struct Scored<'a> {
    case: &'a Case,
    misses: Vec<String>,
    noise: Vec<String>,
    tally: Tally,
    pub(super) judge_error: Option<String>,
}

pub(super) fn score<'a>(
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
pub(super) struct Report {
    pub(super) text: String,
    /// What did not pass; empty: healthy.
    pub(super) failures: Vec<String>,
    /// The cases the judge failed on.
    pub(super) judge_failed: usize,
}

fn percent(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

/// The cases with a miss, noise or a judge that failed, or `all` of them: one
/// line each, under a heading and before a blank line. Empty with none to
/// show.
pub(super) fn cases_table(scored: &[Scored<'_>], all: bool) -> String {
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
pub(super) fn by_tool(scored: &[Scored<'_>]) -> BTreeMap<Tool, Tally> {
    let mut out: BTreeMap<Tool, Tally> = BTreeMap::new();
    for s in scored {
        out.entry(s.case.tool).or_default().add(&s.tally);
    }
    out
}

/// One line per tool, under a heading.
pub(super) fn tools_table(tools: &BTreeMap<Tool, Tally>) -> String {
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
pub(super) fn signals_table(signals: &BTreeMap<String, SignalTally>) -> String {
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
pub(super) fn regressions(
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

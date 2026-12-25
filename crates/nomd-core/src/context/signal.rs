//! Why an item or a rule comes with a message, and how many points each
//! reason gives.
//!
//! Every item gets a score from the signals (`Signal`):
//!
//! | Signal | Points |
//! |---|---|
//! | `#N` cited | `CITED` (brings even a closed or archived item) |
//! | a path in the prompt matches the item's `refs` | `PATH_IN_PROMPT` |
//! | a path only in the git diff (`git status`, untracked included) | `PATH_CHANGED` |
//! | full-text match | `TEXT` × (BM25 / best BM25), see below |
//! | open blocker of a relevant item | +`BLOCKER` |
//! | parent of a relevant item | +`PARENT` |
//!
//! An item enters at `THRESHOLD`. Closed tasks, debts and bugs, and
//! discarded and archived items, only enter when cited; the full-text
//! search leaves them out before it ranks (#249), so they neither take the
//! `TEXT_CANDIDATES` places nor set the best BM25 score (closed work never
//! leaves the index). A text match counts only if its
//! ratio is at least `TEXT_MIN_RATIO` **and** the item has at least two
//! of the prompt's terms (or the only one), or a matching term is written
//! in its title as a name (two capitals, or a letter next to a digit:
//! PostgreSQL, FTS5): one common word alone is noise. Paths match by suffix
//! (`store.rs` matches `crates/nomd-core/src/store.rs`; `file.rs:42` and
//! `file.rs:42:7`, line and column, count as `file.rs`).
//!
//! Priority and in-progress bonuses only reorder; they are not signals
//! (#250). The signals' points alone decide what reaches `THRESHOLD`:
//! what goes to the judge, which items bring their blockers and parent,
//! and what enters; they are the score recorded with the entry
//! (`injections.score`). The bonuses, +(4 − P) × `PRIORITY_STEP` and
//! +`IN_PROGRESS` for an item `in_progress`, then order what passed, in
//! the judge's list and in the text. So a text match alone enters from a
//! ratio of `THRESHOLD` / `TEXT` (0.4) whatever the item's priority;
//! between `TEXT_MIN_RATIO` and that, it only adds to another signal (in a
//! claim, to shared topics).

use std::collections::BTreeSet;

use crate::model::{Item, Status};

// Scores (tuned in Phase 6 from the injection metrics).
pub(super) const CITED: f64 = 100.0;
pub(super) const ALWAYS_RULE: f64 = 50.0;
pub(super) const PATH_IN_PROMPT: f64 = 8.0;
pub(super) const PATH_CHANGED: f64 = 4.0;
/// A rule's trigger matched (#202): the owner named what the rule is for,
/// or the agent is about to run it. Strong, as a path the owner wrote:
/// the judge does not overrule it.
pub(super) const TRIGGER: f64 = 8.0;
pub(super) const TEXT: f64 = 5.0;
/// A text match counts only if its BM25 score is at least this fraction of
/// the best one among the items that may enter (#249).
pub(super) const TEXT_MIN_RATIO: f64 = 0.25;
pub(super) const BLOCKER: f64 = 6.0;
pub(super) const PARENT: f64 = 4.0;
const PRIORITY_STEP: f64 = 0.3;
const IN_PROGRESS: f64 = 0.5;
pub(super) const THRESHOLD: f64 = 2.0;

/// Brought only by signals a judge may overrule: a text match or a file
/// changed in the worktree (not a `#N` or a path the user wrote).
pub(super) fn weak(signals: &BTreeSet<Signal>) -> bool {
    signals
        .iter()
        .all(|s| matches!(s, Signal::Text | Signal::PathChanged))
}

/// Priority and in-progress bonuses: they order what reached `THRESHOLD`
/// on its signals, never decide whether it does (#250).
pub(super) fn item_bonus(i: &Item) -> f64 {
    let mut b = f64::from(4 - i.priority.min(4)) * PRIORITY_STEP;
    if i.status == Status::InProgress {
        b += IN_PROGRESS;
    }
    b
}

/// Why an entry was injected, recorded with it (`injections.signals`) so
/// the metrics can say which signal brings hits and which brings noise.
/// Priority and in-progress bonuses only reorder; they are not signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Signal {
    /// `#N` in the prompt.
    Cited,
    /// File reference named in the prompt.
    PathInPrompt,
    /// File reference changed in the worktree.
    PathChanged,
    /// Full-text match.
    Text,
    /// Blocks a relevant item.
    Blocker,
    /// Parent of a relevant item.
    Parent,
    /// At start: `always` rule.
    AlwaysRule,
    /// At start: last handoff.
    Handoff,
    /// At start: item in progress.
    InProgress,
    /// A rule's trigger (#202): its words in the owner's message, or its
    /// pattern in the command the agent is about to run.
    Trigger,
    /// The relevance judge kept it (with the weak signals that brought it).
    Judged,
    /// The relevance judge was to decide on it and failed: it went in on
    /// its weak signals alone, unfiltered (#291). Entries with only weak
    /// signals and neither this nor `judged` went in with no judge asked.
    JudgeFailed,
}

impl Signal {
    pub const ALL: [Signal; 12] = [
        Signal::Cited,
        Signal::PathInPrompt,
        Signal::PathChanged,
        Signal::Text,
        Signal::Blocker,
        Signal::Parent,
        Signal::AlwaysRule,
        Signal::Handoff,
        Signal::InProgress,
        Signal::Trigger,
        Signal::Judged,
        Signal::JudgeFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Signal::Cited => "cited",
            Signal::PathInPrompt => "path_in_prompt",
            Signal::PathChanged => "path_changed",
            Signal::Text => "text",
            Signal::Blocker => "blocker",
            Signal::Parent => "parent",
            Signal::AlwaysRule => "always_rule",
            Signal::Handoff => "handoff",
            Signal::InProgress => "in_progress",
            Signal::Trigger => "trigger",
            Signal::Judged => "judged",
            Signal::JudgeFailed => "judge_failed",
        }
    }

    pub fn parse(s: &str) -> Option<Signal> {
        Signal::ALL.into_iter().find(|x| x.as_str() == s)
    }

    /// Comma-separated, as stored.
    pub(super) fn join(signals: &BTreeSet<Signal>) -> String {
        signals
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

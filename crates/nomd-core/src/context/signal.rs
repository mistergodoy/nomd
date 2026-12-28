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
//! An item enters at `THRESHOLD`. Closed tasks, debts and bugs, and discarded
//! and archived items, only enter when cited; the full-text search leaves them
//! out before it ranks (#249), so they neither take the `TEXT_CANDIDATES`
//! places nor set the best BM25 score (closed work never leaves the index). A
//! text match counts only if its ratio is at least `TEXT_MIN_RATIO` **and**
//! the item has at least two of the prompt's terms (or the only one), or a
//! matching term is written in its title as a name (two capitals, or a letter
//! next to a digit: PostgreSQL, FTS5): one common word alone is noise. Paths
//! match by suffix (`store.rs` matches `crates/nomd-core/src/store.rs`;
//! `file.rs:42` and `file.rs:42:7`, line and column, count as `file.rs`).
//!
//! A file many items cite says little about each of them (#823): the points
//! of a path divided by how many items that may enter uncited it brings are
//! its *share*. A path the message writes is a strong signal only while the
//! shares of the written ones reach `THRESHOLD` (up to four items on one
//! file); past that, the judge decides on the item as on a changed file. And
//! where no judge answered, a path counts only its share, so the `README.md`
//! or the big module that dozens of items cite brings none of them by itself.
//! A rule's scope is written for its files: its points are never shared.
//! An item that writes one file two ways (`src/a.rs`, `./src/a.rs`) gets its
//! points once, and a short name beside whole paths (`a.rs`, `src/a.rs`) is
//! no file apart.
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

use std::collections::{BTreeSet, HashMap};

use crate::model::{Item, Status, str_enum};

// Scores (tuned in Phase 6 from the injection metrics).
pub(super) const CITED: f64 = 100.0;
pub(super) const ALWAYS_RULE: f64 = 50.0;
/// A pending handoff, at the start of a session.
pub(super) const HANDOFF: f64 = 50.0;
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

/// Priority and in-progress bonuses: they order what reached `THRESHOLD`
/// on its signals, never decide whether it does (#250).
pub(super) fn item_bonus(i: &Item) -> f64 {
    let mut b = f64::from(4 - i.priority.min(4)) * PRIORITY_STEP;
    if i.status == Status::InProgress {
        b += IN_PROGRESS;
    }
    b
}

str_enum!(
    /// Why an entry was injected, recorded with it (`injections.signals`) so
    /// the metrics can say which signal brings hits and which brings noise.
    /// Priority and in-progress bonuses only reorder; they are not signals.
    Signal {
        /// `#N` in the prompt.
        Cited => "cited",
        /// File reference named in the prompt.
        PathInPrompt => "path_in_prompt",
        /// File reference changed in the worktree.
        PathChanged => "path_changed",
        /// Full-text match.
        Text => "text",
        /// Blocks a relevant item.
        Blocker => "blocker",
        /// Parent of a relevant item.
        Parent => "parent",
        /// `always` rule: at the start, or with a message when the
        /// conversation was not given it.
        AlwaysRule => "always_rule",
        /// At start: pending handoff.
        Handoff => "handoff",
        /// At start, before #92: item in progress. Only in entries recorded
        /// then; it is a title line since, with no signal.
        InProgress => "in_progress",
        /// A rule's trigger (#202): its words in the owner's message, or its
        /// pattern in the command the agent is about to run.
        Trigger => "trigger",
        /// The relevance judge kept it (with the weak signals that brought it).
        Judged => "judged",
        /// The relevance judge was to decide on it and failed: it went in on
        /// its weak signals alone, unfiltered (#291). Entries with only weak
        /// signals and neither this nor `judged` went in with no judge asked.
        JudgeFailed => "judge_failed",
    }
);

impl Signal {
    /// `None` for a name of another version of nomd.
    pub fn parse(s: &str) -> Option<Signal> {
        s.parse().ok()
    }

    /// The signals of an entry, as [`Signal::join`] stored them.
    pub(crate) fn split(signals: &str) -> Vec<Signal> {
        signals.split(',').filter_map(Signal::parse).collect()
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

/// What brings an entry, an item or a rule: its signals, and what their
/// points add up to.
#[derive(Debug, Default)]
pub(super) struct Score {
    pub(super) points: f64,
    pub(super) signals: BTreeSet<Signal>,
    /// What of `points` a path gives past its share: other items cite the
    /// same file (#823).
    unshared: f64,
    /// The shares of the paths the message writes.
    written: f64,
}

impl Score {
    /// The score of an entry that one signal brings.
    pub(super) fn of(points: f64, signal: Signal) -> Self {
        Self {
            points,
            signals: BTreeSet::from([signal]),
            ..Self::default()
        }
    }

    /// Brought only by signals a judge may overrule: a text match, a file
    /// changed in the worktree or a path the user wrote that many items cite
    /// (not a `#N` or a path few items cite).
    pub(super) fn weak(&self) -> bool {
        self.signals.iter().all(|s| match s {
            Signal::Text | Signal::PathChanged => true,
            Signal::PathInPrompt => self.written < THRESHOLD,
            _ => false,
        })
    }
}

/// The score of each entry, by its id: of the items, or of the rules.
#[derive(Debug, Default)]
pub(super) struct Scores(HashMap<i64, Score>);

impl Scores {
    /// `signal` brings entry `id`, with its points.
    pub(super) fn add(&mut self, id: i64, points: f64, signal: Signal) {
        let score = self.0.entry(id).or_default();
        score.points += points;
        score.signals.insert(signal);
    }

    /// A path brings item `id`, and `citing` items in all, with its points.
    pub(super) fn add_path(&mut self, id: i64, points: f64, signal: Signal, citing: usize) {
        self.add(id, points, signal);
        let share = points / citing.max(1) as f64;
        let score = self.0.entry(id).or_default();
        score.unshared += points - share;
        if signal == Signal::PathInPrompt {
            score.written += share;
        }
    }

    /// No judge decided: each path counts only its share (#823).
    pub(super) fn share_paths(&mut self) {
        for score in self.0.values_mut() {
            score.points -= std::mem::take(&mut score.unshared);
        }
    }

    /// Notes `signal` in entry `id`, with no points: what became of it at
    /// the relevance judge.
    pub(super) fn mark(&mut self, id: i64, signal: Signal) {
        self.0.entry(id).or_default().signals.insert(signal);
    }

    /// Takes entry `id` out, its signals with it.
    pub(super) fn remove(&mut self, id: i64) {
        self.0.remove(&id);
    }

    /// Whether anything brings entry `id`.
    pub(super) fn has(&self, id: i64) -> bool {
        self.0.contains_key(&id)
    }

    /// The entries, in no order.
    pub(super) fn ids(&self) -> impl Iterator<Item = i64> {
        self.0.keys().copied()
    }

    /// Keeps only the entries `keep` says.
    pub(super) fn retain(&mut self, keep: impl Fn(i64) -> bool) {
        self.0.retain(|&id, _| keep(id));
    }

    /// The entries that go in, strongest first, then by id. The points of
    /// the signals decide which reach [`THRESHOLD`]; `bonus` only orders
    /// them (#250).
    pub(super) fn ranked(&self, bonus: impl Fn(i64) -> f64) -> Vec<(i64, &Score)> {
        let mut out: Vec<(i64, &Score, f64)> = self
            .0
            .iter()
            .filter(|(_, s)| s.points >= THRESHOLD)
            .map(|(&id, s)| (id, s, s.points + bonus(id)))
            .collect();
        out.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
        out.into_iter().map(|(id, s, _)| (id, s)).collect()
    }
}

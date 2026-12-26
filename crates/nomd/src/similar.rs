//! Whether a new item is already recorded (#237): before an item is
//! created (`create_item` in MCP, `nomd add`), the live items of its kind
//! closest in words ([`Store::similar_items`]) go to Jev with it, and Jev
//! says whether the new one is about the same thing as one of them. Two
//! items on one subject split what is known about it: the next session
//! finds one and misses the other. The second opinion on its kind is asked
//! at the same time, on another thread (`kind_judge::alongside`, #314).
//!
//! The candidates are read before Jev is asked, and the item is written
//! after: two creations of one subject at the same time would each read
//! them without the other's item, and both be written (#617). So the
//! transaction that writes looks again ([`create_checked`]): an item of
//! the kind, close in words, created since the candidates were read sends
//! the new one back to Jev, up to [`READINGS`] times in all. A review
//! round's promotion is refused instead, for the next promote to check.
//!
//! The same request asks which items of any kind, close in words
//! ([`Store::related_items`]), bear on the new one (#238): once it is
//! created, the answer names them, with the `link` to make. An item that
//! nothing links to is found only by search; linked, `claim`, `start` and
//! `show` bring it along with the work it bears on.
//!
//! The refusal brings the start of the body of the item it names
//! ([`recorded`], #778, the owner's answer of 24/12/2026), for the agent to
//! compare the two there: with the title alone, none of 21 items created
//! again with `not_same_as` had the other opened first (#776).
//!
//! What a new item, an edited decision or a new rule contradicts is asked in
//! `conflicts`; the project's objective, and what goes to the owner, are in
//! `objective`; an update that makes an item a decision, in `retype`.
//!
//! Same switch as the kind judge (`NOMD_KIND_JUDGE`, `NOMD_KIND_JUDGE_MODEL`,
//! `NOMD_KIND_JUDGE_URL`): Jev by default, with `TYPESAFE_API_KEY`; with
//! `off`, or `claude`, or without the key, no check; with an unknown value,
//! none either, and the answer says so ([`unknown_judge`], #390;
//! [`objective_unknown_judge`], #782).
//!
//! Asking both in one request was measured against asking each alone, on
//! the requests the binary builds for this project's 216 live items, with
//! two runs of the grouped one for Jev's own noise (11/12/2026): the
//! refusals are the same (7 in each grouped run, 8 alone; the one apart,
//! #63 against #13, is rightly not refused grouped), and grouped suggests
//! slightly more links from [`RELATED_MIN`] (274 and 269 against 258,
//! answers 0.010 higher on average); the 22 pairs only the grouped request
//! suggests read right, 8 of them already linked.
//!
//! The questions on what a decision contradicts were measured the same way
//! (13/12/2026, see [`CONFLICT_MIN`]): on this project's 82 live
//! decisions, with them and without, the refusals and the related
//! suggestions stay as many (4 and 6 refusals from [`SAME_MIN`] in each
//! pair of runs; 143 and 141 suggestions without, 142 and 144 with), with
//! no drift (the mean change, signed, is 0.0003 for the same and -0.0025
//! for the related); the readings move a little more than between two runs
//! of one request (0.010 against 0.008 for the same, 0.027 against 0.017
//! for the related).
//!
//! What goes out: the new item's title and whole body, and the kind, title
//! and start of the body ([`BODY_CHARS`](candidates::BODY_CHARS)) of up to [`CANDIDATES`](candidates::CANDIDATES) items of
//! its kind and [`RELATED_CANDIDATES`](candidates::RELATED_CANDIDATES) of any kind; for a decision or a
//! note, also up to [`CONFLICT_CANDIDATES`](candidates::CONFLICT_CANDIDATES) decisions and notes, as the
//! others, and the start of the text ([`RULE_CHARS`](candidates::RULE_CHARS)) of up to
//! [`RULE_CANDIDATES`] rules; for a decision, the whole objective. For an
//! edited decision, its title and whole body with those decisions, notes
//! and rules only; for a new rule, its text with up to
//! [`CONFLICT_CANDIDATES`](candidates::CONFLICT_CANDIDATES) decisions and [`RULE_CANDIDATES_OF_RULE`] rules.
//! The new item is checked before (#245): one the creation would refuse, a
//! secret in it above all, is refused without asking; and so are an update
//! ([`before_update`]) and a rule the write would refuse (#809).

use nomd_core::{Kind, Rule, Store};

use crate::kind_judge::picked_from_env;

mod candidates;
mod conflicts;
mod create;
mod found;
mod jev;
mod objective;
mod retype;
#[cfg(test)]
mod tests;

pub use candidates::{Candidates, candidates};
pub use conflicts::{ConflictCheck, ConflictsRead, edited, new_rule};
pub use create::{Checked, Created, READINGS, create_checked, missed_each_time, promote};
pub use found::{CONFLICT_MIN, Found, RELATED_MIN, SAME_MIN, citation_note, recorded, rule_start};
pub use jev::from_env;
pub use objective::{
    Act, AgentReading, OBJECTIVE_MIN, Stance, import_question, objective_check, objective_not_run,
    objective_unknown_judge,
};
pub use retype::{CheckedRetype, before_update, retype, retype_check};

use candidates::{RULE_CANDIDATES, RULE_CANDIDATES_OF_RULE};
use found::ranked;

/// What is asked what it diverges from or contradicts: a decision, new or
/// edited (#494, #515), a new note or a new rule (#515).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    #[default]
    Decision,
    Note,
    Rule,
}

impl Subject {
    /// What an item of `kind` is asked about as; `None` for work, which
    /// settles nothing.
    pub fn of(kind: Kind) -> Option<Self> {
        match kind {
            Kind::Decision => Some(Self::Decision),
            Kind::Note => Some(Self::Note),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Note => "note",
            Self::Rule => "rule",
        }
    }

    /// The kinds of the items it is asked about; active rules always.
    fn against(self) -> &'static [Kind] {
        match self {
            Self::Decision | Self::Note => &[Kind::Decision, Kind::Note],
            Self::Rule => &[Kind::Decision],
        }
    }

    /// How many rules it is asked about, at most.
    fn rules(self) -> usize {
        match self {
            Self::Decision | Self::Note => RULE_CANDIDATES,
            Self::Rule => RULE_CANDIDATES_OF_RULE,
        }
    }

    /// It, once recorded as `id`, as a note names it.
    fn named(self, id: i64) -> String {
        match self {
            Self::Rule => format!("rule R{id}"),
            _ => format!("{} #{id}", self.as_str()),
        }
    }
}

/// What is read: an item about to be created, a decision as an update leaves
/// it, or, for `nomd similar`, an item as it is.
pub struct New<'a> {
    pub kind: Kind,
    pub title: &'a str,
    pub body: Option<&'a str>,
}

impl<'a> New<'a> {
    /// What the judge reads of `item`.
    pub fn of(item: &'a nomd_core::NewItem) -> Self {
        Self {
            kind: item.kind,
            title: &item.title,
            body: item.body.as_deref(),
        }
    }
}

/// What the judge read, by item id.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reading {
    /// For each item of the new one's kind: how sure it is that the new
    /// item is about the same thing.
    pub same: Vec<(i64, f64)>,
    /// For each item asked about as related: how sure it is that it bears
    /// on the new one.
    pub related: Vec<(i64, f64)>,
    /// For each decision and note asked about (a [`Subject`] only): how
    /// sure it is that the new one diverges from or contradicts it.
    pub conflict: Vec<(i64, f64)>,
    /// The same for each rule, by rule id.
    pub rule_conflict: Vec<(i64, f64)>,
    /// For a new decision, when the project has an objective: how sure it
    /// is that the decision diverges from it (#668).
    pub objective: Option<f64>,
    /// The decisions, notes and rules asked about that the answer left
    /// out, as a note names them (`#5 (decision: title)`, `rule R3
    /// (text)`): not read as "no contradiction", nor as a reason to drop
    /// the rest of the answer, the objective's above all.
    pub unanswered: Vec<String>,
    /// The items asked about as related that the answer left out, named the
    /// same way (#425): not read as unrelated.
    pub related_unanswered: Vec<String>,
}

pub trait SimilarJudge {
    fn read(&self, new: &New<'_>, c: &Candidates) -> Result<Reading, String>;

    /// The same for a new rule, `text`, asked only what it contradicts
    /// (#515).
    fn read_rule(&self, text: &str, c: &Candidates) -> Result<Reading, String>;
}

/// The note that the check did not run, with why: for a decision or a
/// note, the check of what it contradicts did not run either (#494, #515). Not for a
/// decision while the project has an objective: that one is not created
/// ([`objective_not_run`], #668).
pub fn not_run(kind: Kind, why: &str) -> String {
    let what = match Subject::of(kind) {
        Some(s) => format!(
            "the check for the same item already recorded, and for what the {} diverges from or \
             contradicts,",
            s.as_str()
        ),
        None => "the check for the same item already recorded".to_owned(),
    };
    format!("note: {what} did not run: {why}\n")
}

/// [`not_run`] when there is no judge because `NOMD_KIND_JUDGE` has an
/// unknown value (#390); empty when it was turned off, or has no key. Not a
/// judge that fails: a decision would then be refused while the project has
/// an objective, where with no judge the agent's own reading does
/// (`undeclared`).
pub fn unknown_judge(kind: Kind) -> String {
    picked_from_env()
        .err()
        .map(|why| not_run(kind, &why))
        .unwrap_or_default()
}

/// Judges the candidates found for `new`, in one request. A new item that
/// looks like it holds a secret is not sent (#245): the creation refuses it
/// before asking ([`Store::check_new_item`]); this holds for the other
/// callers (`nomd similar --title`) and for a check left out.
pub fn judge(judge: &dyn SimilarJudge, new: &New<'_>, c: Candidates) -> Result<Found, String> {
    judge_with(new.title, new.body, c, |c| judge.read(new, c))
}

/// [`judge`], with the reading `read` makes of the candidates.
fn judge_with(
    title: &str,
    body: Option<&str>,
    c: Candidates,
    read: impl FnOnce(&Candidates) -> Result<Reading, String>,
) -> Result<Found, String> {
    nomd_core::secrets::refuse("the title", title)
        .and_then(|()| nomd_core::secrets::refuse_opt("the body", body))
        .map_err(|e| e.to_string())?;
    if c.is_empty() {
        return Ok(Found {
            last: c.last,
            ..Found::default()
        });
    }
    let r = read(&c)?;
    let mut rule_conflict: Vec<(Rule, f64)> = c
        .rules
        .into_iter()
        .map(|rule| {
            let p = r
                .rule_conflict
                .iter()
                .find(|(id, _)| *id == rule.id)
                .map_or(0.0, |(_, p)| *p);
            (rule, p)
        })
        .collect();
    rule_conflict.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
    Ok(Found {
        same: ranked(c.same, &r.same),
        related: ranked(c.related, &r.related),
        subject: c.subject,
        conflict: ranked(c.conflict, &r.conflict),
        rule_conflict,
        objective: c.objective.map(|o| (o, r.objective.unwrap_or(0.0))),
        unanswered: r.unanswered,
        related_unanswered: r.related_unanswered,
        last: c.last,
    })
}

/// Looks for `new` among the items, `exclude` left out.
pub fn check(
    store: &Store,
    judge: &dyn SimilarJudge,
    new: &New<'_>,
    exclude: Option<i64>,
) -> Result<Found, String> {
    let c = candidates(store, new, exclude).map_err(|e| e.to_string())?;
    self::judge(judge, new, c)
}

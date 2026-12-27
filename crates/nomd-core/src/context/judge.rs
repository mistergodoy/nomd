//! The relevance judge: what it reads and what it decides. The core only
//! defines the contract.
//!
//! **Relevance judge** (`Store::context_prompt_with`, [`RelevanceJudge`]).
//! Words are a weak signal: a one-word message like "continuar" matches every
//! item that says "continua", and two common words of the project match half
//! the database. Entries brought only by a text match, a changed file or a
//! path the user wrote that many items cite (`Score::weak`, #823), that would enter
//! and the session was not given yet, go to
//! a judge with the message and the newest handoff (up to `JUDGE_MAX` items
//! and as many rules, strongest first). The message is masked first
//! ([`crate::secrets::mask`], #389), whoever calls: a key in it goes to the
//! judge as `[secret: <kind>]`, and the selection is made from the masked
//! text, as the message hook, which masks before it records, makes it. When it
//! answers, every weak entry it did not keep stays out, those past the cap
//! included; blockers and parents then come only for what is left. An item it
//! left out that is the blocker or parent of one that stays comes back by that
//! signal alone, recorded without the match the judge refused, and is not
//! listed as left out (`Context::dropped`, #303). A weak entry the session was
//! given already is not judged, since it is not given again, and brings no
//! blocker or parent either, even when there is nothing else to judge and the
//! judge is not called (#312). What it keeps goes in with the `judged` signal
//! too, so the metrics split the judge's hits and noise from entries that went
//! in without one. A `#N`, or a path the user wrote that few items
//! cite, is never judged. If the judge fails, the mechanical selection stands
//! (`Context::judge_error`), each path counting only its share
//! ([`signal`](super::signal)), and
//! the weak entries it was to decide on go in with the `judge_failed` signal:
//! the metrics tell them from entries no judge was asked about (#291). The
//! binary picks the judge (`relevance.rs` in the `nomd` crate), and the
//! message hook tells the conversation once that it failed
//! ([`Piece::JudgeFailed`](super::Piece::JudgeFailed)).
//!
//! What comes related to an item goes to it the same way
//! ([`related`](super::related)).

use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;

use super::Context;
use super::signal::{Scores, Signal};
use crate::model::{Item, Rule};
use crate::text::cut;
use crate::{Result, Store};

/// At most this many items, and this many rules, go to the judge.
pub(super) const JUDGE_MAX: usize = 12;
const JUDGE_BODY_CHARS: usize = 400;
const JUDGE_HANDOFF_CHARS: usize = 700;

/// An entry the relevance judge decides on: `key` is `#12` for an item,
/// `R3` for a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub key: String,
    /// The item's kind, or `rule`.
    pub kind: String,
    pub title: String,
    /// The start of the body (empty for a rule: its text is the title).
    pub text: String,
}

impl Candidate {
    pub(super) fn item(i: &Item) -> Self {
        Self {
            key: item_key(i.id),
            kind: i.kind.as_str().to_owned(),
            title: i.title.clone(),
            text: cut(i.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS),
        }
    }

    pub(super) fn rule(r: &Rule) -> Self {
        Self {
            key: rule_key(r.id),
            kind: "rule".to_owned(),
            title: cut(&r.text, JUDGE_BODY_CHARS),
            text: String::new(),
        }
    }
}

/// The key of item `id` ([`Candidate::key`]).
pub(super) fn item_key(id: i64) -> String {
    format!("#{id}")
}

/// The key of rule `id` ([`Candidate::key`]).
pub(super) fn rule_key(id: i64) -> String {
    format!("R{id}")
}

/// What the judge reads: the user's message (or, for what is related to an
/// item, the work on it: `Work on #12 (task): ..`), the newest handoff (what
/// the conversation is probably continuing) and the candidates.
#[derive(Debug, Clone, Copy)]
pub struct RelevanceAsk<'a> {
    pub message: &'a str,
    pub handoff: Option<&'a str>,
    pub candidates: &'a [Candidate],
}

/// Decides which candidates the agent needs, for a message or for the work on
/// an item. The core only defines the contract; the binary answers it with a
/// language model.
pub trait RelevanceJudge {
    /// The keys of the candidates to keep. An error keeps them all.
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> std::result::Result<Vec<String>, String>;

    /// Why the judge will not answer now, asked right before it would be
    /// (#700): the hook it runs in has too little of its time left. The
    /// selection then goes as without a judge, unfiltered, and
    /// [`Context::judge_declined`] says why. `None` by default: it answers.
    fn declines(&self) -> Option<String> {
        None
    }
}

/// What the judge is asked, owned: whoever asks it may have let go of the
/// store (#535).
#[derive(Debug)]
pub(super) struct JudgeAsk {
    message: String,
    handoff: Option<String>,
    candidates: Vec<Candidate>,
}

impl JudgeAsk {
    /// Asks the judge, if there is one and anything to ask (seconds).
    pub(super) fn judge(self, judge: Option<&dyn RelevanceJudge>) -> JudgeAnswer {
        let Some(judge) = judge.filter(|_| !self.candidates.is_empty()) else {
            return JudgeAnswer::NotAsked;
        };
        if let Some(why) = judge.declines() {
            return JudgeAnswer::Declined(why);
        }
        let begun = Instant::now();
        let answer = judge.relevant(&RelevanceAsk {
            message: &self.message,
            handoff: self.handoff.as_deref(),
            candidates: &self.candidates,
        });
        JudgeAnswer::Asked {
            took: begun.elapsed(),
            keys: self.candidates.into_iter().map(|c| c.key).collect(),
            answer,
        }
    }
}

/// What came of asking the judge.
#[derive(Debug)]
pub(super) enum JudgeAnswer {
    /// There is no judge, or nothing to ask it.
    NotAsked,
    /// It has too little time left, and says so (#700): the selection goes
    /// as without a judge.
    Declined(String),
    Asked {
        /// The keys of the candidates it read.
        keys: Vec<String>,
        /// Those it keeps, or why it failed.
        answer: std::result::Result<Vec<String>, String>,
        took: Duration,
    },
}

impl JudgeAnswer {
    /// Whether the entry of `key`, one the judge decides on, goes in: not
    /// when the judge answered and did not keep it, even one past the cap,
    /// which it did not read (it would rank below those it read).
    pub(super) fn keeps(&self, key: &str) -> bool {
        match self {
            JudgeAnswer::Asked {
                answer: Ok(kept), ..
            } => kept.iter().any(|k| k == key),
            _ => true,
        }
    }

    /// Whether the mechanical selection stands because the judge did not
    /// answer: it failed or declined.
    pub(super) fn missed(&self) -> bool {
        matches!(
            self,
            JudgeAnswer::Declined(_) | JudgeAnswer::Asked { answer: Err(_), .. }
        )
    }

    /// Does to the entries it decides on, `ids` of `scores`, what it says:
    /// one it keeps gets the `judged` signal, one it was to decide on and
    /// failed `judge_failed` (#291), and one it did not keep leaves with its
    /// signals. So one that comes back as the blocker or parent of an entry
    /// that stays comes by that signal alone, not by the match the judge
    /// refused (#303). Returns those that left.
    pub(super) fn apply(
        &self,
        scores: &mut Scores,
        ids: &[i64],
        key: fn(i64) -> String,
    ) -> Vec<i64> {
        let mark = match self {
            JudgeAnswer::NotAsked | JudgeAnswer::Declined(_) => None,
            JudgeAnswer::Asked { answer: Ok(_), .. } => Some(Signal::Judged),
            JudgeAnswer::Asked { answer: Err(_), .. } => Some(Signal::JudgeFailed),
        };
        let mut left = Vec::new();
        for &id in ids {
            if !self.keeps(&key(id)) {
                scores.remove(id);
                left.push(id);
            } else if let Some(signal) = mark {
                scores.mark(id, signal);
            }
        }
        left
    }

    /// Says it in `ctx`; `dropped` are the keys of the entries it left out
    /// that stay out.
    pub(super) fn note(self, ctx: &mut Context, dropped: Vec<String>) {
        ctx.dropped = dropped;
        match self {
            JudgeAnswer::NotAsked => {}
            JudgeAnswer::Declined(why) => ctx.judge_declined = Some(why),
            JudgeAnswer::Asked { keys, answer, took } => {
                match answer {
                    Ok(kept) => {
                        ctx.kept = keys.iter().filter(|k| kept.contains(k)).cloned().collect();
                    }
                    Err(e) => ctx.judge_error = Some(e),
                }
                ctx.asked = keys;
                ctx.judge_took = Some(took);
            }
        }
    }
}

impl Store {
    /// The question to the judge about `candidates`, for `message`. The
    /// handoff is read only when there is something to ask.
    pub(super) fn judge_ask(
        &self,
        message: String,
        candidates: Vec<Candidate>,
    ) -> Result<JudgeAsk> {
        let handoff = if candidates.is_empty() {
            None
        } else {
            self.handoff_for_judge()?
        };
        Ok(JudgeAsk {
            message,
            handoff,
            candidates,
        })
    }

    /// The newest recorded handoff, as the judge reads it: what the
    /// conversation is probably continuing.
    fn handoff_for_judge(&self) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT summary, next_step FROM sessions WHERE summary IS NOT NULL
                  ORDER BY coalesce(handoff_event, 0) DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .map(|(done, next)| {
                let mut s = format!("done: {}", cut(&done, JUDGE_HANDOFF_CHARS));
                if let Some(next) = next {
                    s.push_str(&format!("\nnext: {}", cut(&next, JUDGE_HANDOFF_CHARS)));
                }
                s
            }))
    }
}

//! The relevance judge: what it reads and what it decides. The core only
//! defines the contract.
//!
//! **Relevance judge** (`Store::context_prompt_with`, [`RelevanceJudge`]).
//! Words are a weak signal: a one-word message like "continuar" matches
//! every item that says "continua", and two common words of the project
//! match half the database. Entries brought only by a text match or a
//! changed file (`weak`), that would enter and the session was not given
//! yet, go to a judge with the message and the newest handoff (up to
//! `JUDGE_MAX` items and as many rules, strongest first). The message is
//! masked first ([`crate::secrets::mask`], #389), whoever calls: a key in
//! it goes to the judge as `[secret: <kind>]`, and the selection is made
//! from the masked text, as the message hook, which masks before it
//! records, makes it. When it answers,
//! every weak entry it did not keep stays out, those past the cap included;
//! blockers and parents then come only for what is left. An item it left
//! out that is the blocker or parent of one that stays comes back by that
//! signal alone, recorded without the match the judge refused, and is not
//! listed as left out (`Context::dropped`, #303). A weak entry the session
//! was given already is not judged, since it is not given again, and
//! brings no blocker or parent either, even when there is nothing else to
//! judge and the judge is not called (#312). What it keeps
//! goes in with the `judged` signal too, so the metrics split the judge's
//! hits and noise from entries that went in without one. A `#N` or a path
//! the user wrote is never judged. If the judge fails, the mechanical
//! selection stands (`Context::judge_error`), and the weak entries it was
//! to decide on go in with the `judge_failed` signal: the metrics tell
//! them from entries no judge was asked about (#291). The binary picks the
//! judge (`relevance.rs` in the `nomd` crate), and the message hook tells
//! the conversation once that it failed ([`Piece::JudgeFailed`](super::Piece::JudgeFailed)).

use rusqlite::OptionalExtension;

use crate::{Result, Store};

/// At most this many items, and this many rules, go to the judge.
pub(super) const JUDGE_MAX: usize = 12;
pub(super) const JUDGE_BODY_CHARS: usize = 400;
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

/// What the judge reads: the user's message, the newest handoff (what the
/// conversation is probably continuing) and the candidates.
#[derive(Debug, Clone, Copy)]
pub struct RelevanceAsk<'a> {
    pub message: &'a str,
    pub handoff: Option<&'a str>,
    pub candidates: &'a [Candidate],
}

/// Decides which candidates the agent needs for a message. The core only
/// defines the contract; the binary answers it with a language model.
pub trait RelevanceJudge {
    /// The keys of the candidates to keep. An error keeps them all.
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> std::result::Result<Vec<String>, String>;

    /// Why the judge will not answer now, asked right before it would be
    /// (#700): the hook it runs in has too little of its time left. The
    /// selection then goes as without a judge, unfiltered, and
    /// [`Context::judge_declined`](super::Context::judge_declined) says why. `None` by default: it answers.
    fn declines(&self) -> Option<String> {
        None
    }
}

/// The first `max` characters on one line, with `…` when cut.
pub(super) fn excerpt(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        one
    } else {
        let mut s: String = one.chars().take(max).collect();
        s.push('…');
        s
    }
}

impl Store {
    /// The newest recorded handoff, as the judge reads it: what the
    /// conversation is probably continuing.
    pub(super) fn latest_handoff(&self) -> Result<Option<String>> {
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
                let mut s = format!("done: {}", excerpt(&done, JUDGE_HANDOFF_CHARS));
                if let Some(next) = next {
                    s.push_str(&format!("\nnext: {}", excerpt(&next, JUDGE_HANDOFF_CHARS)));
                }
                s
            }))
    }
}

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
use std::collections::BTreeMap;

use nomd_core::context::{RelevanceAsk, RelevanceJudge};
use serde::{Deserialize, Serialize};

use crate::judge::Which;

/// A judge's answers, by message, then candidate: kept or not.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Recorded {
    pub(super) judge: String,
    pub(super) answers: BTreeMap<String, BTreeMap<String, bool>>,
}

// ------------------------------------------------------------- the judges

/// Which judge a run uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Judge {
    /// None: the mechanical selection.
    Off,
    /// Jev's answers recorded in `eval/jev.json`.
    Recorded,
    /// That judge, over the network.
    Live(Which),
}

impl Judge {
    pub(super) fn label(self) -> &'static str {
        match self {
            Judge::Off => "mechanical selection (no judge)",
            Judge::Recorded => "Jev, recorded answers (eval/jev.json)",
            Judge::Live(Which::Jev) => "Jev, live",
            Judge::Live(Which::Claude) => "Claude (Haiku), live",
        }
    }

    pub(super) fn thresholds(self) -> &'static str {
        match self {
            Judge::Off => "mechanical",
            _ => "judged",
        }
    }
}

/// Replays recorded answers; a candidate never answered fails it.
pub(super) struct Replay(pub(super) Recorded);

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
pub(super) struct Recorder {
    pub(super) inner: Box<dyn RelevanceJudge>,
    pub(super) answers: RefCell<BTreeMap<String, BTreeMap<String, bool>>>,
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

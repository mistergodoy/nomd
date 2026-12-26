//! What is close in words to what is written, for the judge to read.

use nomd_core::{Item, Kind, Rule, Store};

use super::{New, Subject};

/// Items sent with the new one, at most.
pub(super) const CANDIDATES: usize = 5;
/// How much of each candidate's body goes.
pub(super) const BODY_CHARS: usize = 1500;

/// Items of any kind asked about as related, at most.
pub(super) const RELATED_CANDIDATES: usize = 6;

/// Decisions and notes asked about as contradicted by a decision, a note or a
/// rule, at most (#494, #515).
pub(super) const CONFLICT_CANDIDATES: usize = 6;
/// Rules asked about as contradicted by a decision or a note, at most.
pub(super) const RULE_CANDIDATES: usize = 3;
/// The same for a new rule (#515): it is short, and the long rules of a
/// project take the first places by words alone.
pub(super) const RULE_CANDIDATES_OF_RULE: usize = 6;
/// How much of a rule's text goes.
pub(super) const RULE_CHARS: usize = 1500;

/// The candidates for `new`: items of its kind that may be the same
/// ([`Store::similar_items`]), items of any kind that may bear on it
/// ([`Store::related_items`]); for a decision or a note, the decisions, notes
/// and rules it may contradict ([`conflict_candidates`]); and for a decision
/// the project's objective, if any ([`Store::objective`]). `exclude` is left
/// out.
pub fn candidates(
    store: &Store,
    new: &New<'_>,
    exclude: Option<i64>,
) -> nomd_core::Result<Candidates> {
    let decision = new.kind == Kind::Decision;
    // Before the searches: an item created between is looked at twice,
    // never missed (#617).
    let last = store.last_item_id()?;
    Ok(Candidates {
        same: store.similar_items(new.kind, new.title, new.body, exclude, CANDIDATES)?,
        related: store.related_items(new.title, new.body, exclude, RELATED_CANDIDATES)?,
        objective: if decision { store.objective()? } else { None },
        last: Some(last),
        ..match Subject::of(new.kind) {
            Some(s) => conflict_candidates(store, s, new.title, new.body, exclude)?,
            None => Candidates::default(),
        }
    })
}

/// What `subject`, `title` and `body` (a rule's text as the title), may
/// contradict, and nothing else to ask: the decisions and notes
/// ([`Store::conflict_items`]) and the active rules
/// ([`Store::conflict_rules`]) close to it in words.
pub(super) fn conflict_candidates(
    store: &Store,
    subject: Subject,
    title: &str,
    body: Option<&str>,
    exclude: Option<i64>,
) -> nomd_core::Result<Candidates> {
    let conflict =
        store.conflict_items(subject.against(), title, body, exclude, CONFLICT_CANDIDATES)?;
    Ok(Candidates {
        subject,
        conflict,
        rules: store.conflict_rules(title, body, subject.rules())?,
        ..Candidates::default()
    })
}

/// What [`candidates`] found, for [`judge`](super::judge).
#[derive(Default)]
pub struct Candidates {
    pub same: Vec<Item>,
    pub related: Vec<Item>,
    /// What is asked what it contradicts.
    pub subject: Subject,
    /// Decisions and notes it may contradict.
    pub conflict: Vec<Item>,
    /// Rules it may contradict.
    pub rules: Vec<Rule>,
    /// The project's objective, which a new decision may diverge from
    /// (#668).
    pub objective: Option<String>,
    /// The newest item when they were read (`Store::last_item_id`, #617);
    /// `None` when no item was searched for.
    pub last: Option<i64>,
}

impl Candidates {
    /// The objective a decision is read against, as the writes take it
    /// (`given`, #668), refused if it is another by then: `Some(None)` when
    /// the project has none, `None` for an item of another kind, as where no
    /// judge is asked.
    pub fn objective_given(&self, kind: Kind) -> Option<Option<String>> {
        (kind == Kind::Decision).then(|| self.objective.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.same.is_empty()
            && self.related.is_empty()
            && self.conflict.is_empty()
            && self.rules.is_empty()
            && self.objective.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::similar::tests::{NEW, item};
    use crate::similar::{Reading, SimilarJudge, judge};

    /// #245: a secret in the new item never goes to the judge, whoever
    /// calls it.
    #[test]
    fn a_new_item_with_a_secret_is_not_sent() {
        struct Never;
        impl SimilarJudge for Never {
            fn read_rule(&self, _: &str, _: &Candidates) -> Result<Reading, String> {
                unreachable!()
            }
            fn read(&self, _: &New<'_>, _: &Candidates) -> Result<Reading, String> {
                panic!("a secret was sent to the judge")
            }
        }
        let candidates = || Candidates {
            same: vec![item(1, Kind::Task, "Deploy the release")],
            ..Candidates::default()
        };
        let token = "ghp_1234567890abcdefghijABCDEFGHIJ123456";
        let body = format!("push with {token}");
        for new in [
            New {
                body: Some(&body),
                ..NEW
            },
            New {
                title: &body,
                ..NEW
            },
        ] {
            let Err(e) = self::judge(&Never, &new, candidates()) else {
                panic!("judged")
            };
            assert!(e.contains("GitHub token") && !e.contains("ghp_"), "{e}");
        }
    }
}

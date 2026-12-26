//! How close two candidates of a round are ([`Store::similar_candidates`]),
//! read by the terms the search uses, computed when asked: there is no index to
//! keep current. It warns, it never refuses: the judge of what is already
//! recorded runs only at the promotion, against the items that existed
//! (`nomd round promote`).

use std::collections::HashSet;

use super::candidates::Candidate;
use crate::{Result, Store};

/// Terms of a candidate's text read for closeness, at most (as the
/// closeness of a new item, `Store::similar_items`).
const TERMS: usize = 48;
/// Terms two candidates share, at least, to be close at all.
const CLOSE_MIN_TERMS: usize = 3;

/// A candidate close in words to another, with the terms they share.
#[derive(Debug, Clone)]
pub struct Close {
    pub candidate: Candidate,
    /// Terms shared by the titles.
    pub title_terms: usize,
    /// Terms shared by the whole texts.
    pub terms: usize,
    /// Close enough to warn that the two may be one finding.
    pub alike: bool,
}

/// Two candidates close enough to warn that they may be one finding: at
/// least half the terms of the shorter title shared (the titles of a round
/// all speak of the same code, so the words of the whole text alone match
/// too much), and at least three terms of the whole texts.
fn is_alike(
    title_terms_a: usize,
    title_terms_b: usize,
    shared_title: usize,
    shared: usize,
) -> bool {
    let shorter = title_terms_a.min(title_terms_b).max(1);
    shared >= CLOSE_MIN_TERMS && shared_title * 2 >= shorter && shared_title > 0
}

/// Terms of a candidate's title, and of its whole text.
fn candidate_terms(title: &str, body: Option<&str>) -> (Vec<String>, HashSet<String>) {
    let title_terms = crate::search::terms(title, TERMS);
    let all = crate::search::terms(&format!("{title} {}", body.unwrap_or("")), TERMS);
    (title_terms, all.into_iter().collect())
}

impl Store {
    /// The candidates of the same round closest in words to candidate
    /// `id`, most alike first, at most `max`: those sharing at least three
    /// terms, the title's counting ten times. What the reviewers read
    /// instead of every title of the round.
    pub fn similar_candidates(&self, id: i64, max: usize) -> Result<Vec<Close>> {
        let c = self.candidate(id)?;
        self.close_to(c.round_id, &c.title, c.body.as_deref(), Some(id), max)
    }

    /// The candidates of round `round` closest in words to `title` and
    /// `body`, `exclude` left out, as [`Store::similar_candidates`].
    fn close_to(
        &self,
        round: i64,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<Close>> {
        let (title_terms, all) = candidate_terms(title, body);
        let mut out = Vec::new();
        for other in self.candidates(round, None)? {
            if Some(other.id) == exclude {
                continue;
            }
            let (other_title, other_all) = candidate_terms(&other.title, other.body.as_deref());
            let shared = all.intersection(&other_all).count();
            if shared < CLOSE_MIN_TERMS.min(all.len()).max(1) {
                continue;
            }
            let shared_title = title_terms
                .iter()
                .filter(|t| other_title.contains(t))
                .count();
            out.push(Close {
                alike: is_alike(title_terms.len(), other_title.len(), shared_title, shared),
                candidate: other,
                title_terms: shared_title,
                terms: shared,
            });
        }
        out.sort_by_key(|c| {
            (
                std::cmp::Reverse(c.title_terms * 10 + c.terms),
                c.candidate.id,
            )
        });
        out.truncate(max);
        Ok(out)
    }
}

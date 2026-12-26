//! The check by meaning: what a [`TopicJudge`] is asked about a new topic or
//! alias, and what is made of its answer.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::IMPORTED;
use super::gates::Known;
use super::names::slug;
use crate::{Error, Result};

/// What a semantic judge says about a proposed topic. Each topic is named
/// by its name or by one of its aliases (#424); a word that is neither
/// counts for nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The existing topic it is the same subject as.
    pub same_as: Option<String>,
    /// Existing topics related to it but different.
    pub close: Vec<String>,
}

/// Judges by meaning whether a proposed topic repeats an existing one.
/// Implemented outside the core (the CLI asks a language model); tests use
/// a fake.
pub trait TopicJudge {
    /// `existing`: name and description of each topic to compare with.
    /// `Err`: the judge could not run (the reason goes into the note).
    fn judge(
        &self,
        existing: &[(String, String)],
        name: &str,
        description: &str,
    ) -> std::result::Result<Verdict, String>;
}

/// No semantic check: only the lexical gates.
pub struct NoJudge;

impl TopicJudge for NoJudge {
    fn judge(
        &self,
        _: &[(String, String)],
        _: &str,
        _: &str,
    ) -> std::result::Result<Verdict, String> {
        Err("no semantic judge configured".to_owned())
    }
}

/// The judge's verdict, kept to topics that exist, each by its name (an
/// answer with an alias is the topic's name, #424).
#[derive(Debug, Default)]
pub(super) struct Semantic {
    pub(super) same_as: Option<String>,
    pub(super) close: BTreeSet<String>,
}

/// A topic as the judge sees it: name, and description with its aliases.
fn shown(k: &Known) -> (String, String) {
    let mut d = k.description.clone();
    if k.slugs.len() > 1 {
        let _ = write!(d, " (also called: {})", k.slugs[1..].join(", "));
    }
    (k.name.clone(), d)
}

/// Whether the semantic judge compares with this topic (all but [`IMPORTED`]).
fn judged_with(k: &Known) -> bool {
    k.name != IMPORTED
}

fn not_run(e: String) -> String {
    format!("the semantic check did not run ({e}); only the lexical checks were made")
}

/// The topic of `pool` a name in the judge's answer stands for: its name
/// or one of its aliases, which the judge sees in the description
/// ([`shown`]) and may answer with, being the word nearest the proposed one
/// (#424). A name ahead of an alias. Any other word is one the judge made
/// up and counts for nothing.
fn named<'a>(pool: &[&'a Known], answer: &str) -> Option<&'a Known> {
    let n = slug(answer);
    pool.iter()
        .find(|k| k.name == n)
        .or_else(|| pool.iter().find(|k| k.slugs.contains(&n)))
        .copied()
}

/// Asks the judge, comparing with `pool`. `Err` holds the note.
fn ask(
    judge: &dyn TopicJudge,
    pool: &[&Known],
    name: &str,
    description: &str,
) -> std::result::Result<Semantic, String> {
    let pool: Vec<&Known> = pool.iter().copied().filter(|k| judged_with(k)).collect();
    if pool.is_empty() {
        return Ok(Semantic::default());
    }
    let existing: Vec<(String, String)> = pool.iter().map(|k| shown(k)).collect();
    let v = judge.judge(&existing, name, description).map_err(not_run)?;
    let known = |n: &str| named(&pool, n).map(|k| k.name.clone());
    let same_as = v.same_as.as_deref().and_then(known);
    let close = v
        .close
        .iter()
        .filter_map(|n| known(n))
        .filter(|n| Some(n) != same_as.as_ref())
        .collect();
    Ok(Semantic { same_as, close })
}

/// What the lexical checks let through of a topic to create or change, for
/// the judge to read with no store at hand (#535).
#[derive(Debug)]
pub struct TopicAsk {
    pub(super) name: String,
    /// The description to compare: a new topic's, or the new one of a topic
    /// that exists; `None` when only aliases are to be read.
    pub(super) description: Option<String>,
    /// The description the topic goes by, for its aliases.
    pub(super) own_description: String,
    /// The aliases to add, as slugs.
    pub(super) aliases: Vec<String>,
    /// The topics to compare with: all but the one that changes.
    pub(super) others: Vec<Known>,
    /// The `topics_version` they were read at.
    pub(super) seen: i64,
}

/// What the judge made of a [`TopicAsk`], which the write goes by.
#[derive(Debug)]
pub struct TopicReading {
    pub(super) semantic: Semantic,
    /// The semantic check did not run, and why.
    pub(super) note: Option<String>,
    pub(super) seen: i64,
}

impl TopicAsk {
    /// Asks the judge (seconds): the description, then each new alias,
    /// until it fails. Refuses an alias it places in another topic.
    pub fn judge(&self, judge: &dyn TopicJudge) -> Result<TopicReading> {
        let others: Vec<&Known> = self.others.iter().collect();
        let (semantic, mut note) = match &self.description {
            None => (Semantic::default(), None),
            Some(d) => match ask(judge, &others, &self.name, d) {
                Ok(s) => (s, None),
                Err(n) => (Semantic::default(), Some(n)),
            },
        };
        for a in &self.aliases {
            if note.is_some() {
                break;
            }
            note = check_alias_meaning(judge, a, &self.name, &self.own_description, &others)?;
        }
        Ok(TopicReading {
            semantic,
            note,
            seen: self.seen,
        })
    }
}

/// A new alias of `own` that the judge places in another topic, by its
/// name or one of its aliases ([`named`]), is ambiguous. The judge sees
/// every topic, `own` included, without being told which one the alias is
/// meant for: told, it tends to agree. Returns the note when the judge did
/// not run.
fn check_alias_meaning(
    judge: &dyn TopicJudge,
    alias: &str,
    own: &str,
    own_description: &str,
    others: &[&Known],
) -> Result<Option<String>> {
    let others: Vec<&Known> = others.iter().copied().filter(|k| judged_with(k)).collect();
    let mut existing: Vec<(String, String)> = others.iter().map(|k| shown(k)).collect();
    existing.push((own.to_owned(), own_description.to_owned()));
    existing.sort();
    let description = "a word proposed as another name (alias) for one of the topics above";
    let v = match judge.judge(&existing, alias, description) {
        Ok(v) => v,
        Err(e) => return Ok(Some(not_run(e))),
    };
    match v.same_as.and_then(|n| named(&others, &n)) {
        Some(k) => Err(Error::invalid(format!(
            "alias '{alias}' would be ambiguous: a semantic check judged it the topic \
             '{}' ({}), not '{own}'",
            k.name, k.description
        ))),
        None => Ok(None),
    }
}

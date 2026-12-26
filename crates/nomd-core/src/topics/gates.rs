//! What the words of a new topic, alias or description are checked against: the
//! topics there are, by name and by description.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rusqlite::Connection;

use super::meaning::Semantic;
use super::names::{check_slug, key, levenshtein, reserved, slug, without_digits};
use crate::search::terms;
use crate::{Error, Result, db};

/// Shortest accepted reason in `distinct_from`.
const MIN_REASON_CHARS: usize = 15;
const MIN_DESCRIPTION_CHARS: usize = 20;
const MIN_DESCRIPTION_TERMS: usize = 3;
/// Share of the smaller description's terms found in the other one.
const DESCRIPTION_OVERLAP: f64 = 0.5;
const DESCRIPTION_MIN_COMMON: usize = 3;

/// Why a name or description looks like an existing topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closeness {
    /// Same words once normalized: refused outright.
    SameName,
    /// A typo away.
    Spelling,
    /// One name's words contain the other's.
    Contains,
    /// One is named in the other's description.
    NamedInDescription,
    /// The descriptions share most of their words.
    Description,
    /// The semantic judge found them related.
    Judged,
}

impl Closeness {
    fn says(self) -> &'static str {
        match self {
            Closeness::SameName => "same name once accents, plurals and endings are removed",
            Closeness::Spelling => "names a typo apart",
            Closeness::Contains => "one name contains the other",
            Closeness::NamedInDescription => "one is named in the other's description",
            Closeness::Description => "descriptions share most of their words",
            Closeness::Judged => "a semantic check found them related",
        }
    }
}

/// One existing topic as the checks see it.
#[derive(Debug)]
pub(super) struct Known {
    pub(super) name: String,
    pub(super) description: String,
    /// Keys of its name and aliases.
    keys: Vec<Vec<String>>,
    /// Slugs of its name and aliases.
    pub(super) slugs: Vec<String>,
    /// Terms of name, aliases and description.
    terms: BTreeSet<String>,
}

/// The aliases of each topic that has any, by name.
pub(crate) fn aliases(conn: &Connection) -> Result<BTreeMap<String, Vec<String>>> {
    Ok(db::grouped(db::rows(
        conn,
        "SELECT topic, alias FROM topic_aliases ORDER BY topic, alias",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?))
}

pub(super) fn known(conn: &Connection) -> Result<Vec<Known>> {
    let mut aliases = aliases(conn)?;
    let rows = db::rows(
        conn,
        "SELECT name, description FROM topics ORDER BY name",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )?;
    Ok(rows
        .into_iter()
        .map(|(name, description)| {
            let mut slugs = vec![name.clone()];
            slugs.extend(aliases.remove(&name).unwrap_or_default());
            let keys = slugs.iter().map(|s| key(s)).collect();
            let terms = description_terms(&slugs.join(" "), &description);
            Known {
                name,
                description,
                keys,
                slugs,
                terms,
            }
        })
        .collect())
}

pub(super) fn description_terms(names: &str, description: &str) -> BTreeSet<String> {
    terms(&format!("{} {description}", names.replace('-', " ")), 64)
        .into_iter()
        .collect()
}

/// How close a name (and, for a topic, its description terms) is to `k`.
pub(super) fn closeness(
    slug: &str,
    desc: Option<&BTreeSet<String>>,
    k: &Known,
) -> Option<Closeness> {
    let mine = key(slug);
    if k.keys.contains(&mine) {
        return Some(Closeness::SameName);
    }
    for other in &k.slugs {
        let shorter = slug.len().min(other.len());
        let limit = if shorter <= 5 { 1 } else { 2 };
        if shorter >= 3
            && levenshtein(slug, other) <= limit
            && without_digits(slug) != without_digits(other)
        {
            return Some(Closeness::Spelling);
        }
    }
    let contains = |a: &[String], b: &[String]| !a.is_empty() && a.iter().all(|w| b.contains(w));
    if k.keys
        .iter()
        .any(|other| contains(&mine, other) || contains(other, &mine))
    {
        return Some(Closeness::Contains);
    }
    let desc = desc?;
    let name_in = |name: &[String], terms: &BTreeSet<String>| {
        !name.is_empty() && name.iter().all(|w| terms.contains(w))
    };
    let other_desc_terms = description_terms("", &k.description);
    if name_in(&mine, &other_desc_terms) || k.keys.iter().any(|other| name_in(other, desc)) {
        return Some(Closeness::NamedInDescription);
    }
    let common = desc.intersection(&k.terms).count();
    let smaller = desc.len().min(k.terms.len()).max(1);
    if common >= DESCRIPTION_MIN_COMMON && common as f64 / smaller as f64 >= DESCRIPTION_OVERLAP {
        return Some(Closeness::Description);
    }
    None
}

pub(super) fn check_description(description: &str) -> Result<String> {
    let d = description.trim();
    if d.chars().count() < MIN_DESCRIPTION_CHARS || terms(d, 64).len() < MIN_DESCRIPTION_TERMS {
        return Err(Error::invalid(format!(
            "a topic needs a description of at least {MIN_DESCRIPTION_CHARS} characters saying \
             what belongs under it (list its synonyms too: they help catch duplicates)"
        )));
    }
    crate::secrets::refuse("the description", d)?;
    Ok(d.to_owned())
}

/// Refuses a secret in a reason of `distinct_from` (#325), before the judge
/// is asked: alone, and after the topic's name, as it is stored and as
/// `verify` reads it.
pub(super) fn check_reasons(distinct_from: &[(String, String)]) -> Result<()> {
    for (topic, reason) in distinct_from {
        let reason = reason.trim();
        crate::secrets::refuse("a reason in distinct_from", reason)?;
        let kept = format!("{}: {reason}", slug(topic));
        crate::secrets::refuse("a reason in distinct_from, after its topic", &kept)?;
    }
    Ok(())
}

/// Close topics without a reason in `distinct_from` → refusal. Returns the
/// reasons to keep, one `name: reason` per line.
pub(super) fn check_close(
    slug: &str,
    desc: &BTreeSet<String>,
    others: &[&Known],
    distinct_from: &[(String, String)],
    semantic: &Semantic,
) -> Result<Option<String>> {
    if let Some(k) = semantic
        .same_as
        .as_ref()
        .and_then(|n| others.iter().find(|k| k.name == *n))
    {
        return Err(Error::invalid(format!(
            "a semantic check judged '{slug}' the same subject as the topic '{}' ({}). \
             Tag with '{}'; if this word is how people call it, add it as an alias of '{}' \
             (update_topic add_aliases). If they really are different subjects, rewrite the \
             description so the difference is explicit and retry.",
            k.name, k.description, k.name, k.name
        )));
    }
    let reasons: BTreeMap<String, &str> = distinct_from
        .iter()
        .map(|(t, r)| (self::slug(t), r.trim()))
        .collect();
    let mut same = Vec::new();
    let mut missing = Vec::new();
    let mut kept = Vec::new();
    for k in others {
        let Some(c) = closeness(slug, Some(desc), k).or_else(|| {
            semantic
                .close
                .contains(&k.name)
                .then_some(Closeness::Judged)
        }) else {
            continue;
        };
        if c == Closeness::SameName {
            same.push(k);
            continue;
        }
        match reasons.get(&k.name) {
            Some(r) if r.chars().count() >= MIN_REASON_CHARS => {
                kept.push(format!("{}: {r}", k.name));
            }
            _ => missing.push((k, c)),
        }
    }
    if let Some(k) = same.first() {
        return Err(same_name(slug, k));
    }
    if !missing.is_empty() {
        let mut msg = format!(
            "'{slug}' looks too close to existing topics; synonyms registered as different \
             topics split the search. If it is the same subject, tag with the existing topic \
             (or add '{slug}' as its alias). If it really is different, retry with \
             distinct_from = {{topic: why it is different}} (at least {MIN_REASON_CHARS} \
             characters) for each of these:"
        );
        for (k, c) in &missing {
            let _ = write!(msg, "\n- {}: {} ({})", k.name, k.description, c.says());
        }
        return Err(Error::invalid(msg));
    }
    Ok((!kept.is_empty()).then(|| kept.join("\n")))
}

fn same_name(slug: &str, k: &Known) -> Error {
    Error::invalid(format!(
        "'{slug}' is the topic '{}' ({}): {}. Tag with '{}'; if this word is how people \
         call it, add it as an alias of '{}' (update_topic add_aliases).",
        k.name,
        k.description,
        Closeness::SameName.says(),
        k.name,
        k.name
    ))
}

/// Gate 2 alone, before spending a semantic check.
pub(super) fn refuse_same_name(slug: &str, pool: &[&Known]) -> Result<()> {
    match pool
        .iter()
        .find(|k| closeness(slug, None, k) == Some(Closeness::SameName))
    {
        Some(k) => Err(same_name(slug, k)),
        None => Ok(()),
    }
}

/// An alias must not be (close to) any topic but its own.
fn check_alias(raw: &str, own: &str, all: &[Known]) -> Result<String> {
    let a = slug(raw);
    check_slug(&a, "alias", raw)?;
    let k = key(&a);
    if k.is_empty() {
        return Err(Error::invalid(format!(
            "alias {raw:?} has no meaningful word"
        )));
    }
    if let Some(r) = reserved(&a) {
        return Err(Error::invalid(format!(
            "alias '{a}' repeats '{r}', a kind or status: items already have that field"
        )));
    }
    for t in all {
        if t.name == own {
            if t.slugs.contains(&a) {
                return Err(Error::invalid(format!(
                    "'{a}' is already a name of '{own}'"
                )));
            }
            continue;
        }
        if let Some(c) = closeness(&a, None, t) {
            return Err(Error::invalid(format!(
                "alias '{a}' would be ambiguous with topic '{}' ({}): {}",
                t.name,
                t.description,
                c.says()
            )));
        }
    }
    Ok(a)
}

/// The aliases a request adds to `own`, each checked by [`check_alias`],
/// as slugs: each once, in the order given, and without `own` itself
/// (named among the aliases of a new topic). Two spellings of one slug
/// (`Manual`, `manual`) are one alias: inserted twice, the second hit the
/// table's key and the whole request failed with SQLite's message (#373);
/// judged twice, they cost a second call.
pub(super) fn new_aliases(raw: &[String], own: &str, all: &[Known]) -> Result<Vec<String>> {
    let mut aliases = Vec::new();
    for r in raw {
        let a = check_alias(r, own, all)?;
        if a != own && !aliases.contains(&a) {
            aliases.push(a);
        }
    }
    Ok(aliases)
}

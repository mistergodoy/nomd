//! The project's vocabulary of topics: the only values an item tag may
//! take. Each topic has a description saying what belongs under it, so the
//! agent picks one by reading them.
//!
//! Synonyms registered as different topics would split the search, so a
//! new topic (or alias) goes through three gates:
//!
//! 1. **Read the list first**: the caller passes the `topics_version` it got
//!    from [`Store::list_topics`]; any topic change since bumps it. For an
//!    alias of a topic that exists it may be left out (#369): the alias is
//!    compared with every topic here, and the version read before that
//!    stands for it.
//! 2. **Same name**: once normalized like the search (accents, plurals,
//!    stem), a name equal to an existing topic or alias is refused
//!    outright. So is a kind or status (`bugs`, `Decisões`, `em andamento`),
//!    compared without the stem (#368): the search's stemmer is Portuguese,
//!    and on the English kinds and statuses it refused Portuguese words
//!    that are no form of them (`dono` as `done`).
//! 3. **Close**: a name a typo away, one name containing the other, one
//!    named in the other's description, or descriptions sharing most of
//!    their words. Refused unless the caller says, for each close topic,
//!    why this one is different (`distinct_from`), which is kept.
//!
//! Gates 2 and 3 are lexical: synonyms with no word in common get past
//! them. A [`TopicJudge`] adds the meaning: a language model that says
//! whether the new topic is the same subject as an existing one (refused,
//! like gate 2) or related to some (added to gate 3). It runs before the
//! write transaction (it takes seconds) and the write checks the version
//! again, for a new alias too: a verdict on topics that changed meanwhile
//! is not used. A caller whose store others wait for (the MCP server's, one
//! for every call, #535) asks it with the store free: what to ask
//! ([`Store::topic_ask`], [`Store::topic_update_ask`]), the judge
//! ([`TopicAsk::judge`]), the write ([`Store::create_topic_read`],
//! [`Store::update_topic_read`]). Without a judge, or when it fails, the lexical gates still apply
//! and the result carries a note saying the semantic check did not run.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rusqlite::{Connection, OptionalExtension, params};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::search::{name_words, name_words_unstemmed, terms};
use crate::store::Writer;
use crate::{Error, Result, Status, Store};

/// The topic `nomd import-md` tags what it brings in with (migration 0006).
/// It marks where an item came from, not what it is about, so the semantic
/// judge never compares with it: any new subject would look related to
/// "items still to sort" (#31). [`Store::merge_topic`] refuses it either way
/// (#370): merged, the next import would tag with another subject.
pub const IMPORTED: &str = "imported";
/// Active topics per project: past this, merge before adding.
pub const MAX_TOPICS: usize = 40;
/// Tags per item.
pub const MAX_TAGS_PER_ITEM: usize = 3;
/// Shortest accepted reason in `distinct_from`.
pub const MIN_REASON_CHARS: usize = 15;
const MIN_DESCRIPTION_CHARS: usize = 20;
const MIN_DESCRIPTION_TERMS: usize = 3;
/// Share of the smaller description's terms found in the other one.
const DESCRIPTION_OVERLAP: f64 = 0.5;
const DESCRIPTION_MIN_COMMON: usize = 3;

/// Kinds and statuses, in English and Portuguese: they already have their
/// own fields, a topic must not repeat them. A name is compared with them
/// by [`reserved_key`], without the stemmer (#368), so the feminine of each
/// Portuguese participle is a word of its own here (aberta, feita).
const RESERVED: &[&str] = &[
    "task",
    "debt",
    "decision",
    "note",
    "bug",
    "open",
    "in-progress",
    "review",
    "awaiting-owner",
    "blocked",
    "done",
    "discarded",
    "tarefa",
    "debito",
    "divida",
    "decisao",
    "nota",
    "erro",
    "defeito",
    "aberto",
    "aberta",
    "andamento",
    "bloqueado",
    "bloqueada",
    "feito",
    "feita",
    "concluido",
    "concluida",
    "descartado",
    "descartada",
    "pendente",
    "pendencia",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub name: String,
    pub description: String,
    pub aliases: Vec<String>,
    /// Items tagged with it, by status (archived ones left out).
    pub counts: BTreeMap<Status, i64>,
}

#[derive(Debug, Clone, Default)]
pub struct NewTopic {
    pub name: String,
    pub description: String,
    pub aliases: Vec<String>,
    /// For each close topic the core named: why this one is different.
    pub distinct_from: Vec<(String, String)>,
    /// `topics_version` from the last [`Store::list_topics`].
    pub seen_version: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct TopicPatch {
    pub description: Option<String>,
    /// Two spellings of one slug (`Manual`, `manual`) are one alias, here
    /// and in `remove_aliases` (#373).
    pub add_aliases: Vec<String>,
    pub remove_aliases: Vec<String>,
    /// As in [`NewTopic`], when the new description is close to another topic.
    pub distinct_from: Vec<(String, String)>,
    /// Required with a new description. With new aliases alone, optional:
    /// given, it must be the current one; left out, the version read before
    /// the checks takes its place, and the write is refused if the topics
    /// changed since (#369).
    pub seen_version: Option<i64>,
}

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

/// A result and, when the semantic check did not run, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged<T> {
    pub value: T,
    pub note: Option<String>,
}

/// The judge's verdict, kept to topics that exist, each by its name (an
/// answer with an alias is the topic's name, #424).
#[derive(Debug, Default)]
struct Semantic {
    same_as: Option<String>,
    close: BTreeSet<String>,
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
    name: String,
    /// The description to compare: a new topic's, or the new one of a topic
    /// that exists; `None` when only aliases are to be read.
    description: Option<String>,
    /// The description the topic goes by, for its aliases.
    own: String,
    /// The aliases to add, as slugs.
    aliases: Vec<String>,
    /// The topics to compare with: all but the one that changes.
    others: Vec<Known>,
    /// The `topics_version` they were read at.
    seen: i64,
}

/// What the judge made of a [`TopicAsk`], which the write goes by.
#[derive(Debug)]
pub struct TopicReading {
    semantic: Semantic,
    /// The semantic check did not run, and why.
    note: Option<String>,
    seen: i64,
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
            note = check_alias_meaning(judge, a, &self.name, &self.own, &others)?;
        }
        Ok(TopicReading {
            semantic,
            note,
            seen: self.seen,
        })
    }
}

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

/// Lowercase, no accents, words joined by `-` (`"Busca de Contexto"` →
/// `busca-de-contexto`).
pub fn slug(raw: &str) -> String {
    let folded: String = raw
        .trim()
        .to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect();
    folded
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn check_slug(s: &str, what: &str, raw: &str) -> Result<()> {
    let n = s.chars().count();
    if !(2..=32).contains(&n) || !s.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Err(Error::invalid(format!(
            "{what} {raw:?} must have 2 to 32 letters, digits or '-' and start with a letter"
        )));
    }
    Ok(())
}

/// Normalized words of a name (search stems, stopwords dropped; not the
/// prose-only ones, so `todo` is a name, #366). Numbers stay, without
/// leading zeros: the search drops one-character terms, and fase-6 and
/// fase-7 are not the same name.
fn key(slug: &str) -> Vec<String> {
    key_by(slug, name_words)
}

/// [`key`] without the stemmer: accents, plurals and stopwords only. What
/// a name is compared with [`RESERVED`] by (#368): the stemmer is
/// Portuguese and the list has English words, which it joined with
/// Portuguese ones that are no form of them (dono refused as done,
/// progresso as in-progress, notar as note).
fn reserved_key(slug: &str) -> Vec<String> {
    key_by(slug, name_words_unstemmed)
}

fn key_by(slug: &str, words: fn(&str, usize) -> Vec<String>) -> Vec<String> {
    let is_number = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = slug.split('-').filter(|p| !is_number(p)).collect();
    let mut k = words(&parts.join(" "), 16);
    for part in slug.split('-').filter(|p| is_number(p)) {
        let n = part.trim_start_matches('0');
        let n = if n.is_empty() { "0" } else { n };
        if !k.iter().any(|t| t == n) {
            k.push(n.to_owned());
        }
    }
    k.sort();
    k
}

/// The slug without its digits: two names equal here differ only in
/// numbers (v1 and v2), which is no misspelling.
fn without_digits(slug: &str) -> String {
    slug.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// The kind or status a name repeats, if any.
fn reserved(slug: &str) -> Option<&'static str> {
    let k = reserved_key(slug);
    RESERVED.iter().copied().find(|r| reserved_key(r) == k)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != *cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// One existing topic as the checks see it.
#[derive(Debug)]
struct Known {
    name: String,
    description: String,
    /// Keys of its name and aliases.
    keys: Vec<Vec<String>>,
    /// Slugs of its name and aliases.
    slugs: Vec<String>,
    /// Terms of name, aliases and description.
    terms: BTreeSet<String>,
}

fn known(conn: &Connection) -> Result<Vec<Known>> {
    let mut aliases: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut stmt = conn.prepare("SELECT alias, topic FROM topic_aliases ORDER BY alias")?;
    for r in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (alias, topic) = r?;
        aliases.entry(topic).or_default().push(alias);
    }
    let mut stmt = conn.prepare("SELECT name, description FROM topics ORDER BY name")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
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

fn description_terms(names: &str, description: &str) -> BTreeSet<String> {
    terms(&format!("{} {description}", names.replace('-', " ")), 64)
        .into_iter()
        .collect()
}

/// How close a name (and, for a topic, its description terms) is to `k`.
fn closeness(slug: &str, desc: Option<&BTreeSet<String>>, k: &Known) -> Option<Closeness> {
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

fn version(conn: &Connection) -> Result<i64> {
    Ok(conn
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'topics_version'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn check_seen(conn: &Connection, seen: Option<i64>) -> Result<()> {
    let current = version(conn)?;
    if seen != Some(current) {
        return Err(Error::invalid(format!(
            "read the current topics first: call list_topics (topics_version is {current}), \
             check that none of them already covers this subject, then retry with \
             seen_version = {current}. Each topic created or changed moves the version on: \
             make these calls one at a time, not in parallel"
        )));
    }
    Ok(())
}

fn check_description(description: &str) -> Result<String> {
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
fn check_reasons(distinct_from: &[(String, String)]) -> Result<()> {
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
fn check_close(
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
fn refuse_same_name(slug: &str, pool: &[&Known]) -> Result<()> {
    match pool
        .iter()
        .find(|k| closeness(slug, None, k) == Some(Closeness::SameName))
    {
        Some(k) => Err(same_name(slug, k)),
        None => Ok(()),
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
fn new_aliases(raw: &[String], own: &str, all: &[Known]) -> Result<Vec<String>> {
    let mut aliases = Vec::new();
    for r in raw {
        let a = check_alias(r, own, all)?;
        if a != own && !aliases.contains(&a) {
            aliases.push(a);
        }
    }
    Ok(aliases)
}

/// The topic a tag stands for: its name or one of its aliases. Unknown →
/// refusal naming the nearest topics. Another spelling of the same name
/// (plural, accents) is the topic.
pub(crate) fn resolve_tag(conn: &Connection, raw: &str) -> Result<String> {
    resolve(conn, raw, false)
}

/// The tag a filter by topic looks for: the one rule of `ls`, `search`,
/// `todo` and the web (#259). As [`resolve_tag`], with one addition: a tag
/// stored outside the topics (from before them, which `verify` reports) is
/// found as written, ahead of another spelling of a topic. Any other
/// unknown word is refused naming the nearest topics, not taken for a tag
/// no item has: an empty list would read as "nothing about it".
pub(crate) fn resolve_filter(conn: &Connection, raw: &str) -> Result<String> {
    resolve(conn, raw, true)
}

fn resolve(conn: &Connection, raw: &str, stored: bool) -> Result<String> {
    let s = slug(raw);
    if let Some(t) = lookup(conn, &s)? {
        return Ok(t);
    }
    if stored {
        let found: Option<String> = conn
            .query_row(
                "SELECT name FROM tags WHERE name IN (?1, ?2)
                  ORDER BY name = ?1 DESC LIMIT 1",
                [raw.trim(), s.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(t) = found {
            return Ok(t);
        }
    }
    let all = known(conn)?;
    if let Some(k) = all
        .iter()
        .find(|k| closeness(&s, None, k) == Some(Closeness::SameName))
    {
        return Ok(k.name.clone());
    }
    let near: Vec<String> = all
        .iter()
        .filter(|k| closeness(&s, None, k).is_some())
        .map(|k| format!("'{}' ({})", k.name, k.description))
        .collect();
    let mut msg = format!("'{s}' is not a topic of this project.");
    if near.is_empty() {
        msg.push_str(" Call list_topics and pick one; create_topic only if none fits.");
    } else {
        let _ = write!(msg, " Did you mean {}?", near.join(" or "));
    }
    Err(Error::invalid(msg))
}

/// Topic name for a name or alias, if there is one.
pub(crate) fn lookup(conn: &Connection, slug: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM topics WHERE name = ?1
             UNION ALL SELECT topic FROM topic_aliases WHERE alias = ?1",
            [slug],
            |r| r.get(0),
        )
        .optional()?)
}

impl Writer<'_> {
    fn bump_topics(&self) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES ('topics_version', '1')
             ON CONFLICT(key) DO UPDATE SET value = CAST(value AS INTEGER) + 1",
            [],
        )?;
        Ok(())
    }

    fn insert_alias(&self, alias: &str, topic: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO topic_aliases(alias, topic) VALUES (?1, ?2)",
            params![alias, topic],
        )?;
        self.event("topic", topic, "update", Some("alias"), None, Some(alias))
    }
}

impl Store {
    /// Every topic, with its aliases and item counts, and the
    /// `topics_version` to pass back when creating one. The version is read
    /// before the list (#414): a topic another process writes in between
    /// leaves an old version, which `check_seen` refuses, never a list
    /// without it under the version that has it.
    pub fn list_topics(&self) -> Result<(i64, Vec<Topic>)> {
        let conn = self.connection();
        let version = version(conn)?;
        let mut counts: BTreeMap<String, BTreeMap<Status, i64>> = BTreeMap::new();
        let mut stmt = conn.prepare(
            "SELECT t.name, i.status, count(*) FROM tags t JOIN items i ON i.id = t.item_id
              WHERE i.archived = 0 GROUP BY 1, 2",
        )?;
        for r in stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Status>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })? {
            let (name, status, n) = r?;
            counts.entry(name).or_default().insert(status, n);
        }
        let topics = known(conn)?
            .into_iter()
            .map(|k| Topic {
                counts: counts.remove(&k.name).unwrap_or_default(),
                aliases: k.slugs[1..].to_vec(),
                name: k.name,
                description: k.description,
            })
            .collect();
        Ok((version, topics))
    }

    /// Registers a topic after the checks in the module docs. Returns its
    /// name (as a slug), and a note when the semantic check did not run.
    pub fn create_topic(
        &mut self,
        new: NewTopic,
        judge: &dyn TopicJudge,
    ) -> Result<Judged<String>> {
        let reading = self.topic_ask(&new)?.judge(judge)?;
        self.create_topic_read(new, &reading)
    }

    /// The first step of [`Store::create_topic`]: what to ask the judge of
    /// `new`, once the lexical checks let it through.
    pub fn topic_ask(&self, new: &NewTopic) -> Result<TopicAsk> {
        let name = slug(&new.name);
        check_slug(&name, "topic name", &new.name)?;
        let k = key(&name);
        if k.is_empty() {
            return Err(Error::invalid(format!(
                "topic name {:?} has no meaningful word",
                new.name
            )));
        }
        if let Some(r) = reserved(&name) {
            return Err(Error::invalid(format!(
                "'{name}' repeats '{r}', a kind or status: items already have that field \
                 (list_items filters by kind and status)"
            )));
        }
        let description = check_description(&new.description)?;
        check_reasons(&new.distinct_from)?;

        // Before asking the judge (seconds): what the lexical checks refuse
        // anyway, without a semantic verdict to add.
        let all = known(self.connection())?;
        check_seen(self.connection(), new.seen_version)?;
        if all.len() >= MAX_TOPICS {
            return Err(Error::invalid(format!(
                "this project already has {MAX_TOPICS} topics: merge close ones \
                 (merge_topic) before adding another"
            )));
        }
        let pool: Vec<&Known> = all.iter().collect();
        refuse_same_name(&name, &pool)?;
        let aliases = new_aliases(&new.aliases, &name, &all)?;

        Ok(TopicAsk {
            name,
            own: description.clone(),
            description: Some(description),
            aliases,
            others: all,
            seen: new.seen_version.unwrap_or_default(),
        })
    }

    /// The last step of [`Store::create_topic`]: the write, with what the
    /// judge read. The checks run again: the topics may have changed since.
    pub fn create_topic_read(
        &mut self,
        new: NewTopic,
        reading: &TopicReading,
    ) -> Result<Judged<String>> {
        let name = slug(&new.name);
        let description = check_description(&new.description)?;
        check_reasons(&new.distinct_from)?;
        let name = self.write(|w| {
            check_seen(w.conn, new.seen_version)?;
            let all = known(w.conn)?;
            let desc = description_terms(&name, &description);
            let others: Vec<&Known> = all.iter().collect();
            let distinctions =
                check_close(&name, &desc, &others, &new.distinct_from, &reading.semantic)?;
            let aliases = new_aliases(&new.aliases, &name, &all)?;
            w.conn.execute(
                "INSERT INTO topics(name, description, distinctions) VALUES (?1, ?2, ?3)",
                params![name, description, distinctions],
            )?;
            w.event("topic", &name, "create", None, None, Some(&description))?;
            if let Some(d) = &distinctions {
                w.event(
                    "topic",
                    &name,
                    "update",
                    Some("distinctions"),
                    None,
                    Some(d),
                )?;
            }
            for a in &aliases {
                w.insert_alias(a, &name)?;
            }
            w.bump_topics()?;
            Ok(name)
        })?;
        Ok(Judged {
            value: name,
            note: reading.note.clone(),
        })
    }

    /// Changes a topic's description or aliases. Returns whether anything
    /// changed, and a note when the semantic check did not run.
    pub fn update_topic(
        &mut self,
        name: &str,
        patch: TopicPatch,
        judge: &dyn TopicJudge,
    ) -> Result<Judged<bool>> {
        let reading = self.topic_update_ask(name, &patch)?.judge(judge)?;
        self.update_topic_read(name, patch, &reading)
    }

    /// The first step of [`Store::update_topic`]: what to ask the judge, the
    /// new description against the other topics, and each new alias, once
    /// the lexical checks let them through.
    pub fn topic_update_ask(&self, name: &str, patch: &TopicPatch) -> Result<TopicAsk> {
        let name = slug(name);
        let description = patch
            .description
            .as_deref()
            .map(check_description)
            .transpose()?;
        check_reasons(&patch.distinct_from)?;
        // What the aliases are checked against. Read before the topics: one
        // created between the two reads leaves the version old, and the
        // write refuses.
        let seen = match patch.seen_version {
            Some(v) => v,
            None => version(self.connection())?,
        };
        let mut all = known(self.connection())?;
        let Some(at) = all.iter().position(|k| k.name == name) else {
            return Err(Error::invalid(format!("no topic '{name}'")));
        };
        if !patch.add_aliases.is_empty() {
            check_seen(self.connection(), Some(seen))?;
        }
        let changed = description.clone().filter(|d| *d != all[at].description);
        if changed.is_some() {
            check_seen(self.connection(), patch.seen_version)?;
        }
        let aliases = new_aliases(&patch.add_aliases, &name, &all)?;
        let current = all.remove(at);
        Ok(TopicAsk {
            name,
            own: description.unwrap_or(current.description),
            description: changed,
            aliases,
            others: all,
            seen,
        })
    }

    /// The last step of [`Store::update_topic`]: the write, with what the
    /// judge read, refused if the topics changed since.
    pub fn update_topic_read(
        &mut self,
        name: &str,
        patch: TopicPatch,
        reading: &TopicReading,
    ) -> Result<Judged<bool>> {
        let name = slug(name);
        let description = patch
            .description
            .as_deref()
            .map(check_description)
            .transpose()?;
        check_reasons(&patch.distinct_from)?;

        let changed = self.write(|w| {
            let all = known(w.conn)?;
            let Some(cur) = all.iter().find(|k| k.name == name) else {
                return Err(Error::invalid(format!("no topic '{name}'")));
            };
            if !patch.add_aliases.is_empty() {
                check_seen(w.conn, Some(reading.seen))?;
            }
            let mut changed = false;
            if let Some(d) = description.filter(|d| *d != cur.description) {
                check_seen(w.conn, patch.seen_version)?;
                let desc = description_terms(&cur.slugs.join(" "), &d);
                let others: Vec<&Known> = all.iter().filter(|k| k.name != name).collect();
                let distinctions = check_close(
                    &name,
                    &desc,
                    &others,
                    &patch.distinct_from,
                    &reading.semantic,
                )?;
                w.conn.execute(
                    "UPDATE topics SET description = ?1,
                            distinctions = coalesce(?2, distinctions),
                            updated_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
                      WHERE name = ?3",
                    params![d, distinctions, name],
                )?;
                w.event(
                    "topic",
                    &name,
                    "update",
                    Some("description"),
                    Some(&cur.description),
                    Some(&d),
                )?;
                changed = true;
            }
            // Each slug once, as the aliases added: removed twice, the
            // second found none and refused the request.
            let mut removed = BTreeSet::new();
            for a in &patch.remove_aliases {
                let a = slug(a);
                if !removed.insert(a.clone()) {
                    continue;
                }
                let n = w.conn.execute(
                    "DELETE FROM topic_aliases WHERE alias = ?1 AND topic = ?2",
                    params![a, name],
                )?;
                if n == 0 {
                    return Err(Error::invalid(format!("'{a}' is not an alias of '{name}'")));
                }
                w.event("topic", &name, "update", Some("alias"), Some(&a), None)?;
                changed = true;
            }
            for a in new_aliases(&patch.add_aliases, &name, &all)? {
                w.insert_alias(&a, &name)?;
                changed = true;
            }
            if changed {
                w.bump_topics()?;
            }
            Ok(changed)
        })?;
        Ok(Judged {
            value: changed,
            note: reading.note.clone(),
        })
    }

    /// Merges `from` into `into`: its items get `into`, and `from` (with
    /// its aliases) becomes an alias of `into`. Returns how many items
    /// were retagged. [`IMPORTED`] is refused on both sides (#370): as
    /// `from`, the next import would tag with `into`, its items still to sort
    /// mixed with the sorted ones; as `into`, a subject would become an alias
    /// of a topic the judge never compares with.
    pub fn merge_topic(&mut self, from: &str, into: &str) -> Result<usize> {
        let (from, into) = (slug(from), slug(into));
        if from == into {
            return Err(Error::invalid("merge a topic into a different one"));
        }
        if from == IMPORTED || into == IMPORTED {
            return Err(Error::invalid(format!(
                "'{IMPORTED}' is not a subject: it marks what nomd import-md brought in, still \
                 to sort, so it cannot be merged; to sort an item, change its tags"
            )));
        }
        self.write(|w| {
            for t in [&from, &into] {
                let exists: bool = w.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM topics WHERE name = ?1)",
                    [t],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(Error::invalid(format!("no topic '{t}'")));
                }
            }
            // Where the merge's events begin, kept in its last one: a tag
            // the session changed right before is no part of it (#756).
            let first: i64 =
                w.conn
                    .query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM events", [], |r| {
                        r.get(0)
                    })?;
            let items: Vec<i64> = w
                .conn
                .prepare("SELECT item_id FROM tags WHERE name = ?1 ORDER BY item_id")?
                .query_map([&from], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in &items {
                w.conn.execute(
                    "DELETE FROM tags WHERE item_id = ?1 AND name = ?2",
                    params![id, from],
                )?;
                w.event(
                    "tag",
                    &format!("{id}:{from}"),
                    "delete",
                    None,
                    Some(&from),
                    None,
                )?;
                let n = w.conn.execute(
                    "INSERT OR IGNORE INTO tags(item_id, name) VALUES (?1, ?2)",
                    params![id, into],
                )?;
                if n == 1 {
                    w.event(
                        "tag",
                        &format!("{id}:{into}"),
                        "create",
                        None,
                        None,
                        Some(&into),
                    )?;
                }
            }
            w.conn.execute(
                "UPDATE topic_aliases SET topic = ?1 WHERE topic = ?2",
                params![into, from],
            )?;
            w.conn
                .execute("DELETE FROM topics WHERE name = ?1", [&from])?;
            w.event(
                "topic",
                &from,
                "delete",
                Some("merged_into"),
                Some(&first.to_string()),
                Some(&into),
            )?;
            w.insert_alias(&from, &into)?;
            w.bump_topics()?;
            Ok(items.len())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// #414: a topic another process writes while the list is read, at
    /// whichever step of the reading, is in the list or leaves it with a
    /// version `create_topic` refuses.
    #[test]
    fn a_topic_written_while_the_list_is_read_is_in_it_or_makes_it_old() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, crate::Actor::default()).unwrap();
        let other = Arc::new(Mutex::new(Connection::open(&db).unwrap()));
        let (mut inside, mut missed) = (0, 0);
        for step in 0.. {
            assert!(step < 10_000, "the reading does not end");
            let name = format!("t{step}");
            let (conn, new, mut n) = (other.clone(), name.clone(), 0);
            let written = Arc::new(Mutex::new(false));
            let done = written.clone();
            s.connection_mut()
                .progress_handler(
                    1,
                    Some(move || {
                        if n == step {
                            conn.lock()
                                .unwrap()
                                .execute_batch(&format!(
                                    "BEGIN;
                                     INSERT INTO topics(name, description) VALUES ('{new}', '{new}, written meanwhile');
                                     INSERT INTO meta(key, value) VALUES ('topics_version', '1')
                                       ON CONFLICT(key) DO UPDATE SET value = value + 1;
                                     COMMIT;"
                                ))
                                .unwrap();
                            *done.lock().unwrap() = true;
                        }
                        n += 1;
                        false
                    }),
                )
                .unwrap();
            let (seen, topics) = s.list_topics().unwrap();
            s.connection_mut()
                .progress_handler(0, None::<fn() -> bool>)
                .unwrap();
            if !*written.lock().unwrap() {
                break;
            }
            inside += 1;
            if !topics.iter().any(|t| t.name == name) {
                missed += 1;
                assert!(check_seen(s.connection(), Some(seen)).is_err(), "{step}");
            }
            // The same list at each step.
            other
                .lock()
                .unwrap()
                .execute("DELETE FROM topics WHERE name = ?1", [&name])
                .unwrap();
        }
        assert!(inside > 0 && missed > 0, "{inside} {missed}");
    }
}

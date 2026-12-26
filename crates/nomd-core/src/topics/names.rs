//! The names of the topics: the slug of one, the words it is compared by, and
//! the topic a word stands for.

use std::fmt::Write as _;

use rusqlite::{Connection, OptionalExtension};

use super::gates::{Closeness, closeness, known};
use crate::search::{fold, name_words, name_words_unstemmed};
use crate::{Error, Result};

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

/// Lowercase, no accents, words joined by `-` (`"Busca de Contexto"` →
/// `busca-de-contexto`).
pub fn slug(raw: &str) -> String {
    fold(raw)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// The slug of `raw`, the name of a topic or an alias (`what` it is), once
/// it is one a topic can have: its length, a letter first, a word that says
/// something.
pub(super) fn checked_slug(raw: &str, what: &str) -> Result<String> {
    let s = slug(raw);
    let n = s.chars().count();
    if !(2..=32).contains(&n) || !s.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Err(Error::invalid(format!(
            "{what} {raw:?} must have 2 to 32 letters, digits or '-' and start with a letter"
        )));
    }
    if key(&s).is_empty() {
        return Err(Error::invalid(format!(
            "{what} {raw:?} has no meaningful word"
        )));
    }
    Ok(s)
}

/// Normalized words of a name (search stems, stopwords dropped; not the
/// prose-only ones, so `todo` is a name, #366). Numbers stay, without
/// leading zeros: the search drops one-character terms, and fase-6 and
/// fase-7 are not the same name.
pub(super) fn key(slug: &str) -> Vec<String> {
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
pub(super) fn without_digits(slug: &str) -> String {
    slug.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// The kind or status a name repeats, if any.
pub(super) fn reserved(slug: &str) -> Option<&'static str> {
    let k = reserved_key(slug);
    RESERVED.iter().copied().find(|r| reserved_key(r) == k)
}

pub(super) fn levenshtein(a: &str, b: &str) -> usize {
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
fn lookup(conn: &Connection, slug: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM topics WHERE name = ?1
             UNION ALL SELECT topic FROM topic_aliases WHERE alias = ?1",
            [slug],
            |r| r.get(0),
        )
        .optional()?)
}

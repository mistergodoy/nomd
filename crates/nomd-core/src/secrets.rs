//! Keys, tokens and passwords never go into the database (#169).
//!
//! The database stays out of git, but it is copied into backups and
//! exports, and its text goes into other sessions' context and to the
//! relevance judge (an external service). So the write path checks what
//! comes in, with one detector ([`scan`]) and two policies:
//!
//! - **refuse** ([`refuse`]): text an agent or a person writes on purpose: an
//!   item (its title and body, why it is blocked or returned, what was done,
//!   why no note came of it, its references), a question to the owner, its
//!   alternatives and the answer, the rules with their scope and triggers,
//!   the brief, the objective, the topics and the reasons that tell them
//!   apart, the handoffs, the candidates of a review round and their
//!   verdicts, the name of an image, the notes on archived markdown files.
//!   The error names the field, the kind of secret and where it starts, never
//!   the value, so the agent can write it again without it;
//! - **mask** ([`mask`]): text nomd captures and cannot send back (the user's
//!   message, also for the judge that reads it, the injected context, the
//!   automatic handoff, the values of the history, an imported markdown file,
//!   the log of calls), and what the judge of a priority is sent. The secret
//!   is replaced by `[secret: <kind>]`. Of a text of any size from outside
//!   kept only in part (a server's error page), [`mask_cut`] reads only the
//!   start, and masks the word it read only in part; [`mask_cut_with`] masks
//!   a value given too (the key nomd called the service with).
//!
//! `nomd verify` looks for secrets in what an older nomd already stored.
//!
//! What counts as a secret:
//! - known formats, by prefix and shape (`formats`);
//! - assignments to a secret-sounding name (`assign`, with the names in
//!   `names`), whose value is a real one (`value`): with `:`, which prose uses
//!   too, where its name stands tells a literal in quotes from a word
//!   (`literal`), and so does what is open around it (`nesting`, and
//!   `markdown` for the code spans);
//! - long random-looking strings (`formats`).
//!
//! Not secrets: commit hashes, UUIDs and other hex strings (session ids,
//! sha256), Claude Code's call and agent ids (`toolu_`, `msg_`, `agent_`),
//! placeholders (`$TOKEN`, `<token>`, `***`, `${VAR}`), the name of a
//! secret in its place (#361: `postgres://user:password@localhost`,
//! `mysql://root:pass@localhost`, `f(token=token)`) and text this module
//! already masked. But a value an older nomd masked only up to its first
//! space or delimiter (before #360) is masked whole: what follows the mask
//! from a space or a delimiter on is the rest of the secret, and masking it
//! again gives what masking the original gives now.

use std::collections::HashSet;

use crate::{Error, Result};

mod assign;
mod escapes;
mod formats;
mod json;
mod literal;
mod markdown;
mod masking;
mod names;
mod nesting;
#[cfg(test)]
mod tests;
mod value;

pub use json::mask_json;
pub(crate) use masking::mask_opt;
pub use masking::{MASK_PREFIX, mask, mask_after, mask_cut, mask_cut_with};

use assign::{Pair, assignments, named_pairs};
use escapes::escapes_by_code;
use formats::{
    INNER_SEPS, LONG_RANDOM, between_escapes, inside, known, private_keys, random_key,
    url_passwords,
};
use nesting::Nesting;

/// A secret found in a text: its byte range and what kind it looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secret {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
}

/// Every secret in `text`, in order, without overlaps. A quote written by its
/// code (`\u0022`) is read as one written `\"` (#877, `escapes_by_code`), and a
/// line break or tab (`\u000a`) as `\n` (#874), but a quote may be part of the
/// password of a URL, whose word it would cut before the `@`: those are read in
/// the text as it is written too, where a quote may also end the URL
/// (`formats::ends_in_quotes_by_code`).
pub fn scan(text: &str) -> Vec<Secret> {
    let Some(read) = escapes_by_code(text) else {
        return scan_with(text, &Nesting::new(text));
    };
    let mut found = scan_with(&read.text, &Nesting::new(&read.text));
    for secret in &mut found {
        secret.start = read.written_at(secret.start);
        secret.end = read.written_at(secret.end);
    }
    for (pos, tok) in tokens(text) {
        passwords_of_urls(word_end_trimmed(tok), pos, &mut found);
    }
    joined(found)
}

/// [`scan`] with what is open around each byte of `text` in `nesting`, which
/// reads the text only when a name or a value asks.
fn scan_with(text: &str, nesting: &Nesting<'_>) -> Vec<Secret> {
    #[cfg(test)]
    tests::SCANNED.with(|bytes| bytes.set(bytes.get() + text.len()));
    let mut found = Vec::new();
    private_keys(text, &mut found);
    // Where the private keys start: found before the words, apart from what
    // the words add, in a set that answers at once (the review of df63ddd:
    // looking for one in all that was found, at each value, made a text of
    // many secrets cost the square of their number; the review of c050453:
    // a search by halves, its log, with a private key at each value).
    let pem: HashSet<usize> = found.iter().map(|s| s.start).collect();
    let toks = tokens(text);
    let named = named_words(text, &toks);
    let assigning = where_they_start(text, &toks, &named);
    let mut pairs = named.as_slice();
    for i in 0..toks.len() {
        let (pos, tok) = toks[i];
        let before = found.len();
        let (own, rest) = pairs.split_at(pairs.partition_point(|&(word, _)| word == i));
        pairs = rest;
        // A private key as the value keeps its kind and its block: the
        // string of `"private_key": "-----BEGIN …"` is whole now (#360).
        for (start, end) in assignments(text, &toks, i, nesting, own, &assigning) {
            if pem.contains(&start) {
                continue;
            }
            // A key of a known format keeps its kind:
            // `GITHUB_TOKEN=[secret: a GitHub token]`.
            let kind = known(&text[start..end]).unwrap_or("a password or token assigned to a name");
            found.push(Secret { start, end, kind });
            // The rest of the word is still checked: a pair further on
            // (`…?token=…`) leaves what comes before it
            // (`https://user:pass@host/?token=…`); what falls inside the
            // value is dropped below as an overlap.
        }
        let t = word_end_trimmed(tok);
        passwords_of_urls(t, pos, &mut found);
        if let Some(kind) = known(t) {
            found.push(Secret {
                start: pos,
                end: pos + t.len(),
                kind,
            });
            continue;
        }
        // A key inside the word (`KEY=…`, or glued to a `\n` written in two
        // characters, #825, or to a `%3D`, #924) leaves the name visible; else
        // the whole word may be one (base64 with `=` in the middle).
        let next_to_codes = if t.contains(INNER_SEPS) || t.contains(['\\', '%']) {
            inside(t, pos, &mut found)
        } else {
            Vec::new()
        };
        if found.len() == before {
            if random_key(t) {
                found.push(Secret {
                    start: pos,
                    end: pos + t.len(),
                    kind: LONG_RANDOM,
                });
            } else if t.contains('\\') {
                between_escapes(t, pos, &mut found);
            }
        }
        found.extend(next_to_codes);
    }
    without_overlaps(found)
}

/// The word `tok` without the punctuation of a sentence at its end.
fn word_end_trimmed(tok: &str) -> &str {
    tok.trim_end_matches(['.', ':', '!', '?'])
}

/// The passwords of the URLs in the word `t` at `pos` ([`url_passwords`]).
fn passwords_of_urls(t: &str, pos: usize, found: &mut Vec<Secret>) {
    found.extend(url_passwords(t).map(|(start, end)| Secret {
        start: pos + start,
        end: pos + end,
        kind: "a password in a URL",
    }));
}

/// The pairs of the words `toks` of `text` that assign to a secret name
/// ([`named_pairs`]), each with the index of its word.
fn named_words(text: &str, toks: &[(usize, &str)]) -> Vec<(usize, Pair)> {
    toks.iter()
        .enumerate()
        .filter(|(_, (_, tok))| tok.contains(['=', ':']))
        .flat_map(|(i, &(pos, tok))| {
            named_pairs(text, pos, tok)
                .into_iter()
                .map(move |pair| (i, pair))
        })
        .collect()
}

/// Where each word of `named` ([`named_words`]) starts, and where the
/// backticks right before it do (the word, if none): a value out of quotes
/// ends before the next of them (`value`). Read once (the review of 27c7322:
/// the backticks taken off again at each value, many values before many of
/// them glued to one such word cost the square of their number).
fn where_they_start(
    text: &str,
    toks: &[(usize, &str)],
    named: &[(usize, Pair)],
) -> Vec<(usize, usize)> {
    let mut assigning: Vec<(usize, usize)> = Vec::new();
    for &(i, _) in named {
        let word = toks[i].0;
        if assigning.last().is_none_or(|&(last, _)| last != word) {
            assigning.push((word, text[..word].trim_end_matches('`').len()));
        }
    }
    assigning
}

/// `found` in order, but for the secrets that start inside the one before.
fn without_overlaps(mut found: Vec<Secret>) -> Vec<Secret> {
    found.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut out: Vec<Secret> = Vec::with_capacity(found.len());
    for s in found {
        if out.last().is_none_or(|l| s.start >= l.end) {
            out.push(s);
        }
    }
    out
}

/// `found` in order, those that overlap as one, of the kind of the first: of
/// two readings of a text, each may see a part of a secret the other does not
/// (`token=https://user:pass\u0027word@host`).
fn joined(mut found: Vec<Secret>) -> Vec<Secret> {
    found.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut out: Vec<Secret> = Vec::with_capacity(found.len());
    for s in found {
        match out.last_mut() {
            Some(last) if s.start < last.end => last.end = last.end.max(s.end),
            _ => out.push(s),
        }
    }
    out
}

/// Refuses `text` for `field` if it holds a secret, without echoing it.
pub fn refuse(field: &str, text: &str) -> Result<()> {
    let Some(s) = scan(text).into_iter().next() else {
        return Ok(());
    };
    let at = text[..s.start].chars().count() + 1;
    Err(Error::Invalid(format!(
        "{field} looks like it holds a secret ({}, at character {at}): nomd does not store \
         keys, tokens or passwords. Write it without the value: say where it lives (an \
         environment variable, a secrets manager)",
        s.kind
    )))
}

/// [`refuse`] for an optional text.
pub fn refuse_opt(field: &str, text: Option<&str>) -> Result<()> {
    text.map_or(Ok(()), |t| refuse(field, t))
}

/// Whether `c` ends a word: a space, a quote, a backtick, a bracket, or `,`,
/// `;` or `|`.
fn is_delim(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | '<' | '>' | '[' | ']' | '{' | '}' | ',' | ';' | '|'
        )
}

/// Words of `text` with their byte offsets: runs between delimiters.
fn tokens(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (is_delim(c), start) {
            (true, Some(s)) => {
                out.push((s, &text[s..i]));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, &text[s..]));
    }
    out
}

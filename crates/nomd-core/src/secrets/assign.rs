//! Assignments to a secret-sounding name: which they are, and where their
//! value starts.
//!
//! The names (`names`) are `password=`, `senha:`, `api_key=`,
//! `GITHUB_TOKEN=`..., in camelCase too, `clientSecret:`, and `PGPASSWORD=`
//! (#359). One counts at the start of a word, and also:
//! - in a pair after `?`, `&` or `#` (a query string, a form body:
//!   `?api_key=…`, `user=bob&password=…`), whose value ends at the next `&`;
//! - after a prefix with `:` in the word (`config:senha=…`,
//!   `app.yml:12:password=…`, #690), but not after a path's `::` nor a URL's
//!   `://`, nor as the kind of resource an AWS ARN names
//!   (`arn:aws:secretsmanager:…:secret:…`);
//! - after a break written in two characters, as JSON or a log pasted has it
//!   (`done\ntoken=…`, #872).
//!
//! The quotes of a name and of its value may be escaped, as in JSON inside a
//! string (`{\"token\":\"…\"}`, #874), or written by their code (`\u0022`,
//! #877), which [`scan`](super::scan) reads as the same. A line break written
//! in two characters, or by its code (`\u000a`), may come between the separator
//! and the value there (`\"token\":\n\"…\"`), and so may one, or a tab,
//! before the separator (`\"token\"\t:\"…\"`).
//!
//! After any of these also with spaces around the separator
//! (`config.py:12:password = …`, what grep prints, #739). A path is no name
//! (`token::decode`, #283).

use super::escapes::{
    after_breaks, ends_escape, opening_quote, without_quote_escape, without_written_spaces,
    written_space, written_spaces,
};
use super::names::{last_name, secret_name};
use super::nesting::Nesting;
use super::value::{Assignment, value_span, value_start};

/// Only spaces and quotes between a name and its separator, with the
/// backslashes that escape a quote: anything else (a comma, a closing backtick, a new line) means it is not an assignment.
fn adjacent(gap: &str) -> bool {
    gap.trim_start_matches('\\')
        .chars()
        .all(|c| matches!(c, ' ' | '\t' | '"' | '\''))
}

/// The values of `name=value` or `name: value` starting at token `i`
/// whose name sounds secret and whose value is real: in a word, each of its
/// pairs (#498: `?password=…&token=…` holds two), given in `named` as
/// [`named_pairs`] tells them, after the index of the word, then what the
/// separator after the word gives its last name (#739). `assigning`:
/// where the words that assign to a secret name start, each with the
/// backticks right before it ([`Assignment`]).
pub(super) fn assignments(
    text: &str,
    toks: &[(usize, &str)],
    i: usize,
    nesting: &Nesting<'_>,
    named: &[(usize, Pair)],
    assigning: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let (pos, tok) = toks[i];
    // `key=value` or `key:value` in one token, in any of its pairs.
    named
        .iter()
        .filter_map(|&(_, pair)| {
            let Pair { at, sep_at, .. } = pair;
            // The value is read in the text, past the end of the token
            // (#360); a pair further on ends at its `&`.
            let after = Assignment {
                at: pos + at + sep_at + 1,
                sep: tok.as_bytes()[at + sep_at],
                amp: pair.amp,
                until: pair.until.map(|until| pos + until),
                spaced: false,
                quoted_name: false,
                name: &tok[at..at + sep_at],
                name_at: name_place(tok, at).then_some(pos + at),
                assigning,
            };
            value_span(text, after, nesting)
        })
        .chain(assignment_spaced(text, toks, i, nesting, assigning))
        .chain(assignments_past_breaks(text, toks[i], nesting, assigning))
        .collect()
}

/// Whether the place of the name at byte `at` of the word `tok` is read
/// (`literal`): it starts the word, or comes after a `:` in it, which may be
/// that of the place grep prints before a line (`app.yml:12:password: …`,
/// #772), or after an escape, which may be a line break written in two
/// characters (`user: bob\ntoken: …`, #874).
fn name_place(tok: &str, at: usize) -> bool {
    at == 0 || tok[..at].ends_with(':') || ends_escape(&tok[..at])
}

/// The value of `name = value` or `name : value` starting at token `i`, if
/// the name sounds secret and the value is real. The name may come after a
/// prefix in its word ([`last_name`]), but is not the kind of resource of an
/// ARN ([`arn_resource`]).
fn assignment_spaced(
    text: &str,
    toks: &[(usize, &str)],
    i: usize,
    nesting: &Nesting<'_>,
    assigning: &[(usize, usize)],
) -> Option<(usize, usize)> {
    let (pos, tok) = toks[i];
    let tok = without_quote_escape(tok, &text[pos + tok.len()..]);
    let at = name_start(tok)?;
    let name = &tok[at..];
    if secret_name(name) {
        let (spos, s) = *toks.get(i + 1)?;
        // The quote that opens the value may be escaped (`:\"…\"`).
        let s = without_quote_escape(s, &text[spos + s.len()..]);
        let before = &text[pos + tok.len()..spos];
        // `:=` gives a value as `=` does. A `=` may have the value glued to
        // it (`password =hunter22`, #750), but is not part of another
        // operator (`==`, `=>`, `=~`).
        let glued = s.strip_prefix('=').is_some_and(|value| {
            !value.starts_with(['=', '~']) && !text[spos + 1..].starts_with('>')
        });
        // Line breaks written in two characters may be glued to it, before a
        // value in quotes (`\"token\":\n\"…\"`, the review of 4e44101).
        let colon = [":=", ":"].into_iter().find(|sep| {
            s.strip_prefix(sep)
                .is_some_and(|rest| without_written_spaces(rest).is_empty())
        });
        let sep_len = colon.map_or(1, str::len);
        if (glued || colon.is_some()) && adjacent(before) {
            let rest = &text[spos + sep_len..];
            // A separator in quotes of its own is grammar, not an
            // assignment: `token "=" ( token / quoted-string )`. The quote
            // of `"key":` is the key's.
            let own = before
                .strip_suffix(['"', '\''])
                .is_some_and(|b| b.ends_with([' ', '\t']) && rest.starts_with(&before[b.len()..]));
            if own || (colon == Some(":") && at > 0 && arn_resource(&text[..pos + at - 1])) {
                return None;
            }
            let after = Assignment {
                at: spos + sep_len,
                sep: if colon == Some(":") { b':' } else { b'=' },
                amp: false,
                until: None,
                // With the value glued to the `=`, a word of letters reads
                // as code too.
                spaced: before.contains([' ', '\t'])
                    && (s.len() > sep_len || rest.starts_with([' ', '\t'])),
                // The quote that closes the name: `"password":`.
                quoted_name: opening_quote(before).is_some(),
                name,
                name_at: name_place(tok, at).then_some(pos + at),
                assigning,
            };
            if colon.is_some_and(|sep| sep.len() < s.len())
                && opening_quote(&text[value_start(text, after)..]).is_none()
            {
                return None;
            }
            return value_span(text, after, nesting);
        }
    }
    None
}

/// Where the name that a separator after the word `tok` gives a value to starts
/// in it: at the word itself, when all of it names a secret (`#db_password`,
/// #750: read as a prefix, what comes before its last name hid where it
/// stands), or at its [`last_name`].
fn name_start(tok: &str) -> Option<usize> {
    if !tok.contains(['=', ':']) && secret_name(tok) {
        Some(0)
    } else {
        last_name(tok)
    }
}

/// The values in quotes given to a secret name of the word `tok`, at `pos` in
/// `text`, with line breaks or tabs written in two characters between the name
/// and the separator (#874, the review of 1f2d7c0: `\"token\"\t:\"…\"`,
/// `password\t= \"…\"`): a name each run of them in the word ends, and the one
/// the word ends with, whose quote or spaces come before them.
fn assignments_past_breaks(
    text: &str,
    (pos, tok): (usize, &str),
    nesting: &Nesting<'_>,
    assigning: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    // Each name is looked for from the break before it on, so a word of many
    // breaks is read once.
    let mut from = 0;
    let mut read = 0;
    while let Some(found) = tok[read..].find('\\') {
        let end = read + found;
        let rest = &tok[end..];
        let spaces = without_written_spaces(rest);
        if spaces.len() < rest.len() {
            out.extend(past_breaks(text, pos, tok, from..end, nesting, assigning));
            from = tok.len() - spaces.len();
            read = from;
        } else {
            read = tok.len() - rest.trim_start_matches('\\').len();
        }
    }
    let end = without_quote_escape(tok, &text[pos + tok.len()..]).len();
    if from < end {
        out.extend(past_breaks(text, pos, tok, from..end, nesting, assigning));
    }
    out
}

/// The value of the name that ends the part `part` of the word `tok`, for
/// [`assignments_past_breaks`]. Only one in quotes, and of the string the
/// breaks are in, as after the separator (`value::value_start`): `\t` comes
/// with `\"`, `\\t` with `\\\"`. A quote with no backslash is that of the
/// string (`"token\t:" + x`), unless the name is in the same one too
/// (`'{"token"\t:"…"}'`, not `"'token'\t:" + x`). A name in the other quote
/// needs no backslash (`"{'token'\t:\"…\"}"`).
fn past_breaks(
    text: &str,
    pos: usize,
    tok: &str,
    part: std::ops::Range<usize>,
    nesting: &Nesting<'_>,
    assigning: &[(usize, usize)],
) -> Option<(usize, usize)> {
    let at = part.start + name_start(&tok[part.clone()])?;
    let name = &tok[at..part.end];
    if !secret_name(name) {
        return None;
    }
    let end = pos + part.end;
    // The quote that closes the name; a written break is none.
    let name_quote = opening_quote(&text[end..]);
    let gap = &text[end + name_quote.map_or(0, |(slashes, _)| slashes + 1)..];
    let gap = gap.trim_start_matches([' ', '\t']);
    let depth = written_space(gap)?.0 - 1;
    let (len, lines) = written_spaces(gap, depth);
    let rest = &gap[len..];
    let sep = [":=", ":", "="]
        .into_iter()
        .find(|sep| rest.starts_with(sep))?;
    let value = &rest[sep.len()..];
    // Not the `::` of a path nor another operator (`==`, `=>`, `=~`).
    if (sep == ":" && value.starts_with(':')) || (sep == "=" && value.starts_with(['=', '>', '~']))
    {
        return None;
    }
    // A label of prose is not read past a blank line, nor is the kind of
    // resource of an ARN a name.
    if sep == ":"
        && ((lines > 1 && name_quote.is_none())
            || (at > 0 && tok[..at].ends_with(':') && arn_resource(&text[..pos + at - 1])))
    {
        return None;
    }
    let after = Assignment {
        at: text.len() - value.len(),
        sep: if sep == ":" { b':' } else { b'=' },
        amp: false,
        until: None,
        spaced: true,
        quoted_name: name_quote.is_some(),
        name,
        name_at: name_place(tok, at).then_some(pos + at),
        assigning,
    };
    let (slashes, quote) = opening_quote(&text[value_start(text, after)..])?;
    let of_value = if slashes == 0 {
        name_quote == Some((0, quote))
    } else {
        2 * depth == slashes + 1
            && name_quote.is_none_or(|(of_name, name_quote)| {
                of_name == slashes || (of_name == 0 && name_quote != quote)
            })
    };
    if !of_value {
        return None;
    }
    value_span(text, after, nesting)
}

/// Where the `name=value` pairs of a word start (#281): the word itself,
/// whose value runs to its end (`password=a&b#c` is one value; but see
/// `form_value`), then what follows each `?`, `&` or `#`, up to the next
/// `&` (a query string, a form body: `user=bob&password=…`,
/// `?api_key=…&page=2`).
fn pairs(t: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(t.match_indices(['?', '&', '#']).map(|(i, s)| i + s.len()))
}

/// A pair of a word whose name sounds secret ([`named_pairs`]).
#[derive(Clone, Copy)]
pub(super) struct Pair {
    /// Where it starts in the word.
    at: usize,
    /// Where its separator is in the pair, a `=` or a `:`.
    sep_at: usize,
    /// Whether its value ends at the next `&`.
    amp: bool,
    /// Where in the word its value ends at the latest, if before its end.
    until: Option<usize>,
}

/// The pairs of the word `tok`, at `pos` in `text`, whose name sounds secret:
/// those of [`pairs`], those after a break written in two characters
/// ([`after_breaks`], #872: `done\ntoken=…`), whose value runs to the end of
/// the word as that of the first does, then those after a prefix
/// ([`prefixed_pairs`]). The separator is not that of a path:
/// `token::decode` is none (#283).
///
/// In a word of more than [`MANY_PAIRS`] of them, the value of each ends
/// before the next, as after a prefix: read to the end of the word at each
/// pair, a word of many (`#senha:…#senha:…`) cost the square of its length
/// (#695).
pub(super) fn named_pairs(text: &str, pos: usize, tok: &str) -> Vec<Pair> {
    // Where the separators of a name and the `&` are, each found once: looked
    // for from each pair on, they were read to the end of the word again.
    let separators: Vec<usize> = tok.match_indices(['=', ':']).map(|(i, _)| i).collect();
    let amps: Vec<usize> = tok.match_indices('&').map(|(i, _)| i).collect();
    let next = |found: &[usize], from: usize| {
        found
            .get(found.partition_point(|&i| i < from))
            .copied()
            .unwrap_or(tok.len())
    };
    let lines = after_breaks(tok).map(|at| (at, false));
    let mut out: Vec<Pair> = pairs(tok)
        .map(|at| (at, at > 0))
        .chain(lines)
        .filter_map(|(at, amp)| {
            let sep = next(&separators, at);
            // A pair further on ends at its `&`: its name is before it.
            if sep == tok.len() || (at > 0 && sep > next(&amps, at)) {
                return None;
            }
            let (key, rest) = (&tok[at..sep], &tok[sep..]);
            (!key.is_empty() && secret_name(key) && !rest.starts_with("::")).then_some(Pair {
                at,
                sep_at: sep - at,
                amp,
                until: None,
            })
        })
        .collect();
    out.extend(prefixed_pairs(text, pos, tok));
    if out.len() > MANY_PAIRS {
        let mut starts: Vec<usize> = out.iter().map(|pair| pair.at).collect();
        starts.sort_unstable();
        for pair in &mut out {
            // The next one past the separator: a name may hold a `#`, after
            // which another pair starts within it.
            let after = starts.partition_point(|&at| at <= pair.at + pair.sep_at + 1);
            if let Some(&at) = starts.get(after) {
                pair.until = Some(pair.until.map_or(at - 1, |until| until.min(at - 1)));
            }
        }
    }
    out
}

/// Above how many pairs that name a secret the value of each pair of a word
/// ends before the next ([`named_pairs`]). Up to it, the value of the first
/// runs to the end of its word (`password=a&b#pwd=c` is one value): more is
/// no query string of a real page, and what reading each value costs stays
/// within this many times the word.
const MANY_PAIRS: usize = 8;

/// The pairs of the word `tok`, at `pos` in `text`, that start after a `:` in
/// it and whose name sounds secret (#690: `config:senha=…`,
/// `1:file:password=…`), but not after the `::` of a path nor the `:` of a
/// URL's scheme, nor where an ARN says its kind of resource
/// ([`arn_resource`]). The name goes to the next `=` or `:`, and holds no `?`,
/// `&` or `#`, which start a pair of their own ([`pairs`]). The value goes as
/// far as that of the pair the `:` is in: to the end of the word (but see
/// `form_value`) or, past a `?`, `&` or `#`, to the next `&`; and it ends
/// before the next of these pairs, so a word of many costs what reading it
/// once does.
fn prefixed_pairs(text: &str, pos: usize, tok: &str) -> Vec<Pair> {
    let query = tok.find(['?', '&', '#']).unwrap_or(tok.len());
    let mut out: Vec<Pair> = Vec::new();
    for (colon, _) in tok.match_indices(':') {
        let at = colon + 1;
        let rest = &tok[at..];
        if tok[..colon].ends_with(':') || rest.starts_with(':') || rest.starts_with("//") {
            continue;
        }
        let Some(sep_at) = rest.find(['=', ':', '?', '&', '#']) else {
            continue;
        };
        let (key, value) = rest.split_at(sep_at);
        if !value.starts_with(['=', ':']) || value.starts_with("::") || !secret_name(key) {
            continue;
        }
        if value.starts_with(':') && arn_resource(&text[..pos + colon]) {
            continue;
        }
        if let Some(last) = out.last_mut() {
            last.until = Some(colon);
        }
        out.push(Pair {
            at,
            sep_at,
            amp: query < at,
            until: None,
        });
    }
    out
}

/// Whether what follows `before` and a `:` is the resource of an AWS ARN
/// (`arn:partition:service:region:account:resource`), whose first word is
/// its kind: the `secret` of `arn:aws:secretsmanager:…:secret:prod/db-…`
/// names an identifier, not a value (the review of 938d23b). Only that field:
/// a name further on, or one with `=`, is still an assignment. A field may
/// be a placeholder with `:` of its own (`${AWS::Region}`, `<account>`), and
/// with spaces and quotes (#742: `${{ env.REGION }}`, `<your region>`,
/// `{{ lookup('env', 'REGION') }}`), which out of one end the word. The
/// `arn` may come right after an escape as JSON writes it (`\narn:…`).
/// Reads back at most 256 characters, so a word of many names costs no more
/// than its length.
fn arn_resource(before: &str) -> bool {
    let mut colons = 0;
    let mut depth = 0u32;
    for (i, c) in before.char_indices().rev().take(256) {
        match c {
            '}' | '>' => depth += 1,
            '{' | '<' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => {
                colons += 1;
                if colons == 4 {
                    return before[..i].strip_suffix("arn").is_some_and(|b| {
                        ends_escape(b) || !b.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    });
                }
            }
            '\n' | '\r' => return false,
            c if depth == 0 && (c.is_whitespace() || matches!(c, '"' | '\'' | '`')) => {
                return false;
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests;

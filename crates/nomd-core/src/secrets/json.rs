//! Masking JSON (#677), whose strings are read as what they say.

use std::borrow::Cow;

use super::masking::{MASK_PREFIX, json_escaped, mask};
use super::{Secret, scan};

/// What JSON's `raw`, between the quotes of a string, says. An escape that
/// is none (cut in the middle) stays as it is written.
fn json_unescaped(raw: &str) -> Cow<'_, str> {
    if !raw.contains('\\') {
        return Cow::Borrowed(raw);
    }
    let unit = |s: &str| {
        let hex = s.strip_prefix("\\u")?.get(..4)?;
        hex.bytes()
            .all(|b| b.is_ascii_hexdigit())
            .then(|| u16::from_str_radix(hex, 16).ok())?
    };
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let simple = match rest.as_bytes().get(1) {
            Some(b'"') => Some('"'),
            Some(b'\\') => Some('\\'),
            Some(b'/') => Some('/'),
            Some(b'n') => Some('\n'),
            Some(b'r') => Some('\r'),
            Some(b't') => Some('\t'),
            Some(b'b') => Some('\u{8}'),
            Some(b'f') => Some('\u{c}'),
            _ => None,
        };
        let (c, len) = if let Some(c) = simple {
            (c, 2)
        } else if let Some(first) = unit(rest) {
            // A character past U+FFFF is written as a pair of them.
            let pair = unit(&rest[6..])
                .and_then(|second| char::decode_utf16([first, second]).next()?.ok())
                .filter(|c| c.len_utf16() == 2);
            match (pair, char::from_u32(first.into())) {
                (Some(c), _) => (c, 12),
                (None, Some(c)) => (c, 6),
                (None, None) => (char::REPLACEMENT_CHARACTER, 6),
            }
        } else {
            ('\\', 1)
        };
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// [`mask`] for JSON, as the arguments of an MCP call in the log of calls
/// (#677): each string is masked as what it says, without its escapes, and
/// written back as JSON. Masked as running text, a secret glued to an
/// escape (`\nghp_…`) went unseen, and a value in quotes (`\"…\"`) took the
/// text around it or the string's own closing quote with it. A string whose
/// name is a secret's (`"password":"…"`) is masked whole. Only strings
/// change, so what was JSON still is.
///
/// The JSON may be cut at its end, as the log cuts it. A text that is not
/// JSON up to there is masked as running text.
pub fn mask_json(text: &str) -> Cow<'_, str> {
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    // The string before, with its quotes, while it may be a name.
    let mut before: Option<&str> = None;
    let mut rest = text;
    if !text.trim_start().starts_with(['{', '[']) {
        return mask(text);
    }
    loop {
        let (outside, string) = match rest.find('"') {
            Some(at) => (&rest[..at], Some(&rest[at..])),
            None => (rest, None),
        };
        if !outside_strings(outside) {
            return mask(text);
        }
        out.push_str(outside);
        let Some(string) = string else { break };
        let end = string_end(string);
        let raw = &string[1..end.unwrap_or(string.len())];
        let name = before.filter(|_| outside.trim() == ":");
        let value = json_unescaped(raw);
        let new = match name.and_then(|name| named_secret(name, raw)) {
            Some(kind) => Some(format!("{MASK_PREFIX}{kind}]")),
            None => match mask(&value) {
                Cow::Owned(m) => Some(json_escaped(&m, false, false)),
                Cow::Borrowed(_) => None,
            },
        };
        out.push('"');
        out.push_str(new.as_deref().unwrap_or(raw));
        changed |= new.is_some();
        let Some(end) = end else { break };
        out.push('"');
        before = Some(&string[..=end]);
        rest = &string[end + 1..];
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

/// Where the string that starts `text`, at its opening quote, closes.
fn string_end(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, b) in text.bytes().enumerate().skip(1) {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return Some(at),
            _ => {}
        }
    }
    None
}

/// Whether `text` is what JSON has out of its strings: punctuation, numbers
/// and `true`, `false` and `null`, the last maybe cut (`tru…`).
fn outside_strings(text: &str) -> bool {
    text.trim_end_matches('…')
        .split(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '[' | ']' | ':' | ','))
        .all(|word| {
            ["true", "false", "null"]
                .iter()
                .any(|w| w.starts_with(word))
                || word
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
        })
}

/// The kind of the secret that `raw`, the string of `name` (in its quotes)
/// in a JSON object, is by its name. The spaces at its ends are not in what
/// [`value_span`](super::value::value_span) gives (#737: asked for the whole string, a value with one
/// went as it was).
fn named_secret(name: &str, raw: &str) -> Option<&'static str> {
    let pair = format!("{{{name}:\"{raw}\"}}");
    let value = raw.trim();
    let start = name.len() + 3 + (raw.len() - raw.trim_start().len());
    scan(&pair)
        .into_iter()
        .find(|s| s.start == start && s.end >= start + value.len())
        .map(|s| s.kind)
}

/// `found` in order, the secrets that overlap joined into one, of the kind
/// of the first.
pub(super) fn joined(mut found: Vec<Secret>) -> Vec<Secret> {
    found.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut out: Vec<Secret> = Vec::with_capacity(found.len());
    for s in found {
        match out.last_mut() {
            Some(l) if s.start < l.end => l.end = l.end.max(s.end),
            _ => out.push(s),
        }
    }
    out
}

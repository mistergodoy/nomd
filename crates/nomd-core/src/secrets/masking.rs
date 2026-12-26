//! Hiding the secrets of a text: `[secret: <kind>]` in the place of each.

use std::borrow::Cow;

use super::json::joined;
use super::{Secret, scan};

/// What a masked secret becomes: `[secret: <kind>]`.
pub const MASK_PREFIX: &str = "[secret: ";

/// Within how many bytes a mask closes: more than any kind has.
pub(super) const MASK_MAX: usize = 200;

/// `text` with every secret replaced by `[secret: <kind>]`.
pub fn mask(text: &str) -> Cow<'_, str> {
    masked(text, scan(text))
}

/// `text` with each of `found` (in order, without overlaps) replaced by
/// `[secret: <kind>]`.
pub(super) fn masked(text: &str, found: Vec<Secret>) -> Cow<'_, str> {
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for s in found {
        out.push_str(&text[at..s.start]);
        out.push_str(MASK_PREFIX);
        out.push_str(s.kind);
        out.push(']');
        at = s.end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// [`mask`] for an optional text.
pub(crate) fn mask_opt(text: Option<&str>) -> Option<Cow<'_, str>> {
    text.map(mask)
}

/// How many characters past the cut [`mask_cut`] reads: room for a secret
/// that starts before the cut to be read whole (a PEM private key of 2048
/// bits is some 1700; a value in quotes, or a private key, cut at the end of
/// what is read is masked up to that end).
const CUT_MARGIN: usize = 2000;

/// What [`mask_cut`] puts where it stopped reading in the middle of a word.
const UNREAD: &str = "a word too long to check";

/// The first `max` characters of `text` in one line, with its secrets
/// masked whole: [`crate::text::cut`] of [`mask`], reading only 2000
/// characters past the cut (`CUT_MARGIN`; #691, the review of 7c6645a).
/// For a text of any size from outside, as a server's error page: the
/// detector's cost grows faster than the text (with many assignments, each
/// looks back at what was found), and masking all of it to keep 200
/// characters held a return past its time limit.
///
/// What is read ends after a space or a quote, where neither a word nor a
/// value out of quotes goes on (`extent`), so none is cut into a piece
/// that no longer reads as the secret it is. The word read only in part is
/// never shown: it becomes `[secret: a word too long to check]`, even when
/// it is all that was read (the review of 396484c: the password of a URL
/// whose `@` came past what was read went as it was).
pub fn mask_cut(text: &str, max: usize) -> String {
    mask_cut_with(text, max, "", UNREAD)
}

/// [`mask_cut`] that masks `value` too, as `kind`, wherever it is in what is
/// read: a secret of no shape the detector knows, as the key nomd calls a
/// service with (#691). It is masked in the text as it came, with the
/// detector's secrets, and a secret it starts or ends joins its mask into
/// one: masked first, it would leave the rest of a value it began
/// (`password=<key>hunter22`) looking like text after a mask, which is not
/// masked again (the review of 396484c).
///
/// It is masked as it is and as JSON writes it in a string (`spellings`):
/// an error that echoes the request in JSON doubles a `\` of it (the review
/// of e8c3a09: the echo of a key with one went as it was). A value of fewer
/// than 4 characters (`APART_BELOW`) is masked only where it stands apart,
/// not between letters or digits, but for the one that ends an escape of
/// JSON before it, as the `n` of `\n` (`stands_apart`; the review of
/// df63ddd): so short, it is in the text's own words by chance, and masked
/// in each of them (one letter, at each time it is written) the error would
/// be made of masks before the cut, its use lost (the review of e8c3a09).
/// Longer, it is masked inside words too. It is looked for at every byte it
/// starts at, where two overlap too (`occurrences`: of `\nnn`, `nn` is the
/// one after the escape). An empty `value` masks nothing more.
pub fn mask_cut_with(text: &str, max: usize, value: &str, kind: &'static str) -> String {
    let (read, cut) = head(text, max.saturating_add(CUT_MARGIN));
    let mut found = scan(read);
    if !value.is_empty() {
        let apart = value.chars().count() < APART_BELOW;
        for spelling in spellings(value) {
            found.extend(
                occurrences(read, &spelling)
                    .map(|at| (at, at + spelling.len()))
                    .filter(|&(start, end)| !apart || stands_apart(read, start, end))
                    .map(|(start, end)| Secret { start, end, kind }),
            );
        }
        found = joined(found);
    }
    let mut out = masked(read, found).into_owned();
    if cut {
        out.push_str(MASK_PREFIX);
        out.push_str(UNREAD);
        out.push(']');
    }
    crate::text::cut(&out, max)
}

/// Below how many characters [`mask_cut_with`] masks its value only where
/// it stands apart ([`stands_apart`]).
const APART_BELOW: usize = 4;

/// Where `pat` starts in `text`, each time, those that overlap included (the
/// review of c050453: `match_indices` skips them, and of `\nnn` the value
/// `nn` was seen only at the `n` of the escape, which does not stand apart,
/// never at the one after it). In one pass over the bytes of `text`, as
/// Knuth, Morris and Pratt find a word (the review of 8b1eecf: a search from
/// each character on read the whole value again at each, and a long value
/// of one letter repeated, in a text twice as long, cost the square of its
/// length). Each is given as it is found, so what the caller drops is never
/// kept (the review of a131fd3: all were kept before the filter of
/// [`stands_apart`], and a value of one character in a long word only of
/// it kept a number for each of its bytes). A match starts and ends between
/// characters: the first byte of `pat` starts one, and its last ends one.
/// `pat` is not empty.
fn occurrences<'a>(text: &'a str, pat: &'a str) -> Occurrences<'a> {
    let pat = pat.as_bytes();
    // For each prefix of `pat`, the longest of its own proper prefixes that
    // ends it too: where a match goes on from after a mismatch.
    let mut border = vec![0; pat.len()];
    let mut k = 0;
    for i in 1..pat.len() {
        while k > 0 && pat[i] != pat[k] {
            k = border[k - 1];
        }
        if pat[i] == pat[k] {
            k += 1;
        }
        border[i] = k;
    }
    Occurrences {
        text: text.as_bytes(),
        pat,
        border,
        at: 0,
        k: 0,
    }
}

/// The search of [`occurrences`], which reads the text only as far as the
/// next match asked for.
struct Occurrences<'a> {
    text: &'a [u8],
    pat: &'a [u8],
    border: Vec<usize>,
    /// How many bytes of the text were read.
    at: usize,
    /// How many bytes of `pat` match the text right before `at`.
    k: usize,
}

impl Iterator for Occurrences<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        let (pat, border) = (self.pat, &self.border);
        while let Some(&b) = self.text.get(self.at) {
            self.at += 1;
            while self.k > 0 && b != pat[self.k] {
                self.k = border[self.k - 1];
            }
            if b == pat[self.k] {
                self.k += 1;
            }
            if self.k == pat.len() {
                self.k = border[self.k - 1];
                return Some(self.at - pat.len());
            }
        }
        None
    }
}

/// Whether bytes `start` to `end` of `text` stand apart: not right after
/// nor right before a letter or a digit. The letter or digit that ends an
/// escape of JSON (`\n`, `\t`, `\u00e7`) is the escape's, not a word's (the
/// review of df63ddd: after a line break written `\n`, a short key was seen
/// after its `n` and went as it was).
fn stands_apart(text: &str, start: usize, end: usize) -> bool {
    let before = &text[..start];
    (ends_escape(before)
        || !before
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric))
        && !text[end..]
            .chars()
            .next()
            .is_some_and(char::is_alphanumeric)
}

/// Whether `text` ends with an escape of JSON written with a letter or with
/// digits: `\n`, `\r`, `\t`, `\b`, `\f` or `\u` and four hex digits, after
/// one or more backslashes, as [`escape`](super::formats::escape) reads them (a JSON string inside
/// another doubles them).
pub(super) fn ends_escape(text: &str) -> bool {
    let b = text.as_bytes();
    let slash_at = |at: usize| at > 0 && b[at - 1] == b'\\';
    let n = b.len();
    (n >= 2 && matches!(b[n - 1], b'n' | b'r' | b't' | b'b' | b'f') && slash_at(n - 1))
        || (n >= 6
            && b[n - 5] == b'u'
            && b[n - 4..].iter().all(u8::is_ascii_hexdigit)
            && slash_at(n - 5))
}

/// How `value` may be written in a text, each once: as it is, and as JSON
/// writes it in a string, a `"`, a `\` and a control character escaped
/// (`\"`, `\\`, `\n`, `\u001b`); also what is not printable ASCII as `\u…`
/// (Python's `json`), and `/` as `\/` with it (PHP's `json_encode`).
fn spellings(value: &str) -> Vec<String> {
    let mut out = vec![value.to_owned()];
    for (ascii, slash) in [(false, false), (true, false), (true, true)] {
        out.push(json_escaped(value, ascii, slash));
    }
    out.sort();
    out.dedup();
    out
}

/// `value` as JSON writes it between the quotes of a string; with `ascii`,
/// what is not printable ASCII as `\u…`, and with `slash`, `/` as `\/`.
pub(super) fn json_escaped(value: &str, ascii: bool, slash: bool) -> String {
    let mut s = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '/' if slash => s.push_str("\\/"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            '\u{8}' => s.push_str("\\b"),
            '\u{c}' => s.push_str("\\f"),
            c if c < ' ' || (ascii && !matches!(c, ' '..='~')) => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    s.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => s.push(c),
        }
    }
    s
}

/// Where [`head`] may stop reading: a space or a quote, which end a word
/// and a value out of quotes alike (`extent`). Not the other delimiters:
/// a value goes on across them (`password=hunter22(x)…`), and cut at one it
/// may read as code (`hunter22(`). Nor a backtick, which ends a value only
/// where it closes the code span the value is in (the review of 8b1eecf):
/// cut after one, the start of a value would read as all of it.
fn ends_value(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'')
}

/// The start of `text` up to `chars` characters, and whether a word was cut
/// there: the whole text when it is no longer; else what is read, up to and
/// with the last space or quote in it ([`ends_value`]) when what follows it
/// goes on past them, and nothing when there is none.
pub(super) fn head(text: &str, chars: usize) -> (&str, bool) {
    let Some((end, _)) = text.char_indices().nth(chars) else {
        return (text, false);
    };
    let read = &text[..end];
    if text[end..].starts_with(ends_value) {
        return (read, false);
    }
    let kept = read
        .char_indices()
        .rev()
        .find(|&(_, c)| ends_value(c))
        .map_or(0, |(at, c)| at + c.len_utf8());
    (&read[..kept], true)
}

/// [`mask`] for a value written after `fields` fields, each ended by a
/// `:`, as an event's target names a reference (`N:kind:value`) or a topic
/// (`N:topic`) (#498). The value is masked apart from the fields before
/// it, whatever they hold: one that names a secret would otherwise take the
/// value as its own (a topic `token`), and a value in quotes or with spaces
/// around its `=` is read as it is alone. The
/// fields are masked apart too, and the text whole when neither holds a
/// secret (one across the cut); with fewer fields, the text is masked
/// whole.
pub fn mask_after(fields: usize, text: &str) -> Cow<'_, str> {
    let Some((at, _)) = fields
        .checked_sub(1)
        .and_then(|n| text.match_indices(':').nth(n))
    else {
        return mask(text);
    };
    let (head, value) = text.split_at(at + 1);
    match (mask(head), mask(value)) {
        (Cow::Borrowed(_), Cow::Borrowed(_)) => mask(text),
        (head, value) => Cow::Owned(format!("{head}{value}")),
    }
}

#[cfg(test)]
mod tests;

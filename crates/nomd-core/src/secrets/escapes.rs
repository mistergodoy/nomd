//! The escapes JSON writes in a string, read and written.

use std::borrow::Cow;

/// What JSON's `raw`, between the quotes of a string, says. An escape that
/// is none (cut in the middle) stays as it is written.
pub(super) fn json_unescaped(raw: &str) -> Cow<'_, str> {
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

/// The escape `t` starts with: its length in bytes and the escaped
/// character, after one or more backslashes (a JSON string inside another
/// doubles them).
pub(super) fn escape(t: &str) -> Option<(usize, u8)> {
    let slashes = t.len() - t.trim_start_matches('\\').len();
    let c = *t.as_bytes().get(slashes)?;
    (slashes > 0).then_some((slashes + 1, c))
}

/// How long the escape `t` starts with is, if it is one that text glues to
/// a word (#825): `\n`, `\r`, `\t` or `\u` and four hex digits (some JSON
/// writes a quote as `\u0022`), after one or more backslashes, as [`escape`]
/// reads them. Not `\b` nor `\f`, which no log has and which start folders
/// (`\bin`, `\backend`, `\frontend`).
pub(super) fn written_break(t: &str) -> Option<usize> {
    match escape(t)? {
        (len, b'n' | b'r' | b't') => Some(len),
        (len, b'u') => t
            .as_bytes()
            .get(len..len + 4)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .then_some(len + 4),
        _ => None,
    }
}

/// The quote `t` starts with, after the backslashes that escape it, if any
/// (#874: `\"`, as JSON inside a string has it): how many they are, and which
/// quote it is.
pub(super) fn opening_quote(t: &str) -> Option<(usize, char)> {
    let slashes = t.len() - t.trim_start_matches('\\').len();
    let quote = t[slashes..].chars().next()?;
    matches!(quote, '"' | '\'').then_some((slashes, quote))
}

/// A text whose quotes written by their code (`\u0022`, `\u0027`, as .NET's
/// JSON has them) are read as those written `\"` and `\'`, and its line breaks
/// and tabs (`\u000a`, `\u000d`, `\u0009`) as `\n`, `\r` and `\t`
/// ([`escapes_by_code`]).
pub(super) struct EscapesByCode {
    /// The text with them written in two characters.
    pub(super) text: String,
    escapes: Vec<EscapeByCode>,
}

/// One escape of [`EscapesByCode`]: where its escape, its own backslashes
/// included, starts and ends in the text read and in the original.
struct EscapeByCode {
    read: (usize, usize),
    written: (usize, usize),
}

impl EscapesByCode {
    /// The byte of the original text that byte `at` of the text read is. One
    /// inside one of these escapes is where that escape starts, so what ends
    /// there leaves it whole.
    pub(super) fn written_at(&self, at: usize) -> usize {
        let before = self.escapes.partition_point(|escape| escape.read.0 < at);
        let Some(escape) = before.checked_sub(1).map(|i| &self.escapes[i]) else {
            return at;
        };
        if at < escape.read.1 {
            escape.written.0
        } else {
            escape.written.1 + (at - escape.read.1)
        }
    }
}

/// `text` with each quote written by its code as the `\"` or `\'` of the same
/// depth (#877: `{\u0022token\u0022:\u0022…\u0022}`), if it has any.
///
/// Each string around it doubles the backslash of `\u0022` (`\\u0022`), but
/// also escapes the quote of `\"` (`\\\"`). So after `n` backslashes, of which
/// the greatest power of two that divides `n` are the escape's own (the others
/// write a `\` of the text before it), the same quote written `\"` has twice
/// that power less one of its own: after 1, 2, 3 and 4 backslashes, it is after
/// 1, 3, 3 and 7. A line break or tab has as many backslashes in both forms:
/// what is escaped is its letter (#874: `\"token\":\u000a\"…\"`).
pub(super) fn escapes_by_code(text: &str) -> Option<EscapesByCode> {
    let mut out = String::new();
    let mut escapes = Vec::new();
    let mut from = 0;
    for (code, _) in text.match_indices("\\u00") {
        let c = match text.as_bytes().get(code + 4..code + 6) {
            Some(b"22") => '"',
            Some(b"27") => '\'',
            Some(b"0a" | b"0A") => 'n',
            Some(b"0d" | b"0D") => 'r',
            Some(b"09") => 't',
            _ => continue,
        };
        // Up to the last backslash, which is the one matched.
        let slashes = code + 1 - text[from..=code].trim_end_matches('\\').len() - from;
        let own = 1 << slashes.trailing_zeros();
        let written = (code + 1 - own, code + 6);
        out.push_str(&text[from..written.0]);
        let start = out.len();
        let slashes = if matches!(c, '"' | '\'') {
            2 * own - 1
        } else {
            own
        };
        out.extend(std::iter::repeat_n('\\', slashes));
        out.push(c);
        escapes.push(EscapeByCode {
            read: (start, out.len()),
            written,
        });
        from = written.1;
    }
    if escapes.is_empty() {
        return None;
    }
    out.push_str(&text[from..]);
    Some(EscapesByCode { text: out, escapes })
}

/// The word `tok`, which `after` follows in its text, without the backslashes
/// at its end that escape a quote right after it (#874: the `token\` of
/// `\"token\"`).
pub(super) fn without_quote_escape<'a>(tok: &'a str, after: &str) -> &'a str {
    if after.starts_with(['"', '\'']) {
        tok.trim_end_matches('\\')
    } else {
        tok
    }
}

/// `before` without the line break written in two characters it ends with
/// (`\n`, `\r`, or more of them: `\r\n`), if it ends with one: what comes
/// after it starts a line of the text that a string holds.
pub(super) fn before_written_line(before: &str) -> Option<&str> {
    let mut text = before;
    while let Some(line) = text
        .strip_suffix(['n', 'r'])
        .filter(|line| line.ends_with('\\'))
    {
        text = line.trim_end_matches('\\');
    }
    (text.len() < before.len()).then_some(text)
}

/// The line break or tab written in two characters that `t` starts with
/// (`\n`, `\r`, `\t`): its length, one more than its backslashes, and its
/// letter.
pub(super) fn written_space(t: &str) -> Option<(usize, u8)> {
    escape(t).filter(|&(_, c)| matches!(c, b'n' | b'r' | b't'))
}

/// `t` without the line breaks and tabs written in two characters it starts
/// with ([`written_space`]).
pub(super) fn without_written_spaces(mut t: &str) -> &str {
    while let Some((len, _)) = written_space(t) {
        t = &t[len..];
    }
    t
}

/// The line breaks and tabs written in two characters, each with `depth`
/// backslashes, that `t` starts with, spaces between and after them included:
/// their length, and how many lines they end (`\r\n` is one break).
pub(super) fn written_spaces(t: &str, depth: usize) -> (usize, usize) {
    let mut at = 0;
    let mut lines = 0;
    let mut last = 0;
    while let Some((len, c)) = written_space(&t[at..]).filter(|&(len, _)| len == depth + 1) {
        lines += usize::from(c == b'r' || (c == b'n' && last != b'r'));
        last = c;
        at += len;
        let rest = &t[at..];
        let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if spaces > 0 {
            last = 0;
        }
        at += spaces;
    }
    (at, lines)
}

/// `t` without the line breaks and tabs, real tabs and spaces too, that it
/// ends with, written in two characters or not.
pub(super) fn before_written_spaces(mut t: &str) -> &str {
    loop {
        t = t.trim_end_matches([' ', '\t']);
        match t.strip_suffix(['n', 'r', 't']) {
            Some(before) if before.ends_with('\\') => t = before.trim_end_matches('\\'),
            _ => return t,
        }
    }
}

/// Where what follows each [`written_break`] of `t` starts, or the last of
/// those with nothing between them (`\r\n`): between the two, the `\n` would
/// be read as part of what follows (`\nnext_token`).
pub(super) fn after_breaks(t: &str) -> impl Iterator<Item = usize> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let at = from + t[from..].find('\\')?;
            let rest = &t[at..];
            if let Some(len) = written_break(rest) {
                from = at + len;
                if written_break(&t[from..]).is_none() {
                    return Some(from);
                }
                continue;
            }
            from = t.len() - rest.trim_start_matches('\\').len();
        }
    })
}

/// Whether `text` ends with an escape of JSON written with a letter or with
/// digits: `\n`, `\r`, `\t`, `\b`, `\f` or `\u` and four hex digits, after
/// one or more backslashes, as [`escape`] reads them (a JSON string inside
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

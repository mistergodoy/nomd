//! A value given to a secret-sounding name: where it ends, and whether it is a
//! real secret or a placeholder, code or prose.
//!
//! The value is whole (#360). In quotes, it goes up to the closing quote,
//! spaces included, also when it starts on the next line
//! (`"password":\n  "…"`; past a blank line only after a name in quotes or a
//! `=`, not after a label of prose). Out of quotes, it goes up to the next
//! space or quote, parentheses and commas included, but not into the next word
//! that assigns to a secret name (`password=…,token=…` holds two); that of a
//! word's first pair ends at its `&` when only pairs of a form follow it
//! (`password=…&page=2`, #498). Backticks are its own too, but those that
//! close the code span of markdown it is in and, out of quotes, those that
//! open one.
//!
//! The quotes may be escaped, as in JSON inside a string (`\"…\"`, #874): a
//! value in them ends where one of the same depth closes it, or the string
//! that holds them does.
//!
//! With `=` any real value counts. With `:`, which prose uses too
//! ("token: 3500", "senha: pede"), it needs letters and digits and 8
//! characters or more; but in quotes it counts as with `=` when its name is in
//! quotes too (`{"password":"…"}`, JSON, a dict) or it is a literal by its
//! line (`literal`).
//!
//! Out of quotes, code and prose are not a value (#283): a path, or a call, an
//! index or a generic type that takes the whole value (`req.header(…)`,
//! `os.environ[…]`, `input.password`, `std::env::var`, `Option<u64>`), a
//! keyword (`await`), a word only of letters with spaces around the `=`
//! (`token = chars / 2.2`) and, after `:`, a type name
//! (`password: Utf8String`). Nor is the result of a test, after `pass` alone
//! (`PASS: TestLogin2`, `pass=12`).

use std::cell::OnceCell;

use super::escapes::{ends_escape, opening_quote, written_space};
use super::formats::known;
use super::is_delim;
use super::literal::literal_by_line;
use super::masking::{MASK_MAX, MASK_PREFIX};
use super::names::{SECRET_NAMES, secret_name, snake_case};
use super::nesting::Nesting;

/// What a value comes after: the name it is given to and the separator, and
/// what the text around them says of where it ends and of how it is judged.
#[derive(Clone, Copy)]
pub(super) struct Assignment<'a> {
    /// The byte just after the separator: the value starts there, or past
    /// the spaces.
    pub(super) at: usize,
    /// The separator, a `=` or a `:`.
    pub(super) sep: u8,
    /// In a pair further on in a word: the value ends at the next `&`.
    pub(super) amp: bool,
    /// Where the value ends at the latest: before the next pair after a `:`
    /// in its word (`assign`).
    pub(super) until: Option<usize>,
    /// With spaces on both sides of the separator (`token = …`, not
    /// `token=…`).
    pub(super) spaced: bool,
    /// With the name in quotes (`"token":`).
    pub(super) quoted_name: bool,
    /// The name as it is written.
    pub(super) name: &'a str,
    /// The byte where the name starts, whose place ([`literal_by_line`]) is
    /// read only when a value in quotes after `:` asks it and the name has no
    /// quotes of its own; none in a pair of a query string.
    pub(super) name_at: Option<usize>,
    /// Where the words of the text that assign to a secret name start (a
    /// pair of [`named_pairs`](super::assign::named_pairs)), in order, which
    /// a value out of quotes does not reach ([`extent`]), each with where the
    /// backticks right before it start (the word, if none).
    pub(super) assigning: &'a [(usize, usize)],
}

/// A value that stands for the secret instead of holding it: `$VAR`,
/// `<x>`, `***`, `${X}`, `your_…`, a word like `example` or `changeme`, or
/// the name of a secret in its place (#361): the password of
/// `postgres://user:password@localhost`, `mysql://root:pass@…`,
/// `f(token=token)`, `f(clientSecret=clientSecret)`.
pub(super) fn placeholder(v: &str) -> bool {
    let lower = v.to_lowercase();
    let word = lower.replace('-', "_");
    v.starts_with(['$', '%', '<', '{', '*', '['])
        || SECRET_NAMES.contains(&word.as_str())
        || SECRET_NAMES.contains(&snake_case(v).as_str())
        || v.contains("...")
        || v.contains('…')
        || v.chars().all(|c| c == v.chars().next().unwrap_or(' '))
        || matches!(
            lower.as_str(),
            "none"
                | "null"
                | "nil"
                | "true"
                | "false"
                | "redacted"
                | "changeme"
                | "example"
                // GitHub's fixed password for a token given as the URL's user.
                | "x-oauth-basic"
        )
        || lower.starts_with("your_")
        || lower.starts_with("your-")
        || lower.starts_with("env:")
}

/// The byte range of the value that starts at `after`, if it is a real
/// secret.
pub(super) fn value_span(
    text: &str,
    after: Assignment<'_>,
    nesting: &Nesting<'_>,
) -> Option<(usize, usize)> {
    let at = extent(text, after, nesting)?;
    let raw = &text[at.start..at.end];
    let v = if at.quote.is_some() {
        raw.trim()
    } else {
        trim_value(raw)
    };
    let start = at.start + (raw.len() - raw.trim_start().len());
    let span = (start, start + v.len());
    // A value an older nomd masked only up to the first space or
    // delimiter (#360): what follows the mask from one of them is the rest
    // of it. Other text after a mask is not (the `\n` that ends the string
    // of a masked private key).
    if let Some(masked) = v.strip_prefix(MASK_PREFIX) {
        return masked
            .find(']')
            .is_some_and(|i| masked[i + 1..].starts_with(is_delim))
            .then_some(span);
    }
    // The first field of a form (#498): its value alone, if it is real; else
    // the whole word is judged, as a password with a `&` in it.
    if at.quote.is_none() && !after.amp && after.sep == b'=' && start == after.at {
        let field = Extent {
            ran_on: false,
            ..at
        };
        let first = form_value(v).filter(|f| is_real(text, after, field, f, nesting));
        if let Some(first) = first {
            return Some((start, start + first.len()));
        }
    }
    is_real(text, after, at, v, nesting).then_some(span)
}

/// The value of the first field of a form's body, given the word from it on
/// (`hunter22&page=2` gives `hunter22`, #498): what comes before the first
/// `&`, when each `&` starts a pair, a name of two characters or more and a
/// `=`. Else none: the `&` is the value's own (`ab&cd#12`).
fn form_value(v: &str) -> Option<&str> {
    let (first, rest) = v.split_once('&')?;
    rest.split('&')
        .all(|pair| {
            pair.split_once('=').is_some_and(|(name, _)| {
                name.len() >= 2
                    && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && name.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '[' | ']')
                    })
            })
        })
        .then_some(first)
}

/// Whether `v`, the value read `at` its place in `text` ([`extent`]), is a
/// real secret, not a placeholder, code or prose.
fn is_real(text: &str, after: Assignment<'_>, at: Extent, v: &str, nesting: &Nesting<'_>) -> bool {
    let quoted = at.quote.is_some();
    // Judged without the `=` at its end: the padding of base64
    // (`?token=…==`, #498) is the value's, but `token==` holds none, nor
    // does the name of another assignment (`token=api_key=`).
    let bare = v.trim_end_matches('=');
    if bare.is_empty()
        || bare.ends_with(':')
        || placeholder(bare)
        || (bare.len() < v.len() && secret_name(bare))
        || test_result(after, quoted, v)
    {
        return false;
    }
    // A literal in quotes or a key of a known format is a value even if it
    // reads as code. A value that runs into the next word that assigns to a
    // secret name ([`extent`]) is a literal of a list of them, not a name in
    // code after spaces around `=` nor, after `:`, a word of prose: of 4
    // characters or more, as after `=` (the review of 27c7322: cut before
    // that word, a password of letters after `password = ` read as a name and
    // was shown; read whole to the space before, it held the next value and
    // was masked).
    if !quoted && known(bare).is_none() && expression(bare, after.sep, after.spaced && !at.ran_on) {
        return false;
    }
    // In quotes after `:`, a value whose name is in quotes too
    // (`{"password":"riverstone"}`) is a literal, not prose: it counts as
    // after `=` (#691, the review of 7c6645a: it went to Jev as it was). So
    // is one that ends the entry of a key, as in YAML (`password:
    // "correct horse"`, spaces and all) or in braces; not a word in quotes
    // after a label in a sentence (`the password: "Required" field`), which
    // is what the line tells, not the value (the review of 396484c;
    // [`literal_by_line`]). A PEM header that [`private_keys`] did not read
    // as a key is still talk about the format (`"private_key": "-----BEGIN
    // …\x"`). After `=` any value in quotes counts already: where its name
    // stands is not read (the review of df63ddd: it was, and the braces of
    // the whole text with it).
    let literal = after.sep == b':'
        && at.quote.is_some_and(|quote| {
            (after.quoted_name || literal_by_line(text, after, at.start, at.end, quote, v, nesting))
                && !v.starts_with("-----BEGIN ")
        });
    if after.sep == b'=' || literal || at.ran_on {
        v.chars().count() >= 4
    } else {
        v.chars().count() >= 8
            && v.chars().any(char::is_alphabetic)
            && v.chars().any(|c| c.is_ascii_digit())
    }
}

/// Whether `v`, in quotes or not (`quoted`), is what a test gave and not a
/// password (the review of 32fd947): `pass` alone also labels a result
/// (`--- PASS: TestLogin2 (0.00s)` of `go test -v`, `PASS: test_2.sh`) and
/// counts them (`PASS=12 WARN=0`, `pass=12,fail=3`). So after `:` it takes
/// only a value in quotes, and not after a name with capitals out of quotes
/// (`PASS: "adds 2 items"`); after `=`, out of quotes, no number. A name with
/// more before it (`DB_PASS`) is no such label.
fn test_result(after: Assignment<'_>, quoted: bool, v: &str) -> bool {
    let name = after.name;
    // What a log may glue before the word: a line break written `\n`, and
    // the end of a terminal's color (`ESC[32mPASS`).
    let mut word = name;
    if let Some(at) = name.rfind('\\')
        && let Some((escape, rest)) = name.split_at_checked(at + 2)
        && ends_escape(escape)
    {
        word = rest;
    }
    let color = word.trim_start_matches(|c: char| c.is_ascii_digit());
    if color.len() < word.len() {
        word = color.strip_prefix('m').unwrap_or(word);
    }
    let word = word.trim_start_matches(['-', '$', '@']);
    if !word.eq_ignore_ascii_case("pass") {
        return false;
    }
    if after.sep == b':' {
        !quoted || (!after.quoted_name && word != "pass")
    } else {
        let rest = v.trim_start_matches(|c: char| c.is_ascii_digit());
        !quoted && rest.len() < v.len() && !rest.starts_with(char::is_alphanumeric)
    }
}

/// Where a value lies in its text, as a byte range ([`extent`]).
#[derive(Clone, Copy)]
struct Extent {
    start: usize,
    end: usize,
    /// The quote it is in, if any.
    quote: Option<char>,
    /// Whether, out of quotes, it runs into the next word that assigns to a
    /// secret name: nothing ended it before that word, nor do the backticks
    /// right before it, if any (`password = hunter,token=…`,
    /// `token = hunter``password=…`). It is judged as a literal
    /// ([`is_real`]).
    ran_on: bool,
}

/// Where the value that starts `after` its separator lies in `text` (#360): a
/// string in quotes ([`quoted_end`]) or a value out of them ([`bare_end`]).
/// `None` when no value of its own follows: a delimiter, a new line not
/// followed by a string, the end of the text.
fn extent(text: &str, after: Assignment<'_>, nesting: &Nesting<'_>) -> Option<Extent> {
    let start = value_start(text, after);
    if let Some((slashes, quote)) = opening_quote(&text[start..]) {
        let body = start + slashes + 1;
        return Some(Extent {
            start: body,
            end: quoted_end(text, body, quote, slashes, nesting),
            quote: Some(quote),
            ran_on: false,
        });
    }
    let (end, ran_on) = bare_end(text, start, after, nesting)?;
    Some(Extent {
        start,
        end,
        quote: None,
        ran_on,
    })
}

/// Where the value starts, `after` its separator: past spaces, and on the next
/// line where a string starts it, as JSON laid out with the value apart
/// (`"password":\n  "…"`, the review of 396484c). Not past a blank line, in the
/// next paragraph (the review of 2a26637): it ends a label's value in prose.
/// But it ends nothing of code (the review of e8c3a09), after a name in quotes
/// (JSON takes any space between `:` and the value) or a `=` (an argument of
/// Python across lines). The line break may be written in two characters, in a
/// string ([`written_value_start`]).
pub(super) fn value_start(text: &str, after: Assignment<'_>) -> usize {
    let spaces = |s: &str| s.len() - s.trim_start_matches([' ', '\t']).len();
    let start = after.at + spaces(&text[after.at..]);
    let rest = &text[start..];
    if rest.starts_with('\\') {
        return written_value_start(text, after, start).unwrap_or(start);
    }
    let next = if !rest.starts_with(['\n', '\r']) {
        None
    } else if after.quoted_name || after.sep == b'=' {
        Some(rest.trim_start())
    } else {
        rest.strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix(['\n', '\r']))
            .map(|next| &next[spaces(next)..])
    };
    next.filter(|next| opening_quote(next).is_some())
        .map_or(start, |next| text.len() - next.len())
}

/// Where the value in quotes starts past the line breaks and tabs written in
/// two characters at byte `start` of `text` (#874, the review of 4e44101:
/// `{\"token\":\n\"…\"}` was let through), if one does; as after real ones, not
/// past a blank line after a label.
///
/// The quote is of the string the break is in: `\n` comes with `\"`, `\\n` with
/// `\\\"` (as in [`quoted_end`]). One with no backslash closes the string
/// (`"token=\n" + x`), unless it is the one the name is in
/// (`'{"token":\n"…"}'`), which then is not that of the string.
fn written_value_start(text: &str, after: Assignment<'_>, start: usize) -> Option<usize> {
    let mut at = start;
    let mut depth = None;
    let mut lines = 0;
    let mut last = 0;
    while let Some((len, c)) = written_space(&text[at..]) {
        if *depth.get_or_insert(len - 1) != len - 1 {
            return None;
        }
        // `\r\n` is one break.
        lines += usize::from(c == b'r' || (c == b'n' && last != b'r'));
        last = c;
        at += len;
        let rest = &text[at..];
        let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if spaces > 0 {
            last = 0;
        }
        at += spaces;
    }
    if lines > 1 && !after.quoted_name && after.sep == b':' {
        return None;
    }
    let (slashes, quote) = opening_quote(&text[at..])?;
    let of_name = || {
        let name = text[..after.at].trim_end_matches([':', '=', ' ', '\t']);
        after.quoted_name
            && name
                .strip_suffix(quote)
                .is_some_and(|name| !name.ends_with('\\'))
    };
    (2 * depth? == slashes + 1 || (slashes == 0 && of_name())).then_some(at)
}

/// Whether the backtick at a byte of the text closes the code span of markdown
/// the value from byte `from` on is in ([`Nesting::code_closes`]), which ends
/// the value, in quotes or not: the end of the code, as in `` `password="…"`
/// `` left open. Any other is the value's own (the review of 8b1eecf: the
/// first one ended it, and of a password of JSON with one in it only what came
/// before it was masked, the rest shown). The text is read for it once a
/// value, when the first backtick is met.
fn closes_code(nesting: &Nesting<'_>, from: usize) -> impl Fn(usize) -> bool {
    let close = OnceCell::new();
    move |at| *close.get_or_init(|| nesting.code_closes(from)) == Some(at)
}

/// Where the string whose text starts at byte `body`, after its `quote`, ends:
/// at the quote that closes it (one escaped with `\` does not), so a password
/// with spaces is whole, at the end of the line, or with the code it is in
/// ([`closes_code`]).
///
/// The quote may be escaped itself, by `slashes` backslashes (#874: one in
/// JSON inside a string, three one string deeper). Each depth doubles the
/// backslashes of the one it is in, so a quote of the value's own has
/// `2 * slashes + 1` of them, after any number of pairs that write a `\` of
/// the value. Any other quote closes it: its own, before whose backslashes the
/// value ends, or that of the string around it, where a value left open ends
/// (`"{\"token\":\"" + token`). The end of the line ends it too, which the
/// string around it writes `\n` for a quote written `\"`, `\\n` for one
/// written `\\\"`; a line break of the value's own has one backslash more than
/// its quotes have (read on past the end of the line, a quote that closes a
/// string took the code after it: `\"[secret: \";\n…`).
fn quoted_end(
    text: &str,
    body: usize,
    quote: char,
    slashes: usize,
    nesting: &Nesting<'_>,
) -> usize {
    let closes = closes_code(nesting, body);
    let depth = slashes + 1;
    // The backslashes right before the character read.
    let mut run = 0;
    for (i, c) in text[body..].char_indices() {
        let at = body + i;
        if c == '\\' {
            run += 1;
            continue;
        }
        if c == quote && run % (2 * depth) != 2 * depth - 1 {
            return at - run.min(slashes);
        }
        let line_end = slashes > 0 && 2 * run == depth && matches!(c, 'n' | 'r');
        if line_end {
            return at - run;
        }
        if (matches!(c, '\n' | '\r') && run % 2 == 0) || (c == '`' && closes(at)) {
            return at;
        }
        run = 0;
    }
    text.len()
}

/// Where the value out of quotes from byte `start` on ends, and whether it ran
/// into the next word that assigns to a secret name ([`Extent`]). It goes to
/// the next space or quote, across the parentheses, commas and other
/// delimiters that end a word in [`tokens`](super::tokens) (`abc(def`), but
/// not into that word ([`Assignment`]'s `assigning`): it ends before it, and
/// before the backticks right before it (`password=hunter22,token=…` holds two
/// values). The review of a1dd8d1: in a fence, where backticks open no span, a
/// line of many `senha:` with a password of letters, each after a backtick,
/// read the rest of the line at each, which cost the square of its length, as
/// commas and parentheses did between such words (#695). In a pair further on
/// in a word (`amp`), it ends at the next `&` too, and one after a prefix ends
/// before the next such pair of its word (`until`, #690), as before the next
/// word that assigns. A mask an older nomd left at its start does not end it
/// at its spaces, nor at such a word.
///
/// Besides the backtick that closes the code it is in ([`closes_code`]), one
/// that opens a span ends it ([`Nesting::code_opens`]): code starts there, as
/// CommonMark reads it, and a value of prose ends (the review of a131fd3: read
/// on past it, each value out of a span between runs that pair read to the end
/// of its word, and a word of many assignments with a backtick between each
/// cost the square of its length). Assumed: a password written out of quotes
/// and of code with two backticks in it (`password=ab`cd`ef`) is read as
/// CommonMark reads it, its start, then code.
fn bare_end(
    text: &str,
    start: usize,
    after: Assignment<'_>,
    nesting: &Nesting<'_>,
) -> Option<(usize, bool)> {
    let rest = &text[start..];
    let (from, cut) = if rest.starts_with(MASK_PREFIX) {
        // One not closed where a mask is holds no value (#750: looked for to
        // the end of the text at each, many cost the square of their number).
        let close = rest.bytes().take(MASK_MAX).position(|b| b == b']')?;
        (start + close + 1, None)
    } else if rest.starts_with(is_delim) {
        return None;
    } else {
        // Before the next word that assigns to a secret name, and the
        // backticks right before it: past the start, which is no backtick.
        let next = after.assigning.partition_point(|&(word, _)| word <= start);
        let next = after.assigning.get(next).map(|&(_, cut)| cut);
        (start, after.until.or(next))
    };
    let to = cut.unwrap_or(text.len()).max(from);
    let closes = closes_code(nesting, start);
    let ends = |at: usize, c: char| {
        c.is_whitespace()
            || matches!(c, '"' | '\'')
            || (after.amp && c == '&')
            || (c == '`' && (closes(at) || nesting.code_opens(at)))
    };
    let stop = text[from..to]
        .char_indices()
        .find(|&(i, c)| ends(from + i, c))
        .map(|(i, _)| from + i);
    // Nothing ended it before the word, nor do the backticks right before
    // it: the value runs into it.
    let ran_on =
        stop.is_none() && cut.is_some_and(|cut| !(text[cut..].starts_with('`') && ends(cut, '`')));
    Some((stop.unwrap_or(to), ran_on))
}

/// An unquoted value without what ends the sentence or the code around it:
/// `,`, `.` and `;` at its end, and closing brackets it does not open
/// (`(senha=abc123)`, `f(token=self.token)`).
///
/// The brackets are counted once and discounted as they go: counting them
/// again at each one took time quadratic in the closing ones (#828).
fn trim_value(v: &str) -> &str {
    const PAIRS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];
    let mut v = v.trim_end_matches([',', '.', ';']);
    if !v.ends_with(PAIRS.map(|(_, close)| close)) {
        return v;
    }
    // How many closing brackets of each pair are left over. Only closing
    // ones come off, so the opening ones stay as counted.
    let mut extra = PAIRS.map(|(open, close)| {
        v.matches(close)
            .count()
            .saturating_sub(v.matches(open).count())
    });
    while let Some(i) = PAIRS.iter().position(|&(_, close)| v.ends_with(close)) {
        if extra[i] == 0 {
            break;
        }
        extra[i] -= 1;
        v = v[..v.len() - 1].trim_end_matches([',', '.', ';']);
    }
    v
}

/// Words that start an expression, not a value: `token = await fetch(…)`.
const KEYWORDS: &[&str] = &[
    "await", "yield", "new", "self", "this", "super", "lambda", "function", "typeof",
];

/// Whether the unquoted value `v` is code or prose that gives a name
/// something rather than the secret itself (#283):
/// - code: a path (`input.password`, `std::env::var`), or a call, an index
///   or a generic type ([`code`]);
/// - a keyword (`await`, `self`, `new`);
/// - with spaces on both sides of `=`, a word only of letters (`token = chars
///   / 2.2`, `o token = metade`, `token = accessToken`);
/// - after `:`, a type name whose digits join two words (`password:
///   Utf8String`, `Sha256Digest`).
fn expression(v: &str, sep: u8, spaced: bool) -> bool {
    code(v)
        || KEYWORDS.contains(&v)
        || (sep == b'=' && spaced && v.chars().all(|c| c.is_alphabetic() || c == '_'))
        || (sep == b':' && type_name(v))
}

/// Whether the whole of `v` reads as code: identifiers joined by `.` or
/// `::` (`self.token`, `std::env::var`, `::core::option`), or one followed
/// by calls, indexes and generic arguments, then fields and `?`
/// (`getpass()`, `os.environ[…]`, `hashlib.sha256(raw).hexdigest()`,
/// `Option<u64>`, `format!(…)`, `tokens[i].0`), after a `&` or `*`
/// (`&args[1]`, `&[0; 48]`). A bracket left open at the end counts as
/// closed: the value ends at a quote or a space (`req.header("…")` gives
/// `req.header(`). Since the value no longer ends at the first bracket
/// (#360), the call has to take all of it: `abc(Def)123!` is not code.
fn code(v: &str) -> bool {
    let unref = v.trim_start_matches(['&', '*']);
    // A reference to a literal: `&[0; 48]`.
    if unref.len() < v.len() && unref.starts_with(['(', '[']) {
        return true;
    }
    // A word alone is a value, not a path; `::core::option` is one.
    let mut shaped = unref.starts_with("::");
    let mut rest = unref.strip_prefix("::").unwrap_or(unref);
    let Some(n) = identifier_len(rest) else {
        return false;
    };
    rest = &rest[n..];
    // Right after a bracket, a field may be a tuple's: `tokens[i].0`.
    let mut closed = false;
    loop {
        let Some(&c) = rest.as_bytes().first() else {
            return shaped;
        };
        if let Some(r) = rest.strip_prefix("::").or_else(|| rest.strip_prefix('.')) {
            shaped = true;
            let digits = r.len() - r.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            // `Vec::<u8>` goes on to the brackets.
            let field = if r.starts_with('<') {
                Some(0)
            } else {
                identifier_len(r).or((closed && digits > 0).then_some(digits))
            };
            let Some(n) = field else {
                return false;
            };
            rest = &r[n..];
            closed = false;
            continue;
        }
        match c {
            b'(' | b'[' | b'<' => {
                shaped = true;
                let Some(n) = closing(rest) else {
                    return true;
                };
                rest = &rest[n..];
                closed = true;
            }
            // `?` of Rust and of JS (`user?.token`); `!` of a macro.
            b'?' => rest = &rest[1..],
            b'!' if rest[1..].starts_with(['(', '[']) => rest = &rest[1..],
            _ => return false,
        }
    }
}

/// The length of the bracket group `t` starts with, up to the bracket that
/// closes it, or `None` if it is not closed.
fn closing(t: &str) -> Option<usize> {
    let open = t.as_bytes()[0];
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        _ => b'>',
    };
    let mut depth = 0usize;
    for (i, &b) in t.as_bytes().iter().enumerate() {
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}

/// The length of the identifier `t` starts with, if it starts with one.
fn identifier_len(t: &str) -> Option<usize> {
    let n = t
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(t.len());
    identifier(&t[..n]).then_some(n)
}

/// A name in code: a letter or `_`, then letters, digits and `_`, with the
/// digits in one run at most (`req`, `oauth2`, `sha256`, `s3Client`). Base64
/// mixes digits in many runs, so a token cut at its dots (Discord's) is not
/// read as a path.
fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        && digit_runs(s) <= 1
}

/// How many runs of digits `s` has.
fn digit_runs(s: &str) -> usize {
    let b = s.as_bytes();
    (0..b.len())
        .filter(|&i| b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit()))
        .count()
}

/// A type name with digits, as in a typed field (`password: Utf8String`):
/// upper case first, letters and digits, and every run of digits followed by
/// an upper-case letter that starts the next word. `Summer2024` or
/// `Passw0rd` are not.
fn type_name(v: &str) -> bool {
    let b = v.as_bytes();
    b.first().is_some_and(u8::is_ascii_uppercase)
        && b.iter().all(u8::is_ascii_alphanumeric)
        && b.iter().any(u8::is_ascii_lowercase)
        && b.iter().any(u8::is_ascii_digit)
        && (0..b.len()).all(|i| {
            !b[i].is_ascii_digit()
                || b.get(i + 1)
                    .is_some_and(|n| n.is_ascii_digit() || n.is_ascii_uppercase())
        })
}

#[cfg(test)]
mod tests;

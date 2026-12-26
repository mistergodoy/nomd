//! A value given to a secret-sounding name: where it ends, and whether it is a
//! real secret or a placeholder, code or prose.

use std::cell::OnceCell;

use super::escapes::ends_escape;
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
    // A blank line ends a label's value in prose, not one of code: after a
    // name in quotes (JSON takes any space between `:` and the value) or a
    // `=` (an argument of Python across lines).
    let paragraphs = after.quoted_name || after.sep == b'=';
    let (start, end, quote, ran_on) = extent(text, after, paragraphs, nesting)?;
    let quoted = quote.is_some();
    let raw = &text[start..end];
    let v = if quoted { raw.trim() } else { trim_value(raw) };
    let start = start + (raw.len() - raw.trim_start().len());
    let span = Some((start, start + v.len()));
    // A value an older nomd masked only up to the first space or
    // delimiter (#360): what follows the mask from one of them is the rest
    // of it. Other text after a mask is not (the `\n` that ends the string
    // of a masked private key).
    if let Some(masked) = v.strip_prefix(MASK_PREFIX) {
        return masked
            .find(']')
            .is_some_and(|i| masked[i + 1..].starts_with(is_delim))
            .then_some(span)
            .flatten();
    }
    // The first field of a form (#498): its value alone, if it is real; else
    // the whole word is judged, as a password with a `&` in it.
    if quote.is_none() && !after.amp && after.sep == b'=' && start == after.at {
        let first =
            form_value(v).filter(|f| is_real(text, after, (start, end), None, false, f, nesting));
        if let Some(first) = first {
            return Some((start, start + first.len()));
        }
    }
    is_real(text, after, (start, end), quote, ran_on, v, nesting)
        .then_some(span)
        .flatten()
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

/// Whether `v`, the value read between the bytes `start` and `end` of
/// `text` ([`extent`]), is a real secret, not a placeholder, code or prose.
fn is_real(
    text: &str,
    after: Assignment<'_>,
    (start, end): (usize, usize),
    quote: Option<char>,
    ran_on: bool,
    v: &str,
    nesting: &Nesting<'_>,
) -> bool {
    let quoted = quote.is_some();
    // Judged without the `=` at its end: the padding of base64
    // (`?token=…==`, #498) is the value's, but `token==` holds none, nor
    // does the name of another assignment (`token=api_key=`).
    let bare = v.trim_end_matches('=');
    if bare.is_empty()
        || bare.ends_with(':')
        || placeholder(bare)
        || (bare.len() < v.len() && secret_name(bare))
        || test_result(after.name, after.quoted_name, after.sep, quoted, v)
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
    if !quoted && known(bare).is_none() && expression(bare, after.sep, after.spaced && !ran_on) {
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
        && quote.is_some_and(|q| {
            (after.quoted_name || literal_by_line(text, after, start, end, q, v, nesting))
                && !v.starts_with("-----BEGIN ")
        });
    if after.sep == b'=' || literal || ran_on {
        v.chars().count() >= 4
    } else {
        v.chars().count() >= 8
            && v.chars().any(char::is_alphabetic)
            && v.chars().any(|c| c.is_ascii_digit())
    }
}

/// Whether `v`, given to the name `key` after `sep`, is what a test gave and
/// not a password (the review of 32fd947): `pass` alone also labels a result
/// (`--- PASS: TestLogin2 (0.00s)` of `go test -v`, `PASS: test_2.sh`) and
/// counts them (`PASS=12 WARN=0`, `pass=12,fail=3`). So after `:` it takes
/// only a value in quotes, and not after a name with capitals out of quotes
/// (`PASS: "adds 2 items"`); after `=`, out of quotes, no number. A name with
/// more before it (`DB_PASS`) is no such label.
fn test_result(key: &str, quoted_name: bool, sep: u8, quoted: bool, v: &str) -> bool {
    // What a log may glue before the word: a line break written `\n`, and
    // the end of a terminal's color (`ESC[32mPASS`).
    let mut word = key;
    if let Some(at) = key.rfind('\\')
        && let Some((escape, rest)) = key.split_at_checked(at + 2)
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
    if sep == b':' {
        !quoted || (!quoted_name && word != "pass")
    } else {
        let after = v.trim_start_matches(|c: char| c.is_ascii_digit());
        !quoted && after.len() < v.len() && !after.starts_with(char::is_alphanumeric)
    }
}

/// Where the value that starts `after` its separator lies in `text`, as a byte
/// range, and the quote it is in, if any (#360). Past spaces, a string in
/// quotes runs to its closing quote (one escaped with `\` does not close it)
/// or the end of the line, so a password with spaces is whole; it may start on
/// the next line, as JSON laid out with the value apart (`"password":\n  "…"`,
/// the review of 396484c), but not past a blank line, in the next paragraph
/// (the review of 2a26637), unless `paragraphs` (code, where a blank line ends
/// nothing: the review of e8c3a09). Else the value runs to the next space or
/// quote, across the parentheses, commas and other delimiters that end a word
/// in [`tokens`](super::tokens) (`abc(def`), but not into the next word that
/// assigns to a secret name ([`Assignment`]'s `assigning`): it ends before it,
/// and before the backticks right before it (`password=hunter22,token=…` holds
/// two values). The review of a1dd8d1: in a fence, where backticks open no
/// span, a line of many `senha:` with a password of letters, each after a
/// backtick, read the rest of the line at each, which cost the square of its
/// length, as commas and parentheses did between such words (#695). In a pair
/// further on in a word (`amp`), it ends at the next `&` too, and one after a
/// prefix ends before the next such pair of its word (`until`, #690), as
/// before the next word that assigns. A mask an older nomd left at its start
/// does not end it at its spaces, nor at such a word. `None` when no value of
/// its own follows: a delimiter, a new line not followed by a string, the end
/// of the text.
///
/// In quotes or not, a backtick ends the value in the run that closes the code
/// span of markdown the value is in, read in `nesting`
/// ([`Nesting::code_closes`], asked only when one is met): the end of the
/// code, as in `` `password="…"` `` left open. Out of quotes and of a span,
/// also in a run that opens one ([`Nesting::code_opens`]): code starts there,
/// as CommonMark reads it, and a value of prose ends (the review of a131fd3:
/// read on past it, each value out of a span between runs that pair read to
/// the end of its word, and a word of many assignments with a backtick between
/// each cost the square of its length). Any other run is the value's own (the
/// review of 8b1eecf: the first one ended it, and of a password of JSON with
/// one in it only what came before it was masked, the rest shown). Assumed: a
/// password written out of quotes and of code with two backticks in it
/// (`password=ab`cd`ef`) is read as CommonMark reads it, its start, then code.
///
/// Last, whether the value out of quotes runs into the next word that
/// assigns to a secret name: nothing ended it before that word, nor do the
/// backticks right before it, if any (`password = hunter,token=…`,
/// `token = hunter``password=…`). Such a value is judged as a literal
/// ([`value_span`]).
fn extent(
    text: &str,
    after: Assignment<'_>,
    paragraphs: bool,
    nesting: &Nesting<'_>,
) -> Option<(usize, usize, Option<char>, bool)> {
    let spaces = |s: &str| s.len() - s.trim_start_matches([' ', '\t']).len();
    let mut start = after.at + spaces(&text[after.at..]);
    let rest = &text[start..];
    let next = if !rest.starts_with(['\n', '\r']) {
        None
    } else if paragraphs {
        Some(rest.trim_start())
    } else {
        rest.strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix(['\n', '\r']))
            .map(|next| &next[spaces(next)..])
    };
    if let Some(next) = next.filter(|next| next.starts_with(['"', '\''])) {
        start = text.len() - next.len();
    }
    let rest = &text[start..];
    let first = rest.chars().next()?;
    // Whether the backtick at byte `i` closes the code span byte `from` is in.
    let close = OnceCell::new();
    let closes =
        |from: usize, i: usize| *close.get_or_init(|| nesting.code_closes(from)) == Some(i);
    if matches!(first, '"' | '\'') {
        let body = start + 1;
        let mut escaped = false;
        let end = text[body..]
            .char_indices()
            .find(|&(i, c)| {
                let ends = (!escaped && (c == first || matches!(c, '\n' | '\r')))
                    || (c == '`' && closes(body, body + i));
                escaped = !escaped && c == '\\';
                ends
            })
            .map_or(text.len(), |(i, _)| body + i);
        return Some((body, end, Some(first), false));
    }
    let (from, cut) = if rest.starts_with(MASK_PREFIX) {
        // One not closed where a mask is holds no value (#750: looked for to
        // the end of the text at each, many cost the square of their number).
        let close = rest.bytes().take(MASK_MAX).position(|b| b == b']')?;
        (close + 1, None)
    } else if is_delim(first) {
        return None;
    } else {
        // Before the next word that assigns to a secret name, and the
        // backticks right before it: past the start, which is no backtick.
        let next = after.assigning.partition_point(|&(word, _)| word <= start);
        let next = after.assigning.get(next).map(|&(_, cut)| cut);
        (0, after.until.or(next))
    };
    let from = start + from;
    let to = cut.unwrap_or(text.len()).max(from);
    let ends = |at: usize, c: char| {
        c.is_whitespace()
            || matches!(c, '"' | '\'')
            || (after.amp && c == '&')
            || (c == '`' && (closes(start, at) || nesting.code_opens(at)))
    };
    let stop = text[from..to]
        .char_indices()
        .find(|&(i, c)| ends(from + i, c))
        .map(|(i, _)| from + i);
    // Nothing ended it before the word, nor do the backticks right before
    // it: the value runs into it.
    let ran_on =
        stop.is_none() && cut.is_some_and(|cut| !(text[cut..].starts_with('`') && ends(cut, '`')));
    Some((start, stop.unwrap_or(to), None, ran_on))
}

/// An unquoted value without what ends the sentence or the code around it:
/// `,`, `.` and `;` at its end, and closing brackets it does not open
/// (`(senha=abc123)`, `f(token=self.token)`).
fn trim_value(mut v: &str) -> &str {
    loop {
        let t = v.trim_end_matches([',', '.', ';']);
        let t = match t.chars().next_back() {
            Some(c @ (')' | ']' | '}' | '>')) => {
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    '}' => '{',
                    _ => '<',
                };
                if t.matches(c).count() > t.matches(open).count() {
                    &t[..t.len() - 1]
                } else {
                    t
                }
            }
            _ => t,
        };
        if t.len() == v.len() {
            return v;
        }
        v = t;
    }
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

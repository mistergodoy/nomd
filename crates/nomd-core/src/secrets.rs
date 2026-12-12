//! Keys, tokens and passwords never go into the database (#169).
//!
//! The database stays out of git, but it is copied into backups and
//! exports, and its text goes into other sessions' context and to the
//! relevance judge (an external service). So the write path checks what
//! comes in, with one detector ([`scan`]) and two policies:
//!
//! - **refuse** ([`refuse`]): text an agent or a person writes on purpose
//!   (item title, body and blocked reason, rules, the brief, topics,
//!   handoffs, notes on archived markdown files). The error names the field,
//!   the kind of secret and where it starts, never the value, so the agent
//!   can write it again without it;
//! - **mask** ([`mask`]): text nomd captures and cannot send back (the
//!   user's message, the injected context, the automatic handoff, the
//!   values of the history, an imported markdown file). The secret is
//!   replaced by `[secret: <kind>]`.
//!
//! `nomd verify` looks for secrets in what an older nomd already stored.
//!
//! What counts as a secret:
//! - known formats, by prefix and shape: Anthropic and OpenAI-style `sk-`
//!   keys, GitHub (`ghp_`, `github_pat_`...), GitLab, Slack, AWS access key
//!   ids, Google API keys, Stripe, npm, PyPI, SendGrid, JWTs, PEM private
//!   keys (also indented, or on one line with its breaks written as `\n`,
//!   as in a service account's JSON) and passwords in URLs
//!   (`scheme://user:password@host`). A key is
//!   found also inside a word: after `=`, `:`, `/`, `@`, `?`, `&`, `#` or
//!   `*` (`AWS_ACCESS_KEY_ID=AKIA…`, a token as the user of a URL,
//!   `**ghp_…**`);
//! - assignments to a secret-sounding name (`password=`, `senha:`,
//!   `api_key=`, `GITHUB_TOKEN=`...), also in a pair after `?`, `&` or `#`
//!   (a query string, a form body: `?api_key=…`, `user=bob&password=…`),
//!   whose value ends at the next `&`. With `=` any real value counts; with
//!   `:`, which prose uses too ("token: 3500", "senha: pede"), the value
//!   needs letters and digits and 8 characters or more. Out of quotes, code
//!   and prose are not a value (#283): a call, an index or a path
//!   (`req.header(…)`, `os.environ[…]`, `input.password`, `std::env::var`),
//!   a keyword (`await`), a word only of letters with spaces around the `=`
//!   (`token = chars / 2.2`) and, after `:`, a type name (`password:
//!   Utf8String`); nor is a path a name (`token::decode`);
//! - long random-looking strings: 40+ characters of base64 or base62 with
//!   upper case, lower case and digits, and a high Shannon entropy; inside a
//!   word too, cut at the same characters but `/` (base64 uses it, and a
//!   long id in a URL path is not a key).
//!
//! Not secrets: commit hashes, UUIDs and other hex strings (session ids,
//! sha256), Claude Code's call and agent ids (`toolu_`, `msg_`, `agent_`),
//! placeholders (`$TOKEN`, `<token>`, `***`, `${VAR}`) and text this module
//! already masked.

use std::borrow::Cow;

use crate::{Error, Result};

/// A secret found in a text: its byte range and what kind it looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secret {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
}

/// What a masked secret becomes: `[secret: <kind>]`.
pub const MASK_PREFIX: &str = "[secret: ";

/// Names whose value is a secret, compared lowercased with `-` as `_`;
/// `x_token` and `x.token` count as `token`.
const SECRET_NAMES: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "senha",
    "secret",
    "token",
    "apikey",
    "api_key",
    "access_key",
    "secret_key",
    "private_key",
    "client_secret",
];

/// Prefixes of ids that look random and are not secrets.
const NOT_SECRET_PREFIXES: &[&str] = &["toolu_", "srvtoolu_", "msg_", "req_", "agent_"];

/// Every secret in `text`, in order, without overlaps.
pub fn scan(text: &str) -> Vec<Secret> {
    let mut found = Vec::new();
    private_keys(text, &mut found);
    let toks = tokens(text);
    for i in 0..toks.len() {
        let (pos, tok) = toks[i];
        let before = found.len();
        if let Some((start, end)) = assignment(text, &toks, i) {
            // A key of a known format keeps its kind:
            // `GITHUB_TOKEN=[secret: a GitHub token]`.
            let kind = known(&text[start..end]).unwrap_or("a password or token assigned to a name");
            found.push(Secret { start, end, kind });
            // The rest of the word is still checked: a pair further on
            // (`…?token=…`) leaves what comes before it
            // (`https://user:pass@host/?token=…`); what falls inside the
            // value is dropped below as an overlap.
        }
        let t = tok.trim_end_matches(['.', ':', '!', '?']);
        if let Some((start, end)) = url_password(t) {
            found.push(Secret {
                start: pos + start,
                end: pos + end,
                kind: "a password in a URL",
            });
        }
        if let Some(kind) = known(t) {
            found.push(Secret {
                start: pos,
                end: pos + t.len(),
                kind,
            });
            continue;
        }
        // A key inside the word (`KEY=…`) leaves the name visible; else the
        // whole word may be one (base64 with `=` in the middle).
        if t.contains(INNER_SEPS) {
            inside(t, pos, &mut found);
        }
        if found.len() == before && random_looking(t) {
            found.push(Secret {
                start: pos,
                end: pos + t.len(),
                kind: "a long random-looking string",
            });
        }
    }
    found.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut out: Vec<Secret> = Vec::with_capacity(found.len());
    for s in found {
        if out.last().is_none_or(|l| s.start >= l.end) {
            out.push(s);
        }
    }
    out
}

/// `text` with every secret replaced by `[secret: <kind>]`.
pub fn mask(text: &str) -> Cow<'_, str> {
    let found = scan(text);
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
pub fn mask_opt(text: Option<&str>) -> Option<Cow<'_, str>> {
    text.map(mask)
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

fn secret_name(key: &str) -> bool {
    let key = key
        .trim_start_matches(['-', '$', '@'])
        .to_lowercase()
        .replace('-', "_");
    SECRET_NAMES.iter().any(|n| {
        key == *n
            || key
                .strip_suffix(n)
                .is_some_and(|rest| rest.ends_with('_') || rest.ends_with('.'))
    })
}

fn placeholder(v: &str) -> bool {
    let lower = v.to_lowercase();
    v.starts_with(['$', '%', '<', '{', '*', '['])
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

/// Only spaces and quotes between a separator and its value: anything else
/// (a comma, a closing backtick, a new line) means the value is not there.
fn adjacent(gap: &str) -> bool {
    gap.chars().all(|c| matches!(c, ' ' | '\t' | '"' | '\''))
}

/// A quote between the separator and the value: in code, a string literal.
fn quoted(gap: &str) -> bool {
    gap.contains(['"', '\''])
}

/// The value of `name=value` or `name: value` starting at token `i`, if the
/// name sounds secret and the value is real.
fn assignment(text: &str, toks: &[(usize, &str)], i: usize) -> Option<(usize, usize)> {
    let (pos, tok) = toks[i];
    // `key=value` or `key:value` in one token, in any of its pairs.
    if tok.contains(['=', ':']) {
        for (at, pair) in pairs(tok) {
            let Some(sep_at) = pair.find(['=', ':']) else {
                continue;
            };
            let (key, rest) = pair.split_at(sep_at);
            // `token::decode` is a path, not a value (#283).
            if key.is_empty() || !secret_name(key) || rest.starts_with("::") {
                continue;
            }
            let sep = rest.as_bytes()[0];
            let value = &rest[1..];
            let span = if !value.is_empty() {
                // `password=:` or `senha:` followed by nothing of its own.
                let around = Around {
                    quoted: false,
                    spaced: false,
                };
                value_span(text, pos + at + sep_at + 1, value, sep, around)
            } else if at + pair.len() == tok.len() {
                // `key=` then the value in the next token.
                toks.get(i + 1).and_then(|&(vpos, v)| {
                    let gap = &text[pos + tok.len()..vpos];
                    let around = Around {
                        quoted: quoted(gap),
                        spaced: false,
                    };
                    adjacent(gap)
                        .then(|| value_span(text, vpos, v, sep, around))
                        .flatten()
                })
            } else {
                None
            };
            if span.is_some() {
                return span;
            }
        }
        return None;
    }
    // `key = value`, `key : value`.
    if secret_name(tok) {
        let (spos, s) = *toks.get(i + 1)?;
        let before = &text[pos + tok.len()..spos];
        if (s == "=" || s == ":") && adjacent(before) {
            let (vpos, v) = *toks.get(i + 2)?;
            let after = &text[spos + 1..vpos];
            if adjacent(after) {
                let around = Around {
                    quoted: quoted(after),
                    spaced: before.contains([' ', '\t']) && after.contains([' ', '\t']),
                };
                return value_span(text, vpos, v, s.as_bytes()[0], around);
            }
        }
    }
    None
}

/// The `name=value` pairs of a word, with their byte offsets (#281): the
/// word itself, whose value runs to its end (`password=a&b#c` is one
/// value), then what follows each `?`, `&` or `#` up to the next `&` (a
/// query string, a form body: `user=bob&password=…`, `?api_key=…&page=2`).
fn pairs(t: &str) -> impl Iterator<Item = (usize, &str)> {
    std::iter::once((0, t)).chain(t.match_indices(['?', '&', '#']).map(|(i, s)| {
        let start = i + s.len();
        let rest = &t[start..];
        (start, &rest[..rest.find('&').unwrap_or(rest.len())])
    }))
}

/// How a value stands after its separator: in quotes, and with spaces on
/// both sides of the separator (`token = …`, not `token=…`).
#[derive(Clone, Copy)]
struct Around {
    quoted: bool,
    spaced: bool,
}

/// The byte range of `value`, at `pos` in `text` after the separator `sep`,
/// if it is a real secret.
fn value_span(
    text: &str,
    pos: usize,
    value: &str,
    sep: u8,
    around: Around,
) -> Option<(usize, usize)> {
    let v = value.trim_end_matches([',', '.', ';']);
    if v.is_empty() || v.ends_with([':', '=']) || placeholder(v) {
        return None;
    }
    // A literal in quotes or a key of a known format is a value even if it
    // reads as code.
    if !around.quoted
        && known(v).is_none()
        && expression(v, &text[pos + value.len()..], sep, around.spaced)
    {
        return None;
    }
    let real = if sep == b'=' {
        v.chars().count() >= 4
    } else {
        v.chars().count() >= 8
            && v.chars().any(char::is_alphabetic)
            && v.chars().any(|c| c.is_ascii_digit())
    };
    real.then_some((pos, pos + v.len()))
}

/// Words that start an expression, not a value: `token = await fetch(…)`.
const KEYWORDS: &[&str] = &[
    "await", "yield", "new", "self", "this", "super", "lambda", "function", "typeof",
];

/// Whether the unquoted value `v`, followed in the text by `after`, is code or
/// prose that gives a name something rather than the secret itself (#283):
/// - a call or an index (`req.header(…)`, `getpass()`, `os.environ[…]`) or a
///   path (`input.password`, `std::env::var`), made of identifiers;
/// - a keyword (`await`, `self`, `new`);
/// - with spaces on both sides of `=`, a word only of letters (`token = chars
///   / 2.2`, `o token = metade`, `token = accessToken`);
/// - after `:`, a type name whose digits join two words (`password:
///   Utf8String`, `Sha256Digest`).
fn expression(v: &str, after: &str, sep: u8, spaced: bool) -> bool {
    let path = v.split("::").flat_map(|s| s.split('.')).all(identifier);
    (path && (after.starts_with(['(', '[']) || v.contains(['.', ':'])))
        || KEYWORDS.contains(&v)
        || (sep == b'=' && spaced && v.chars().all(|c| c.is_alphabetic() || c == '_'))
        || (sep == b':' && type_name(v))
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

fn tail_ok(rest: &str, min: usize) -> bool {
    rest.len() >= min
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The kind of a token in a known secret format.
fn known(t: &str) -> Option<&'static str> {
    let after = |p: &str| t.strip_prefix(p);
    if let Some(r) = after("sk-ant-") {
        return tail_ok(r, 20).then_some("an Anthropic API key");
    }
    if let Some(r) = after("sk-") {
        return (tail_ok(r, 20) && r.chars().any(|c| c.is_ascii_digit()))
            .then_some("an API key (sk-)");
    }
    for p in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"] {
        if let Some(r) = after(p) {
            return tail_ok(r, 30).then_some("a GitHub token");
        }
    }
    if let Some(r) = after("glpat-") {
        return tail_ok(r, 20).then_some("a GitLab token");
    }
    for p in ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-", "xapp-"] {
        if let Some(r) = after(p) {
            return tail_ok(r, 10).then_some("a Slack token");
        }
    }
    for p in ["AKIA", "ASIA"] {
        if let Some(r) = after(p) {
            return (r.len() == 16
                && r.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
            .then_some("an AWS access key");
        }
    }
    if let Some(r) = after("AIza") {
        return (r.len() == 35 && tail_ok(r, 35)).then_some("a Google API key");
    }
    for p in ["sk_live_", "rk_live_", "sk_test_", "rk_test_"] {
        if let Some(r) = after(p) {
            return tail_ok(r, 16).then_some("a Stripe key");
        }
    }
    if let Some(r) = after("npm_") {
        return (r.len() == 36 && tail_ok(r, 36)).then_some("an npm token");
    }
    if let Some(r) = after("pypi-") {
        return tail_ok(r, 50).then_some("a PyPI token");
    }
    if let Some(r) = after("SG.") {
        let parts: Vec<&str> = r.split('.').collect();
        return (parts.len() == 2 && parts.iter().all(|p| tail_ok(p, 16)))
            .then_some("a SendGrid key");
    }
    if t.starts_with("eyJ") {
        let parts: Vec<&str> = t.split('.').collect();
        return (parts.len() == 3 && t.len() >= 40 && parts.iter().all(|p| tail_ok(p, 10)))
            .then_some("a JWT");
    }
    None
}

/// Where a word is cut to find a key inside it: after a name
/// (`AWS_ACCESS_KEY_ID=AKIA…`, `GitHub:ghp_…`), in a URL
/// (`https://ghp_…@github.com`, `?token=…&`, `#access_token=…`) or in
/// markdown (`**ghp_…**`).
const INNER_SEPS: &[char] = &['=', ':', '/', '@', '?', '&', '#', '*'];

/// [`INNER_SEPS`] but `/`, which base64 uses: where a random-looking string
/// is cut. A long id in a URL path (a Google Docs link) then stays part of
/// the path, whose dots mean it is not a key.
const RANDOM_SEPS: &[char] = &['=', ':', '@', '?', '&', '#', '*'];

/// Known formats between [`INNER_SEPS`] and random-looking strings between
/// [`RANDOM_SEPS`] inside the word `t` at `pos` (#280): what a word that is
/// not a key as a whole holds after a name, in a URL or in markdown.
fn inside(t: &str, pos: usize, found: &mut Vec<Secret>) {
    for (at, piece) in pieces(t, INNER_SEPS) {
        let piece = piece.trim_end_matches(['.', '!']);
        if let Some(kind) = known(piece) {
            found.push(Secret {
                start: pos + at,
                end: pos + at + piece.len(),
                kind,
            });
        }
    }
    for (at, piece) in pieces(t, RANDOM_SEPS) {
        let trimmed = piece.trim_start_matches('/');
        let at = at + piece.len() - trimmed.len();
        let piece = trimmed.trim_end_matches(['/', '.', '!']);
        if random_looking(piece) {
            found.push(Secret {
                start: pos + at,
                end: pos + at + piece.len(),
                kind: "a long random-looking string",
            });
        }
    }
}

/// The non-empty runs of `t` between `seps`, with their byte offsets.
fn pieces<'a>(t: &'a str, seps: &[char]) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in t.char_indices() {
        if seps.contains(&c) {
            if i > start {
                out.push((start, &t[start..i]));
            }
            start = i + c.len_utf8();
        }
    }
    if start < t.len() {
        out.push((start, &t[start..]));
    }
    out
}

/// The password of `scheme://user:password@host`, as a byte range of `t`.
fn url_password(t: &str) -> Option<(usize, usize)> {
    let scheme_end = t.find("://")? + 3;
    let rest = &t[scheme_end..];
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    let at = authority.rfind('@')?;
    let colon = authority[..at].find(':')?;
    let pass = &authority[colon + 1..at];
    (!pass.is_empty() && !placeholder(pass)).then_some((scheme_end + colon + 1, scheme_end + at))
}

fn random_looking(t: &str) -> bool {
    if t.len() < 40
        || NOT_SECRET_PREFIXES.iter().any(|p| t.starts_with(p))
        || !t
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
        || t.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return false;
    }
    t.chars().any(|c| c.is_ascii_uppercase())
        && t.chars().any(|c| c.is_ascii_lowercase())
        && t.chars().any(|c| c.is_ascii_digit())
        && entropy(t) >= 4.5
}

/// Shannon entropy of `t`, in bits per character.
fn entropy(t: &str) -> f64 {
    let mut counts = [0u32; 128];
    for b in t.bytes() {
        counts[(b & 0x7f) as usize] += 1;
    }
    let n = t.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = f64::from(c) / n;
            -p * p.log2()
        })
        .sum()
}

/// PEM private keys: the header, then key material on the next line, up to
/// the footer (or the end of the text). The line breaks may be written as
/// `\n` or `\r\n`, as in a service account's JSON or a one-line `.env`, and
/// the lines may be indented (#282).
fn private_keys(text: &str, out: &mut Vec<Secret>) {
    let mut from = 0;
    while let Some(rel) = text[from..].find("-----BEGIN ") {
        let start = from + rel;
        let head_rest = &text[start + 11..];
        let Some(dash) = head_rest.find("-----") else {
            break;
        };
        let label = &head_rest[..dash];
        let header_end = start + 11 + dash + 5;
        from = header_end;
        if !label.ends_with("PRIVATE KEY")
            || !label.chars().all(|c| c.is_ascii_uppercase() || c == ' ')
            || !material_line(skip_breaks(&text[header_end..]))
        {
            continue;
        }
        let end = text[header_end..]
            .find("-----END ")
            .and_then(|e| {
                let footer = header_end + e;
                text[footer + 9..].find("-----").map(|d| footer + 9 + d + 5)
            })
            .unwrap_or(text.len());
        out.push(Secret {
            start,
            end,
            kind: "a private key",
        });
        from = end;
    }
}

/// `t` without the line breaks and indentation it starts with, real or
/// written (`\n`, `\r\n`, `\\n`).
fn skip_breaks(t: &str) -> &str {
    let mut rest = t;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        match escape(rest) {
            Some((len, b'n' | b'r')) => rest = &rest[len..],
            _ => return rest,
        }
    }
}

/// Whether `t` starts with a line of key material: 20 or more characters of
/// base64 (JSON may write its `/` as `\/`), then a line break, real or
/// written, or the end of the text.
fn material_line(t: &str) -> bool {
    let b = t.as_bytes();
    let (mut at, mut chars) = (0, 0);
    while at < b.len() {
        if b[at].is_ascii_alphanumeric() || matches!(b[at], b'+' | b'/' | b'=') {
            at += 1;
        } else if let Some((len, b'/')) = escape(&t[at..]) {
            at += len;
        } else {
            break;
        }
        chars += 1;
    }
    let rest = &t[at..];
    chars >= 20
        && (rest.is_empty()
            || rest.starts_with(['\r', '\n'])
            || matches!(escape(rest), Some((_, b'n' | b'r'))))
}

/// The escape `t` starts with: its length in bytes and the escaped
/// character, after one or more backslashes (a JSON string inside another
/// doubles them).
fn escape(t: &str) -> Option<(usize, u8)> {
    let slashes = t.len() - t.trim_start_matches('\\').len();
    let c = *t.as_bytes().get(slashes)?;
    (slashes > 0).then_some((slashes + 1, c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(text: &str) -> Option<&'static str> {
        scan(text).first().map(|s| s.kind)
    }

    const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";

    #[test]
    fn known_formats() {
        let cases = [
            (
                "key sk-ant-api03-AbCdEf1234567890xyzXYZ-_abc here",
                "Anthropic",
            ),
            ("OPENAI sk-proj-1234567890abcdefABCDEF", "sk-"),
            (GH, "GitHub"),
            (
                "github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuv",
                "GitHub",
            ),
            ("glpat-abcdefghij1234567890", "GitLab"),
            ("xoxb-123456789012-abcdefABCDEF", "Slack"),
            ("AKIAIOSFODNN7EXAMPLE", "AWS"),
            ("AIzaSyA1234567890abcdefghijklmnopqrstuv", "Google"),
            ("sk_live_51H8abcdefghijklmnop", "Stripe"),
            ("npm_abcdefghijklmnopqrstuvwxyz0123456789", "npm"),
            (
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                "JWT",
            ),
            ("postgres://admin:hunter22@db.example.com/app", "URL"),
        ];
        for (text, want) in cases {
            let k = kind(text).unwrap_or_else(|| panic!("not found in {text}"));
            assert!(k.contains(want), "{text}: {k}");
        }
    }

    #[test]
    fn private_key_blocks() {
        let pem = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gun\nVTLw7onLRnrq0/IzW7yWR7QkrmBL7jTKEn5u+qKhbwKfBstIs+bMY2Zkp18gnTxK\n-----END RSA PRIVATE KEY-----\nafter";
        let s = scan(pem);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, "a private key");
        assert_eq!(mask(pem), "before\n[secret: a private key]\nafter");
        // Talking about the format is not a key.
        assert!(scan("-----BEGIN ... PRIVATE KEY-----").is_empty());
        assert!(scan("-----BEGIN RSA PRIVATE KEY----- headers").is_empty());
    }

    /// Synthetic key material: base64 lines with `/` and `+`, the last one
    /// short.
    const PEM_LINES: [&str; 3] = [
        "MIIEvAIBADANSyntheticKey/Material0nlyForTests0123456789abcdef+AB",
        "Fake/Key+Material0123456789ZYXWVUTSRQPONMabcdefghijklmnop/qrstuv",
        "AbCd1234==",
    ];

    /// A PEM private key whose lines end in `br`.
    fn pem(br: &str) -> String {
        format!(
            "-----BEGIN PRIVATE KEY-----{br}{}{br}-----END PRIVATE KEY-----",
            PEM_LINES.join(br)
        )
    }

    #[test]
    fn private_keys_with_written_line_breaks() {
        // #282: `\n` written, as in a service account's JSON or a `.env`.
        let pk = "[secret: a private key]";
        let json = |key: &str| {
            format!(
                r#"{{"type": "service_account", "private_key": "{key}\n", "client_email": "a@b.iam.gserviceaccount.com"}}"#
            )
        };
        let cases = [
            (json(&pem(r"\n")), json(pk)),
            // JSON may write `/` as `\/`.
            (json(&pem(r"\n").replace('/', r"\/")), json(pk)),
            // The mask takes the whole block, not only `-----BEGIN`.
            (
                format!(r#"PRIVATE_KEY="{}""#, pem(r"\n")),
                format!(r#"PRIVATE_KEY="{pk}""#),
            ),
            (
                format!("PRIVATE_KEY={}", pem(r"\n")),
                format!("PRIVATE_KEY={pk}"),
            ),
            (pem(r"\r\n"), pk.to_string()),
            // A JSON string inside another doubles the backslashes.
            (
                format!(r#""{{\"private_key\": \"{}\\n\"}}""#, pem(r"\\n")),
                format!(r#""{{\"private_key\": \"{pk}\\n\"}}""#),
            ),
            // Indented, as in YAML: the short last line goes with the rest.
            (
                format!("tls:\n  key: |\n    {}\n  cert: x", pem("\n    ")),
                format!("tls:\n  key: |\n    {pk}\n  cert: x"),
            ),
            (
                format!("key:\r\n\t{}", pem("\r\n\t")),
                format!("key:\r\n\t{pk}"),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(mask(&text), want, "{text}");
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
        // Talking about the format is not a key.
        for text in [
            r"-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----",
            r#""private_key": "-----BEGIN PRIVATE KEY-----\nMIIEvAIBADANSyntheticKey…""#,
            r#""private_key": "-----BEGIN PRIVATE KEY-----\nMIIEvAIBADANSyntheticKey\x""#,
            r"-----BEGIN PRIVATE KEY-----\nnot the key itself\n",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    #[test]
    fn assignments() {
        for text in [
            "password=hunter22",
            "export GITHUB_TOKEN=abcd1234",
            "api_key: \"AbCd1234XyZ\"",
            "senha: minhaSenha123",
            "db.password = s3cr3tvalue",
            "client-secret=qwerty12",
            "NOMD_TOKEN='zzzz9999'",
        ] {
            assert_eq!(
                kind(text),
                Some("a password or token assigned to a name"),
                "{text}"
            );
        }
        for text in [
            "token: 3500",
            "tokens: 3500",
            "sudo pede senha: pede a do dono",
            "`password=`, `senha:`, `token=` e `api_key=`",
            "password=$DB_PASSWORD",
            "token=<your token>",
            "password: ***",
            "api_key=${API_KEY}",
            "secret: the reason why",
            "max_tokens=1024",
            "senha:",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    #[test]
    fn code_and_prose_are_not_values() {
        // #283: what code or prose gives a secret name is not the secret.
        for text in [
            r#"let token = req.header("Authorization");"#,
            "let token = chars / 2.2;",
            r#"SECRET_KEY = os.environ["SECRET_KEY"]"#,
            "password = input.password",
            "use token::decode_hs256;",
            "use crate::token::{decode_hs256, encode};",
            "pub struct Login { pub password: Utf8String, digest: Sha256Digest }",
            "    password: Utf8String",
            "const token = accessToken;",
            "const token = await getToken();",
            "token=await fetch(url)",
            "o token = metade dos caracteres, e o resto",
            r#"let token = std::env::var("GITHUB_TOKEN")?;"#,
            "connect(password=getpass(), token=self.token)",
            "Client(api_key=settings.api_key2)",
            "{ token: req.headers.authorization2 }",
            "password = hashlib.sha256(raw).hexdigest()",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
        let a = Some("a password or token assigned to a name");
        for text in [
            // In quotes it is a literal, even if it reads as code.
            r#"password = "hunter""#,
            "token = 'req.header'",
            r#"password: "Utf8String""#,
            // Without spaces around `=` (`.env`, a URL), letters are a value.
            "PASSWORD=hunter",
            "password = hunter22",
            "senha: Summer2024",
            "senha: Passw0rd99",
            "senha: minhaSenha123",
            // A token cut at dots is not a path: its parts mix the digits.
            "DISCORD_TOKEN=MTAxNjc4OTAxMjM0NTY3ODkw.GaBc1D.Synthetic0nlyForTests_abc123XYZ",
        ] {
            assert_eq!(kind(text), a, "{text}");
        }
        // A key of a known format is caught whatever surrounds it.
        assert_eq!(kind(&format!("token = {GH}")), Some("a GitHub token"));
        assert_eq!(
            mask("let token = env::var(\"X\"); password = \"hunter22\""),
            "let token = env::var(\"X\"); password = \"[secret: a password or token assigned to a name]\""
        );
    }

    #[test]
    fn assignments_in_a_query_or_a_form() {
        // #281: every pair of the word, not only its first `=` or `:`.
        let a = "[secret: a password or token assigned to a name]";
        let cases = [
            (
                "curl -d \"user=bob&password=hunter22\" https://x/login".to_string(),
                format!("curl -d \"user=bob&password={a}\" https://x/login"),
            ),
            (
                "curl \"https://api.example.com/v1/items?api_key=abcd1234efgh5678\"".to_string(),
                format!("curl \"https://api.example.com/v1/items?api_key={a}\""),
            ),
            // The value of a pair ends at the next `&`.
            (
                "https://api.example.com/v1/items?api_key=abcd1234efgh5678&page=2".to_string(),
                format!("https://api.example.com/v1/items?api_key={a}&page=2"),
            ),
            (
                "https://app.example.com/cb#access_token=abcd1234efgh&token_type=bearer"
                    .to_string(),
                format!("https://app.example.com/cb#access_token={a}&token_type=bearer"),
            ),
            // What comes before the pair is still checked.
            (
                "https://admin:hunter22@db.example.com/?token=abcd1234".to_string(),
                format!("https://admin:[secret: a password in a URL]@db.example.com/?token={a}"),
            ),
            // A placeholder in the first pair does not hide the next one.
            (
                "token=$T&password=hunter22".to_string(),
                format!("token=$T&password={a}"),
            ),
            // The value in quotes after the last pair's `=`.
            (
                "-d user=bob&password=\"hunter22\"".to_string(),
                format!("-d user=bob&password=\"{a}\""),
            ),
            // A key of a known format keeps its kind.
            (
                format!("export GITHUB_TOKEN={GH}"),
                "export GITHUB_TOKEN=[secret: a GitHub token]".to_string(),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&mask(&text)).is_empty(), "{text}");
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
        // The first pair's value is the rest of the word, as before.
        assert_eq!(mask("password=ab&cd#12"), format!("password={a}"));
        for text in [
            "https://example.com/search?q=token&page=2",
            "https://example.com/a?token_type=bearer&max_tokens=1024",
            "user=bob&password=&remember=1",
            "https://example.com/login?password=$DB_PASSWORD&user=bob",
            "https://example.com/docs?api_key=<your key>",
            "https://example.com/hook?token=…&x=1",
            "R&D: token=…, AT&T#senha:",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    #[test]
    fn legitimate_ids_are_not_secrets() {
        for text in [
            "commit 3dcd1e8a5b7c9d0e1f2a3b4c5d6e7f8091a2b3c4 on main",
            "sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "session 6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b",
            "call toolu_01AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
            "crates/nomd-core/migrations/0017_agents.sql",
            "SessionStartHookAdditionalContextBudget",
            "https://github.com/owner/repo/pull/12",
            "ssh user@sd-server",
            "sk-learn and sk-ant- are names",
            "JWT eyJ... and the sk- prefix",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// Synthetic: 42 characters, upper, lower and digits, high entropy.
    const RANDOM: &str = "Zx9Qm2Lp7Rt4Vb8Nc1Hy6Kd3Wf5Gs0Ja2Ue7Io4Pz";

    #[test]
    fn keys_inside_a_word() {
        // #280: after a name, in a URL, in markdown.
        let gh = "[secret: a GitHub token]";
        let rnd = "[secret: a long random-looking string]";
        let cases = [
            (
                format!("git clone https://{GH}@github.com/o/r.git"),
                format!("git clone https://{gh}@github.com/o/r.git"),
            ),
            (
                format!("https://{GH}:x-oauth-basic@github.com/o/r.git"),
                format!("https://{gh}:x-oauth-basic@github.com/o/r.git"),
            ),
            (
                "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE".to_string(),
                "AWS_ACCESS_KEY_ID=[secret: an AWS access key]".to_string(),
            ),
            (
                "STRIPE_KEY=sk_live_FAKE0000fake0000FAKE".to_string(),
                "STRIPE_KEY=[secret: a Stripe key]".to_string(),
            ),
            (format!("GitHub:{GH}."), format!("GitHub:{gh}.")),
            (
                format!("o token **{GH}** vale"),
                format!("o token **{gh}** vale"),
            ),
            (
                format!("https://example.com/hook?token={GH}&x=1"),
                format!("https://example.com/hook?token={gh}&x=1"),
            ),
            (format!("MY_KEY={GH}"), format!("MY_KEY={gh}")),
            (
                format!("https://{RANDOM}@host.example.com/"),
                format!("https://{rnd}@host.example.com/"),
            ),
            (
                format!("db.example.com:{RANDOM}"),
                format!("db.example.com:{rnd}"),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&mask(&text)).is_empty(), "{text}");
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
    }

    #[test]
    fn words_with_separators_are_not_keys() {
        // A Google Docs id looks random, but in its URL it is part of a path.
        let id = "1AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE";
        assert!(random_looking(id));
        for text in [
            format!("planilha: https://docs.google.com/spreadsheets/d/{id}/edit?usp=sharing"),
            "crate::secrets::scan and nomd_core::store::Store".to_string(),
            "glob **/*.rs and src/**/mod.rs".to_string(),
            "npm i @types/node; mail dono@example.com".to_string(),
            "C:\\Users\\dono\\x at 12:34:56".to_string(),
            "the prefixes `KEY=ghp_`, **ghp_**, `sk_live_` and AKIA".to_string(),
            "https://github.com/owner/repo/blob/3dcd1e8a5b7c9d0e1f2a3b4c5d6e7f8091a2b3c4/src/lib.rs"
                .to_string(),
            "https://user@example.com:8080/path?q=1&page=2#top".to_string(),
        ] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }

    #[test]
    fn random_strings() {
        let s = "the value Zx9Qm2Lp7Rt4Vb8Nc1Hy6Kd3Wf5Gs0Ja2Ue7Io4Pz is long";
        assert_eq!(kind(s), Some("a long random-looking string"));
    }

    #[test]
    fn mask_replaces_only_the_secret() {
        let text = format!("use {GH} and password=hunter22, then go");
        assert_eq!(
            mask(&text),
            "use [secret: a GitHub token] and password=[secret: a password or token assigned to a name], then go"
        );
        // Masked text is clean.
        assert!(scan(&mask(&text)).is_empty());
        assert!(matches!(mask("nothing here"), Cow::Borrowed(_)));
        assert_eq!(
            mask("postgres://admin:hunter22@db/app"),
            "postgres://admin:[secret: a password in a URL]@db/app"
        );
    }

    #[test]
    fn refusal_names_the_field_never_the_value() {
        let err = refuse("body", &format!("token {GH}"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("body") && err.contains("GitHub token"),
            "{err}"
        );
        assert!(err.contains("at character 7"), "{err}");
        assert!(!err.contains("ghp_"), "{err}");
        assert!(refuse("body", "fine").is_ok());
    }
}

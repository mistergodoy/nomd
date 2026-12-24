//! Keys, tokens and passwords never go into the database (#169).
//!
//! The database stays out of git, but it is copied into backups and
//! exports, and its text goes into other sessions' context and to the
//! relevance judge (an external service). So the write path checks what
//! comes in, with one detector ([`scan`]) and two policies:
//!
//! - **refuse** ([`refuse`]): text an agent or a person writes on purpose
//!   (item title, body and blocked reason, rules, the brief, the objective,
//!   topics and the reasons that tell them apart, references,
//!   handoffs, notes on archived markdown files). The error names the field,
//!   the kind of secret and where it starts, never the value, so the agent
//!   can write it again without it;
//! - **mask** ([`mask`]): text nomd captures and cannot send back (the
//!   user's message, the injected context, the automatic handoff, the
//!   values of the history, an imported markdown file). The secret is
//!   replaced by `[secret: <kind>]`. Of a text of any size from outside
//!   kept only in part (a server's error page), [`mask_cut`] reads only the
//!   start, and masks the word it read only in part; [`mask_cut_with`]
//!   masks a value given too (the key nomd called the service with).
//!
//! `nomd verify` looks for secrets in what an older nomd already stored.
//!
//! What counts as a secret:
//! - known formats, by prefix and shape: Anthropic and OpenAI-style `sk-`
//!   keys (20 characters or more of base64url, with a digit but after
//!   `sk-ant-`),
//!   Helicone's (`sk-` or `pk-helicone-` and four groups of 7) and
//!   Langfuse's, which its operator may choose (`sk-lf-` and 8 characters
//!   with a digit, or that do not read as words), but no `sk-` key after a
//!   name that is none, in any of these shapes (scikit-learn's in the slug
//!   of an article, `sk-learn-…`, #483), GitHub
//!   (`ghp_`, `github_pat_`...), GitLab (the routable format,
//!   with a dot before its version and CRC, too), Slack, AWS access key
//!   ids, Google API keys, Stripe, npm, PyPI, SendGrid, JWTs, PEM private
//!   keys (also indented, or on one line with its breaks written as `\n`,
//!   as in a service account's JSON) and passwords in URLs
//!   (`scheme://user:password@host`). A key is
//!   found also inside a word: after `=`, `:`, `/`, `@`, `?`, `&`, `#` or
//!   `*` (`AWS_ACCESS_KEY_ID=AKIA…`, a token as the user of a URL,
//!   `**ghp_…**`);
//! - assignments to a secret-sounding name (`password=`, `senha:`,
//!   `api_key=`, `GITHUB_TOKEN=`..., in camelCase too, `clientSecret:`, and
//!   `PGPASSWORD=`, #359; `pass` alone only where it is not the result of a
//!   test, `PASS: TestLogin2`, `pass=12`), also in a pair after `?`, `&` or `#`
//!   (a query string, a form body: `?api_key=…`, `user=bob&password=…`),
//!   whose value ends at the next `&`, as that of a word's first pair does
//!   when only pairs of a form follow it (`password=…&page=2`, #498), and
//!   after a prefix with `:` in the word (`config:senha=…`,
//!   `app.yml:12:password=…`, #690), but not after a path's `::` nor a
//!   URL's `://`, nor the kind of resource an AWS ARN names
//!   (`arn:aws:secretsmanager:…:secret:…`); after any of these prefixes also
//!   with spaces around the separator (`config.py:12:password = …`, what
//!   grep prints, #739). The value is whole (#360): in quotes,
//!   up to the closing quote, spaces included, also when it starts on the
//!   next line (`"password":\n  "…"`; past a blank line only after a name in
//!   quotes or a `=`, not after a label of prose); out of quotes, up to the
//!   next space or quote, parentheses and commas included, but not into the
//!   next word that assigns to a secret name (`password=…,token=…` holds
//!   two); backticks too, but those that close the code span of markdown it
//!   is in, and out of quotes those that open one (a span ends with its
//!   block, as CommonMark lays them out: a blank line, a heading, a list
//!   item, a nested quote...; none is in code, in a fence or indented 4
//!   columns). With `=` any
//!   real value counts; with `:`, which prose uses too ("token: 3500",
//!   "senha: pede"), the value needs letters and digits and 8 characters or
//!   more, but a value in quotes counts as with `=` when its name is in
//!   quotes too (`{"password":"…"}`, JSON, a dict) or it ends the entry of
//!   a key: the line of a name that starts it (`password: "…"`, YAML, a
//!   comment after it included, `#1 …` too; on the next line, indented
//!   deeper; also after the place grep prints, `app.yml:12:`, #772), or an entry in braces left open, after the `{` or a `,` or
//!   starting a line in them, opened on its line or one before, counted out
//!   of strings, of comments in them and of markdown's code (`{user: bob,
//!   password: "…"}`, `{user: bob,\n password: "…", port: 5432}`). That is a
//!   literal, not prose (#691), unlike a word in quotes after a label in a
//!   sentence, or a label of a form after a name written as a sentence
//!   starts (`Password: "Required"`).
//!   Out of quotes, code and prose are not a value (#283): a path, or a
//!   call, an index or a generic type that takes the whole value
//!   (`req.header(…)`, `os.environ[…]`, `input.password`, `std::env::var`,
//!   `Option<u64>`), a keyword (`await`), a word only of letters with spaces
//!   around the `=` (`token = chars / 2.2`) and, after `:`, a type name
//!   (`password: Utf8String`); nor is a path a name (`token::decode`);
//! - long random-looking strings: 40+ characters of base64 or base62 with
//!   upper case, lower case and digits, and a high Shannon entropy; inside a
//!   word too, cut at the same characters but `/` (base64 uses it, and a
//!   long id in a URL path is not a key).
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

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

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

/// Within how many bytes a mask closes: more than any kind has.
const MASK_MAX: usize = 200;

/// The kind of a PEM private key.
const PRIVATE_KEY: &str = "a private key";

/// Names whose value is a secret, compared lowercased with `-` as `_`;
/// `x_token`, `x.token` and `xToken` count as `token` ([`secret_name`]).
///
/// Not `credentials` (#359): what it is given is mostly the path of a file
/// (`GOOGLE_APPLICATION_CREDENTIALS=/etc/key.json`) or a mode
/// (`credentials: "include"`, of `fetch`).
const SECRET_NAMES: &[&str] = &[
    "password",
    "passphrase",
    "passwd",
    "pass",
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

/// The [`SECRET_NAMES`] that count also glued to the word before them
/// (`PGPASSWORD`, `dbpassword`, #359): no other word ends in them, as
/// `compass` does in `pass` and `desenha` in `senha`.
const GLUED_NAMES: &[&str] = &["password", "passphrase", "passwd"];

/// Names that end in one of [`SECRET_NAMES`] and are common in code for what
/// is no secret (#359): a filter, a pass of a renderer, the token of the next
/// page of a list. In snake_case, alone or as the last words of a name.
const NOT_SECRET_NAMES: &[&str] = &[
    "low_pass",
    "high_pass",
    "band_pass",
    "render_pass",
    "next_token",
    "page_token",
];

/// Prefixes of ids that look random and are not secrets.
const NOT_SECRET_PREFIXES: &[&str] = &["toolu_", "srvtoolu_", "msg_", "req_", "agent_"];

/// Every secret in `text`, in order, without overlaps.
pub fn scan(text: &str) -> Vec<Secret> {
    scan_with(text, &Braces::new(text))
}

/// [`scan`] with where braces stand open in `text` read in `braces`, which
/// reads them only when a name asks ([`key_at`]).
fn scan_with(text: &str, braces: &Braces<'_>) -> Vec<Secret> {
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
    // The pairs of the words that assign to a secret name ([`named_pairs`]),
    // read once, each with the index of its word. A value out of quotes ends before the next
    // of these words, and the backticks right before it ([`extent`]): where
    // each starts, and where they do, read once too (the review of 27c7322:
    // taken off again at each value, many values before many backticks
    // glued to one such word cost the square of their number).
    let named: Vec<(usize, Pair)> = toks
        .iter()
        .enumerate()
        .filter(|(_, (_, tok))| tok.contains(['=', ':']))
        .flat_map(|(i, &(pos, tok))| {
            named_pairs(text, pos, tok)
                .into_iter()
                .map(move |pair| (i, pair))
        })
        .collect();
    let mut assigning: Vec<(usize, usize)> = Vec::new();
    for &(i, _) in &named {
        let word = toks[i].0;
        if assigning.last().is_none_or(|&(last, _)| last != word) {
            assigning.push((word, text[..word].trim_end_matches('`').len()));
        }
    }
    let mut pairs = named.as_slice();
    for i in 0..toks.len() {
        let (pos, tok) = toks[i];
        let before = found.len();
        let (own, rest) = pairs.split_at(pairs.partition_point(|&(word, _)| word == i));
        pairs = rest;
        // A private key as the value keeps its kind and its block: the
        // string of `"private_key": "-----BEGIN …"` is whole now (#360).
        for (start, end) in assignments(text, &toks, i, braces, own, &assigning) {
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
    masked(text, scan(text))
}

/// `text` with each of `found` (in order, without overlaps) replaced by
/// `[secret: <kind>]`.
fn masked(text: &str, found: Vec<Secret>) -> Cow<'_, str> {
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

/// How many characters past the cut [`mask_cut`] reads: room for a secret
/// that starts before the cut to be read whole (a PEM private key of 2048
/// bits is some 1700; a value in quotes, or a private key, cut at the end of
/// what is read is masked up to that end).
const CUT_MARGIN: usize = 2000;

/// What [`mask_cut`] puts where it stopped reading in the middle of a word.
const UNREAD: &str = "a word too long to check";

/// The first `max` characters of `text` in one line, with its secrets
/// masked whole: [`crate::draft::cut`] of [`mask`], reading only 2000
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
    crate::draft::cut(&out, max)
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
/// one or more backslashes, as [`escape`] reads them (a JSON string inside
/// another doubles them).
fn ends_escape(text: &str) -> bool {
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
fn json_escaped(value: &str, ascii: bool, slash: bool) -> String {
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
/// [`value_span`] gives (#737: asked for the whole string, a value with one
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
fn joined(mut found: Vec<Secret>) -> Vec<Secret> {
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

/// Where [`head`] may stop reading: a space or a quote, which end a word
/// and a value out of quotes alike ([`extent`]). Not the other delimiters:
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
fn head(text: &str, chars: usize) -> (&str, bool) {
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

/// How many characters of a name, from its end, [`secret_name`] reads: more
/// than any name it knows and what comes before it to set it apart.
const NAME_TAIL: usize = 64;

/// Whether `key` names a secret: one of [`SECRET_NAMES`], alone or as the
/// last words of the name, set apart by `_`, `-`, `.` or the capitals of
/// camelCase (`dbPassword`, `clientSecret`, #359), or one of
/// [`GLUED_NAMES`] at its end (`PGPASSWORD`); but none of
/// [`NOT_SECRET_NAMES`] (`renderPass`, `nextToken`).
fn secret_name(key: &str) -> bool {
    // Only its end tells: a name asked for at each pair of a word, lowercased
    // whole each time, cost the square of the word's length (#695).
    let key = key
        .char_indices()
        .rev()
        .nth(NAME_TAIL - 1)
        .map_or(key, |(at, _)| &key[at..]);
    let key = key.trim_start_matches(['-', '$', '@']);
    let plain = key.to_lowercase().replace('-', "_");
    let glued = GLUED_NAMES.iter().any(|n| {
        plain
            .strip_suffix(n)
            .is_some_and(|rest| rest.ends_with(char::is_alphanumeric))
    });
    // As it is written too: `apiKey` is `apikey`, `PassWord` is `password`.
    if glued {
        return true;
    }
    let snake = snake_case(key);
    (ends_in_name(&plain, SECRET_NAMES) || ends_in_name(&snake, SECRET_NAMES))
        && !ends_in_name(&snake, NOT_SECRET_NAMES)
}

/// Whether `key`, in snake_case, is one of `names` or ends in one after a
/// `_` or a `.`.
fn ends_in_name(key: &str, names: &[&str]) -> bool {
    names.iter().any(|n| {
        key.strip_suffix(n)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with(['_', '.']))
    })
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

/// `name` lowercased, with `-` as `_` and a `_` where camelCase starts a
/// word: at a capital after a lower case letter or a digit (`dbPassword`,
/// `oauth2Token`), and at the last of a run of capitals before a lower case
/// letter (`DBPassword`, `APIToken`).
fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev = '_';
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let starts = c.is_uppercase()
            && (prev.is_lowercase()
                || prev.is_numeric()
                || (prev.is_uppercase() && chars.peek().is_some_and(|n| n.is_lowercase())));
        if starts {
            out.push('_');
        }
        if c == '-' {
            out.push('_');
        } else {
            out.extend(c.to_lowercase());
        }
        prev = c;
    }
    out
}

/// A value that stands for the secret instead of holding it: `$VAR`,
/// `<x>`, `***`, `${X}`, `your_…`, a word like `example` or `changeme`, or
/// the name of a secret in its place (#361): the password of
/// `postgres://user:password@localhost`, `mysql://root:pass@…`,
/// `f(token=token)`, `f(clientSecret=clientSecret)`.
fn placeholder(v: &str) -> bool {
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

/// Only spaces and quotes between a name and its separator: anything else
/// (a comma, a closing backtick, a new line) means it is not an assignment.
fn adjacent(gap: &str) -> bool {
    gap.chars().all(|c| matches!(c, ' ' | '\t' | '"' | '\''))
}

/// The values of `name=value` or `name: value` starting at token `i`
/// whose name sounds secret and whose value is real: in a word, each of its
/// pairs (#498: `?password=…&token=…` holds two), given in `named` as
/// [`named_pairs`] tells them, after the index of the word, then what the
/// separator after the word gives its last name (#739). `assigning`:
/// where the words that assign to a secret name start, each with the
/// backticks right before it ([`Value`]).
fn assignments(
    text: &str,
    toks: &[(usize, &str)],
    i: usize,
    braces: &Braces<'_>,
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
            let after = Value {
                at: pos + at + sep_at + 1,
                sep: tok.as_bytes()[at + sep_at],
                amp: pair.amp,
                until: pair.until.map(|until| pos + until),
                spaced: false,
                quoted_name: false,
                name: name_place(tok, at).then_some(pos + at),
                capitalized: capitalized(&tok[at..at + sep_at]),
                key: &tok[at..at + sep_at],
                assigning,
            };
            value_span(text, after, braces)
        })
        .chain(assignment_spaced(text, toks, i, braces, assigning))
        .collect()
}

/// Whether the place of the name at byte `at` of the word `tok` is read
/// ([`key_at`]): it starts the word, or comes after a `:` in it, which may
/// be that of the place grep prints before a line (`app.yml:12:password: …`,
/// #772).
fn name_place(tok: &str, at: usize) -> bool {
    at == 0 || tok[..at].ends_with(':')
}

/// Where the name that a separator after the word `tok` would assign to
/// starts in it: the word itself, or what follows its last `:`, `?`, `&` or
/// `#` (#739: `config.py:12:password = …`, `a&password = …`). None after the
/// `::` of a path, the `:` of a URL's scheme or a `=`, whose value it is.
fn last_name(tok: &str) -> Option<usize> {
    let Some(sep_at) = tok.rfind(['=', ':', '?', '&', '#']) else {
        return Some(0);
    };
    let (before, rest) = tok.split_at(sep_at);
    let path = rest.starts_with(':') && (before.ends_with(':') || rest.starts_with("://"));
    (!rest.starts_with('=') && !path).then_some(sep_at + 1)
}

/// The value of `name = value` or `name : value` starting at token `i`, if
/// the name sounds secret and the value is real. The name may come after a
/// prefix in its word ([`last_name`]), but is not the kind of resource of an
/// ARN ([`arn_resource`]).
fn assignment_spaced(
    text: &str,
    toks: &[(usize, &str)],
    i: usize,
    braces: &Braces<'_>,
    assigning: &[(usize, usize)],
) -> Option<(usize, usize)> {
    let (pos, tok) = toks[i];
    // The word itself, when all of it names a secret (`#db_password`, #750):
    // read as a prefix, what comes before its last name hid where it stands.
    let at = if !tok.contains(['=', ':']) && secret_name(tok) {
        0
    } else {
        last_name(tok)?
    };
    let name = &tok[at..];
    if secret_name(name) {
        let (spos, s) = *toks.get(i + 1)?;
        let before = &text[pos + tok.len()..spos];
        // `:=` gives a value as `=` does. A `=` may have the value glued to
        // it (`password =hunter22`, #750), but is not part of another
        // operator (`==`, `=>`, `=~`).
        let glued = s.strip_prefix('=').is_some_and(|value| {
            !value.starts_with(['=', '~']) && !text[spos + 1..].starts_with('>')
        });
        let sep_len = if s == ":=" { 2 } else { 1 };
        if (glued || s == ":" || s == ":=") && adjacent(before) {
            let rest = &text[spos + sep_len..];
            // A separator in quotes of its own is grammar, not an
            // assignment: `token "=" ( token / quoted-string )`. The quote
            // of `"key":` is the key's.
            let own = before
                .strip_suffix(['"', '\''])
                .is_some_and(|b| b.ends_with([' ', '\t']) && rest.starts_with(&before[b.len()..]));
            if own || (s == ":" && at > 0 && arn_resource(&text[..pos + at - 1])) {
                return None;
            }
            let after = Value {
                at: spos + sep_len,
                sep: if s == ":" { b':' } else { b'=' },
                amp: false,
                until: None,
                // With the value glued to the `=`, a word of letters reads
                // as code too.
                spaced: before.contains([' ', '\t'])
                    && (s.len() > sep_len || rest.starts_with([' ', '\t'])),
                // The quote that closes the name: `"password":`.
                quoted_name: before.starts_with(['"', '\'']),
                name: name_place(tok, at).then_some(pos + at),
                capitalized: capitalized(name),
                key: name,
                assigning,
            };
            return value_span(text, after, braces);
        }
    }
    None
}

/// Where the `name=value` pairs of a word start (#281): the word itself,
/// whose value runs to its end (`password=a&b#c` is one value; but see
/// [`form_value`]), then what follows each `?`, `&` or `#`, up to the next
/// `&` (a query string, a form body: `user=bob&password=…`,
/// `?api_key=…&page=2`).
fn pairs(t: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(t.match_indices(['?', '&', '#']).map(|(i, s)| i + s.len()))
}

/// A pair of a word whose name sounds secret ([`named_pairs`]).
#[derive(Clone, Copy)]
struct Pair {
    /// Where it starts in the word.
    at: usize,
    /// Where its separator is in the pair, a `=` or a `:`.
    sep_at: usize,
    /// Whether its value ends at the next `&`.
    amp: bool,
    /// Where in the word its value ends at the latest, if before its end.
    until: Option<usize>,
}

/// The pairs of the word `tok`, at `pos` in `text`, whose name sounds secret: those of [`pairs`],
/// then those after a prefix ([`prefixed_pairs`]). The separator is not that
/// of a path: `token::decode` is none (#283).
///
/// In a word of more than [`MANY_PAIRS`] of them, the value of each ends
/// before the next, as after a prefix: read to the end of the word at each
/// pair, a word of many (`#senha:…#senha:…`) cost the square of its length
/// (#695).
fn named_pairs(text: &str, pos: usize, tok: &str) -> Vec<Pair> {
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
    let mut out: Vec<Pair> = pairs(tok)
        .filter_map(|at| {
            let sep = next(&separators, at);
            // A pair further on ends at its `&`: its name is before it.
            if sep == tok.len() || (at > 0 && sep > next(&amps, at)) {
                return None;
            }
            let (key, rest) = (&tok[at..sep], &tok[sep..]);
            (!key.is_empty() && secret_name(key) && !rest.starts_with("::")).then_some(Pair {
                at,
                sep_at: sep - at,
                amp: at > 0,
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

/// The pairs of the word `tok`, at `pos` in `text`, that start after a `:` in it and whose name
/// sounds secret (#690: `config:senha=…`, `1:file:password=…`), but not
/// after the `::` of a path nor the `:` of a URL's scheme, nor where an ARN
/// says its kind of resource ([`arn_resource`]). The name goes to
/// the next `=` or `:`, and holds no `?`, `&` or `#`, which start a pair of
/// their own ([`pairs`]). The value goes as far as that of the pair the `:`
/// is in: to the end of the word (but see [`form_value`]) or, past a `?`,
/// `&` or `#`, to the next `&`; and it ends before the next of these pairs,
/// so a word of many costs what reading it once does.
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

/// Where a value starts: the byte `at` of the text just after the separator
/// `sep`; `amp`, in a pair further on in a word, whose value ends at the
/// next `&`; `until`, where it ends at the latest, before the next pair
/// after a `:` in its word ([`prefixed_pairs`]); `spaced`, with spaces on both sides of the separator (`token =
/// …`, not `token=…`); `quoted_name`, after a name in quotes (`"token":`);
/// `name`, the byte where a name out of quotes starts, whose place
/// ([`key_at`]) is read only when a value in quotes after `:` asks it, none
/// in a pair of a query string ([`name_place`]); `capitalized`, after a name written as
/// the first word of a sentence ([`capitalized`]); `key`, the name as it is
/// written ([`test_result`]); `assigning`, where the
/// words of the text that assign to a secret name start (a pair of
/// [`named_pairs`]), in order, which a value out of quotes does not reach
/// ([`extent`]), each with where the backticks right before it start (the
/// word, if none).
#[derive(Clone, Copy)]
struct Value<'a> {
    at: usize,
    sep: u8,
    amp: bool,
    until: Option<usize>,
    spaced: bool,
    quoted_name: bool,
    name: Option<usize>,
    capitalized: bool,
    key: &'a str,
    assigning: &'a [(usize, usize)],
}

/// Where a name out of quotes stands, which tells a literal in quotes after
/// it from a word in quotes after a label in a sentence (#691).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    /// After other words: a label in a sentence.
    Prose,
    /// Starting its line, as the key of a YAML mapping: before it, only
    /// spaces, tabs and a list's `-` or `*`, and the place grep prints
    /// ([`grep_prefix`]); not in braces left open.
    Block,
    /// In braces left open ([`Braces`]), right after the `{` or a `,`: a
    /// YAML mapping in flow, an object of JS or Ruby (`{user: bob,
    /// password: "…"}`), also one opened on a line before; or starting a
    /// line in them, an entry of a mapping in flow laid out on many lines
    /// (`{user: bob,\n password: "…", port: 5432}`).
    Flow,
}

/// Where the name at byte `at` of `text` stands ([`Key`]), with what is
/// open around it read in `braces`. It reads back only over the spaces,
/// tabs, `-` and `*` right before the name, not to the start of its line:
/// a long line of many names costs what reading it once does (the review of
/// e8c3a09: going back to the start of the line at each one made it
/// quadratic).
///
/// A name that starts its line in braces left open is an entry of them,
/// not a key of YAML's block (the review of df63ddd: read as one first,
/// another field after its value on the line failed the end of its entry,
/// and a password of letters went to Jev as it was).
///
/// The place grep prints before a line (`app.yml:12:`, [`grep_prefix`]) is
/// not part of it: a name right after it, or after the indentation grep
/// keeps, starts the line (#772).
fn key_at(text: &str, at: usize, braces: &Braces<'_>) -> Key {
    let lead = text[..at].trim_end_matches([' ', '\t']);
    let starts_line = starts_line(lead) || grep_prefix(lead);
    if (starts_line || lead.ends_with(['{', ','])) && braces.open_at(at) {
        Key::Flow
    } else if starts_line {
        Key::Block
    } else {
        Key::Prose
    }
}

/// Whether what comes after `before` starts its line, but for spaces, tabs
/// and a list's `-` or `*`.
fn starts_line(before: &str) -> bool {
    let line = before.trim_end_matches([' ', '\t', '-', '*']);
    line.is_empty() || line.ends_with(['\n', '\r'])
}

/// Whether `before` is, from the start of its line, what grep prints before
/// one (#772): the number of the line, after the path of the file or not,
/// each with its `:` (`app.yml:12:`, `C:\app\app.yml:12:`, `12:`), then the
/// indentation of the line and a list's `-` or `*`. Not a path with spaces:
/// `see item 3:12: password: "…"` is a sentence. Nor a path with no number
/// (`app.yml:`), which reads as a label.
///
/// It reads back no further than the quote before, and is asked only of a
/// name with a value in quotes: a line of many names is read once.
fn grep_prefix(before: &str) -> bool {
    let line = before.trim_end_matches([' ', '\t', '-', '*']);
    let Some(numbered) = line.strip_suffix(':') else {
        return false;
    };
    let place = numbered.trim_end_matches(|c: char| c.is_ascii_digit());
    if place.len() == numbered.len() {
        return false;
    }
    if starts_line(place) {
        return true;
    }
    place.strip_suffix(':').is_some_and(|path| {
        path.char_indices()
            .rev()
            .take_while(|&(_, c)| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`'))
            .last()
            .is_some_and(|(from, _)| starts_line(&path[..from]))
    })
}

/// Where braces stand open in a text (#691, the review of e8c3a09), and its
/// code spans of markdown: read once, in one pass ([`depths`]), the first
/// time a name that may be an entry of them asks (right after a `{` or a
/// `,`, or starting its line: [`key_at`]) or a value meets a backtick
/// ([`extent`]), so a text of many names costs what reading it once does.
/// A value after `=` never asks for the braces (the review of df63ddd).
struct Braces<'a> {
    text: &'a str,
    read: OnceCell<Read>,
}

/// What [`depths`] reads of a text.
struct Read {
    /// The bytes where how many braces stand open changes, each with how
    /// many from it on.
    depths: Vec<(usize, u32)>,
    /// The code spans, in order: where the run of backticks that opens each
    /// starts, where its code starts (past that run) and where the run that
    /// closes it starts.
    spans: Vec<(usize, usize, usize)>,
}

impl<'a> Braces<'a> {
    fn new(text: &'a str) -> Self {
        Braces {
            text,
            read: OnceCell::new(),
        }
    }

    fn read(&self) -> &Read {
        self.read.get_or_init(|| depths(self.text))
    }

    /// Whether braces stand open at byte `at` ([`depths`]).
    fn open_at(&self, at: usize) -> bool {
        let depths = &self.read().depths;
        let i = depths.partition_point(|&(byte, _)| byte < at);
        i > 0 && depths[i - 1].1 > 0
    }

    /// Where the run of backticks starts that closes the code span byte
    /// `at` is in, if it is in one; the run itself counts as in it.
    fn code_closes(&self, at: usize) -> Option<usize> {
        let spans = &self.read().spans;
        let i = spans.partition_point(|&(_, code, _)| code <= at);
        let (_, _, close) = *spans.get(i.checked_sub(1)?)?;
        (at <= close).then_some(close)
    }

    /// Whether a run of backticks that opens a code span starts at byte `at`.
    fn code_opens(&self, at: usize) -> bool {
        let spans = &self.read().spans;
        spans
            .binary_search_by_key(&at, |&(open, _, _)| open)
            .is_ok()
    }
}

/// How many braces stand open through `text`, and where its code spans of
/// markdown are ([`Read`]). The braces are counted as code has them, not
/// as they are written (the review of e8c3a09: a `}` in a string of a field
/// before left the password after it as prose, and a `{` in markdown's code
/// before a label in a sentence made it a key):
/// - not in a string: in quotes opened after a space or a delimiter (not an
///   apostrophe, after a letter), up to the closing quote not escaped with
///   `\` or the end of the line. Out of braces it is a quote of prose, which
///   may be stray, and the braces in it count, from where they are (more
///   open, never fewer): a quote that reads as opening one ([`opens`]) does
///   not close it, and opens another; if it closes, or the code span it is
///   in does, those it left open close with it (`Type "{", then …`), and if
///   it does not, at the end of its line, at that quote or where a code span
///   opens in it, they stand open past it (`say "hi {user: bob, password:
///   "…"}`). The review of 1c4741f: those of a quote of prose that closed
///   were dropped, and of `The log printed "{password: '…'}", before` the
///   mapping in it was not read as one, nor the one after a quote that read
///   as opening one and held it up to an apostrophe that closed it
///   (`'Config: ', followed by {password: "…"} isn't`): their passwords of
///   letters went as prose. In a mapping in it, an [`apostrophe`] does not
///   close it (#718: of `'{user: bob, it's on, password: "…"}'` the one of
///   `it's` closed the mapping too, and the password of letters went as
///   prose), and a string in the other
///   quotes has its own braces, and once it closes, a `{` left open that
///   prose only names counts for nothing ([`Held`], the review of e3ffb76:
///   the `}` of `"{note: '}', password: '…'}"` closed the mapping, and the
///   password went as prose; and a label in `"Press { to expand, Password:
///   'Required', …"` was refused as an entry). A string's
///   backticks are its own, but for the run that closes the code span it is
///   in, which ends it, and out of braces a run that opens one (the review
///   of c050453: in a mapping in flow, two backticks in a string ended it,
///   the `}` after them in it closed the mapping, and a password of letters
///   on the next line went as prose; the review of a131fd3: out of braces a
///   backtick that opens and closes nothing ended it, and a `{` in a quote
///   of prose after one stood open on the next line, where a label of a form
///   after a comma was refused as an entry);
/// - not in a regular expression of JS, where a value may be in a mapping,
///   nor do the quotes in one open or close a string ([`regex_end`], the
///   review of 4d10376: the `'` of `"{pattern: /'/, nested: {note: 'ok'},
///   password: '…'}"` opened a string that took the `{` after it, and the
///   password went as prose);
/// - not in a comment, in braces left open: from a `#` or a `//` at the
///   start of a line or after a space or a tab to the end of the line, as
///   YAML and JS read them (the review of df63ddd: a `}` in a comment closed
///   the mapping, and a password after it went as prose);
/// - in a code span of markdown, only those opened in it, for the names in
///   it. As CommonMark has it, a run of backticks opens one when a run as
///   long follows it in its block ([`closed_runs`]), and that run closes it,
///   across line breaks (the review of df63ddd: two backticks around a `{`
///   were read as two spans, empty, and the `{` between them as prose, which
///   made a label in a sentence on the next line a key; the review of
///   c050453: the end of the line closed the span, the run that closed it on
///   the next line opened another, and a `{` between them stood open past
///   it, which made a label of a form a key). A run that none follows is
///   backticks, not code, and changes nothing, of the braces or of the
///   strings: those opened after it count as any other, past its line too
///   (the review of 8b1eecf: they closed with its line, as those of a span
///   left open by mistake, and with a backtick of a contraction in a
///   mapping in flow, a mapping opened in it on that line closed the outer
///   one at its `}` on the next line, and a password of letters after it
///   went as prose). Assumed: after a span left open by mistake (`` See `{a
///   ``), or in a quote of prose left open at the end of its line (`He typed
///   "{`), the `{` stands open on the next line as written, and a label of a
///   form there reads as an entry;
/// - out of one, those opened on the lines before too, but not past a blank
///   line, in the next paragraph.
///
/// Out of braces a `#` starts nothing: in prose it is a reference (`#12
/// {user: bob, …}`), and the braces after it are a mapping's.
fn depths(text: &str) -> Read {
    let closed = closed_runs(text);
    // The next of `closed` that may be where the text is read.
    let mut next_closed = 0;
    let mut count = Count {
        outer: 0,
        code: None,
        depths: Vec::new(),
    };
    let mut spans = Vec::new();
    let mut string: Option<char> = None;
    // Of a string opened out of braces, a quote of prose that may be stray:
    // the braces in it, each with its byte, which count in it, and past it
    // if it does not close.
    let mut held: Option<Held> = None;
    let mut comment = false;
    // Where the last regular expression read ends ([`regex_end`]).
    let mut regex = 0;
    let mut escaped = false;
    let mut prev = ' ';
    // The last character of the line so far that is no space or tab ([`opens`]);
    // a space at its start.
    let mut sign = ' ';
    // The line so far holds only spaces and tabs, after a line break.
    let mut blank = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let before = count.now();
        match c {
            // `\r\n` is one line break, at its `\n`.
            '\r' if chars.peek().is_some_and(|&(_, n)| n == '\n') => continue,
            '\n' | '\r' => {
                if string.take().is_some() {
                    count.release(held.take());
                }
                comment = false;
                // A blank line ends the paragraph, and what is open in it; a
                // code span goes on across a line break, and closes in its
                // block before it ([`closed_runs`]).
                if blank {
                    count.outer = 0;
                    count.code = None;
                }
                blank = true;
            }
            ' ' | '\t' => {}
            '`' => {
                blank = false;
                let mut run = 1;
                while chars.next_if(|&(_, n)| n == '`').is_some() {
                    run += 1;
                }
                while closed.get(next_closed).is_some_and(|&at| at < i) {
                    next_closed += 1;
                }
                // In a string, escaped or in braces left open, a run is the
                // string's own, even one that would open a code span.
                let owned = string.is_some() && (escaped || before > 0);
                if let Some(code) = count.code.filter(|code| code.run == run) {
                    // The braces of a quote of prose in the span close with
                    // it, as all opened in it.
                    count.release(held.take());
                    spans.push((code.open, code.from, i));
                    count.code = None;
                    string = None;
                    comment = false;
                } else if !owned
                    && !comment
                    && count.code.is_none()
                    && closed.get(next_closed) == Some(&i)
                {
                    if string.take().is_some() {
                        count.release(held.take());
                    }
                    count.code = Some(Code {
                        open: i,
                        run,
                        from: i + run,
                        depth: 0,
                    });
                } else {
                    // Any other run is characters as any other: of the
                    // string it is in, and of nothing else.
                    escaped = false;
                }
            }
            _ => {
                blank = false;
                match (string, c) {
                    _ if comment || i < regex => {}
                    (Some(_), _) if escaped => escaped = false,
                    (Some(_), '\\') => escaped = true,
                    // An apostrophe in a mapping in a quote of prose, or in a
                    // string of it, whose own `}` closes nothing (#746).
                    (Some('\''), '\'')
                        if held
                            .as_ref()
                            .is_some_and(|held| held.depth > 0 || held.inner.is_some())
                            && apostrophe(prev, chars.peek().map(|&(_, n)| n)) => {}
                    (Some(q), _) if c == q => {
                        let next = chars.peek().map(|&(_, n)| n);
                        // The quote of prose lets its braces stand open
                        // past it, or closes those it left open.
                        let opening = held
                            .as_ref()
                            .is_some_and(|held| opens(prev, sign, next, held.depth > 0));
                        if opening {
                            count.release(held.take());
                            held = (count.now() == 0).then(Held::default);
                        } else {
                            string = None;
                            if let Some(held) = held.take() {
                                count.close(held.closed(text, i), i);
                            }
                        }
                    }
                    (Some(_), '{' | '}') => {
                        if let Some(held) = held.as_mut() {
                            held.brace(i, c);
                        }
                    }
                    (Some(_), '"' | '\'') => {
                        if let Some(held) = held.as_mut() {
                            held.quote(text, i, c);
                        }
                    }
                    (Some(_), '/') => {
                        if held.as_ref().is_some_and(Held::in_mapping) {
                            regex = regex_end(text, i, sign).unwrap_or(regex);
                        }
                    }
                    (Some(_), _) => {}
                    (None, '"' | '\'') if !prev.is_alphanumeric() => {
                        string = Some(c);
                        escaped = false;
                        held = (before == 0).then(Held::default);
                    }
                    (None, '#') if before > 0 && prev.is_whitespace() => comment = true,
                    (None, '/')
                        if before > 0
                            && prev.is_whitespace()
                            && chars.peek().is_some_and(|&(_, n)| n == '/') =>
                    {
                        comment = true
                    }
                    (None, '/') if before > 0 => {
                        regex = regex_end(text, i, sign).unwrap_or(regex);
                    }
                    (None, '{' | '}') => count.brace(i, c),
                    (None, _) => {}
                }
            }
        }
        prev = c;
        if matches!(c, '\n' | '\r') {
            sign = ' ';
        } else if !matches!(c, ' ' | '\t') {
            sign = c;
        }
        count.mark(i);
    }
    // The end of the text ends a string as the end of its line does.
    if string.is_some() {
        count.release(held);
    }
    Read {
        depths: count.depths,
        spans,
    }
}

/// Whether a quote between the characters `prev` and `next` (none at the
/// end of the text) reads as opening a string rather than closing one, in a
/// quote of prose ([`depths`]), with `sign` the last character before it on
/// its line that is no space or tab, and `open` whether a `{` of the quote
/// of prose stands open: before a letter or a digit, after no letter or
/// digit; in a mapping in it, also after a `:`, a `=`, a `,`, a `(` or a
/// `[` there, which a value follows, before any character but a line break,
/// and after a space before a sign. The review of a1dd8d1: only a letter or
/// a digit after it opened one, and of `say "{user: bob, password: "!…"}`
/// the quote before a password that starts with a sign closed the quote of
/// prose, whose `{` was dropped, and the password of letters went as prose;
/// the review of 27c7322: so did the quote of `password: " !…"`, before a
/// space. The review of 2fdbee7: the sign counted out of a mapping too, and
/// of `the 'Config: ' {password: "…"} but isn't` the quote after `: ` stood
/// open past the mapping, which it held, and dropped it at the apostrophe of
/// `isn't`, which closed it: the password of letters went as prose. The
/// review of 1c4741f: so did the quote after a space before a sign, out of
/// a mapping (`'Config: ', followed by {…} isn't`). A quote at the end of
/// its line closes one, and so do one before a space after no such sign or
/// out of a mapping, one after another sign before a sign and one out of a
/// mapping before a sign (`Type "{", then …`, `Type "{ " and …`,
/// `the 'Config:'. {…}`, `the 'Config: ', then {…}`). Assumed: a quote of
/// prose that ends in such a sign and a space in a mapping
/// (`He typed "{a: " and left`) is read as opening a string at its last
/// quote, and its `{` stands open.
fn opens(prev: char, sign: char, next: Option<char>, open: bool) -> bool {
    let Some(next) = next.filter(|n| !matches!(n, '\n' | '\r')) else {
        return false;
    };
    let value = open && matches!(sign, ':' | '=' | ',' | '(' | '[');
    if next.is_whitespace() {
        return value;
    }
    if next.is_alphanumeric() {
        return !prev.is_alphanumeric();
    }
    value || (open && prev.is_whitespace())
}

/// Whether a `'` between the characters `prev` and `next` (none at the end of
/// the text) is an apostrophe in a word: between two letters or digits.
fn apostrophe(prev: char, next: Option<char>) -> bool {
    prev.is_alphanumeric() && next.is_some_and(char::is_alphanumeric)
}

/// The braces in a quote of prose ([`depths`]), kept until it is known
/// whether it closes.
#[derive(Default)]
struct Held {
    /// Each with its byte, in order.
    braces: Vec<(usize, char)>,
    /// How many stand open after them, counted from none open.
    depth: usize,
    /// The string in the other quotes open in a mapping in it: its quote,
    /// and how many braces were held and how many stood open where it opened.
    inner: Option<(char, usize, usize)>,
}

impl Held {
    /// Whether it is in a mapping, out of the strings in it.
    fn in_mapping(&self) -> bool {
        self.depth > 0 && self.inner.is_none()
    }

    /// Keeps the brace `c` (`{` or `}`) at byte `at`.
    fn brace(&mut self, at: usize, c: char) {
        self.braces.push((at, c));
        self.depth = if c == '{' {
            self.depth + 1
        } else {
            self.depth.saturating_sub(1)
        };
    }

    /// Reads the quote `c` at byte `at` of `text`, other than the one of the
    /// quote of prose: after a `{` in such quotes on its own (`'{'`), which
    /// prose names, it drops it. Else in a mapping it opens a string, not an
    /// apostrophe after a letter, and the same one closes it and drops the
    /// braces in it, which are its own. Of a string that does not close in
    /// the quote of prose, a stray quote, they stay. Out of a mapping it
    /// opens none (`"'tis {password: '…'}"`).
    fn quote(&mut self, text: &str, at: usize, c: char) {
        let named = text[..at]
            .strip_suffix('{')
            .is_some_and(|before| before.ends_with(c))
            && !text[at + 1..].starts_with(char::is_alphanumeric);
        if self.inner.is_none() && named {
            self.braces.pop();
            self.depth -= 1;
            return;
        }
        match self.inner {
            Some((quote, braces, depth)) if quote == c => {
                self.braces.truncate(braces);
                self.depth = depth;
                self.inner = None;
            }
            None if self.depth > 0 && !text[..at].ends_with(char::is_alphanumeric) => {
                self.inner = Some((c, self.braces.len(), self.depth));
            }
            _ => {}
        }
    }

    /// The braces that count in the quote of prose, which closed at byte
    /// `end` of `text`: all but a `{` nothing closes in it that reads as a character prose
    /// names ([`named_brace`]).
    fn closed(self, text: &str, end: usize) -> Vec<(usize, char)> {
        let mut open = Vec::new();
        for (i, &(_, c)) in self.braces.iter().enumerate() {
            if c == '{' {
                open.push(i);
            } else {
                open.pop();
            }
        }
        let quoted = text[..end].trim_end();
        let cut = quoted.ends_with("...") || quoted.ends_with('…');
        let mut open = open.into_iter().peekable();
        let mut braces = self.braces;
        let mut i = 0;
        braces.retain(|&(at, _)| {
            let left_open = open.next_if_eq(&i).is_some();
            i += 1;
            !(left_open && named_brace(text, at, cut))
        });
        braces
    }
}

/// Whether the `{` at byte `at` of `text`, which nothing closes, is a
/// character prose names rather than the start of a mapping cut short:
/// right before a `,`, or before a space and more than one word of prose up
/// to a `,` (`Press { to expand, …`), after a word or in a quote of prose
/// that is not `cut` (ends in no `...`). One word may be a field of JS
/// (`{user, password: …`), and a `:` or a `=` comes after a name. An
/// [`apostrophe`] is of its word (`Press { if it isn't open, …`, #718).
/// The review of 4d10376: more than one word was enough, and the `{` of
/// `"{... defaults, password: '…', po..."` was dropped, and the password of
/// letters went as prose. The review of a50fa4b: only after a word was a `{`
/// named, and the label of `"{ to expand, Password: 'Required', then …"` was
/// refused. Assumed: `config { first name, password: …` cut short reads as
/// prose, and so does `"{ first name, password: …"` cut with no `...`. It reads up to the next brace at most, and back
/// over the spaces before this one, so many cost what reading them once does.
fn named_brace(text: &str, at: usize, cut: bool) -> bool {
    let rest = &text[at + 1..];
    let mut prev = '{';
    let end = rest.char_indices().find(|&(i, c)| {
        let before = std::mem::replace(&mut prev, c);
        match c {
            '\'' => !apostrophe(before, rest[i + 1..].chars().next()),
            _ => matches!(c, ',' | ':' | '=' | '{' | '}' | '"' | '\n' | '\r'),
        }
    });
    let Some((end, ',')) = end else {
        return false;
    };
    let words = &rest[..end];
    words.trim().is_empty()
        || ((!cut || text[..at].trim_end().ends_with(char::is_alphanumeric))
            && words.starts_with(char::is_whitespace)
            && words
                .trim_start()
                .starts_with(|c: char| c.is_alphabetic() || c == '(')
            && words.split_whitespace().count() > 1)
}

/// How many bytes of a regular expression [`regex_end`] reads: a limit, so
/// that many a `/` that none closes take linear time.
const REGEX_MAX: usize = 500;

/// Where the regular expression of JS that the `/` at byte `at` of `text`
/// starts ends, past its last `/`, if it reads as one, in a mapping: after a
/// `sign` ([`opens`]) that a value follows, up to the first `/` on its line
/// not escaped nor in brackets, with flags and what ends a value after it.
/// A path is none (`{dir: /etc/hosts, …}`), nor what goes from one to the
/// next (`{dir: /tmp, other: {dir: /, …}}`), whose braces count.
///
/// The review of a50fa4b: a `/` in a string of a later field ended one, and
/// of `{dir: /tmp, note: 'x / }', password: '…'}` the quote that opens the
/// string was skipped, the `}` in it closed the mapping, and the password of
/// letters went as prose. So none has, out of brackets, a quote after a space
/// or a comma, or a `:` after a comma, as the next field does, but the comma
/// of a count (`{1,3}`) and the `:` of a group (`(?:`), nor ends at a `/`
/// between spaces. Assumed: a regular expression with those (`/say 'x/`) is
/// read as a path, and its quotes and braces count.
fn regex_end(text: &str, at: usize, sign: char) -> Option<usize> {
    if !matches!(sign, ':' | '=' | ',' | '(' | '[') {
        return None;
    }
    let body = &text[at + 1..];
    if body.starts_with(|c: char| c.is_whitespace() || matches!(c, '/' | '*' | ',')) {
        return None;
    }
    let (mut escaped, mut class, mut comma) = (false, false, false);
    let mut prev = '/';
    for (i, c) in body.char_indices().take_while(|&(i, _)| i < REGEX_MAX) {
        match c {
            '\n' | '\r' => return None,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => class = true,
            ']' => class = false,
            _ if class => {}
            '"' | '\'' if prev.is_whitespace() || prev == ',' => return None,
            ':' if comma && prev != '?' => return None,
            ',' => {
                let count = prev.is_ascii_digit()
                    && body[i + 1..].starts_with(|c: char| c.is_ascii_digit() || c == '}');
                comma |= !count;
            }
            '/' => {
                let read = &body[..i];
                let value = read.trim_end();
                if value.len() < read.len() && value.ends_with([':', '=', ',', '(', '[']) {
                    return None;
                }
                if value.len() < read.len() && body[i + 1..].starts_with(char::is_whitespace) {
                    return None;
                }
                let after = body[i + 1..].trim_start_matches(|c| "dgimsuvy".contains(c));
                let ends = |c: char| c.is_whitespace() || matches!(c, ',' | '}' | ')' | ']' | '.');
                return (after.is_empty() || after.starts_with(ends)).then_some(at + 1 + i + 1);
            }
            _ => {}
        }
        prev = c;
    }
    None
}

/// A code span open, as [`depths`] reads it: where its run of backticks
/// starts, how long the run is, where its code starts, and how many braces
/// opened in it stand open.
#[derive(Clone, Copy)]
struct Code {
    open: usize,
    run: usize,
    from: usize,
    depth: u32,
}

/// The braces open as [`depths`] reads them: out of code, and in the code
/// span open; and where how many stand open changed.
struct Count {
    outer: u32,
    code: Option<Code>,
    depths: Vec<(usize, u32)>,
}

impl Count {
    /// How many stand open where the text is read.
    fn now(&self) -> u32 {
        self.code.map_or(self.outer, |code| code.depth)
    }

    /// Counts the brace `c` (`{` or `}`) at byte `at`.
    fn brace(&mut self, at: usize, c: char) {
        let depth = match self.code.as_mut() {
            Some(code) => &mut code.depth,
            None => &mut self.outer,
        };
        *depth = if c == '{' {
            depth.saturating_add(1)
        } else {
            depth.saturating_sub(1)
        };
        self.mark(at);
    }

    /// Counts the braces `held` in a quote of prose, each from where it is:
    /// no change was marked since it opened, so they come in order.
    fn release(&mut self, held: Option<Held>) {
        self.count(held.map(|held| held.braces).unwrap_or_default());
    }

    /// Counts `braces`, in order, each from where it is.
    fn count(&mut self, braces: Vec<(usize, char)>) {
        for (at, c) in braces {
            self.brace(at, c);
        }
    }

    /// Counts the `braces` of a quote of prose that closed at byte `at`
    /// ([`Held::closed`]), and closes there those left open: it opened where none stood
    /// open, and they stand open only in it ([`depths`]).
    fn close(&mut self, braces: Vec<(usize, char)>, at: usize) {
        self.count(braces);
        match self.code.as_mut() {
            Some(code) => code.depth = 0,
            None => self.outer = 0,
        }
        self.mark(at);
    }

    /// Marks how many stand open from byte `at` on, if it changed.
    fn mark(&mut self, at: usize) {
        let now = self.now();
        if self.depths.last().map_or(0, |&(_, d)| d) != now {
            self.depths.push((at, now));
        }
    }
}

/// Where the runs of backticks of `text` start that a run as long follows
/// in their block, in order: those that open a code span of markdown, as
/// CommonMark has it ([`depths`]). A run is read whole. The blocks are those
/// of text, where a span may be (a paragraph, a heading, a row of a table),
/// read line by line as CommonMark lays them out ([`Blocks`]); a line of
/// code, in a fence or indented, is in none, and its backticks open nothing.
///
/// The review of 8b1eecf: a backtick none closed in a heading of `#` and the
/// one of a contraction in a mapping on the next line were read as a span,
/// which took the braces of the mapping from the names after it, and a
/// password of letters went as prose. In one pass and one back over the
/// runs, keeping for each length the block of the last run seen, so no block
/// costs what those before it held.
fn closed_runs(text: &str) -> Vec<usize> {
    // Each run: where it starts, how long it is, and its block.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    let mut blocks = Blocks::default();
    for (start, line) in lines(text) {
        let Some(block) = blocks.line(line) else {
            continue;
        };
        let mut chars = line.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '`' {
                let mut run = 1;
                while chars.next_if(|&(_, n)| n == '`').is_some() {
                    run += 1;
                }
                runs.push((start + i, run, block));
            }
        }
    }
    let mut later: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for &(at, run, block) in runs.iter().rev() {
        if later.insert(run, block) == Some(block) {
            out.push(at);
        }
    }
    out.reverse();
    out
}

/// The lines of `text`, each with the byte where it starts, without its
/// line break (`\n`, `\r\n` or `\r`).
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = Some(0);
    std::iter::from_fn(move || {
        let start = at?;
        let rest = &text[start..];
        let Some(end) = rest.find(['\n', '\r']) else {
            at = None;
            return Some((start, rest));
        };
        let line_break = if rest[end..].starts_with("\r\n") {
            2
        } else {
            1
        };
        at = Some(start + end + line_break);
        Some((start, &rest[..end]))
    })
}

/// The blocks of markdown open where a text is read, line by line
/// ([`Blocks::line`]), as CommonMark lays them out, after its reference
/// implementation, cmark (#691). A line goes on with the containers open,
/// in order: a quote, with its `>` after up to three columns; a list item,
/// indented as deep as its text, or blank once it holds something. Past
/// them it may open others, then start a block in the last; a paragraph
/// goes on with a line of text in its containers, or with a lazy one, which
/// goes on with fewer of them and leaves the rest open (`> a` then `b`).
/// Columns count a tab up to the next multiple of 4. Not the reader the
/// readers of a markdown file's structure share ([`crate::markdown::Fences`],
/// #565), which by design tracks no paragraph and takes no quote for a
/// container: what ends a code span is the end of its paragraph.
/// - Indented 4 columns or more past its containers, a line starts no block
///   (the review of a1dd8d1: a fence of backticks so indented was read as
///   one, and the false fence took the span around the `}` of a mapping,
///   whose password of letters went as prose): in a paragraph, open or
///   lazy, it goes on with it; else it is code, as the lines after it that
///   are blank or as indented.
/// - A fence of code (three backticks or more with no backtick after them on
///   the line, or three tildes or more, after up to three columns) holds the
///   lines after it up to the one that closes it in the same containers (of
///   its character, as long or longer, after up to three columns, with only
///   spaces and tabs after it; the review of a1dd8d1: `> ~~~` in a fence
///   opened out of any quote closed it, and two passwords after it made a
///   span), to the end of those containers or of the text. Its lines are
///   code, and its own too.
/// - A quote, a heading of `#`, a fence, a thematic break and a row of a
///   table (`|` first) interrupt a paragraph; so does a list item, but in the
///   containers of the paragraph (the line goes on with all of them) only
///   as a bullet or the number 1, with text after its marker (the review of
///   a131fd3: `2.` in a paragraph ended a span that went on in it). A lazy
///   line is read in the containers it goes on with, where no paragraph is
///   open, so any item starts a block there: CommonMark's example of a
///   delimiter that changes (`1. foo`, `2. bar`, `3) baz`) starts a list at
///   `3)`, where the paragraph `bar` would take the line as lazy, and cmark
///   reads a quote alike (`> > a` then `> 2. b`: a list in the outer quote;
///   the review of a1dd8d1 read it by the letter of the rule, a lazy line).
/// - The line under a paragraph in its containers that is only `=`, or only
///   `-`, makes it a heading of setext and ends it.
///
/// Simpler than cmark: a block of HTML is read as a paragraph, and a row of
/// a table as a block alone, with no row of `-` asked under the first.
#[derive(Default)]
struct Blocks {
    /// The containers open, the outermost first.
    open: Vec<Container>,
    /// From which of them on all are list items that hold something: a line
    /// blank with no column left past the containers before goes on with
    /// them all at once, as with each, and changes none ([`Blocks::line`]).
    /// Any index from which that holds will do: the lower, the fewer are
    /// visited one by one.
    filled_from: usize,
    /// The block of lines open in the last of them.
    leaf: Leaf,
    /// The number of the last block of text started.
    block: usize,
}

/// A container of markdown ([`Blocks`]).
#[derive(Clone, Copy)]
enum Container {
    /// A quote: its lines start with `>`.
    Quote,
    /// A list item: how many columns its lines take before its text, and
    /// whether it holds anything yet (one opened empty ends at a blank line).
    Item { width: usize, filled: bool },
}

/// The block of lines open in the last container ([`Blocks`]).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Leaf {
    #[default]
    None,
    Paragraph,
    /// A fence of code: its character and how many.
    Fence {
        ch: u8,
        len: usize,
    },
    /// Code indented 4 columns.
    Indented,
}

/// A block a line starts past the containers it opens, but a paragraph
/// ([`Blocks::line`]).
#[derive(Clone, Copy)]
enum Start {
    /// A block of text of one line: a heading of `#`, a row of a table.
    Alone,
    /// A thematic break, or the line under a heading of setext: the end of
    /// the paragraph, with no text.
    End,
    Fence {
        ch: u8,
        len: usize,
    },
    Indented,
}

impl Blocks {
    /// Reads the next line of the text (cmark's `S_process_line`): the
    /// number of the block of text it is in, if it is in one (a paragraph,
    /// a heading of `#`, a row of a table); `None` for a blank line, a line
    /// of code (in a fence, its own included, or indented), a thematic break
    /// and the line under a heading of setext.
    fn line(&mut self, line: &str) -> Option<usize> {
        let mut at = Cursor::new(line.as_bytes());
        // Of `*`, `-` and `_`, the last byte of the line that is no space,
        // no tab and not that character: a thematic break of it starts past
        // it. Looked for once (the review of 27c7322: at each bullet of a
        // line of many, `- - … x`, the rest of the line was read to its end).
        let blockers = b"*-_".map(|c| {
            let last = at
                .line
                .iter()
                .rposition(|&b| !matches!(b, b' ' | b'\t') && b != c);
            (c, last)
        });
        let count = self.open.len();
        let mut matched = 0;
        // Of the containers, the first where the line is blank with no
        // column left: from it on, one goes on with the line only as an item
        // that holds something, and takes nothing of it. Before it, each that
        // goes on takes a column of the line at least.
        let mut bare = None;
        for container in &mut self.open {
            let (first, indent) = at.nonspace();
            let blank = first == at.line.len();
            if blank && indent == 0 {
                if matched >= self.filled_from {
                    // Not visited one by one (the review of 2fdbee7: many
                    // items one in the other and as many blank lines after
                    // them cost the square of their number).
                    matched = count;
                    break;
                }
                bare.get_or_insert(matched);
            }
            match container {
                Container::Quote if indent <= 3 && at.line.get(first) == Some(&b'>') => {
                    at.quote(indent);
                }
                Container::Item { width, filled } if indent >= *width => {
                    at.advance(*width);
                    *filled |= !blank;
                }
                Container::Item { filled: true, .. } if blank => at.advance(indent),
                _ => break,
            }
            matched += 1;
        }
        // Those that went on past `bare` hold something; those that did not
        // close with the line, a blank one, which no paragraph takes as lazy.
        if let Some(bare) = bare {
            self.filled_from = self.filled_from.min(bare);
        }
        let all = matched == count;
        let (first, indent) = at.nonspace();
        let blank = first == at.line.len();
        if all {
            match self.leaf {
                Leaf::Fence { ch, len } => {
                    let rest = &at.line[first..];
                    let run = lead(rest, ch);
                    if indent <= 3 && run >= len && spaces_only(&rest[run..]) {
                        self.leaf = Leaf::None;
                    }
                    return None;
                }
                Leaf::Indented if indent >= 4 || blank => return None,
                _ => {}
            }
        }
        // The paragraph goes on in its containers, unless a block starts.
        let paragraph = all && self.leaf == Leaf::Paragraph && !blank;
        let mut opened: Vec<Container> = Vec::new();
        let start = loop {
            let (first, indent) = at.nonspace();
            let rest = &at.line[first..];
            if indent >= 4 {
                // Code, but where a paragraph may take it as a lazy line.
                let lazy = opened.is_empty() && self.leaf == Leaf::Paragraph;
                break (!lazy && !rest.is_empty()).then_some(Start::Indented);
            }
            let Some(&c) = rest.first() else {
                break None;
            };
            if c == b'>' {
                at.quote(indent);
                opened.push(Container::Quote);
                continue;
            }
            // In the paragraph's containers, under it.
            let under = paragraph && opened.is_empty();
            let hashes = lead(rest, b'#');
            if (1..=6).contains(&hashes) && apart(&rest[hashes..]) {
                break Some(Start::Alone);
            }
            if matches!(c, b'`' | b'~') {
                let len = lead(rest, c);
                if len >= 3 && (c == b'~' || !rest[len..].contains(&b'`')) {
                    break Some(Start::Fence { ch: c, len });
                }
            }
            let underline = matches!(c, b'=' | b'-') && spaces_only(&rest[lead(rest, c)..]);
            let thematic = blockers
                .iter()
                .find(|&&(t, _)| t == c)
                .is_some_and(|&(_, last)| last.is_none_or(|last| last < first))
                && rest.iter().filter(|&&b| b == c).count() >= 3;
            if (under && underline) || thematic {
                break Some(Start::End);
            }
            if c == b'|' {
                break Some(Start::Alone);
            }
            let Some((width, one)) = marker(rest) else {
                break None;
            };
            let text = !spaces_only(&rest[width..]);
            if under && !(one && text) {
                break None;
            }
            // The text of the item starts past one to four spaces after
            // its marker; more, or none before the end of the line, and it
            // starts one past the marker.
            at.advance(indent + width);
            let mut past = at;
            let mut spaces = 0;
            while spaces <= 5 && matches!(past.line.get(past.off), Some(b' ' | b'\t')) {
                past.advance(1);
                spaces += 1;
            }
            let pad = if (1..5).contains(&spaces) && text {
                at = past;
                spaces
            } else {
                at.advance(1);
                1
            };
            opened.push(Container::Item {
                width: indent + width + pad,
                filled: text,
            });
        };
        if opened.is_empty()
            && start.is_none()
            && !blank
            && self.leaf == Leaf::Paragraph
            && !paragraph
        {
            // A lazy line: the paragraph goes on, and the containers it
            // does not go on with stay open.
            return Some(self.block);
        }
        let goes_on = paragraph && opened.is_empty() && start.is_none();
        self.open.truncate(matched);
        self.filled_from = self.filled_from.min(matched);
        let held = |c: &Container| matches!(c, Container::Item { filled: true, .. });
        if let Some(last) = opened.iter().rposition(|c| !held(c)) {
            self.filled_from = matched + last + 1;
        }
        self.open.extend(opened);
        let empty = at.nonspace().0 == at.line.len();
        let (leaf, text) = match start {
            Some(Start::Alone) => (Leaf::None, true),
            Some(Start::End) => (Leaf::None, false),
            Some(Start::Fence { ch, len }) => (Leaf::Fence { ch, len }, false),
            Some(Start::Indented) => (Leaf::Indented, false),
            None if empty => (Leaf::None, false),
            None => (Leaf::Paragraph, true),
        };
        self.leaf = leaf;
        if text && !goes_on {
            self.block += 1;
        }
        text.then_some(self.block)
    }
}

/// Where a line of markdown is read ([`Blocks::line`]): the byte, and the
/// column there, which a tab moves to the next multiple of 4; a tab may be
/// taken in part (the space after a `>`), so the column may be inside it.
/// `ahead`: the first byte from a byte before on that is not a space or a
/// tab, and its column, once looked for ([`Cursor::nonspace`]).
#[derive(Clone, Copy)]
struct Cursor<'a> {
    line: &'a [u8],
    off: usize,
    col: usize,
    ahead: Option<(usize, usize)>,
}

impl<'a> Cursor<'a> {
    /// At the start of `line`.
    fn new(line: &'a [u8]) -> Self {
        Cursor {
            line,
            off: 0,
            col: 0,
            ahead: None,
        }
    }

    /// The first byte from here on that is not a space or a tab, and how
    /// many columns come before it. Looked for again only past the one found
    /// before: the columns of a byte are the same from wherever in the
    /// spaces before it the cursor stands, a tab ending at the next multiple
    /// of 4 (the review of 27c7322: each container of a line looked for it
    /// over the spaces left, and a line of many items one in the other, then
    /// one of as many spaces, cost the square of their number).
    fn nonspace(&mut self) -> (usize, usize) {
        let (at, col) = match self.ahead {
            Some((at, col)) if at >= self.off => (at, col),
            _ => {
                let mut at = self.off;
                let mut col = self.col;
                while let Some(&b) = self.line.get(at) {
                    match b {
                        b' ' => col += 1,
                        b'\t' => col += 4 - col % 4,
                        _ => break,
                    }
                    at += 1;
                }
                self.ahead = Some((at, col));
                (at, col)
            }
        };
        (at, col - self.col)
    }

    /// Moves on `n` columns, over spaces, tabs and the ASCII of a marker:
    /// a tab wider than what is left of them is taken in part.
    fn advance(&mut self, mut n: usize) {
        while n > 0 {
            let Some(&b) = self.line.get(self.off) else {
                break;
            };
            let width = if b == b'\t' { 4 - self.col % 4 } else { 1 };
            let step = width.min(n);
            self.col += step;
            n -= step;
            if step == width {
                self.off += 1;
            }
        }
    }

    /// Past the `>` of a quote after `indent` columns, and the space or tab
    /// after it, if any (one column of it).
    fn quote(&mut self, indent: usize) {
        self.advance(indent + 1);
        if matches!(self.line.get(self.off), Some(b' ' | b'\t')) {
            self.advance(1);
        }
    }
}

/// How many bytes `c` starts `s` with.
fn lead(s: &[u8], c: u8) -> usize {
    s.iter().take_while(|&&b| b == c).count()
}

/// Whether `s` is empty or starts with a space or a tab.
fn apart(s: &[u8]) -> bool {
    s.first().is_none_or(|b| matches!(b, b' ' | b'\t'))
}

/// Whether `s` holds only spaces and tabs.
fn spaces_only(s: &[u8]) -> bool {
    s.iter().all(|b| matches!(b, b' ' | b'\t'))
}

/// The marker of a list item that starts `s`, if one does: how many bytes
/// it takes, and whether it is a bullet or the number 1. A bullet is `-`,
/// `+` or `*`; a number, one to nine digits and `.` or `)`; then a space, a
/// tab or the end of the line.
fn marker(s: &[u8]) -> Option<(usize, bool)> {
    let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
    let (width, one) = match *s.first()? {
        b'-' | b'+' | b'*' => (1, true),
        _ if (1..=9).contains(&digits) && matches!(s.get(digits), Some(b'.' | b')')) => {
            let number = s[..digits]
                .iter()
                .fold(0u32, |n, b| n * 10 + u32::from(b - b'0'));
            (digits + 1, number == 1)
        }
        _ => return None,
    };
    apart(&s[width..]).then_some((width, one))
}

/// The byte where the line of byte `at` of `text` starts.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1)
}

/// The spaces and tabs that start the line of byte `at` of `text`.
fn indent(text: &str, at: usize) -> usize {
    let line = &text[line_start(text, at)..];
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Whether the value in quotes that ends at byte `end` of `text` (its
/// closing quote, or where it stops without one) ends the entry of a name
/// at `key`: the line, as a YAML value does (after it, only spaces, tabs,
/// `,` and `}`, then the end of the line or a comment after a space, `// …`
/// or `# …`); in braces, a `,` or a `}` too, before another entry (the
/// review of 2a26637: both went to Jev as they were).
///
/// A `#` after a space starts a comment whatever follows it, as YAML reads
/// it (the review of e8c3a09: `password: "riverstone" #1 main` went as it
/// was). So prose that starts its line with a name and a word in quotes
/// followed by a reference (`token: "expired" #123 after the refresh`)
/// reads as YAML: refused, it is written again; the other way, a password
/// would go to Jev.
fn ends_entry(text: &str, end: usize, quote: char, key: Key) -> bool {
    let rest = &text[end..];
    let rest = rest.strip_prefix(quote).unwrap_or(rest);
    if key == Key::Flow && rest.trim_start_matches([' ', '\t']).starts_with([',', '}']) {
        return true;
    }
    let tail = rest.trim_start_matches([' ', '\t', ',', '}']);
    let spaced = rest[..rest.len() - tail.len()].ends_with([' ', '\t']);
    let comment = tail.starts_with("//") || tail.starts_with('#');
    tail.is_empty() || tail.starts_with(['\n', '\r']) || (spaced && comment)
}

/// Whether `name` is written as the first word of a sentence: a capital,
/// then lower case letters (`Password`, `Senha`; not `password`,
/// `PASSWORD` or `Db_password`).
fn capitalized(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(char::is_uppercase)
        && !chars.as_str().is_empty()
        && chars.all(char::is_lowercase)
}

/// Whether `v` reads as a label of a form or a screen: words of letters,
/// the first one capitalized, maybe ended by `.`, `?`, `!`, `…` or `:`
/// (`Required`, `Forgot your password?`, `Mostrar senha`).
fn form_label(v: &str) -> bool {
    let words = v.trim_end_matches(['.', '?', '!', '…', ':']);
    words.chars().next().is_some_and(char::is_uppercase)
        && words
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '\'' | '-'))
}

/// Whether the value in quotes `v`, from byte `body` to byte `end` of
/// `text`, after a name out of quotes, is a literal by its line (#691): its
/// name stands as a key ([`Key::Block`], [`Key::Flow`], with what is open
/// around it in `braces`) and it ends the entry ([`ends_entry`]); on the
/// line after its name, it is indented deeper, as YAML has it (a line after
/// a label, as prose lays it out, is not; nor one past a blank line, which
/// [`extent`] does not cross after such a name). Not a label of a form
/// after a name as a sentence starts (`Password: "Required"`, the review of
/// 2a26637: a line of prose was refused for it).
fn literal_by_line(
    text: &str,
    after: Value<'_>,
    body: usize,
    end: usize,
    quote: char,
    v: &str,
    braces: &Braces<'_>,
) -> bool {
    let key = after.name.map_or(Key::Prose, |at| key_at(text, at, braces));
    let next_line = text[after.at..body].contains(['\n', '\r']);
    if key == Key::Prose
        || (next_line && indent(text, body) <= indent(text, after.at))
        || !ends_entry(text, end, quote, key)
    {
        return false;
    }
    !(key == Key::Block && after.capitalized && form_label(v))
}

/// The byte range of the value that starts at `after`, if it is a real
/// secret.
fn value_span(text: &str, after: Value<'_>, braces: &Braces<'_>) -> Option<(usize, usize)> {
    // A blank line ends a label's value in prose, not one of code: after a
    // name in quotes (JSON takes any space between `:` and the value) or a
    // `=` (an argument of Python across lines).
    let paragraphs = after.quoted_name || after.sep == b'=';
    let (start, end, quote, ran_on) = extent(text, after, paragraphs, braces)?;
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
            form_value(v).filter(|f| is_real(text, after, (start, end), None, false, f, braces));
        if let Some(first) = first {
            return Some((start, start + first.len()));
        }
    }
    is_real(text, after, (start, end), quote, ran_on, v, braces)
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
    after: Value<'_>,
    (start, end): (usize, usize),
    quote: Option<char>,
    ran_on: bool,
    v: &str,
    braces: &Braces<'_>,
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
        || test_result(after.key, after.quoted_name, after.sep, quoted, v)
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
            (after.quoted_name || literal_by_line(text, after, start, end, q, v, braces))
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

/// Where the value that starts `after` its separator lies in `text`, as a
/// byte range, and the quote it is in, if any (#360). Past spaces, a string
/// in quotes runs to its closing quote (one escaped with `\` does not close
/// it) or the end of the line, so a password with spaces is whole; it may
/// start on the next line, as JSON laid out with the value apart
/// (`"password":\n  "…"`, the review of 396484c), but not past a blank line,
/// in the next paragraph (the review of 2a26637), unless `paragraphs` (code,
/// where a blank line ends nothing: the review of e8c3a09). Else the value
/// runs to the next space or quote, across the parentheses, commas and
/// other delimiters that end a word in [`tokens`] (`abc(def`), but not into
/// the next word that assigns to a secret name ([`Value`]'s `assigning`): it
/// ends before it, and before the backticks right before it
/// (`password=hunter22,token=…` holds two values). The review of a1dd8d1:
/// in a fence, where backticks open no span, a line of many `senha:` with a
/// password of letters, each after a backtick, read the rest of the line at
/// each, which cost the square of its length, as commas and parentheses
/// did between such words (#695). In a pair further on in a word (`amp`),
/// it ends at the next `&` too, and one after a prefix ends before the next
/// such pair of its word (`until`, #690), as before the next word that
/// assigns. A mask an older nomd left at its start does
/// not end it at its spaces, nor at such a word. `None` when no value of
/// its own follows: a delimiter, a new line not followed by a string, the
/// end of the text.
///
/// In quotes or not, a backtick ends the value in the run that closes the
/// code span of markdown the value is in, read in `braces`
/// ([`Braces::code_closes`], asked only when one is met): the end of the
/// code, as in `` `password="…"` `` left open. Out of quotes and of a span,
/// also in a run that opens one ([`Braces::code_opens`]): code starts
/// there, as CommonMark reads it, and a value of prose ends (the review of
/// a131fd3: read on past it, each value out of a span between runs that
/// pair read to the end of its word, and a word of many assignments with a
/// backtick between each cost the square of its length). Any other run is
/// the value's own (the review of 8b1eecf: the first one ended it, and of a
/// password of JSON with one in it only what came before it was masked, the
/// rest shown). Assumed: a password written out of quotes and of code with
/// two backticks in it (`password=ab`cd`ef`) is read as CommonMark reads
/// it, its start, then code.
///
/// Last, whether the value out of quotes runs into the next word that
/// assigns to a secret name: nothing ended it before that word, nor do the
/// backticks right before it, if any (`password = hunter,token=…`,
/// `token = hunter``password=…`). Such a value is judged as a literal
/// ([`value_span`]).
fn extent(
    text: &str,
    after: Value<'_>,
    paragraphs: bool,
    braces: &Braces<'_>,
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
    let closes = |from: usize, i: usize| *close.get_or_init(|| braces.code_closes(from)) == Some(i);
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
            || (c == '`' && (closes(start, at) || braces.code_opens(at)))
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

fn tail_ok(rest: &str, min: usize) -> bool {
    rest.len() >= min
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The kind of an `sk-ant-` key.
const ANTHROPIC: &str = "an Anthropic API key";

/// The kind of any other `sk-` key.
const SK: &str = "an API key (sk-)";

/// The kind of a Helicone key that is not an `sk-` one (`pk-helicone-`).
const HELICONE: &str = "a Helicone key";

/// Names written right after `sk-` that are no key (#483): scikit-learn's
/// (`sk-learn`, which starts the slug of many an article) and those of the
/// SK group's companies that start news slugs (`sk-hynix`, `sk-telecom`,
/// `sk-innovation`). Each has 5 letters or more: with `-` or `_` after it,
/// in any case, it starts fewer than 2 in a billion random bodies.
const SK_NAMES: &[&str] = &["learn", "hynix", "telecom", "innovation"];

/// What Helicone puts between `sk-` or `pk-` and the four groups of its
/// keys, if anything: its name, a region and a kind.
const HELICONE_PARTS: &[&str] = &["helicone", "eu", "cp", "rl"];

/// The kind of key `sk-` and `tail` make, if they make one: the rule
/// before #483, `sk-ant-` and 20 characters or more of base64url, `sk-` and
/// 20 or more with a digit, but for a name that is no key ([`named`]): the
/// slug of an article on scikit-learn (`sk-learn-tutorial-2024-intro`),
/// alone or in a URL (#280), is none. Nor is one in any other shape of
/// key after a bare `sk-`: a slug of four words of 7 letters or digits is
/// in the shape of Helicone's older keys
/// (`sk-telecom-network-upgrade-2024_q3`, the review of 0e99d2e). What it
/// lets go is a key whose body starts with a name and `-` or `_`: fewer than
/// 2 in a billion bodies of 20 random characters of base64url, and about 1
/// in a billion of Helicone's older keys (a first group that is `telecom`,
/// or `learn` or `hynix`, `_` and one character), if their groups are of
/// letters, digits and `_` in any case.
///
/// Any other slug after `sk-` is taken for a key (#483). Words joined by
/// hyphens cannot be told by their shape from a random body of lower-case
/// letters and digits, which LiteLLM's keys (`sk-` and 22 characters of
/// base64url) may be: every rule by shape that was tried let go some keys
/// the rule before #483 takes, and an operator may choose words for a key
/// after a provider's mark (`sk-ant-usr-`, `sk-proj-`). Langfuse lets its
/// operator set its keys, `sk-lf-` and any value, so after `lf-` 8
/// characters are enough, with a digit or not read as words
/// ([`word_runs`]: `NqVpZmtKaXwr` is a key, `prefixed` or `xxxxxxxx` is
/// not); Helicone's keys are known by their shape too ([`helicone`]), even
/// with no digit.
fn sk_key(tail: &str) -> Option<&'static str> {
    if let Some(rest) = tail.strip_prefix("ant-") {
        return tail_ok(rest, 20).then_some(ANTHROPIC);
    }
    if named(tail) {
        return None;
    }
    let digit = tail.contains(|c: char| c.is_ascii_digit());
    let langfuse = tail
        .strip_prefix("lf-")
        .is_some_and(|r| tail_ok(r, 8) && (digit || word_runs(r).is_none()));
    let taken = tail_ok(tail, 20) && digit;
    (taken || langfuse || helicone(tail)).then_some(SK)
}

/// Whether `tail`, what follows `sk-`, starts with one of [`SK_NAMES`], in
/// any case (`sk-Learn-Python3-Tutorial`), then `-`, `_` or nothing.
fn named(tail: &str) -> bool {
    SK_NAMES.iter().any(|n| {
        tail.get(..n.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(n))
            && matches!(tail.as_bytes().get(n.len()), None | Some(b'-' | b'_'))
    })
}

/// Whether `tail`, what follows `sk-` or `pk-`, is a Helicone key in the
/// shape its own code reads them (`worker/src/lib/util/apiKeyRegex.ts`):
/// four groups of 7 letters, digits or `_`, after its name, a region or a
/// kind ([`HELICONE_PARTS`]), or nothing (its older keys, `sk-` and the
/// groups). The groups may all be words and have no digit. Not the
/// placeholders of its documentation and examples, each group a letter
/// repeated (`xxxxxxx-…`, `rrrrrrr-xxxxxxx-…`).
fn helicone(tail: &str) -> bool {
    let parts: Vec<&str> = tail.split('-').collect();
    let Some(at) = parts.len().checked_sub(4) else {
        return false;
    };
    let (head, groups) = parts.split_at(at);
    head.iter().all(|p| HELICONE_PARTS.contains(p))
        && groups
            .iter()
            .all(|g| g.len() == 7 && g.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        && groups
            .iter()
            .any(|g| g.bytes().any(|b| b != g.as_bytes()[0]))
}

/// How many runs `rest` has between `-` and `_`, if every one is a [`word`]:
/// if it reads as words, as the placeholder of a Langfuse key does
/// (`sk-lf-prefixed`, `sk-lf-YOUR_SECRET_KEY`). An id of hex digits is no
/// word, nor is a run of a random body, most of the time.
fn word_runs(rest: &str) -> Option<usize> {
    rest.split(['-', '_'])
        .filter(|r| !r.is_empty())
        .try_fold(0, |n, r| word(r).then_some(n + 1))
}

/// Whether `run` reads as a word: a number, or words of letters and
/// then the digits of a number, if any (`python3`, `Part2`, `API2`). The
/// letters are one word in capitals (`API`), or words in camel case: lower
/// case first, if any (`learn`), then each a capital and three or more
/// lower-case letters (`Learn`, `learnPython`), with digits only before a
/// capital (`Python3Developers`), and never five consonants in a row
/// ([`consonants`]). A random body mixes them in ways a word does not
/// (`x9fq`, `aB`, `Ab7c`, `kvjnrytbzcw`), and so do some words, which after
/// `sk-lf-` make a key (`k8s`, `3rd`, `XGBoost`, `To`, `lengths`, `https`).
fn word(run: &str) -> bool {
    let b = run.as_bytes();
    if consonants(b) {
        return false;
    }
    let n = b.len() - b.iter().rev().take_while(|c| c.is_ascii_digit()).count();
    let w = &b[..n];
    if w.is_empty() || (w.len() >= 2 && w.iter().all(u8::is_ascii_uppercase)) {
        return !b.is_empty();
    }
    let mut i = 0;
    while i < w.len() {
        // Digits inside go on to a capital, or to lower case that is no
        // word's (`w` ends in a letter).
        i += w[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        let capital = w[i].is_ascii_uppercase();
        let start = i + usize::from(capital);
        let lower = w[start..]
            .iter()
            .take_while(|c| c.is_ascii_lowercase())
            .count();
        let ok = if capital {
            lower >= 3
        } else {
            i == 0 && lower > 0
        };
        if !ok {
            return false;
        }
        i = start + lower;
    }
    true
}

/// Whether `run` has five consonants in a row, of either case, but for one
/// letter repeated (`xxxxxxxx`, `XXXX`: placeholders). `y` counts as a
/// vowel (`rhythm`, `mysql`). Words seldom have them (`lengths`, `https`,
/// `rustfmt`); a random run of letters often does (`kvjnrytbzcw`): random
/// runs of lower-case letters all read as words without this, and with it
/// 61% of those of 7 letters, 48% of 9 and 37% of 11 (#483).
fn consonants(run: &[u8]) -> bool {
    run.windows(5).any(|s| {
        s.iter()
            .all(|c| c.is_ascii_alphabetic() && !b"aeiouyAEIOUY".contains(c))
            && s.iter().any(|c| !c.eq_ignore_ascii_case(&s[0]))
    })
}

/// The kind of a token in a known secret format.
fn known(t: &str) -> Option<&'static str> {
    let after = |p: &str| t.strip_prefix(p);
    if let Some(r) = after("sk-") {
        return sk_key(r);
    }
    if let Some(r) = after("pk-") {
        // A `pk-` key is mostly a public one, but Helicone's is its key to
        // write, which may go in the path of its gateway's URL.
        return (r.starts_with("helicone-") && helicone(r)).then_some(HELICONE);
    }
    for p in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"] {
        if let Some(r) = after(p) {
            return tail_ok(r, 30).then_some("a GitHub token");
        }
    }
    if let Some(r) = after("glpat-") {
        // The routable format (#423) has a dot: 27 characters or more, then
        // 2 of version and 7 of CRC in lowercase base36.
        let routable = r.split_once('.').is_some_and(|(body, tail)| {
            tail_ok(body, 27)
                && tail.len() == 9
                && tail
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        });
        return (tail_ok(r, 20) || routable).then_some("a GitLab token");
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
            kind: PRIVATE_KEY,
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
    use std::cell::Cell;
    use std::time::Duration;

    use super::*;

    thread_local! {
        /// How many bytes [`scan_with`] was given in this thread: what a test
        /// asks to tell how much was read, with no clock (#752).
        pub(super) static SCANNED: Cell<usize> = const { Cell::new(0) };
    }

    fn kind(text: &str) -> Option<&'static str> {
        scan(text).first().map(|s| s.kind)
    }

    /// The time the processor gave this thread so far: what it did, not what
    /// it waited for while others ran (#759). On Windows, where std has no
    /// such clock and this crate forbids `unsafe`, the time that went by.
    #[cfg(unix)]
    fn worked() -> Duration {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
        Duration::try_from(t).unwrap()
    }

    #[cfg(not(unix))]
    fn worked() -> Duration {
        static START: std::sync::LazyLock<std::time::Instant> =
            std::sync::LazyLock::new(std::time::Instant::now);
        START.elapsed()
    }

    /// What `run` gives, and how long this thread worked on it ([`worked`]).
    fn timed<T>(run: impl FnOnce() -> T) -> (T, Duration) {
        let start = worked();
        let out = run();
        (out, worked() - start)
    }

    /// How many times [`assert_keeps_pace`] measures before it fails (#759:
    /// after 6, what is linear was at 1.88 on a machine that built others).
    const ROUNDS: usize = 20;

    /// Fails when `long` takes over 1.75 times as long as `times` runs of
    /// `short`. Timed against each other, not against a clock (#699): the
    /// two sides do about the same work, so they last about as long and a
    /// busy machine slows both alike (one short run could fit in a quiet
    /// moment that a long one never gets), and by the work of the thread, not
    /// the time that went by ([`worked`]). The short runs go half before
    /// and half after the long one, and a round over the limit is measured
    /// again, the fastest of each side kept, up to [`ROUNDS`] times: what is
    /// slower only by chance gets there, what grows faster never does. Measured in a debug build with
    /// the CPU at 100%: up to 1.26 for what is linear; from 2.2 with the
    /// search of df63ddd put back in [`scan`] (a square on top of a linear
    /// part).
    fn assert_keeps_pace(
        what: &str,
        times: u32,
        short: impl Fn() -> Duration,
        long: impl Fn() -> Duration,
    ) {
        let (mut shorts, mut longest) = (Duration::MAX, Duration::MAX);
        for _ in 0..ROUNDS {
            let before: Duration = (0..times / 2).map(|_| short()).sum();
            let took = long();
            let after: Duration = (times / 2..times).map(|_| short()).sum();
            shorts = shorts.min(before + after);
            longest = longest.min(took);
            if longest.as_secs_f64() < 1.75 * shorts.as_secs_f64() {
                return;
            }
        }
        panic!("{what}: {longest:?}, against {shorts:?} for {times} short runs");
    }

    /// Fails when the time `run` gives for a size grows faster than the
    /// size: `n` at once against eight times an eighth of it, which take as
    /// long when the time is linear and an eighth as long when it is
    /// quadratic ([`assert_keeps_pace`]).
    fn assert_linear(what: &str, n: usize, run: impl Fn(usize) -> Duration) {
        assert_keeps_pace(what, 8, || run(n / 8), || run(n));
    }

    /// The rule of [`assert_linear`], with made-up times: slowed three times
    /// but in its last round, what is linear passes; what has a square that
    /// takes the long run to 2.2 times the short ones fails.
    #[test]
    fn a_slow_machine_is_told_from_a_square() {
        let runs = Cell::new(0);
        assert_linear("linear", 8_000, |n| {
            // Nine runs a round, the fifth of them the long one.
            let run = runs.replace(runs.get() + 1);
            let slow = run % 9 == 4 && run / 9 < ROUNDS - 1;
            Duration::from_micros(n as u64 * if slow { 3 } else { 1 })
        });
        assert_eq!(runs.get(), 9 * ROUNDS);
        let square = std::panic::catch_unwind(|| {
            assert_linear("a square", 8_000, |n| {
                let n = n as u64;
                Duration::from_nanos(1000 * n + n * n / 5)
            });
        });
        assert!(square.is_err());
    }

    const GH: &str = "ghp_1234567890abcdefghijABCDEFGHIJ123456";

    /// A GitLab token built at run time, so that the source holds nothing
    /// shaped like one: the classic format (`glpat-` and 20 characters) or
    /// the routable one (#423: 27 characters or more, a dot, 2 of version
    /// and 7 of CRC in lowercase base36).
    fn glpat(routable: bool) -> String {
        let fake = "Fake_0nly-";
        if routable {
            format!("glpat-{}.{}{}", fake.repeat(3), "01", "testcrc")
        } else {
            format!("glpat-{}", fake.repeat(2))
        }
    }

    #[test]
    fn known_formats() {
        let (classic, routable) = (glpat(false), glpat(true));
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
            (classic.as_str(), "GitLab"),
            (routable.as_str(), "GitLab"),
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

    /// Letters and digits, for the bodies of the fake keys below.
    const B62: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

    /// Hex digits, for the bodies of the fake keys below.
    const HEX: &str = "0123456789abcdef";

    /// `n` characters of `alphabet`, the same on every run: the random body
    /// of a fake key, made at run time so that the source holds nothing
    /// shaped like one.
    fn body(seed: u64, n: usize, alphabet: &str) -> String {
        let a = alphabet.as_bytes();
        let mut x = seed;
        (0..n)
            .map(|_| {
                // A 64-bit LCG (the constants of Knuth's MMIX), its high bits.
                x = x
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                char::from(a[(x >> 33) as usize % a.len()])
            })
            .collect()
    }

    /// [`body`] of base62 with a hyphen as every `every`-th character, from
    /// the `from`-th on: no run between them reaches `every` characters.
    fn hyphenated(seed: u64, n: usize, every: usize, from: usize) -> String {
        body(seed, n, B62)
            .chars()
            .enumerate()
            .map(|(i, c)| if i % every == from { '-' } else { c })
            .collect()
    }

    /// A UUID of [`body`]'s hex digits.
    fn uuid(seed: u64) -> String {
        let h = body(seed, 32, HEX);
        format!(
            "{}-{}-{}-{}-{}",
            &h[..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..]
        )
    }

    /// Base64 of `OpenAI`, in the middle of every OpenAI key.
    const OPENAI_MARK: &str = "T3BlbkFJ";

    /// Lower-case letters, for the groups of the fake Helicone keys.
    const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";

    /// `n` characters of words joined by hyphens, as a slug is made.
    fn words(n: usize) -> String {
        "Fake-Only-Body-".repeat(n / 15 + 1)[..n].to_string()
    }

    /// Four groups of 7 characters of `alphabet` joined by hyphens, as
    /// Helicone's keys end.
    fn groups(seed: u64, alphabet: &str) -> String {
        (0..4)
            .map(|i| body(seed + i, 7, alphabet))
            .collect::<Vec<_>>()
            .join("-")
    }

    /// Keys in the shape of the real ones (#483), with their kind: OpenAI's
    /// (`sk-proj-`, `sk-svcacct-`, `sk-admin-`, 58 or 74 characters of
    /// base64url on each side of the mark; the legacy ones, 20 of base62 on
    /// each side and no family), Anthropic's (`sk-ant-api03-`,
    /// `sk-ant-admin01-`, 93 of base64url and `AA`, and families with no
    /// version), OpenRouter's (`sk-or-v1-` and 64 hex digits), Langfuse's
    /// (`sk-lf-` and a UUID, or what its operator sets), Helicone's (four
    /// groups of 7 after `sk-`, `sk-helicone-` or `pk-helicone-`, and its
    /// proxy keys) and the `sk-` of other services (32 hex digits, 22
    /// characters, a UUID).
    fn sk_keys() -> Vec<(String, &'static str)> {
        let b64 = format!("{B62}-_");
        let sk = SK;
        let mark = |family: &str, half: usize, seed: u64, alphabet: &str| {
            format!(
                "sk-{family}{}{OPENAI_MARK}{}",
                body(seed, half, alphabet),
                body(seed + 1, half, alphabet)
            )
        };
        // Groups that are words: letters, then the digits of a number.
        let worded = (0..4)
            .map(|i| {
                format!(
                    "{}{}",
                    body(80 + i, 4, LOWER),
                    body(90 + i, 3, "0123456789")
                )
            })
            .collect::<Vec<_>>()
            .join("-");
        vec![
            (mark("proj-", 74, 1, &b64), sk),
            (mark("proj-", 58, 3, &b64), sk),
            (mark("svcacct-", 74, 5, &b64), sk),
            (mark("admin-", 58, 7, &b64), sk),
            (mark("", 20, 9, B62), sk),
            (format!("sk-ant-api03-{}AA", body(11, 93, &b64)), ANTHROPIC),
            (
                format!("sk-ant-admin01-{}AA", body(12, 93, &b64)),
                ANTHROPIC,
            ),
            // Hyphens of base64url in the body, one right before `AA`.
            (
                format!(
                    "sk-ant-api03-{}-{}_{}-AA",
                    body(13, 40, B62),
                    body(14, 30, B62),
                    body(15, 20, B62)
                ),
                ANTHROPIC,
            ),
            // Hyphens that leave no run of 16 (the 98847e2 rule needed
            // one), `AA` in a short run, and the mark in one.
            (
                format!("sk-ant-api03-{}-AA", hyphenated(22, 92, 13, 12)),
                ANTHROPIC,
            ),
            (
                format!("sk-ant-admin01-{}AA", hyphenated(23, 93, 11, 5)),
                ANTHROPIC,
            ),
            (
                format!(
                    "sk-proj-{}{OPENAI_MARK}-{}",
                    hyphenated(24, 74, 12, 6),
                    hyphenated(25, 73, 12, 11)
                ),
                sk,
            ),
            (
                format!(
                    "sk-proj-{}-{}{OPENAI_MARK}{}-{}",
                    body(16, 3, B62),
                    body(17, 70, B62),
                    body(18, 70, B62),
                    body(19, 3, B62)
                ),
                sk,
            ),
            (format!("sk-or-v1-{}", body(20, 64, HEX)), sk),
            (format!("sk-lf-{}", uuid(26)), sk),
            // Only letters in the groups: words, and no digit.
            (format!("sk-helicone-{}", groups(27, LOWER)), sk),
            (
                format!("sk-helicone-eu-{}", groups(31, "abc0123456789")),
                sk,
            ),
            // Its older keys, the groups after a bare `sk-`: words, with no
            // digit or with the digits of a number.
            (format!("sk-{}", groups(50, LOWER)), sk),
            (format!("sk-{worded}"), sk),
            // Any letter, digit or `_` in the groups, after a region and a
            // kind; a proxy key (base32 groups and a UUID); a key to write.
            (format!("sk-eu-cp-{}", groups(54, &format!("{B62}_"))), sk),
            (format!("sk-helicone-eu-rl-{worded}"), sk),
            (
                format!(
                    "sk-helicone-proxy-{}-{}",
                    groups(58, "abcdefghijklmnopqrstuvwxyz234567"),
                    uuid(62)
                ),
                sk,
            ),
            (format!("pk-helicone-{}", groups(63, LOWER)), HELICONE),
            (format!("pk-helicone-eu-{worded}"), HELICONE),
            // Anthropic's of a family with no version, and words in the
            // body: after `sk-ant-` the words are a key.
            (format!("sk-ant-usr-{}", words(39)), ANTHROPIC),
            (format!("sk-ant-svc-{}", words(24)), ANTHROPIC),
            // Langfuse's as its operator sets them: the example of its
            // documentation, short, and words with a number.
            (format!("sk-lf-{}", "1234567890"), sk),
            (format!("sk-lf-acme-prod-{}-{}", "secret", "2024"), sk),
            // And with no digit, if it does not read as words (the review of
            // 4b38862): letters of both cases, or lower case with five
            // consonants in a row.
            (format!("sk-lf-{}", "NqVpZmtKaXwr"), sk),
            (format!("sk-lf-{}", body(64, 16, &B62[..52])), sk),
            (format!("sk-lf-{}", "qwhfkzmtrb"), sk),
            (format!("sk-{}", body(21, 32, HEX)), sk),
            (format!("sk-{}", uuid(35)), sk),
            // 22 characters a hyphen cuts short (a proxy's, as LiteLLM's).
            (
                format!("sk-{}-{}", body(36, 10, B62), body(37, 11, B62)),
                sk,
            ),
            // The same in lower case, in runs that read as words, or would
            // with no limit of consonants (the reviews of 4b38862 and
            // 5c79a37): words after `sk-` are a key.
            (format!("sk-{}-{}", "muspqcwgh8", "kvjnrytbzcw"), sk),
            (
                format!("sk-{}8-{}", body(65, 9, LOWER), body(66, 11, LOWER)),
                sk,
            ),
            (format!("sk-{}-{}", "kavomebuxi8", "tolerifan"), sk),
            (format!("sk-{}-{}-{}", "qavomebu8", "toler", "ivanog"), sk),
            (
                format!(
                    "sk-{}-{}-{}2",
                    body(67, 8, LOWER),
                    body(68, 5, LOWER),
                    body(69, 6, LOWER)
                ),
                sk,
            ),
            // Anthropic's cut short.
            (
                format!("sk-ant-api03-{}", hyphenated(38, 40, 9, 8)),
                ANTHROPIC,
            ),
            // With no hyphen, no slug: digits only at the end of lower-case
            // letters, and `sk-ant-` of no known family, without a digit.
            (
                format!("sk-{}{}", body(46, 28, LOWER), body(47, 4, "0123456789")),
                sk,
            ),
            (format!("sk-ant-{}", body(48, 40, &B62[..52])), ANTHROPIC),
        ]
    }

    #[test]
    fn sk_keys_in_their_real_shapes() {
        // #483: the rule that leaves a name out still takes every format.
        for (key, kind) in sk_keys() {
            let k = format!("[secret: {kind}]");
            let cases = [
                (key.clone(), k.clone()),
                (
                    format!("a chave {key} vazou."),
                    format!("a chave {k} vazou."),
                ),
                (
                    format!("OPENAI_API_KEY={key}"),
                    format!("OPENAI_API_KEY={k}"),
                ),
                (
                    format!("export KEY=\"{key}\""),
                    format!("export KEY=\"{k}\""),
                ),
                (
                    format!("https://api.example.com/v1/x?key={key}&page=2"),
                    format!("https://api.example.com/v1/x?key={k}&page=2"),
                ),
                (
                    format!("https://example.com/keys/{key}/edit"),
                    format!("https://example.com/keys/{k}/edit"),
                ),
                (format!("**{key}**"), format!("**{k}**")),
            ];
            for (text, want) in cases {
                assert_eq!(mask(&text), want, "{text}");
                assert!(scan(&mask(&text)).is_empty(), "{text}");
                let err = refuse("the body", &text).unwrap_err().to_string();
                assert!(err.contains(kind), "{err}");
                assert!(!err.contains(&key[key.len().saturating_sub(20)..]), "{err}");
            }
        }
    }

    #[test]
    fn words_after_sk_are_a_key() {
        // #483: what reads as words after `sk-` is a key all the same, but
        // after a name that is none (`SK_NAMES`): after a provider's mark
        // (`sk-ant-`, a family) an operator may choose them, and a random
        // body of lower-case letters may read as words. So is a Helicone
        // key with no digit. Helicone's groups as words: four of 7
        // lower-case letters, none with five consonants in a row.
        let hel = ["fake", "only", "test", "demo"]
            .map(|w| format!("{w}key"))
            .join("-");
        // Capitals and `_` in the groups, still with no digit.
        let caps: Vec<String> = hel
            .split('-')
            .map(|g| g[..1].to_uppercase() + &g[1..])
            .collect();
        let caps = caps.join("-");
        let under = format!("ab_cdef-{}", &hel[8..]);
        let keys = [
            (format!("sk-ant-api03-{}ab-AA", words(90)), ANTHROPIC),
            (format!("sk-ant-admin01-{}ab-AA", words(90)), ANTHROPIC),
            // Families with no version, or none.
            (format!("sk-ant-usr-{}", words(20)), ANTHROPIC),
            (format!("sk-ant-svc-{}", words(20)), ANTHROPIC),
            (format!("sk-ant-{}", words(20)), ANTHROPIC),
            (
                "sk-ant-colony-optimization-2024-tutorial-part-1".to_string(),
                ANTHROPIC,
            ),
            (
                format!("sk-proj-{}{OPENAI_MARK}{}", words(74), words(74)),
                SK,
            ),
            (format!("sk-proj-{}-2024", words(19)), SK),
            (format!("sk-svcacct-{}-2024", words(19)), SK),
            (format!("sk-admin-{}-2024", words(19)), SK),
            (format!("sk-or-{}-2024", words(19)), SK),
            (format!("sk-lf-{}-2024", words(19)), SK),
            // Langfuse's from 8 characters after `lf-`.
            (format!("sk-lf-{}-{}", "secret", "1"), SK),
            (format!("sk-helicone-{}-2024", words(19)), SK),
            // Helicone's groups, after a bare `sk-`, its parts, or `pk-helicone-`.
            (format!("sk-{hel}"), SK),
            (format!("sk-helicone-{hel}"), SK),
            (format!("sk-helicone-rl-{hel}"), SK),
            (format!("sk-eu-cp-{hel}"), SK),
            (format!("sk-cp-{caps}"), SK),
            (format!("sk-helicone-{under}"), SK),
            (format!("pk-helicone-{hel}"), HELICONE),
            (format!("pk-helicone-eu-rl-{hel}"), HELICONE),
            // Words with a digit after a bare `sk-`.
            (format!("sk-{}-2024", words(19)), SK),
            (format!("sk-blog-tutorial-{}", "2024-intro"), SK),
        ];
        for (key, kind) in &keys {
            assert_eq!(known(key), Some(*kind), "{key}");
        }
        // Near them, not keys: short after `sk-ant-` or `lf-`, the prefix
        // in prose, words or a placeholder after `lf-` with no digit,
        // Langfuse's public key, `pk-` with no `helicone-`, a group of 6 or
        // a part that is not Helicone's (and no digit), the placeholders of
        // Helicone's documentation, and words with no digit after a bare
        // `sk-`.
        for t in [
            format!("sk-ant-{}", words(19)),
            format!("sk-lf-{}", "secret1"),
            format!("sk-lf-{}", "NqVpZmt"),
            "sk-lf-prefixed".to_string(),
            "sk-lf-acme-production-secret".to_string(),
            "sk-lf-YOUR_SECRET_KEY".to_string(),
            "sk-lf-xxxxxxxxxxxx".to_string(),
            "sk-lf-XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX".to_string(),
            format!("pk-lf-{}", uuid(45)),
            format!("pk-{hel}"),
            format!("sk-{}", &hel[1..]),
            format!("sk-helicone-{}", &hel[1..]),
            format!("sk-blog-{hel}"),
            "sk-helicone-xxxxxxx-xxxxxxx-xxxxxxx-xxxxxxx".to_string(),
            "sk-helicone-rrrrrrr-xxxxxxx-vvvvvvv-wwwwwww".to_string(),
            "pk-helicone-xxxxxxx-xxxxxxx-xxxxxxx-xxxxxxx".to_string(),
        ] {
            assert_eq!(known(&t), None, "{t}");
        }
    }

    #[test]
    fn a_name_after_sk_is_no_key() {
        // #483: `sk-` and 20 characters with a digit were taken for a key,
        // and the name of scikit-learn starts many a slug: alone or in a URL
        // (#280), none is one, whatever follows the name (the review of
        // 5c79a37), even in the shape of a Helicone key (that of 0e99d2e),
        // nor is the slug of a company of the SK group.
        let slug = "sk-learn-tutorial-2024-intro";
        let texts = [
            slug.to_string(),
            format!("veja {slug}."),
            format!("https://example.com/blog/{slug}"),
            format!("https://example.com/blog/{slug}/"),
            format!("[o artigo](https://example.com/blog/{slug}?utm_source=x#parte-2)"),
            format!("https://example.com/login?next=/{slug}&page=2"),
            format!("**{slug}**"),
            "https://example.com/sk-learn-0-24-2-release-highlights-for-2024".to_string(),
            // Capitals and digits in its words: still words.
            "https://example.com/wiki/sk-Learn-Python3-Tutorial-Part2-Intro".to_string(),
            "https://example.com/sk-learn-Python3Developers-guide-2024".to_string(),
            "https://example.com/sk-learn-RandomForestClassifier-API-v1-2".to_string(),
            "https://example.com/blog/sk-learn-rhythm-of-mysql-and-html5-in-2024".to_string(),
            "https://exemplo.com.br/sk-learn-aprendizado-de-maquina-em-2024".to_string(),
            // Whatever follows the name: two words, five consonants in a
            // row, digits between letters, a blog's id, a UUID.
            "https://example.com/sk-learn-introduction2024".to_string(),
            "https://example.com/sk-learn-strengths-and-weaknesses-2024".to_string(),
            "https://example.com/sk-learn-on-k8s-in-2024".to_string(),
            "https://medium.com/@autor/sk-learn-pipelines-explained-3f9a2c1b7e4d".to_string(),
            "https://example.com/sk-learn-6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b".to_string(),
            // The SK group's companies, in any case.
            "https://example.com/news/sk-hynix-q3-2024-earnings-record-high".to_string(),
            "https://example.com/news/sk-Hynix-Q3-2024-Earnings-Record".to_string(),
            "https://example.com/news/sk-telecom-5g-network-in-2024".to_string(),
            "https://example.com/news/sk-innovation-battery-plant-2025".to_string(),
            // In the shape of Helicone's older keys, four groups of 7 after
            // a bare `sk-` (the review of 0e99d2e): with a digit or not, and
            // the name and `_` in the first group.
            "sk-telecom-network-upgrade-2024_q3".to_string(),
            "https://example.com/news/sk-telecom-network-upgrade-2024_q3".to_string(),
            "https://example.com/news/sk-Telecom-Network-Upgrade-Release".to_string(),
            "https://example.com/sk-learn_1-release-summary-2024_q3".to_string(),
            // Words joined by `_`.
            "sk-learn_tutorial_2024_intro_to_machine_learning_part_3".to_string(),
            // The formats written about.
            "the prefixes sk-proj- and sk-ant-api03- come before the body".to_string(),
        ];
        let taken: Vec<(&str, Vec<Secret>)> = texts
            .iter()
            .map(|t| (t.as_str(), scan(t)))
            .filter(|(_, found)| !found.is_empty())
            .collect();
        assert!(taken.is_empty(), "{taken:#?}");
        for text in &texts {
            assert!(refuse("the body", text).is_ok(), "{text}");
            assert!(matches!(mask(text), Cow::Borrowed(_)), "{text}");
        }
        // Next to a key, the slug stays and the key goes.
        let (key, what) = &sk_keys()[0];
        assert_eq!(
            mask(&format!(
                "https://example.com/blog/{slug} e OPENAI_API_KEY={key}"
            )),
            format!("https://example.com/blog/{slug} e OPENAI_API_KEY=[secret: {what}]")
        );
        // Any other slug after `sk-` is taken for a key: by its shape it
        // cannot be told from a random body of lower-case letters and
        // digits, nor from words an operator chose after a provider's mark.
        // So is a name with no `-` or `_` after it, or not right after
        // `sk-`.
        for (text, want) in [
            (
                "https://example.com/sk-ant-colony-optimization-2024-tutorial-part-1",
                ANTHROPIC,
            ),
            ("https://example.com/sk-proj-management-tips-for-2024", SK),
            ("https://example.com/sk-planner-tutorial-2024-intro", SK),
            ("https://example.com/sk-learner-tutorial-2024-intro", SK),
            ("https://example.com/sk-learn2024-tutorial-intro", SK),
            ("https://example.com/sk-my-learn-tutorial-2024", SK),
            // Helicone's groups, with no digit: after its name, or after a
            // name with no `-` or `_` after it.
            (
                "https://example.com/sk-helicone-telecom-network-upgrade-release",
                SK,
            ),
            ("https://example.com/sk-learnxy-network-upgrade-release", SK),
        ] {
            assert_eq!(kind(text), Some(want), "{text}");
        }
        // The slugs in Helicone's shape above are its shape indeed: only
        // the name keeps them from being a key.
        for tail in [
            "telecom-network-upgrade-2024_q3",
            "Telecom-Network-Upgrade-Release",
            "learn_1-release-summary-2024_q3",
        ] {
            assert!(helicone(tail) && named(tail), "{tail}");
            assert_eq!(sk_key(tail), None, "{tail}");
        }
        assert!(named("learn"));
        assert!(named("LEARN_x"));
        assert!(!named("lear"));
        assert!(!named("learn.x"));
    }

    #[test]
    fn what_reads_as_words() {
        // #483: what reads as a word (a placeholder after `sk-lf-`), and
        // what a random body gives.
        for w in [
            "learn",
            "Learn",
            "2024",
            "python3",
            "Part2",
            "API",
            "API2",
            "q3",
            "learnPython",
            "Python3Developers",
            "RandomForestClassifier",
            "api03",
            "v1",
            // Four consonants in a row, `y` as a vowel, a letter repeated.
            "html5",
            "rhythm",
            "mysql",
            "Postgresql",
            "xxxxxxxx",
            "XXXXXXXX",
        ] {
            assert!(word(w), "{w}");
        }
        for w in [
            "k8s",
            "3rd",
            "XGBoost",
            "To",
            "aB",
            "Ab7c",
            "x9fq",
            "3f9a2c1b7e4d",
            "T3BlbkFJ",
            "learnAPI",
            "A",
            // Five consonants in a row (the review of 4b38862), and words
            // that have them.
            "muspqcwgh8",
            "kvjnrytbzcw",
            "HTTPS",
            "lengths",
            "xxxxyxxxxz",
        ] {
            assert!(!word(w), "{w}");
        }
        // How many runs read as words, if all do.
        assert_eq!(word_runs("learn-tutorial_2024--intro"), Some(4));
        assert_eq!(word_runs("--"), Some(0));
        assert_eq!(word_runs("learn-kvjnrytbzcw"), None);
    }

    #[test]
    fn gitlab_tokens_loose_in_a_sentence() {
        // #423: the dot of the routable format no longer hides it. Loose in
        // a sentence, with or without a full stop after it, the token is
        // found whole, as the classic one is.
        let gl = "[secret: a GitLab token]";
        for tok in [glpat(true), glpat(false)] {
            let cases = [
                (
                    format!("o token {tok} vazou"),
                    format!("o token {gl} vazou"),
                ),
                (
                    format!("o token vazou: {tok}"),
                    format!("o token vazou: {gl}"),
                ),
                (
                    format!("o token vazou: {tok}."),
                    format!("o token vazou: {gl}."),
                ),
                (
                    format!("Use {tok}. Depois troque."),
                    format!("Use {gl}. Depois troque."),
                ),
                (format!("(era {tok})."), format!("(era {gl}).")),
                (format!("o token **{tok}**."), format!("o token **{gl}**.")),
                // Assigned to a name, it keeps its kind.
                (
                    format!("GITLAB_TOKEN={tok}."),
                    format!("GITLAB_TOKEN={gl}."),
                ),
            ];
            for (text, want) in cases {
                assert_eq!(mask(&text), want, "{text}");
                assert!(scan(&mask(&text)).is_empty(), "{text}");
                let err = refuse("the body", &text).unwrap_err().to_string();
                assert!(err.contains("a GitLab token"), "{err}");
                assert!(!err.contains(&tok[6..]), "{err}");
            }
        }
        // The format written about is not a token.
        for text in [
            "o formato `glpat-….01…` tem um ponto",
            "o prefixo glpat-. e depois",
            r"a regra: glpat-[0-9a-zA-Z_-]{27,300}\.[0-9a-z]{2}[0-9a-z]{7}",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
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
            // Real CRLF breaks, at the margin (#364).
            (
                format!("key:\r\n{}\r\nend", pem("\r\n")),
                format!("key:\r\n{pk}\r\nend"),
            ),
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
            assert!(scan(&mask(&text)).is_empty(), "{text}");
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
    fn common_names_of_a_secret() {
        // #359: names without a `_` before the word that tells a secret.
        let a = "[secret: a password or token assigned to a name]";
        for name in [
            "PGPASSWORD",
            "dbpassword",
            "DB_PASS",
            "SMTP-PASS",
            "passphrase",
            "SSH_PASSPHRASE",
            "keyPassphrase",
            "dbPassword",
            "DBPassword",
            "dbPass",
            "accessToken",
            "refreshToken",
            "oauth2Token",
            "APIToken",
            "clientSecret",
            "ClientSecret",
            "secretKey",
            "apiKey",
            "awsSecretAccessKey",
            "spring.datasource.dbPassword",
            "minhaSenha",
        ] {
            for (before, after) in [
                (format!("{name}="), " psql -h db"),
                (format!("{name} = \""), "\""),
                (format!("{{\"{name}\":\""), "\"}"),
                (format!("{name}: "), ""),
                (format!("https://h/?a=b&{name}="), "&page=2"),
            ] {
                let text = format!("{before}hunter22{after}");
                assert_eq!(mask(&text), format!("{before}{a}{after}"));
                assert!(refuse("the body", &text).is_err(), "{text}");
            }
        }
        // Words that only end in the same letters, a name that goes on after
        // the secret's, and what a name is given in code and prose.
        for text in [
            "compass=north22a",
            "bypass=enabled1",
            "COMPASS: north22a",
            "desenha=quadro22",
            "tokenCount=1024",
            "maxTokens=1024",
            "accessTokenUrl=https://h/token",
            "passwordHint=hunter22",
            "passphrases=hunter22",
            "GOOGLE_APPLICATION_CREDENTIALS=/etc/app/key.json",
            r#"fetch(url, { credentials: "include" })"#,
            "all tests pass: 1024 of them",
            "accessToken: string",
            "clientSecret=clientSecret",
            "dbPassword=$DB_PASSWORD",
            "PGPASSWORD=<password>",
            "const accessToken = await getToken();",
            "accessToken={props.token}",
            "dbPass = config.dbPass",
            "mysql://root:passphrase@localhost/app",
            // Names of code that end in one of a secret.
            "lowPass=1200.5",
            "highPass: filter22x",
            "renderPass = \"shadow22\"",
            "vk.render_pass=shadow22",
            "nextToken=page22abc",
            r#"{"nextPageToken":"page22abc"}"#,
            "https://h/?pageToken=page22abc",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    #[test]
    fn the_result_of_a_test_is_not_a_password() {
        // The review of 32fd947 (#359): `pass` alone labels a result.
        for text in [
            "=== RUN   TestLogin2\n--- PASS: TestLogin2 (0.00s)\nPASS\nok  \tapp/auth\t0.012s",
            "    --- PASS: TestLogin2/with_token_22 (0.00s)",
            r"FAIL: test_1.sh\nPASS: test_login22.sh\n",
            "\u{1b}[32mPASS: test_login22.sh",
            "PASS: test_login22.sh",
            "PASS:test_login22.sh",
            "PASS : test_login22.sh",
            "Pass: test_login22",
            "pass: test_login22",
            "- PASS: tests/test_login22.py::test_ok",
            "run.log:12:PASS: test_login22.sh",
            r#"PASS: "adds 22 items""#,
            r#"Pass: "adds 22 items""#,
            "Done. PASS=1024 WARN=0 ERROR=0 SKIP=0 TOTAL=1024",
            "pass=1024,fail=3",
            "pass = 1024/1030",
            "pass=1024&fail=3",
            r#"{"pass": 1024, "fail": 3}"#,
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
            assert!(refuse("the body", text).is_ok(), "{text}");
        }
        // What gives a password to `pass`, or to a name that ends in it.
        let a = "[secret: a password or token assigned to a name]";
        for (before, value, after) in [
            ("pass=", "hunter22", " user=bob"),
            ("mysqldump --pass=", "hunter22", " app"),
            ("pass=", "22hunter", ""),
            ("pass = \"", "hunter22", "\""),
            ("PASS=\"", "20241122", "\""),
            ("https://h/?user=bob&pass=", "hunter22", "&page=2"),
            ("{\"pass\":\"", "hunter22", "\"}"),
            ("{\"PASS\": \"", "hunter22", "\"}"),
            ("auth: { user: 'bob', pass: '", "riverstone", "' }"),
            ("smtp:\n  pass: \"", "hunter22", "\""),
            ("DB_PASS: ", "hunter22", ""),
            ("DB_PASS=", "20241122", ""),
            ("dbPass: ", "hunter22", ""),
        ] {
            let text = format!("{before}{value}{after}");
            assert_eq!(mask(&text), format!("{before}{a}{after}"));
        }
        assert_eq!(
            mask_json(r#"{"pass":"riverstone"}"#),
            format!(r#"{{"pass":"{a}"}}"#)
        );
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
    fn values_are_whole() {
        // #360: the value no longer ends at the first space in quotes, nor
        // at the first parenthesis, comma or `|` out of quotes.
        let a = "[secret: a password or token assigned to a name]";
        let cases = [
            (
                r#"use password="correct horse battery" now"#,
                format!(r#"use password="{a}" now"#),
            ),
            // With `:` too, letters and digits counted in the whole value.
            (
                r#"{"password": "abc def 42", "user": "bob"}"#,
                format!(r#"{{"password": "{a}", "user": "bob"}}"#),
            ),
            (
                r#"{"password":"abc def 42"}"#,
                format!(r#"{{"password":"{a}"}}"#),
            ),
            ("senha: 'mesa azul 2024'", format!("senha: '{a}'")),
            // Digits after a dot are no tuple's field out of brackets.
            ("senha=nome.2024", format!("senha={a}")),
            // An escaped quote does not close the string; a closing one
            // further on the line is another string.
            (
                r#"token="ab\"cd ef" and "x y""#,
                format!(r#"token="{a}" and "x y""#),
            ),
            // No closing quote: up to the end of the line, or a backtick.
            (
                "password=\"open quote here\nnext line",
                format!("password=\"{a}\nnext line"),
            ),
            (
                "`password=\"two words` and more",
                format!("`password=\"{a}` and more"),
            ),
            // Out of quotes: up to the next space, brackets and commas in.
            ("password=abc(Def)123! ok", format!("password={a} ok")),
            ("password=a|b(c;d) ok", format!("password={a} ok")),
            ("PASSWORD=abc,def", format!("PASSWORD={a}")),
            ("token=Xy(z)w9", format!("token={a}")),
            // What closes the sentence or the code around it stays out.
            ("(senha=abc123), depois", format!("(senha={a}), depois")),
            ("f(password=hunter22)", format!("f(password={a})")),
            ("password=hunter22; echo", format!("password={a}; echo")),
            (
                "curl -d \"user=bob&password=hunter22\" x",
                format!("curl -d \"user=bob&password={a}\" x"),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(mask(text), want, "{text}");
            assert!(scan(&mask(text)).is_empty(), "{text}");
            assert!(refuse("the body", text).is_err(), "{text}");
        }
        for text in [
            // Still code: the call takes the whole value, or is cut by the
            // quote of its argument.
            r#"password=getpass("Senha: ")"#,
            "token: Option<u64>,",
            "pub secret_key: HashMap<String,u32>,",
            "let token = Token::new(&secret)?;",
            "token=fetch(url).await?",
            "password = &args[1];",
            "token=format!(\"{x}\")",
            "let pre_master_secret = &[0u8; 48];",
            "nodes[i].token = tokens[ix].0;",
            "pub type CREATE_TOKEN = ::core::option::Option<unsafe extern \"system\" fn()>;",
            // A separator in quotes of its own is grammar.
            r#"parameter = token "=" ( token / quoted-string )"#,
            // Text after the name that is not a separator, in any script.
            r#"o token "ção" e a senha "çã" ou senha:ção"#,
            // Still nothing of its own after the separator.
            "password=(none)",
            "password= , token=",
            "password=\nhunter22",
            r#"password="" and"#,
            r#"token="$GITHUB_TOKEN""#,
            r#"password: "<from the vault>""#,
            // Prose in quotes after `:` needs letters and digits (a line
            // of only the name and the value is YAML: #691).
            r#"the secret: "the reason why""#,
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// #691, the review of 7c6645a: a value in quotes after `:` is a
    /// literal when its name is in quotes too (JSON, a dict) or it is one
    /// word (YAML), and counts as after `=`: `{"password":"riverstone"}`
    /// went to Jev as it was, for want of a digit.
    #[test]
    fn a_literal_in_quotes_after_a_colon_is_a_value() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                r#"{"password":"riverstone"}"#,
                format!(r#"{{"password":"{a}"}}"#),
            ),
            (
                r#"{"password": "correct horse battery", "user": "bob"}"#,
                format!(r#"{{"password": "{a}", "user": "bob"}}"#),
            ),
            ("{'api_key': 'riverstone'}", format!("{{'api_key': '{a}'}}")),
            (r#"password: "riverstone""#, format!(r#"password: "{a}""#)),
            ("senha:'riverstone'", format!("senha:'{a}'")),
        ] {
            assert_eq!(mask(text), want, "{text}");
            assert!(refuse("the body", text).is_err(), "{text}");
        }
        for text in [
            // Prose in quotes, the name out of them: letters and digits.
            r#"the secret: "the reason why""#,
            r#"a senha: "mesa azul""#,
            // Too short, a placeholder, nothing of its own.
            r#"{"token":"abc"}"#,
            r#"{"password": "<from the vault>"}"#,
            r#"{"token": "$GITHUB_TOKEN"}"#,
            r#"{"password": ""}"#,
            // A name that is no secret's.
            r#"{"tokens":"riverstone"}"#,
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// #691, the review of 396484c: what makes a value in quotes after `:`
    /// a literal, its name out of quotes, is the line, not the value. A
    /// passphrase of YAML, spaces and all, on a line of only its name and
    /// it, is masked (it went to Jev for its spaces); a word in quotes
    /// after a label in a sentence is not (a title was refused for it).
    #[test]
    fn a_yaml_value_in_quotes_is_told_from_a_label_by_its_line() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "db:\n  password: \"correct horse battery staple\"\n  user: bob",
                format!("db:\n  password: \"{a}\"\n  user: bob"),
            ),
            (
                "senha: 'mesa azul do canto'\r\nporta: 5432",
                format!("senha: '{a}'\r\nporta: 5432"),
            ),
            (
                "- api_key: \"blue sky river\"  ",
                format!("- api_key: \"{a}\"  "),
            ),
            (
                "{password: \"correct horse\"}",
                format!("{{password: \"{a}\"}}"),
            ),
            (
                "config:\n  token: \"riverstone\",\n",
                format!("config:\n  token: \"{a}\",\n"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text}");
            assert!(refuse("the body", text).is_err(), "{text}");
        }
        for text in [
            // A label in a sentence, a word in quotes after it: a title.
            r#"Login form: the password: "Required" label is not translated"#,
            r#"O campo senha: "Obrigatório" aparece em inglês"#,
            // The name starts the line, but the sentence goes on.
            r#"Password: "Required" shows twice on the form"#,
            "token: \"expired\" (#123) after the refresh",
            // Prose with the value on its own line, the sentence going on.
            "The field password:\n\"Required\" is shown in red",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text}");
        }
    }

    /// #691, the review of 396484c: JSON laid out with the value on the
    /// line after its name went to Jev as it was; the string is read on the
    /// next line too. A new line with no string after it is still no value.
    #[test]
    fn a_value_in_quotes_on_the_next_line_is_read() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{\n  \"password\":\n    \"riverstone\"\n}",
                format!("{{\n  \"password\":\n    \"{a}\"\n}}"),
            ),
            (
                "{\"password\":\r\n\t\"correct horse\", \"user\": \"bob\"}",
                format!("{{\"password\":\r\n\t\"{a}\", \"user\": \"bob\"}}"),
            ),
            ("password=\n  \"hunter22\"", format!("password=\n  \"{a}\"")),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            "password=\nhunter22",
            "token:\n\nThe next paragraph",
            "{\"password\":\n  null}",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        }
    }

    /// #691, the review of 2a26637: a YAML password in quotes of letters
    /// only with a comment after it, or with another entry in braces before
    /// or after it, failed the check of the end of the line and went to Jev
    /// as it was. The entry ends at the comment, and in braces at the `,`
    /// or the `}`.
    #[test]
    fn a_literal_ends_its_entry_at_a_comment_or_in_braces() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "db:\n  password: \"riverstone\" # the main one\n  user: bob",
                format!("db:\n  password: \"{a}\" # the main one\n  user: bob"),
            ),
            ("senha: 'mesa azul'\t#", format!("senha: '{a}'\t#")),
            (
                "  token: \"riverstone\", // dev only",
                format!("  token: \"{a}\", // dev only"),
            ),
            (
                "{password: \"riverstone\", user: bob}",
                format!("{{password: \"{a}\", user: bob}}"),
            ),
            (
                "db: {user: bob, password: \"riverstone\"}",
                format!("db: {{user: bob, password: \"{a}\"}}"),
            ),
            (
                "- { user: bob,  api_key: 'blue sky' , port: 5432 } # x",
                format!("- {{ user: bob,  api_key: '{a}' , port: 5432 }} # x"),
            ),
            (
                "login({ password: \"riverstone\" })",
                format!("login({{ password: \"{a}\" }})"),
            ),
            (
                "{ user: bob,\n  password: \"riverstone\" }",
                format!("{{ user: bob,\n  password: \"{a}\" }}"),
            ),
            (
                "{ password: \"riverstone\"\n, user: bob }",
                format!("{{ password: \"{a}\"\n, user: bob }}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            // The sentence goes on after the value (a `#` right after the
            // quote is no comment; one after a space is, whatever follows
            // it: `a_yaml_comment_may_start_with_a_digit`).
            "token: \"expired\", then the refresh",
            "token: \"expired\"#later",
            "token: \"expired\"#123 after the refresh",
            // Not in braces: a label in a sentence after a comma.
            "Fill in the user, password: \"Required\"",
            // Braces closed before the name.
            "{user: bob} and the password: \"riverstone\"",
            // The sentence goes on after the entry in braces.
            "see {the password: \"riverstone\" field}",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
    }

    /// #691, the review of 2a26637: a line of prose that starts with the
    /// label of a password and has only a label of a form in quotes after
    /// it read as YAML and was refused; so was one with the label in quotes
    /// past a blank line, in the next paragraph. A label of a form after a
    /// name written as a sentence starts is not a literal; the string is
    /// not read past a blank line, and on the next line it is a YAML value
    /// only indented deeper than its name.
    #[test]
    fn a_label_of_a_form_on_a_line_of_prose_is_not_a_literal() {
        for text in [
            "The login form shows:\nPassword: \"Required\"\nUser: \"Required\"",
            "- Senha: \"Obrigatório\"",
            "Password: \"Forgot your password?\"",
            "Senha: 'Mostrar senha'",
            "Token: \"Expired\" # after a day",
            // The label past a blank line, in the next paragraph.
            "senha:\n\n\"mesa azul\"",
            "Senha:\n\n\"Obrigatório\" aparece em inglês",
            "The form:\n  password:\r\n\r\n  \"Required\"\n",
            // On the next line, not indented deeper than the name.
            "senha:\n\"mesa azul\"",
            "  password:\n  \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            // A key as configuration writes it, or a value no label is.
            ("password: \"Required\"", format!("password: \"{a}\"")),
            ("PASSWORD: \"Riverstone\"", format!("PASSWORD: \"{a}\"")),
            ("Password: \"riverstone\"", format!("Password: \"{a}\"")),
            ("Password: \"Hunter&Pass\"", format!("Password: \"{a}\"")),
            // In braces, or its name in quotes: code, not prose.
            ("{Password: \"Required\"}", format!("{{Password: \"{a}\"}}")),
            (
                "\"Password\": \"Required\"",
                format!("\"Password\": \"{a}\""),
            ),
            // On the next line, indented deeper, as YAML has it.
            (
                "db:\n  senha:\n    \"mesa azul\"",
                format!("db:\n  senha:\n    \"{a}\""),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
    }

    /// #691, the review of e8c3a09: whether a name stands in braces left
    /// open was told by counting `{` and `}` on its line as written: a `}`
    /// in a string of a field before, or a `{` on a line before with
    /// another field before the name on its own, left a password of letters
    /// in quotes as prose, and a `{` in markdown's code before a label in a
    /// sentence made it a key. Braces are counted as code has them: not in
    /// strings, in a code span only for the names in it, across lines up to
    /// a blank line.
    #[test]
    fn braces_are_counted_out_of_strings_and_code_and_across_lines() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            // A `}` in a string of a field before.
            (
                "{note: \"}\", password: \"riverstone\"}",
                format!("{{note: \"}}\", password: \"{a}\"}}"),
            ),
            (
                "{note: 'a } b', password: \"riverstone\"}",
                format!("{{note: 'a }} b', password: \"{a}\"}}"),
            ),
            (
                "{note: \"say \\\"}\\\"\", password: \"riverstone\"}",
                format!("{{note: \"say \\\"}}\\\"\", password: \"{a}\"}}"),
            ),
            // The `{` on a line before, another field before the name.
            (
                "{\n  user: bob, password: \"riverstone\"\n}",
                format!("{{\n  user: bob, password: \"{a}\"\n}}"),
            ),
            (
                "login({\r\n  user: \"bob\", password: \"riverstone\",\r\n})",
                format!("login({{\r\n  user: \"bob\", password: \"{a}\",\r\n}})"),
            ),
            (
                "{\n  a: {b: 1},\n  user: bob, senha: 'mesa azul'\n}",
                format!("{{\n  a: {{b: 1}},\n  user: bob, senha: '{a}'\n}}"),
            ),
            // In a code span, the braces opened in it; an apostrophe opens
            // no string.
            (
                "Use `{user: bob, password: \"riverstone\"}` there",
                format!("Use `{{user: bob, password: \"{a}\"}}` there"),
            ),
            (
                "It's {user: bob, password: \"riverstone\"}",
                format!("It's {{user: bob, password: \"{a}\"}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            // A `{` in markdown's code or in quotes before a label in a
            // sentence.
            "Press `{` to open the form, password: \"Required\"",
            "Type \"{\" first, password: \"Required\"",
            "In `{a, b}` and the rest, password: \"Required\"",
            // Braces closed on a line before, or left open past a blank
            // line, in another paragraph.
            "{user: bob}\nFill in the user, password: \"Required\"",
            "Set {a, b\n\nFill in the user, password: \"Required\"",
            "Set {a, b\r\n  \r\nFill in the user, password: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        // Assumed (the review of 8b1eecf): a backtick that none closes is
        // no code, and the `{` after it stands open on the next line as
        // written, a code span left open by mistake or not.
        let text = "See `{a\nFill in the user, password: \"Required\"";
        assert!(refuse("the title", text).is_err(), "{text:?}");
    }

    /// #691, the review of e8c3a09: a `#` after a space starts a YAML
    /// comment whatever follows it, a digit too; read as a reference of
    /// prose (`#12`), it left the password before it as it was. Prose that
    /// writes a reference so reads as YAML (assumed: refused, it is written
    /// again).
    #[test]
    fn a_yaml_comment_may_start_with_a_digit() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "db:\n  password: \"riverstone\" #1 main\n  user: bob",
                format!("db:\n  password: \"{a}\" #1 main\n  user: bob"),
            ),
            ("senha: 'mesa azul'\t#2026", format!("senha: '{a}'\t#2026")),
            (
                "{user: bob, token: \"riverstone\"} #3",
                format!("{{user: bob, token: \"{a}\"}} #3"),
            ),
            (
                "token: \"expired\" #123 after the refresh",
                format!("token: \"{a}\" #123 after the refresh"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        // Right after the quote it is no comment, as YAML has it.
        assert!(scan("token: \"expired\"#1 after the refresh").is_empty());
    }

    /// #691, the review of e8c3a09: the string was no longer read past a
    /// blank line after any name, and a password of JSON laid out with a
    /// blank line before its value went to Jev as it was (the commit before
    /// masked it). A blank line ends the value of a label of prose (a name
    /// out of quotes, then `:`), not one of code: after a name in quotes or
    /// a `=`.
    #[test]
    fn a_blank_line_ends_only_a_value_of_prose() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{\"password\":\n\n  \"riverstone\"}",
                format!("{{\"password\":\n\n  \"{a}\"}}"),
            ),
            (
                "{'api_key':\r\n\r\n\t'blue sky'}",
                format!("{{'api_key':\r\n\r\n\t'{a}'}}"),
            ),
            (
                "login(\n    password=\n\n    \"hunter22\",\n)",
                format!("login(\n    password=\n\n    \"{a}\",\n)"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            "senha:\n\n\"mesa azul\"",
            "Password:\n\n  \"Required\" is shown in red",
            "{\"password\":\n\n  null}",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        }
    }

    /// #691, the review of e8c3a09: where a name stands was read going back
    /// to the start of its line, at each assignment (with `=` too, where it
    /// is not needed): a long line of many assignments, with no secret,
    /// took time quadratic in its length. It is read only when a value in
    /// quotes after `:` asks, over what is right before the name, and the
    /// braces open in the text are read once.
    #[test]
    fn a_long_line_of_assignments_is_read_in_linear_time() {
        for unit in [
            "token: \"abc\", ",
            "{a: 1}, senha: 'xyz', ",
            "x, password=abc ",
            "- - token: \"$X\" ",
        ] {
            assert_linear(unit, 40_000, |times| {
                let line = unit.repeat(times);
                let (found, took) = timed(|| scan(&line));
                assert!(found.is_empty(), "{unit}");
                took
            });
        }
    }

    /// #691, the review of df63ddd: a name that starts a line of a mapping
    /// in flow laid out on many lines was read as a key of YAML's block
    /// before what was open around it, and with another field after its
    /// value on the line the `,` failed the end of the entry: a password of
    /// letters went to Jev as it was. Starting a line in braces left open,
    /// it is an entry of them.
    #[test]
    fn a_name_that_starts_a_line_in_open_braces_is_an_entry_of_them() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{\n  user: bob,\n  password: \"riverstone\", host: db\n}",
                format!("{{\n  user: bob,\n  password: \"{a}\", host: db\n}}"),
            ),
            (
                "{user: bob,\n password: \"riverstone\", port: 5432}",
                format!("{{user: bob,\n password: \"{a}\", port: 5432}}"),
            ),
            (
                "login({\r\n  senha: 'mesa azul' , porta: 5432 })",
                format!("login({{\r\n  senha: '{a}' , porta: 5432 }})"),
            ),
            (
                "- {\n  - token: \"riverstone\"}",
                format!("- {{\n  - token: \"{a}\"}}"),
            ),
            // In braces it is code, not a line of a form.
            (
                "{\n  Password: \"Required\", User: bob\n}",
                format!("{{\n  Password: \"{a}\", User: bob\n}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            // Not in braces, or in braces closed before or left open past a
            // blank line: the sentence goes on after the value.
            "password: \"expired\", then the refresh",
            "{user: bob}\npassword: \"expired\", then the refresh",
            "Set {a, b\n\npassword: \"expired\", then the refresh",
            "Set {a, b\r\n\r\nPassword: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
    }

    /// #691, the review of df63ddd: a `}` in a comment of YAML closed the
    /// mapping left open, and a password after it went as prose; and a `{`
    /// in a code span of two backticks was read as prose between two empty
    /// spans, which made a label in a sentence after it a key. In braces
    /// left open a comment runs to the end of its line, its braces none; a
    /// code span closes at a run of backticks as long as the one that
    /// opened it.
    #[test]
    fn comments_in_braces_and_code_spans_of_many_backticks() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{ # closes with }\n  user: bob, password: \"riverstone\" }",
                format!("{{ # closes with }}\n  user: bob, password: \"{a}\" }}"),
            ),
            (
                "{user: bob, # a } here\n host: db, password: \"riverstone\"}",
                format!("{{user: bob, # a }} here\n host: db, password: \"{a}\"}}"),
            ),
            (
                "{\n  user: bob, // see }\n  host: db, password: \"riverstone\"\n}",
                format!("{{\n  user: bob, // see }}\n  host: db, password: \"{a}\"\n}}"),
            ),
            (
                "{\t#}\n user: bob, password: \"riverstone\"}",
                format!("{{\t#}}\n user: bob, password: \"{a}\"}}"),
            ),
            // Out of braces a `#` is a reference of prose, and the braces
            // after it a mapping's.
            (
                "see #12: {user: bob, password: \"riverstone\"}",
                format!("see #12: {{user: bob, password: \"{a}\"}}"),
            ),
            // A code span of two backticks, a single one in it.
            (
                "Use ``{user: bob, password: \"riverstone\"}`` there",
                format!("Use ``{{user: bob, password: \"{a}\"}}`` there"),
            ),
            (
                "Use ``{note: `x`, password: \"riverstone\"}`` there",
                format!("Use ``{{note: `x`, password: \"{a}\"}}`` there"),
            ),
            // A comment in braces in a code span ends at the run that closes it.
            (
                "Use `{a, # }` and {user: bob, password: \"riverstone\"}",
                format!("Use `{{a, # }}` and {{user: bob, password: \"{a}\"}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            // A `{` in a code span of two backticks, on the line before a
            // label in a sentence or on its line.
            "Write ``{`` to open it,\nthe user, password: \"Required\"",
            "Press ``{`` to open the form, password: \"Required\"",
            "Press `` `{` `` to open the form, password: \"Required\"",
            "In ``{a, `b` `` and the rest, password: \"Required\"",
            "In ```{a``` and the rest, password: \"Required\"",
            // In a string or after no space, a `#` or `//` is no comment:
            // the `}` after it closes the braces.
            "{note: \"a # b\"} and the user, password: \"Required\"",
            "{color: x#1} and the user, password: \"Required\"",
            "{url: http://x/} and the user, password: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
    }

    /// #691, the review of df63ddd: a value in quotes after `=` still read
    /// where its name stood, and the braces of the whole text with it,
    /// though after `=` any value in quotes counts. Only a value in quotes
    /// after `:` reads them.
    #[test]
    fn a_value_after_an_equals_sign_does_not_read_the_braces() {
        for text in [
            "{a, token = \"hunter22\"}",
            "f(x, {y}, password=\"riverstone\")",
            "{\n  secret = 'blue sky'\n}",
            "{user=bob, api_key=\"abcd\"}",
        ] {
            let braces = Braces::new(text);
            assert!(!scan_with(text, &braces).is_empty(), "{text:?}");
            assert!(braces.read.get().is_none(), "{text:?}");
        }
        let text = "{user: bob, password: \"riverstone\"}";
        let braces = Braces::new(text);
        assert_eq!(scan_with(text, &braces).len(), 1);
        assert!(braces.read.get().is_some());
    }

    /// #691, the review of c050453: two backticks in a string of a mapping
    /// in flow ended the string, and the `}` after them, in it, closed the
    /// mapping: on the next line a password of letters went as prose (the
    /// commit before masked it). In braces left open a string's backticks
    /// are its own; out of braces a run still ends it, and the braces after
    /// it count.
    #[test]
    fn backticks_in_a_string_in_braces_are_its_own() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{note: \"a``}\",\n password: \"riverstone\", port: 5432}",
                format!("{{note: \"a``}}\",\n password: \"{a}\", port: 5432}}"),
            ),
            (
                "{note: \"a``}\",\n user: bob, password: \"riverstone\"}",
                format!("{{note: \"a``}}\",\n user: bob, password: \"{a}\"}}"),
            ),
            (
                "{note: 'a`}', user: bob,\n password: \"riverstone\", port: 5432}",
                format!("{{note: 'a`}}', user: bob,\n password: \"{a}\", port: 5432}}"),
            ),
            (
                "{\n  note: \"```}\",\n  password: \"riverstone\", port: 5432\n}",
                format!("{{\n  note: \"```}}\",\n  password: \"{a}\", port: 5432\n}}"),
            ),
            // A run as long further on in the paragraph, in a string too.
            (
                "{note: \"a``}\",\n password: \"riverstone\", hint: \"``\"}",
                format!("{{note: \"a``}}\",\n password: \"{a}\", hint: \"``\"}}"),
            ),
            // Out of braces a run ends the string: the `{` after it opens.
            (
                "say \"hi `{user: bob, password: \"riverstone\"}",
                format!("say \"hi `{{user: bob, password: \"{a}\"}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
    }

    /// #691, the review of c050453: the end of a line closed a code span
    /// before the run that closes it, which on the next line opened
    /// another: a `{` in the span on that line stood open past it, and a
    /// label of a form below was refused as a key. A code span goes on
    /// across line breaks to the run as long that closes it in its
    /// paragraph; a run that none follows there is backticks, not code, and
    /// takes nothing from the braces around it.
    #[test]
    fn a_code_span_goes_on_across_line_breaks() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "See ``a\n{`` and\nPassword: \"Required\"",
            "Type `a\n{` then\nPassword: \"Required\"",
            "Use ``x\r\n{`` to open it, and the user, password: \"Required\"",
            // The run that would close it is past a blank line: no span,
            // and the blank line ends the brace.
            "Use ``{\n\n`` and\nPassword: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        for (text, want) in [
            // A mapping in a span laid out on two lines.
            (
                "Use ``{user: bob,\npassword: \"riverstone\", port: 5432}`` there",
                format!("Use ``{{user: bob,\npassword: \"{a}\", port: 5432}}`` there"),
            ),
            // A backtick that none follows is no span, on its line or after.
            (
                "{user: bob, note: it`s, password: \"riverstone\"}",
                format!("{{user: bob, note: it`s, password: \"{a}\"}}"),
            ),
            (
                "{user: bob, it`s\n password: \"riverstone\", port: 5432}",
                format!("{{user: bob, it`s\n password: \"{a}\", port: 5432}}"),
            ),
            // Those opened after it, and those before.
            (
                "{\n user: bob, it`s {x\n password: \"riverstone\", port: 5432}",
                format!("{{\n user: bob, it`s {{x\n password: \"{a}\", port: 5432}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        // Runs whole, matched by length in their paragraph: `b`'s; not the
        // two of two backticks, a blank line between them.
        assert_eq!(closed_runs("a `b` ``c\n\n`` d ``` `"), vec![2]);
        assert_eq!(closed_runs("``a\r\n \r\n``"), Vec::<usize>::new());
        assert_eq!(closed_runs("``a\r\nb``"), vec![0]);
    }

    /// #691, the review of 8b1eecf: the braces opened after a backtick
    /// that none closes closed with its line, as those of a code span left
    /// open by mistake: in a mapping in flow with the backtick of a
    /// contraction, a mapping opened in it on that line lost its depth at
    /// the line break, its `}` on the next line seemed to close the outer
    /// one, and a password of letters in quotes with another field after it
    /// went as prose. Such a backtick changes nothing of the braces.
    #[test]
    fn braces_after_a_backtick_none_closes_stay_open() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{user: bob, note: it`s, meta: {a: 1,\n b: 2}, password: \"riverstone\", port: 5432}",
                format!(
                    "{{user: bob, note: it`s, meta: {{a: 1,\n b: 2}}, password: \"{a}\", port: 5432}}"
                ),
            ),
            (
                "{user: bob, it`s {x,\n y}, senha: 'mesa azul', porta: 5432}",
                format!("{{user: bob, it`s {{x,\n y}}, senha: '{a}', porta: 5432}}"),
            ),
            // Out of braces at the backtick: the mapping opened after it.
            (
                "it`s config: {user: bob,\n password: \"riverstone\", port: 5432}",
                format!("it`s config: {{user: bob,\n password: \"{a}\", port: 5432}}"),
            ),
            (
                "See `{user: bob,\n password: \"riverstone\", port: 5432}",
                format!("See `{{user: bob,\n password: \"{a}\", port: 5432}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
    }

    /// #691, the review of 8b1eecf: a backtick none closed in a heading of
    /// `#` and the one of a contraction in a mapping on the next line were
    /// read as a code span, though CommonMark ends the heading with its
    /// line: the span took the braces of the mapping from the names after
    /// it, and a password of letters went as prose. A code span does not
    /// cross a block of markdown that starts a line: a heading, a fence of
    /// code, a thematic break, the line under a heading of setext, a row of
    /// a table, a list item, a quote; the lines of a quote, and those that
    /// start none, go on with the block before them.
    #[test]
    fn a_code_span_does_not_cross_a_block_of_markdown() {
        let a = "[secret: a password or token assigned to a name]";
        let entry = "{user: bob, it`s, password: \"riverstone\", port: 5432}";
        let masked = format!("{{user: bob, it`s, password: \"{a}\", port: 5432}}");
        for before in [
            "# Setup `notes\n",
            "## Setup `notes\r\n",
            "  ###### Setup `notes\n",
            "Setup `notes\n===\n",
            "Setup `notes\n---\n",
            "see `notes\n* * *\n",
            "Use `x\n```\n",
            "Use `x\n~~~ yaml\n",
            "- see `notes\n- ",
            "1. see `notes\n2) ",
            "see `notes\n> ",
            "| see `notes |\n| ",
            "> # Setup `notes\n> ",
        ] {
            let text = format!("{before}{entry}");
            assert_eq!(mask(&text), format!("{before}{masked}"), "{text:?}");
            assert!(refuse("the body", &text).is_err(), "{text:?}");
        }
        let text =
            "# Setup `notes\n{user: bob, note: it`s,\n password: \"riverstone\", port: 5432}";
        assert!(refuse("the body", text).is_err(), "{text:?}");
        // A span goes on in a quote, in a list item and in a line that starts
        // no block: the `{` in it is code, and the label after it prose.
        for text in [
            "> Press `{\n> to` open the form, password: \"Required\"",
            "- Press `{\n  to` open the form, password: \"Required\"",
            "Press `{\nto` open the form, password: \"Required\"",
            "Press `{\n#to` open the form, password: \"Required\"",
            "Press `{\n-to` open the form, password: \"Required\"",
            "Press `{\n12x` open the form, password: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        assert_eq!(closed_runs("# a `b\nc` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("> a `b\n> c` d"), vec![4]);
        assert_eq!(closed_runs("> a `b\nc` d"), vec![4]);
        assert_eq!(closed_runs("a `b\n> c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("> a `b\n>\n> c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("```x``` y"), vec![0]);
        // Text, not a block that starts: no heading, no item.
        assert_eq!(closed_runs("a `b\n#5 c` d"), vec![2]);
        assert_eq!(closed_runs("a `b\n####### c` d"), vec![2]);
        assert_eq!(closed_runs("a `b\n*emphasis* c` d"), vec![2]);
        // An item numbered 2026, whose text starts at column 6.
        assert_eq!(closed_runs("a `b\n2026. c` d"), vec![2]);
        assert_eq!(closed_runs("2026. a `b\n      c` d"), vec![8]);
        assert_eq!(closed_runs("2026. a `b\n     c` d"), vec![8]);
        assert_eq!(closed_runs(">> - a `b\n>>   c` d"), vec![7]);
        assert_eq!(closed_runs("> a `b\n > \n> c` d"), Vec::<usize>::new());
    }

    /// #691, the review of 8b1eecf: a value in quotes ended at the first
    /// backtick in it not escaped: of a password of JSON with one in it only
    /// what came before was masked, and the rest shown (or nothing, under 4
    /// characters). A backtick ends a value, in quotes or not, only in the
    /// run that closes the code span the value is in; any other is its own.
    #[test]
    fn a_backtick_in_a_value_is_its_own_but_the_end_of_its_code() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "{\"password\": \"correct`horse battery staple\"}",
                format!("{{\"password\": \"{a}\"}}"),
            ),
            (
                "\"password\": \"ab`cdefgh\", \"user\": \"bob\"",
                format!("\"password\": \"{a}\", \"user\": \"bob\""),
            ),
            ("{'token': 'a``b`c d'}", format!("{{'token': '{a}'}}")),
            ("password: \"ab`cd efgh\"", format!("password: \"{a}\"")),
            ("password=\"ab`cdefgh\" x", format!("password=\"{a}\" x")),
            ("password=ab`cdefgh x", format!("password={a} x")),
            // In a code span, a run of another length.
            (
                "Use ``{\"password\": \"ab`cd efgh\"}`` there",
                format!("Use ``{{\"password\": \"{a}\"}}`` there"),
            ),
            // The run that closes the code span ends it.
            (
                "Use `password=\"hunter22` there",
                format!("Use `password=\"{a}` there"),
            ),
            (
                "Use `password=hunter22` and `x`",
                format!("Use `password={a}` and `x`"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            "Use `password=\"` then type it",
            "Run `export TOKEN=\"` and paste the token",
            "Set `token: \"` in the file, then `x`",
            "Set `password=` then `x`",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        // What is read of a long text does not end at a backtick: cut after
        // one, the start of the value would read as all of it.
        assert_eq!(head("ab`cd efgh", 4), ("", true));
        let text = format!("see password=ab`{}", "c".repeat(5000));
        assert_eq!(
            mask_cut(&text, 100),
            "see [secret: a word too long to check]"
        );
    }

    /// #691, the review of a131fd3: a quote nested in another went on with
    /// the block of the one around it, and a backtick in it closed a code
    /// span opened in the quote around it: the false span took the `{` of a
    /// mapping, and a password of letters in quotes after it went as prose.
    /// A nested quote starts a block; a line with fewer `>` goes on with it
    /// as a lazy line, but for one that starts a block.
    #[test]
    fn a_nested_quote_starts_a_block() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "> it`s {user: bob,\n> > it`s ok, password: \"riverstone\", port: 5432}",
                format!("> it`s {{user: bob,\n> > it`s ok, password: \"{a}\", port: 5432}}"),
            ),
            (
                "> see `notes {user: bob,\n>> and` more, password: \"riverstone\", port: 5432}",
                format!("> see `notes {{user: bob,\n>> and` more, password: \"{a}\", port: 5432}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        assert_eq!(closed_runs("> a `b\n> > c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("> a `b\n>> c` d"), Vec::<usize>::new());
        // Fewer `>`: a lazy line of the nested quote, in its paragraph.
        assert_eq!(closed_runs("> > a `b\n> c` d"), vec![6]);
        assert_eq!(closed_runs("> > a `b\nc` d"), vec![6]);
        assert_eq!(closed_runs("> > a `b\n> c\n> > d` e"), vec![6]);
        // But not one that starts a block: it is out of the nested quote.
        assert_eq!(closed_runs("> > a `b\n> - c` d"), Vec::<usize>::new());
    }

    /// #691, the review of a131fd3: the backticks in a fence of code still
    /// made code spans: in an example of INI in a fence, with two passwords
    /// in quotes, each with a backtick, the two read as a span, and the
    /// second password ended at the one that closed it, the rest of it shown.
    /// The lines of a fence are code, up to the fence that closes it (of its
    /// character, as long or longer, with nothing after it), the end of the
    /// text or the end of its quote.
    #[test]
    fn backticks_in_a_fence_of_code_are_code() {
        let a = "[secret: a password or token assigned to a name]";
        let ini = "password = \"ab`cdefgh\"\nsecret = \"xy`zwvuts\"";
        let masked = format!("password = \"{a}\"\nsecret = \"{a}\"");
        for (before, after) in [
            ("```ini\n", "\n```\n"),
            ("~~~\n", "\n~~~"),
            // Not closed by a fence shorter, nor by one with text after it.
            ("````\na\n```\n", "\n````"),
            ("```\n``` x\n", "\n```"),
            // Not closed at all: to the end of the text.
            ("Example:\n\n```\n", ""),
        ] {
            let text = format!("{before}{ini}{after}");
            assert_eq!(mask(&text), format!("{before}{masked}{after}"), "{text:?}");
            assert!(refuse("the body", &text).is_err(), "{text:?}");
        }
        let text = format!("> ```\n> {}\n> ```", ini.replace('\n', "\n> "));
        let want = format!("> ```\n> {}\n> ```", masked.replace('\n', "\n> "));
        assert_eq!(mask(&text), want);
        let text = "~~~\npassword=ab`cdefgh\ntoken=xy`zwvuts\n~~~";
        assert_eq!(mask(text), format!("~~~\npassword={a}\ntoken={a}\n~~~"));
        // Past the fence, a span is a span again.
        for text in [
            "```\nx = 1\n```\nUse `password=\"` then type it",
            "> ```\n> x\nUse `password=\"` then type it",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        assert_eq!(closed_runs("```\na `b\nc` d\n```"), Vec::<usize>::new());
        assert_eq!(closed_runs("```\na\n```\nb `c` d"), vec![12]);
        assert_eq!(closed_runs("> ```\n> a `b\nc `d` e"), vec![15]);
    }

    /// #691, the review of a131fd3: a list item numbered from 2 started a
    /// block in a paragraph, which CommonMark does not have (an item
    /// interrupts one only as a bullet or numbered 1, and with text after
    /// its marker): a code span that went on in a line starting with `2.`
    /// was not read, and the backtick that closed it fell in the value of a
    /// placeholder assigned to a password, which was refused. In a list, a
    /// line less indented than the text of the item is another item,
    /// whatever its number.
    #[test]
    fn an_item_that_may_not_interrupt_a_paragraph_goes_on_with_it() {
        for text in [
            "The demo uses `db:\n2. password=changeme` by default.",
            "The demo uses `db: x,\n10) password=example` by default.",
            "Set `user: bob,\n*\npassword=changeme` first.",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the body", text).is_ok(), "{text:?}");
        }
        // In a paragraph: a number other than 1, or a marker with no text
        // after it, goes on with it; a bullet or 1 with text after it starts
        // a block.
        assert_eq!(closed_runs("a `b\n2. c` d"), vec![2]);
        assert_eq!(closed_runs("a `b\n*\nc` d"), vec![2]);
        assert_eq!(closed_runs("a `b\n1.\nc` d"), vec![2]);
        assert_eq!(closed_runs("> a `b\n> 3. c` d"), vec![4]);
        assert_eq!(closed_runs("a `b\n1. c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("a `b\n* c` d"), Vec::<usize>::new());
        // In a list: less indented than the item's text, another item; as
        // indented, the item's paragraph goes on.
        assert_eq!(closed_runs("1. a `b\n2. c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("- a `b\n7) c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("- a\n  - b `c\n  2. d` e"), Vec::<usize>::new());
        assert_eq!(closed_runs("1. a `b\n   2. c` d"), vec![5]);
        // A lazy line of the item's paragraph goes on with it.
        assert_eq!(closed_runs("- a `b\nc` d"), vec![4]);
    }

    /// #691, the review of a131fd3: out of braces a backtick that opened
    /// and closed nothing still ended a string: a `{` in a quote of prose
    /// after one stood open on the next line, and a label of a form after a
    /// comma there was refused as an entry. Such a backtick is the string's,
    /// as any character. A quote of prose that does not close (at the end of
    /// its line or of the text, at a quote that reads as opening one, or
    /// where a code span opens in it) was stray: the braces in it count, so a
    /// mapping after a stray quote is still read as one.
    #[test]
    fn a_backtick_that_opens_no_span_leaves_a_string_open() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "Type \"it`s {\" to open it,\nthen the user, password: \"Required\"",
            "Type \"don`t press {\" here, then the user, password: \"Required\"",
            "Type 'it`s {' to open it,\nthen the user, password: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        for (text, want) in [
            (
                "say \"hi {user: bob, password: \"riverstone\"}",
                format!("say \"hi {{user: bob, password: \"{a}\"}}"),
            ),
            (
                "say \"hi `{user: bob, password:\"riverstone\"}",
                format!("say \"hi `{{user: bob, password:\"{a}\"}}"),
            ),
            (
                "say \"hi `{user: bob,\n password: \"riverstone\", port: 5432}",
                format!("say \"hi `{{user: bob,\n password: \"{a}\", port: 5432}}"),
            ),
            (
                "say \"hi {user: bob, password: 'riverstone'}",
                format!("say \"hi {{user: bob, password: '{a}'}}"),
            ),
            (
                "say \"hi {user: bob, `x`, password: \"riverstone\"}",
                format!("say \"hi {{user: bob, `x`, password: \"{a}\"}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        // Assumed: a `{` in a quote of prose left open at the end of its line
        // stands open on the next, and a label of a form there is refused.
        let text = "He typed \"{\nthen the user, password: \"Required\"";
        assert!(refuse("the title", text).is_err(), "{text:?}");
    }

    /// #691, the review of a131fd3: out of a code span, a value out of
    /// quotes read on past a run that opens one, to the end of its word: in
    /// a word of many assignments with a backtick between each, each value
    /// out of a span between runs that pair read the rest of the word, which
    /// cost the square of its length (the commit before stopped at the next
    /// backtick). It ends where a span opens, as CommonMark has code start
    /// there; a run that opens none is still its own.
    #[test]
    fn a_value_out_of_code_ends_where_a_span_opens() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "password=hunter22`code` here",
                format!("password={a}`code` here"),
            ),
            (
                "Use token=hunter22``{`` there",
                format!("Use token={a}``{{`` there"),
            ),
            ("password=ab`cdefgh x", format!("password={a} x")),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
        }
        // Each unit, and how many secrets in it. Measured in a debug build:
        // of `token=$TOKEN` and a backtick, 2.5 and 10 thousand took 1.5 s
        // and 16 s before; of `senha:abcdefgh` and one, 2.4 s and 41 s; 80
        // thousand of each take some 2.2 s now, 20 thousand half a second.
        for (unit, each) in [
            ("password=hunter22`", 1),
            ("?password=hunter22`", 1),
            ("token=$TOKEN`", 0),
            ("senha:abcdefgh`", 0),
        ] {
            assert_linear(unit, 20_000, |times| {
                let text = unit.repeat(times);
                let (found, took) = timed(|| scan(&text));
                assert_eq!(found.len(), times * each, "{unit}");
                took
            });
        }
    }

    /// #691, the review of a1dd8d1: a fence of backticks was read after any
    /// indentation, though 4 columns make a line code (or text, in a
    /// paragraph): the false fence took the span around the `}` of a mapping
    /// on the next line, whose password of letters went as prose. Indented 4
    /// columns or more past its containers (a tab up to the next multiple of
    /// 4), a line starts no block.
    #[test]
    fn a_line_indented_four_columns_starts_no_block() {
        let a = "[secret: a password or token assigned to a name]";
        let entry = "{user: bob, note: `}`, password: \"riverstone\"}";
        let masked = format!("{{user: bob, note: `}}`, password: \"{a}\"}}");
        for before in [
            "    ```\n",
            "Notes:\n    ```\n",
            "\t```\n",
            "  \t~~~\n",
            "- a\n\n      ```\n",
        ] {
            let text = format!("{before}{entry}");
            assert_eq!(mask(&text), format!("{before}{masked}"), "{text:?}");
            assert!(refuse("the body", &text).is_err(), "{text:?}");
        }
        // Code, or text: its backticks pair with none after it.
        assert_eq!(closed_runs("    ```\na `b` c"), vec![10]);
        assert_eq!(closed_runs("\t```\na `b` c"), vec![7]);
        assert_eq!(closed_runs("x\n    ```\na `b` c"), vec![12]);
        // Code indented: no span in it, as in a fence.
        assert_eq!(closed_runs("    a `b` c\n    d"), Vec::<usize>::new());
        assert_eq!(closed_runs("x\n\n    a `b` c"), Vec::<usize>::new());
        // But in a paragraph, open or lazy, it is text.
        assert_eq!(closed_runs("x `a\n    b` c"), vec![2]);
        assert_eq!(closed_runs("> x `a\n      b` c"), vec![4]);
        // Up to three columns, or in a list item up to three past the column
        // of its text, a fence is one.
        assert_eq!(closed_runs("   ```\na `b` c"), Vec::<usize>::new());
        assert_eq!(
            closed_runs("- a\n\n    ```\n  b `c` d"),
            Vec::<usize>::new()
        );
    }

    /// #691, the review of a1dd8d1: a fence closed at a line with more `>`
    /// than it had, or indented 4 columns: `> ~~~` in a fence opened out of
    /// any quote closed it, and the backticks of two passwords in quotes
    /// after it made a span, which ended the second at the one that closed
    /// it, the rest shown. A fence closes only in its own containers, after
    /// up to three columns; a line in it with more `>` is code.
    #[test]
    fn a_fence_closes_only_in_its_containers() {
        let a = "[secret: a password or token assigned to a name]";
        let ini = "password = \"ab`cdefgh\"\nsecret = \"xy`zwvuts\"";
        let masked = format!("password = \"{a}\"\nsecret = \"{a}\"");
        for (before, after) in [
            ("~~~\n> ~~~\n", "\n~~~"),
            ("```\n> ```\n", "\n```"),
            ("~~~\n    ~~~\n", "\n~~~"),
        ] {
            let text = format!("{before}{ini}{after}");
            assert_eq!(mask(&text), format!("{before}{masked}{after}"), "{text:?}");
            assert!(refuse("the body", &text).is_err(), "{text:?}");
        }
        for prefix in ["> ", "  "] {
            let open = if prefix == "> " { "> ~~~" } else { "- ~~~" };
            let prefixed = |v: &str| v.replace('\n', &format!("\n{prefix}"));
            let text = format!(
                "{open}\n{prefix}> ~~~\n{prefix}{}\n{prefix}~~~",
                prefixed(ini)
            );
            let want = format!(
                "{open}\n{prefix}> ~~~\n{prefix}{}\n{prefix}~~~",
                prefixed(&masked)
            );
            assert_eq!(mask(&text), want, "{text:?}");
        }
        assert_eq!(closed_runs("~~~\n> ~~~\na `b\nc` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("~~~\n> ~~~\n~~~\na `b` c"), vec![16]);
        // Out of its containers, the fence ends with them.
        assert_eq!(closed_runs("> ~~~\n> a\nb `c` d"), vec![12]);
    }

    /// #691, the review of a1dd8d1: in a quote of prose, a quote opened a
    /// string only before a letter or a digit: of `say "{user: bob,
    /// password: "!…"}` the quote before a password that starts with a sign
    /// closed the quote of prose, its `{` was dropped, and the password of
    /// letters went as prose. A quote opens one before any character that is
    /// no space, after a space or a sign a value follows ([`opens`]).
    #[test]
    fn a_quote_before_a_sign_opens_a_string() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "say \"{user: bob, password: \"!riverstone\"}",
                format!("say \"{{user: bob, password: \"{a}\"}}"),
            ),
            (
                "say \"{user: bob, password:\"#riverstone\"}",
                format!("say \"{{user: bob, password:\"{a}\"}}"),
            ),
            (
                "say \"{user: bob, password: \"-river stone\", port: 5432}",
                format!("say \"{{user: bob, password: \"{a}\", port: 5432}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        // Before a space after another sign, or after another sign before a
        // sign, it closes one.
        for text in [
            "Type \"{\", then the user, password: \"Required\"",
            "Type \"{ \" and then the user, password: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        assert!(opens(' ', 'a', Some('!'), true));
        assert!(opens(':', ':', Some('#'), true));
        assert!(opens('(', '(', Some('a'), false));
        assert!(!opens('{', '{', Some(','), true));
        assert!(!opens(' ', 'a', Some(' '), true));
        assert!(!opens('a', 'a', Some('b'), true));
        assert!(!opens(' ', 'a', None, true));
    }

    /// #691, the review of a1dd8d1: in a fence, where backticks open no
    /// span, a value out of quotes read on past each backtick to the end of
    /// its word: a line of many `senha:` with a password of letters, each
    /// after a backtick, read the rest of the line at each, which cost the
    /// square of its length; commas and parentheses between such words did
    /// so too (#695). A value out of quotes ends before the next word that
    /// assigns to a secret name, and the backticks right before it.
    #[test]
    fn a_value_out_of_quotes_ends_before_the_next_word_that_assigns() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "password=hunter22,token=riverstone1 x",
                format!("password={a},token={a} x"),
            ),
            (
                "~~~\npassword=hunter22`token=riverstone x\n~~~",
                format!("~~~\npassword={a}`token={a} x\n~~~"),
            ),
            (
                "~~~\nsenha:abcd1234``x?api_key=riverstone x\n~~~",
                format!("~~~\nsenha:{a}``x?api_key={a} x\n~~~"),
            ),
            // A word that assigns nothing secret is still the value's.
            ("password=ab`cd,efgh x", format!("password={a} x")),
            ("password=ab,user=bob x", format!("password={a} x")),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
        }
        // Each unit, written 20 thousand times on a line in a fence, the
        // secrets in it, and in the last: a password of letters glued to the
        // next `senha:` runs into it, a literal since the review of 27c7322,
        // and only the last is a word of prose. Measured in a debug build: of
        // `` `senha:abcdefgh ``, 2.5, 5 and 10 thousand took 5 s, 16 s and 65 s
        // before, as long with commas or parentheses in place of the
        // backticks; 40 thousand of each take some 1 s now.
        for (unit, each, last) in [
            ("`senha:abcdefgh", 1, 0),
            ("`senha:abcdefgh`x", 1, 0),
            ("`password=hunter22", 1, 1),
            ("senha:abcdefgh,", 1, 0),
            ("senha:abcdefgh(", 0, 0),
            ("senha:abcdefgh,x?", 1, 0),
            ("password=hunter22,", 1, 1),
        ] {
            assert_linear(unit, 20_000, |times| {
                let text = format!("~~~\n{}\n~~~", unit.repeat(times));
                let (found, took) = timed(|| scan(&text));
                assert_eq!(found.len(), (times - 1) * each + last, "{unit}");
                took
            });
        }
    }

    /// #691, the review of a1dd8d1, which asked for `> 2. c` after `> > a`
    /// to go on with the paragraph of the nested quote, as a lazy line that
    /// `2.` may not interrupt. A lazy line is read in the containers it goes
    /// on with, where no paragraph is open, so any list item starts a block
    /// there: as CommonMark's example of a delimiter that changes (`1. foo`,
    /// `2. bar`, `3) baz`) has a list start at `3)`, and as cmark reads a
    /// quote too. What starts no block goes on with the paragraph as a lazy
    /// line: text, a line of `=`, or of two `-`, a line indented 4 columns.
    #[test]
    fn a_lazy_line_is_read_in_the_containers_it_goes_on_with() {
        assert_eq!(closed_runs("> > a `b\n> 2. c` d"), Vec::<usize>::new());
        assert_eq!(
            closed_runs("1. foo\n2. bar `a\n3) baz` b"),
            Vec::<usize>::new()
        );
        assert_eq!(closed_runs("- a `b\n2. c` d"), Vec::<usize>::new());
        // In the containers of the paragraph, `2.` goes on with it.
        assert_eq!(closed_runs("> > a `b\n> > 2. c` d"), vec![6]);
        // Lazy lines.
        assert_eq!(closed_runs("> > a `b\n> c` d"), vec![6]);
        assert_eq!(closed_runs("> > a `b\n> ===\n> > c` d"), vec![6]);
        assert_eq!(closed_runs("> > a `b\n>       c` d"), vec![6]);
        assert_eq!(closed_runs("- a `b\n--\nc` d"), vec![4]);
    }

    /// #691, the review of 27c7322: a value out of quotes cut before the
    /// next word that assigns to a secret name was judged alone, and after
    /// `password = ` (spaces around the `=`) a password of letters glued to
    /// `,token=…` read as a name in code and was shown (the commit before
    /// read the word whole, which is no name, and masked it). A value that
    /// runs into such a word is a literal of a list of them: not code nor
    /// prose, of 4 characters or more.
    #[test]
    fn a_value_that_runs_into_the_next_assignment_is_a_literal() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "password = hunter,token=riverstone1 x",
                format!("password = {a},token={a} x"),
            ),
            (
                "senha: abcdefgh,token=riverstone x",
                format!("senha: {a},token={a} x"),
            ),
            (
                "token = hunter``password=riverstone x",
                format!("token = {a}``password={a} x"),
            ),
            // Ended by a space, or where a code span opens, it is judged
            // alone, as before: a name in code, a label in prose.
            (
                "password = hunter, token=riverstone1",
                format!("password = hunter, token={a}"),
            ),
            (
                "password = hunter`token=riverstone1` x",
                format!("password = hunter`token={a}` x"),
            ),
            (
                "senha: abcdefgh, token=riverstone x",
                format!("senha: abcdefgh, token={a} x"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
        }
    }

    /// #691, the review of 27c7322: each value out of quotes looked for the
    /// next word that assigns to a secret name and took off the backticks
    /// right before it, again at each: many `password = …` and then many
    /// backticks glued to a `token=` cost the square of their number. Where
    /// each such word cuts a value is read once.
    #[test]
    fn many_values_before_backticks_and_a_word_that_assigns_take_linear_time() {
        // Measured in a debug build: 40 thousand took 214 s before, and take
        // some 2 s now.
        assert_linear("values, then backticks", 20_000, |times| {
            let text = format!(
                "{}{}token=riverstone",
                "password = hunter22 ".repeat(times),
                "`".repeat(times)
            );
            let (found, took) = timed(|| scan(&text));
            assert_eq!(found.len(), times + 1);
            took
        });
    }

    /// #695: each pair after a `?`, `&` or `#` in one word read the value to
    /// the end of the word, and its name from the pair to the next `&`.
    #[test]
    fn many_pairs_in_one_word_take_linear_time() {
        for unit in [
            "#password=hunter22",
            "#senha:riverstone",
            "#password=$x",
            "?token=hunter22",
            "#password=ab",
            "#a",
            "#a_token",
            "&a",
        ] {
            assert_linear(unit, 20_000, |times| {
                let text = format!("{}=x", unit.repeat(times));
                let (found, took) = timed(|| scan(&text));
                assert!(found.len() <= times + 1, "{unit:?}");
                took
            });
        }
        // Many pairs: each value on its own, all masked; few: the first one
        // takes the rest of the word, as before.
        let a = "[secret: a password or token assigned to a name]";
        assert_eq!(
            mask(&"#password=hunter22".repeat(MANY_PAIRS + 2)),
            format!("#password={a}").repeat(MANY_PAIRS + 2)
        );
        assert_eq!(mask("password=a&b#pwd=hunter22"), format!("password={a}"));
    }

    /// #691, the review of 27c7322: each container of a line looked for the
    /// first character past the spaces left, again at each: a line of many
    /// list items one in the other (`1. 1. …`) and a line after it with as
    /// many spaces cost the square of their number; so did a line of many
    /// bullets (`- - … x`), each looking for a thematic break to its end.
    #[test]
    fn many_containers_on_a_line_take_linear_time() {
        type Make = fn(usize) -> String;
        let texts: [Make; 4] = [
            |times| format!("{}a\n{}b `c` d", "1. ".repeat(times), " ".repeat(3 * times)),
            |times| {
                format!(
                    "{}a\n{}\n{}b",
                    "1. ".repeat(times),
                    " ".repeat(3 * times),
                    " ".repeat(3 * times)
                )
            },
            |times| format!("{}a `b` c", "- ".repeat(times)),
            |times| format!("{}a `b` c", "* ".repeat(times)),
        ];
        for (i, make) in texts.into_iter().enumerate() {
            assert_linear(&format!("text {i}"), 20_000, |times| {
                let text = make(times);
                let (runs, took) = timed(|| closed_runs(&text));
                assert!(!runs.is_empty() || !text.contains('`'), "{runs:?}");
                took
            });
        }
        // Read as before: the line of spaces goes on in all the items, with
        // the span in its paragraph; bullets one in the other, and a
        // thematic break.
        assert_eq!(closed_runs("1. 1. a\n      b `c` d"), vec![16]);
        assert_eq!(closed_runs("- - - a `b` c"), vec![8]);
        assert_eq!(closed_runs("- - -\na `b` c"), vec![8]);
    }

    /// #691, the review of 2fdbee7: a blank line went on with each item
    /// that holds something one by one, and many items one in the other,
    /// then as many blank lines, cost the square of their number (8
    /// thousand of each took 3.3 s in a debug build, and take some 40 ms
    /// now). Past where the line is blank with no column left, the items
    /// that hold something go on with it at once ([`Blocks`]).
    #[test]
    fn many_blank_lines_after_many_containers_take_linear_time() {
        type Make = fn(usize) -> String;
        let texts: [Make; 4] = [
            |times| format!("{}a `b`\n{}c `d`", "1. ".repeat(times), "\n".repeat(times)),
            |times| {
                format!(
                    "> {}a `b`\n{}> c `d`",
                    "- ".repeat(times),
                    ">\n".repeat(times)
                )
            },
            |times| format!("{}\n{}a `b`", "1. ".repeat(times), " \n".repeat(times)),
            |times| format!("{}~~~\n{}a `b`", "- ".repeat(times), "\n".repeat(times)),
        ];
        for (i, make) in texts.into_iter().enumerate() {
            assert_linear(&format!("text {i}"), 20_000, |times| {
                let text = make(times);
                let (runs, took) = timed(|| closed_runs(&text));
                assert!(!runs.is_empty(), "{runs:?}");
                took
            });
        }
        // Read as before: the blank lines go on in the items that hold
        // something, and close one that holds nothing, and those after it.
        assert_eq!(closed_runs("- a `b\n\n  c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("> - a `b\n>\n> - c` d"), Vec::<usize>::new());
        assert_eq!(closed_runs("- - a\n\n    b `c` d"), vec![13]);
        assert_eq!(closed_runs("- \n\n  a `b`"), vec![8]);
        assert_eq!(closed_runs("- - \n\n  a `b`"), vec![10]);
    }

    /// #691, the review of 27c7322: in a quote of prose, a quote before a
    /// space closed it, even after a sign a value follows: of `say "{user:
    /// bob, password: " !…"}`, a password in quotes with a space first, the
    /// `{` was dropped, and the password of letters went as prose. After
    /// `:`, `=`, `,`, `(` or `[` and maybe spaces, a quote opens a string
    /// before a space too ([`opens`]).
    #[test]
    fn a_quote_after_a_sign_opens_a_string_before_a_space() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "say \"{user: bob, password: \" !riverstone\"}",
                format!("say \"{{user: bob, password: \" {a}\"}}"),
            ),
            (
                "say \"{user: bob, password:\" river stone\", port: 5432}",
                format!("say \"{{user: bob, password:\" {a}\", port: 5432}}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        // Not after another sign: the quote of prose closes.
        let text = "Type \"{ \" and then the user, password: \"Required\"";
        assert!(refuse("the title", text).is_ok(), "{text:?}");
        assert!(opens(' ', ':', Some(' '), true));
        assert!(opens(',', ',', Some('\t'), true));
        assert!(!opens(' ', '{', Some(' '), true));
        assert!(!opens(' ', ':', Some('\n'), true));
        assert!(!opens(' ', ':', None, true));
    }

    /// #691, the review of 2fdbee7: the sign before a quote counted out of
    /// a mapping too, and of `the 'Config: ' {password: "…", port: 5432}
    /// but isn't active` the quote after `: ` stood open past the mapping,
    /// held its braces and dropped them at the apostrophe of `isn't`, which
    /// closed it: the password of letters went as prose. So it did after `:`
    /// with no space, before a sign (`'Config:'.`) and after `=` or `(`. Out
    /// of a mapping in the quote of prose, that quote closes it ([`opens`]).
    #[test]
    fn a_quote_after_a_sign_out_of_a_mapping_closes_a_quote_of_prose() {
        let a = "[secret: a password or token assigned to a name]";
        for (quoted, prose) in [
            ("'Config: '", "but isn't active"),
            ("'Config:'", "but isn't active"),
            ("'Config:',", "but isn't active"),
            ("'Config:'.", "but isn't active"),
            ("'user=' or", "it isn't active"),
            ("'(' and", "it isn't active"),
        ] {
            let text = format!("The {quoted} {{password: \"riverstone\", port: 5432}} {prose}");
            let want = format!("The {quoted} {{password: \"{a}\", port: 5432}} {prose}");
            assert_eq!(mask(&text), want, "{text:?}");
            assert!(refuse("the body", &text).is_err(), "{text:?}");
        }
        // In double quotes, closed by the inches of `5"`.
        let text = "The \"Config: \" {password: 'riverstone', port: 5432} on the 5\" screen";
        let want = format!("The \"Config: \" {{password: '{a}', port: 5432}} on the 5\" screen");
        assert_eq!(mask(text), want, "{text:?}");
        // In a mapping in it, the quote after the sign opens a string, as
        // before, also once the braces before it closed and opened again.
        let text = "say \"{a: {b: 1}, password: \" riverstone\"}";
        assert_eq!(
            mask(text),
            format!("say \"{{a: {{b: 1}}, password: \" {a}\"}}")
        );
        assert!(!opens(' ', ':', Some(' '), false));
        assert!(!opens(':', ':', Some(' '), false));
        assert!(!opens(':', ':', Some('.'), false));
        for (braces, depth) in [("{}", 0), ("}}{}", 0), ("}{{}", 1)] {
            let mut held = Held::default();
            for (at, c) in braces.char_indices() {
                held.brace(at, c);
            }
            assert_eq!(held.depth, depth, "{braces:?}");
        }
    }

    /// #691, the review of 1c4741f: in a quote of prose, a quote after a
    /// space before a sign opened a string out of a mapping too, and of
    /// `The 'Config: ', followed by {password: "…", port: 5432} isn't
    /// active` the quote after `: ` stood open past the mapping, held its
    /// braces and dropped them at the apostrophe of `isn't`, which closed
    /// it: the password of letters went as prose. The test before had the
    /// space and the sign after the quote apart, not together. Out of a
    /// mapping in the quote of prose, such a quote closes it ([`opens`]),
    /// and the mapping after it stands open past an apostrophe in it.
    #[test]
    fn a_quote_after_a_space_before_a_sign_out_of_a_mapping_closes_a_quote_of_prose() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The 'Config: ', followed by {password: \"riverstone\", port: 5432} isn't active",
            "The 'Config: '. Then {password: \"riverstone\", port: 5432} isn't active",
            "The 'Config: '; then {password: \"riverstone\", port: 5432} isn't active",
            "The ('Config: ') with {password: \"riverstone\", port: 5432} isn't active",
            "The 'Config: ', followed by {user: bob, it's on, password: \"riverstone\"}",
            "The \"Config: \", then {password: 'riverstone', port: 5432} on the 5\" screen",
            "The \"user= \", then {password: 'riverstone', port: 5432} on the 5\" screen",
            "The \"Config: \", then {user: bob, the 5\" one, password: 'riverstone'}",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        assert!(!opens(' ', ':', Some(','), false));
        assert!(!opens(' ', 'a', Some('!'), false));
        assert!(opens(' ', ':', Some(','), true));
        assert!(opens(' ', 'a', Some('b'), false));
    }

    /// #691, the review of 1c4741f: the braces of a quote of prose that
    /// closed were dropped, and of `The log printed "{password: '…'}",
    /// before restarting` the mapping in it was not read as one: the
    /// password of letters went as prose, whatever came after the quote.
    /// They count in it, from where they are, and those it left open close
    /// with it ([`depths`]): a label of a form after it is no entry.
    #[test]
    fn the_braces_of_a_quote_of_prose_count_in_it() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The log printed \"{password: 'riverstone'}\", before restarting",
            "The log printed \"{password: 'riverstone'}\" before restarting",
            "The log printed '{password: \"riverstone\"}'. Then it stopped",
            "He wrote \"{user: bob, password: 'river stone', port: 5432}\" twice",
            // In a code span, closed in it or with it.
            "see `\"{password: 'riverstone'}\"` here",
            "see `\"{password: 'riverstone'}` here",
        ] {
            let want = text.replace("riverstone", a).replace("river stone", a);
            assert_eq!(mask(text), want, "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            "Type \"{\" or \"}\", then the user, password: \"Required\"",
            "Type '{', then the user, password: \"Required\"",
            "see `\"{` then, password: \"Required\"",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        assert_eq!(depths("a \"{b}\" c").depths, vec![(3, 1), (5, 0)]);
        assert_eq!(depths("a \"{b\" c").depths, vec![(3, 1), (5, 0)]);
    }

    /// #691, the review of e3ffb76: in a quote of prose, a brace in a string
    /// of a mapping in it, in the other quotes, counted, and of `"{note:
    /// '}', password: '…'}"` the password of letters went as prose. Such a
    /// string has its own braces ([`Held::quote`]).
    #[test]
    fn a_string_in_a_mapping_in_a_quote_of_prose_has_its_own_braces() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The log says \"Config: \", '{', then \"{note: '}', password: 'riverstone'}\", before restart",
            "The log printed \"{note: '}', password: 'riverstone'}\", before restart",
            "The log printed '{note: \"}\", password: \"riverstone\"}', before restart",
            "The log printed \"{note: 'a } b', on: '}}', password: 'riverstone', port: 5432}\" twice",
            "The log printed \"{note: 'say \"}\" x', password: 'riverstone'}\", before restart",
            // The quote of prose does not close.
            "The log printed \"{note: '}', password: 'riverstone'}, before restart",
            // An apostrophe opens no string, nor does a quote out of a
            // mapping; a stray one leaves the braces after it.
            "The log printed \"{note: it's {a: 1}, password: 'riverstone'}\" twice",
            "He said \"'tis {password: 'riverstone'}\" twice",
            "see `\"{note: '}', password: 'riverstone'}\"` here",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        assert_eq!(depths("\"{a '}' b}\"").depths, vec![(1, 1), (9, 0)]);
        assert_eq!(depths("\"{a '} b\"").depths, vec![(1, 1), (5, 0)]);
    }

    /// #691, the review of e3ffb76: a `{` that prose in quotes only names
    /// made an entry of the label after a comma in the same quotes, and
    /// `"Press { to expand, Password: 'Required', then click Save"` was
    /// refused. Left open in a quote that closes, it counts for nothing
    /// ([`named_brace`]); a mapping cut short there still counts.
    #[test]
    fn a_brace_that_prose_in_quotes_names_opens_no_mapping() {
        for text in [
            "The UI says \"Press { to expand, Password: 'Required', then click Save\".",
            "The UI says 'Press { to expand, Password: \"Required\", then click Save'.",
            "The UI says \"Press {, then the user, password: 'Required', then Save\".",
            "The UI says \"Press '{' to expand, password: 'Required', then Save\".",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The log printed \"{user: bob, password: 'riverstone', po...\" and stopped",
            "The log printed \"{user, password: 'riverstone', po...\" and stopped",
            "The log printed \"{password: 'riverstone', po...\" and stopped",
            "The log printed \"{'user': 1, password: 'riverstone', po...\" and stopped",
            "It says \"Press { to expand, {user: bob, password: 'riverstone'}\" there",
            "It says \"'{' or {password: 'riverstone', port: 5432}\" there",
            "It says \"'{' or {note: '}', password: 'riverstone', po...\" there",
            "It says \"Press { to expand, {user: bob, password: 'riverstone', po...\" there",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
    }

    /// #691, the review of 4d10376: the `{` of a mapping cut short after more
    /// than one word was dropped as one prose names, and the quote in a
    /// regular expression opened a string, which took a `{` or a `}` after
    /// it: passwords of letters went as prose, and a label after the mapping
    /// was refused as an entry ([`named_brace`], [`regex_end`]).
    #[test]
    fn a_mapping_in_a_quote_of_prose_may_start_with_dots_and_hold_a_regex() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The log printed \"{... defaults, password: 'riverstone', por...\" and stopped",
            "The log printed \"{ ... defaults, password: 'riverstone', por...\" and stopped",
            "The log printed \"dump { ... defaults, password: 'riverstone', por...\" and stopped",
            "The log printed \"{ first name, password: 'riverstone', por...\" and stopped",
            "The log printed \"{pattern: /'/, nested: {note: 'ok'}, password: 'riverstone'}\", before restart",
            "The log printed '{pattern: /\"/, nested: {note: \"ok\"}, password: \"riverstone\"}', before restart",
            "The log printed \"{pattern: /[/'}]/gi, nested: {note: 'ok'}, password: 'riverstone'}\" twice",
            "The log printed \"{pattern: /}/, password: 'riverstone', port: 5432}\" twice",
            "{pattern: /}/, password: 'riverstone', port: 5432}",
            // Paths are no regular expressions.
            "The log printed \"{dir: /tmp, other: {dir: /, password: 'riverstone'}}\" twice",
            "The log printed \"{dir: /, other: {dir: /, password: 'riverstone'}}\" twice",
            "The log printed \"{dir: /etc/hosts, note: '}', b: /srv/g, password: 'riverstone'}\" twice",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            "The UI says \"Use {pattern: /'/}, Password: 'Required', then click Save\".",
            "The UI says 'Use {pattern: /\"/}, Password: \"Required\", then click Save'.",
            "The UI says \"Use {pattern: /{/}, Password: 'Required', then click Save\".",
            "Use {pattern: /'/}, Password: 'Required', then click Save.",
            "The UI says \"Press { (left brace) to expand, Password: 'Required', then Save\".",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
    }

    /// #691, the review of a50fa4b: a path out of quotes was read as a regular
    /// expression up to a `/` in a string of a later field, whose `}` closed
    /// the mapping, and a password of letters went as prose ([`regex_end`]).
    #[test]
    fn a_path_before_a_string_with_a_slash_is_no_regex() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "{dir: /tmp, note: 'x / }', password: 'riverstone'}",
            "{route: /users, help: 'GET / returns }', password: 'riverstone'}",
            "{route: /users, help: 'GET/ returns }', password: 'riverstone'}",
            "{dir: /tmp, user, 'note': 'x/, }', password: 'riverstone'}",
            "{dir: /tmp,note:'x / }', password: 'riverstone'}",
            "{dirs: [/tmp, 'x / }'], password: 'riverstone'}",
            "{cmd: /run 'x/ }', password: 'riverstone'}",
            "The log printed \"{dir: /tmp, note: 'x / }', password: 'riverstone'}\", before",
            "The log printed '{dir: /tmp, note: \"x / }\", password: \"riverstone\"}', before",
            // Still regular expressions.
            "{pattern: /^\\d{1,3}:'/, nested: {note: 'ok'}, password: 'riverstone'}",
            "{pattern: /a, (?:b)'/, nested: {note: 'ok'}, password: 'riverstone'}",
            "{pattern: /[, ':]}/, password: 'riverstone', port: 5432}",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
    }

    /// #691, the review of a50fa4b: a `{` that prose names at the start of a
    /// quote, or after a sign, opened a mapping, and the label after the
    /// comma was refused ([`named_brace`]).
    #[test]
    fn a_brace_named_at_the_start_of_a_quote_opens_no_mapping() {
        for text in [
            "The UI says \"{ to expand, Password: 'Required', then click Save\".",
            "The UI says '{ to expand, Password: \"Required\", then click Save'.",
            "The UI says \"{ (left brace) to expand, Password: 'Required', then Save\".",
            "The UI says \"Hint: { to expand, Password: 'Required', then click Save\".",
            "The UI says \"({ to expand, Password: 'Required', then click Save)\".",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The log printed \"{ first name, password: 'riverstone', por…\" and stopped",
            "The log printed \"{ ... defaults, password: 'riverstone', por\" and stopped",
            "The log printed \"{ user, password: 'riverstone', por\" and stopped",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        }
    }

    /// #718: in a mapping in single quotes of prose, an apostrophe closed the
    /// quote and the mapping with it, and of `'{user: bob, it's on, password:
    /// "…"}'` the password of letters went as prose ([`apostrophe`]).
    #[test]
    fn an_apostrophe_in_a_mapping_closes_no_quote_of_prose() {
        let a = "[secret: a password or token assigned to a name]";
        for text in [
            "The log printed '{user: bob, it's on, password: \"riverstone\"}', before",
            "The log printed '{note: \"it's } on\", password: \"riverstone\"}', before",
            "The log printed '{user: bob, it's on, password: \"riverstone\", po...' and stopped",
            // #746: a `}` in the string, then the apostrophe.
            "The log printed '{note: \"a } it's on\", password: \"riverstone\"}', before",
            "The log printed '{note: \"}} it's on\", password: \"riverstone\"}, before",
            "The log printed '{a: {note: \"}} it's\"}, password: \"riverstone\"}' twice",
            "The 'Config: ' {note: \"a } it's on\", password: \"riverstone\"} isn't active",
            "The 'Config: ', followed by {note: \"} it's\", password: \"riverstone\"}",
            "It says '{note: \"} it's\"}' and isn't {user: bob, password: \"riverstone\"}",
            "The log printed '{user: bob, it's on, password: \"riverstone\"}, before",
            "The log printed '{a: {it's: 1}, isn't: 2, password: \"riverstone\"}' twice",
            // Out of a mapping it closes the quote, or one after it.
            "The 'Config: ' {user: bob, it's on, password: \"riverstone\"} isn't active",
            "The 'Config: ', followed by {user: bob, it's on, password: \"riverstone\"}",
            "It says '{a: 1}' and isn't {user: bob, it's on, password: \"riverstone\"}",
        ] {
            assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
            assert!(refuse("the body", text).is_err(), "{text:?}");
        }
        for text in [
            // The quote still closes, and the braces in it.
            "Type '{user: it's', then the user, password: \"Required\"",
            "It's '{it's: 1}', then the user, password: \"Required\"",
            "Type '{note: \"} it's\"}', then the user, password: \"Required\"",
            // A `{` that prose names before a word with an apostrophe.
            "The UI says 'Press { if it isn't open, Password: \"Required\", then Save'.",
            "The UI says \"Press { if it isn't open, Password: 'Required', then Save\".",
        ] {
            assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
            assert!(refuse("the title", text).is_ok(), "{text:?}");
        }
    }

    /// #691: the strings and the braces in a quote of prose are read once
    /// each, however many.
    #[test]
    fn many_strings_in_a_quote_of_prose_take_linear_time() {
        for unit in ["'}' ", "{a ", "{a, 'b' ", "{ a b, ", "a: /b ", "{ a's "] {
            assert_linear(unit, 100_000, |times| {
                let text = format!("say \"{{x: {}\" password: \"Required\"", unit.repeat(times));
                timed(|| depths(&text)).1
            });
        }
    }

    /// #691, the review of df63ddd: at each value found, the private keys
    /// were looked for in all that was found before it: a text of many
    /// secrets (a `{` and many lines with a field and a password in quotes)
    /// cost the square of their number. The time test before had only texts
    /// with none. Measured in a debug build: 40 thousand took 6.5 s before
    /// and 60 thousand 11.4 s (the square growing); 80 thousand take some
    /// 2.5 s now. The review of c050453: nor did it have private keys, each
    /// looked for at a value (by halves then, at once now), with an
    /// assignment after it; nor code spans of many lines. 40 thousand of
    /// those with a private key take some 3 s (the line is longer).
    #[test]
    fn many_secrets_are_found_in_linear_time() {
        let pem = "-----BEGIN PRIVATE KEY-----\\nMIIEvAIBADANSyntheticKeyMaterial0\\n\
                   -----END PRIVATE KEY-----\\n";
        // Each unit, the secrets in it, and how many times it is written.
        for (unit, each, times) in [
            (
                "  user: bob, password: \"riverstone\",\n".to_owned(),
                1,
                40_000,
            ),
            (
                "  password: \"riverstone\", port: 5432\n".to_owned(),
                1,
                40_000,
            ),
            ("password=hunter22 ".to_owned(), 1, 40_000),
            ("\"token\": \"riverstone\", ".to_owned(), 1, 40_000),
            (
                format!("  \"private_key\": \"{pem}\", password=hunter22,\n"),
                2,
                20_000,
            ),
            (
                format!("{}token=hunter22\n", pem.replace("\\n", "\n")),
                2,
                20_000,
            ),
            (
                "  ``{x,\n  password: \"riverstone\", port: 5432}``\n".to_owned(),
                1,
                40_000,
            ),
        ] {
            assert_linear(&unit, times, |times| {
                let text = format!("{{\n{}}}", unit.repeat(times));
                let (found, took) = timed(|| scan(&text));
                assert_eq!(found.len(), times * each, "{unit:?}");
                if unit.contains("-----BEGIN") {
                    let keys = found.iter().filter(|s| s.kind == PRIVATE_KEY).count();
                    assert_eq!(keys, times, "{unit:?}");
                }
                took
            });
        }
    }

    /// #691, the review of 7c6645a: [`mask_cut`] masks a key across the
    /// cut whole, and reads only the start of a text of any size, ended
    /// before a delimiter: with many assignments the detector's cost grows
    /// faster than the text, and masking a whole error page to keep 200
    /// characters of it held a return past its time limit.
    #[test]
    fn mask_cut_reads_only_the_start() {
        // A key across the cut: masked whole, then cut.
        let text = format!("{} {GH} and more", "x".repeat(190));
        let cut = mask_cut(&text, 200);
        assert!(!cut.contains("ghp_"), "{cut}");
        assert!(cut.ends_with(" [secret: …"), "{cut}");
        // Short: as cut of mask, in one line.
        assert_eq!(
            mask_cut("bad\n  password=hunter22  ", 200),
            "bad password=[secret: a password or token assigned to a name]"
        );
        assert_eq!(mask_cut("", 200), "");
        // What is read ends after a space or a quote: no word cut in two.
        assert_eq!(head("abc def ghi", 6), ("abc ", true));
        assert_eq!(head("abc def ghi", 7), ("abc def", false));
        assert_eq!(head("abc def", 7), ("abc def", false));
        assert_eq!(head("abcdefghij", 4), ("", true));
        assert_eq!(head("çãoçãoção x", 9), ("çãoçãoção", false));
        assert_eq!(head("ab \"cdefgh", 6), ("ab \"", true));
        // A key at the end of what is read is not cut into a piece that no
        // longer reads as one: the word goes, or stays whole.
        let edge = format!("{} {GH}", "y".repeat(CUT_MARGIN + 200 - 10));
        assert_eq!(
            head(&edge, CUT_MARGIN + 200),
            (format!("{} ", "y".repeat(CUT_MARGIN + 190)).as_str(), true)
        );
        // A page of many assignments: only its start goes to the detector,
        // told by how much it was given, not by a clock (#752: two short
        // runs of some 10 ms against another failed on a busy machine).
        let page = "password=hunter22 ".repeat(10_000);
        SCANNED.set(0);
        mask_cut(&page, 200);
        let read = SCANNED.get();
        assert!((200..=CUT_MARGIN + 200).contains(&read), "{read}");
        let cut = mask_cut(&page, 200);
        assert!(!cut.contains("hunter22"), "{cut}");
        assert!(
            cut.starts_with("password=[secret: a password or token assigned to a name] ")
                && cut.ends_with('…')
                && cut.chars().count() == 201,
            "{cut}"
        );
    }

    /// #691, the review of 396484c: a word longer than what [`mask_cut`]
    /// reads is never shown in part. The password of a URL whose `@` came
    /// past what was read went as it was, for want of the `@`; now what was
    /// read of the word is masked, also when it is all that was read.
    #[test]
    fn mask_cut_never_shows_a_word_read_in_part() {
        let unread = "[secret: a word too long to check]";
        let long = "x".repeat(CUT_MARGIN + 300);
        let url = format!("postgres://admin:hunter22{long}@db.example.com/app");
        assert_eq!(mask_cut(&url, 200), unread);
        assert_eq!(
            mask_cut(&format!("connecting to {url} failed"), 200),
            format!("connecting to {unread}")
        );
        assert_eq!(
            mask_cut(&format!("bad url \"{url}\""), 200),
            format!("bad url \"{unread}")
        );
        // Whole, the same URL is masked as it always was.
        assert_eq!(
            mask_cut("postgres://admin:hunter22@db/app", 200),
            "postgres://admin:[secret: a password in a URL]@db/app"
        );
        // A value goes on across the delimiters that are no space nor
        // quote, so what is read does not stop at one (cut there,
        // `hunter22(` would read as a call, which is code).
        let call = format!("password=hunter22({long})");
        assert!(!mask_cut(&call, 200).contains("hunter22"));
        assert_eq!(mask_cut(&format!("a {call}"), 200), format!("a {unread}"));
        // A value in quotes cut where it was read is masked up to there.
        let quoted = format!(
            "password: \"correct horse battery {}\"",
            "staple ".repeat(400)
        );
        let cut = mask_cut(&quoted, 200);
        assert!(cut.starts_with("password: \"[secret: "), "{cut}");
        assert!(!cut.contains("horse"), "{cut}");
        // What was read whole is shown as before: the word not read whole
        // is masked past the cut, where nothing is shown.
        let page = format!("{} {long}", "word ".repeat(1000));
        let cut = mask_cut(&page, 200);
        assert_eq!(cut, format!("{}…", "word ".repeat(40)));
    }

    /// #691, the review of 396484c: [`mask_cut_with`] masks the value it is
    /// given (a key of no shape the detector knows) in the text as it came,
    /// with the detector's secrets: masked first, the rest of a password
    /// that began with it read as text after a mask, and was shown.
    #[test]
    fn mask_cut_with_masks_a_value_with_the_secrets_around_it() {
        const KEY: &str = "tsk-riverstone-meadowlark-quartz-91";
        const KIND: &str = "the service's key";
        let with = |t: &str| mask_cut_with(t, 200, KEY, KIND);
        assert_eq!(
            with(&format!("Bearer {KEY} and {KEY}.")),
            "Bearer [secret: the service's key] and [secret: the service's key]."
        );
        for text in [
            format!("{{\"password\": \"{KEY}hunter22\"}}"),
            format!("password={KEY}hunter22 next"),
            format!("password: {KEY}hunter22"),
            format!("{{\"password\": \"hunter22{KEY}\"}}"),
        ] {
            let cut = with(&text);
            assert!(!cut.contains("hunter22"), "{text}: {cut}");
            assert!(!cut.contains("riverstone"), "{text}: {cut}");
            assert_eq!(cut.matches(MASK_PREFIX).count(), 1, "{text}: {cut}");
        }
        assert_eq!(
            with(&format!("password={KEY}hunter22 next")),
            "password=[secret: a password or token assigned to a name] next"
        );
        // Past the cut, as the detector's secrets: masked whole first.
        let cut = with(&format!("{} {KEY}", "x".repeat(190)));
        assert!(
            !cut.contains("riverstone") && cut.ends_with(" [secret: …"),
            "{cut}"
        );
        // Nothing given, nothing more masked.
        assert_eq!(mask_cut_with("a key here", 200, "", KIND), "a key here");
    }

    /// #691, the review of e8c3a09: the value was looked for only as it
    /// is, and an echo in JSON of one with a `\` went as it was; and one of
    /// a character was masked at each time it was written, the text made of
    /// masks before the cut. It is masked as JSON writes it too, and a value
    /// of fewer than 4 characters only where it stands apart.
    #[test]
    fn mask_cut_with_masks_a_value_as_json_writes_it_and_a_short_one_apart() {
        const KIND: &str = "the key";
        let k = "[secret: the key]";
        let with = |t: &str, v: &str| mask_cut_with(t, 200, v, KIND);
        // As JSON writes it in a string.
        for (value, text) in [
            (r"k\9", r#"{"auth": "Bearer k\\9"}"#),
            (r#"k"9"#, r#"{"auth": "Bearer k\"9"}"#),
            (
                "tsk/river\\stone",
                r#"{"auth": "Bearer tsk\/river\\stone"}"#,
            ),
            ("tsk/river\\stone", r#"{"auth": "Bearer tsk/river\\stone"}"#),
            ("chave-ção-9", r#"{"auth": "Bearer chave-\u00e7\u00e3o-9"}"#),
            ("tab\there", r#"{"auth": "Bearer tab\there"}"#),
        ] {
            assert_eq!(
                with(text, value),
                format!(r#"{{"auth": "Bearer {k}"}}"#),
                "{value:?}"
            );
        }
        assert_eq!(with(r"k\9 as sent", r"k\9"), format!("{k} as sent"));
        // A short one stands apart: its letters in the text's words are not
        // it, and what the text says is kept.
        assert_eq!(
            with("Expected a string at line 1, column 7: a", "a"),
            format!("Expected {k} string at line 1, column 7: {k}")
        );
        assert_eq!(
            with("bad key k9, as in Bearer k9!", "k9"),
            format!("bad key {k}, as in Bearer {k}!")
        );
        assert_eq!(with("ok9 k9k k9", "k9"), format!("ok9 k9k {k}"));
        assert_eq!(with("\"x\"", "x"), format!("\"{k}\""));
        // From 4 characters on, inside words too.
        assert_eq!(with("tokenabc1ok", "abc1"), format!("token{k}ok"));
        // Nothing given, or only spaces trimmed away by the caller.
        assert_eq!(
            with("bad password=hunter22", ""),
            "bad password=[secret: a password or token assigned to a name]"
        );
    }

    /// #691, the review of df63ddd: a value of fewer than 4 characters
    /// right after a line break that JSON writes `\n` was seen after the
    /// `n`, a letter, and went as it was. The letter or the digit that ends
    /// an escape of JSON is the escape's: after it the value stands apart.
    #[test]
    fn a_short_value_after_an_escape_of_json_stands_apart() {
        const KIND: &str = "the key";
        let k = "[secret: the key]";
        let with = |t: &str, v: &str| mask_cut_with(t, 200, v, KIND);
        for (value, text, want) in [
            (
                "k9",
                r#"{"detail": "bad key:\nk9"}"#,
                format!(r#"{{"detail": "bad key:\n{k}"}}"#),
            ),
            ("abc", r#""a\r\nabc""#, format!(r#""a\r\n{k}""#)),
            (
                "k9",
                r#""\tk9, \bk9, \fk9""#,
                format!(r#""\t{k}, \b{k}, \f{k}""#),
            ),
            ("k9", r#""ç\u00e7k9""#, format!(r#""ç\u00e7{k}""#)),
            ("k9", r#""\u00BFk9""#, format!(r#""\u00BF{k}""#)),
            // A JSON string inside another doubles the backslash.
            ("k9", r#""line\\nk9""#, format!(r#""line\\n{k}""#)),
        ] {
            assert_eq!(with(text, value), want, "{text}");
        }
        // Still not inside a word: a letter that ends no escape, or one
        // after the value.
        for text in [r"ank9", r"\nk9x", r"\u00ek9", r"\xk9", r"nk9"] {
            assert_eq!(with(text, "k9"), text, "{text}");
        }
        assert!(ends_escape(r"\n") && ends_escape(r"a\\t") && ends_escape(r"\u001b"));
        assert!(!ends_escape("n") && !ends_escape(r"\u01b") && !ends_escape(r"\x"));
    }

    /// #691, the review of c050453: of `\nnn`, `match_indices` gave the
    /// value `nn` only at the `n` of the escape, where it does not stand
    /// apart, and skipped the one after it, which went as it was. Every
    /// byte it starts at is looked at, where two overlap too.
    #[test]
    fn a_short_value_is_looked_for_where_two_overlap() {
        const KIND: &str = "the key";
        let k = "[secret: the key]";
        let with = |t: &str, v: &str| mask_cut_with(t, 200, v, KIND);
        for (value, text, want) in [
            (
                "nn",
                r#"{"detail": "bad key:\nnn"}"#,
                format!(r#"{{"detail": "bad key:\n{k}"}}"#),
            ),
            ("nnn", r#""a\r\nnnn""#, format!(r#""a\r\n{k}""#)),
            ("tt", r#""\ttt, \\ttt""#, format!(r#""\t{k}, \\t{k}""#)),
            ("bb", r#""\bbb""#, format!(r#""\b{k}""#)),
            // Not only after an escape: the first one is inside a word.
            ("a-a", "ba-a-a here", format!("ba-{k} here")),
        ] {
            assert_eq!(with(text, value), want, "{text}");
        }
        // Inside a word it is still not masked.
        for text in [r"\nnnx", "annn", r"\xnn"] {
            assert_eq!(with(text, "nn"), text, "{text}");
        }
        let all = |t, p| occurrences(t, p).collect::<Vec<_>>();
        assert_eq!(all("aaaa", "aa"), [0, 1, 2]);
        assert_eq!(all("çççx", "çç"), [0, 2]);
        assert_eq!(all("abc", "x"), Vec::<usize>::new());
        assert_eq!(all("abababcab", "abab"), [0, 2]);
        assert_eq!(all("aabaaab", "aab"), [0, 4]);
        assert_eq!(all("ab", "abc"), Vec::<usize>::new());
    }

    /// #691, the review of a131fd3: every place the value starts was kept
    /// before the filter of where it stands apart, and a value of one
    /// character in a long word only of it kept a number for each byte. Each
    /// is given as found: the text is read only as far as the match asked.
    #[test]
    fn the_places_of_a_value_are_given_as_found() {
        let text = "a".repeat(1_000_000);
        let mut found = occurrences(&text, "a");
        assert_eq!(found.next(), Some(0));
        assert_eq!(found.at, 1);
        assert_eq!(found.next(), Some(1));
        assert_eq!(found.at, 2);
        let mut found = occurrences("xxabxab", "ab");
        assert_eq!(found.next(), Some(2));
        assert_eq!(found.at, 4);
        assert_eq!(found.next(), Some(5));
        assert_eq!((found.next(), found.at), (None, 7));
        // In a word only of it, a value of one character never stands apart:
        // nothing is masked, and nothing of it kept.
        let word = format!("see {} there", "k".repeat(100_000));
        assert_eq!(mask_cut_with(&word, 200_000, "k", "the key"), word);
        assert_eq!(
            mask_cut_with("see k there", 200, "k", "the key"),
            "see [secret: the key] there"
        );
    }

    /// #691, the review of 8b1eecf: the value was looked for from each
    /// character on, and each search read it whole again: a value of one
    /// letter repeated, in a text twice as long, cost the square of its
    /// length. It is found in one pass over the text. Measured in a debug
    /// build: of 10 and 20 thousand letters, 1.2 s and 5.2 s before; the
    /// three cases here, of 100 thousand, take under a second now.
    #[test]
    fn a_long_repeated_value_is_looked_for_in_linear_time() {
        const KIND: &str = "the key";
        // The value and the text, for a value of `n` letters.
        type Make = fn(usize) -> (String, String);
        let cases: [(&str, Make); 3] = [
            ("a", |n| ("a".repeat(n), "a".repeat(2 * n))),
            ("ab", |n| ("ab".repeat(n / 2), "ab".repeat(n))),
            ("a, then b", |n| {
                (format!("{}b", "a".repeat(n - 1)), "a".repeat(2 * n))
            }),
        ];
        for (name, make) in cases {
            assert_linear(name, 100_000, |n| {
                let (value, text) = make(n);
                let (out, took) = timed(|| mask_cut_with(&text, 400_000, &value, KIND));
                let want = if text.contains(&value) {
                    "[secret: the key]".to_owned()
                } else {
                    text.clone()
                };
                assert_eq!(out, want, "{name}: {n}");
                took
            });
        }
    }

    #[test]
    fn any_text_is_read_without_panicking() {
        // The value is read in the text past its token (#360): every cut
        // falls between characters, whatever comes around the separator.
        let parts = [
            "token",
            "=",
            ":",
            " ",
            "\"",
            "'",
            "ção",
            "(",
            ")",
            "<",
            "\\",
            "`",
            "\n",
            "&",
            ".",
            "::",
            "abc1234",
            "[secret: a password or token assigned to a name]",
        ];
        let mut text = String::new();
        for a in parts {
            for b in parts {
                for c in parts {
                    for d in parts {
                        text.clear();
                        text.extend([a, b, c, d]);
                        let found = scan(&text);
                        assert!(
                            found.iter().all(|s| s.start < s.end
                                && text.is_char_boundary(s.start)
                                && text.is_char_boundary(s.end)),
                            "{text:?}"
                        );
                        mask(&mask(&text));
                    }
                }
            }
        }
    }

    #[test]
    fn what_an_older_nomd_masked_in_part_is_masked_whole() {
        // #360: before, the mask took the value up to its first space or
        // delimiter and left the rest. Masked again, it is whole, as
        // masking the original is now: the history compared masked (#344)
        // agrees once `verify --fix` runs.
        let a = "[secret: a password or token assigned to a name]";
        let cases = [
            (
                format!(r#"password="{a} horse battery""#),
                r#"password="correct horse battery""#.to_string(),
            ),
            (
                format!("password={a}(Def)123!"),
                "password=abcd(Def)123!".to_string(),
            ),
            (
                format!("PASSWORD={a},efgh"),
                "PASSWORD=abcd,efgh".to_string(),
            ),
            (
                format!(r#"token="{a} [secret: a GitHub token]""#),
                format!(r#"token="Bearer {GH}""#),
            ),
        ];
        for (stored, original) in cases {
            assert_eq!(mask(&stored), mask(&original), "{stored}");
            assert_eq!(scan(&stored).len(), 1, "{stored}");
        }
        // A mask alone, or followed only by what ends the sentence, is done.
        for text in [
            format!(r#"password="{a}""#),
            format!("password={a}"),
            format!("(senha={a}), depois"),
            format!("`password={a}`"),
            format!("?api_key={a}&page=2"),
            format!("x-access-token:{a}"),
            "password=[secret: a pass".to_string(),
            r#""private_key": "[secret: a private key]\n", "x": 1"#.to_string(),
        ] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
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
            // Nor does a secret in it (#498): each pair is masked.
            (
                "https://example.com/hook?password=73519&token=abcd1234&page=2".to_string(),
                format!("https://example.com/hook?password={a}&token={a}&page=2"),
            ),
            (
                "user=bob&pwd=hunter22&api_key=abcd1234efgh".to_string(),
                format!("user=bob&pwd={a}&api_key={a}"),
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
        // The first pair's value is the rest of the word, as before, unless
        // that is the other fields of a form (#498).
        for text in [
            "password=ab&cd#12",
            "password=ab&cd=12",
            "password=hunter22&x&page=2",
        ] {
            assert_eq!(mask(text), format!("password={a}"), "{text}");
        }
        for (text, want) in [
            ("password=hunter22&page=2", format!("password={a}&page=2")),
            (
                "password=hunter22&token=abcd1234&page=2",
                format!("password={a}&token={a}&page=2"),
            ),
            // The padding of base64 is the value's (#498).
            (
                "https://example.com/hook?token=YWJjZDEyMw==&page=2",
                format!("https://example.com/hook?token={a}&page=2"),
            ),
            (
                "https://example.com/hook?token=YWJjZDEyMzQ=",
                format!("https://example.com/hook?token={a}"),
            ),
            (
                r#"{"password":"YWJjZDEyMw=="}"#,
                format!(r#"{{"password":"{a}"}}"#),
            ),
        ] {
            assert_eq!(mask(text), want, "{text}");
            assert!(scan(&want).is_empty(), "{text}");
        }
        for text in [
            "if token== x",
            "token=api_key=",
            "token=self.token=",
            "token=$T=",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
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
    fn assignments_after_a_prefix_with_a_colon() {
        // #690: the name after a `:` of the word, not only its first one.
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            ("config:senha=hunter22", format!("config:senha={a}")),
            ("1:file:password=73519", format!("1:file:password={a}")),
            (
                "app.yml:12:password: hunter2024",
                format!("app.yml:12:password: {a}"),
            ),
            (
                "env:DB_PASSWORD=\"a b c d\"",
                format!("env:DB_PASSWORD=\"{a}\""),
            ),
            ("x:token=abcd1234,y", format!("x:token={a}")),
            // The value ends as that of the pair the `:` is in.
            ("config:password=ab&cd#12", format!("config:password={a}")),
            (
                "config:password=hunter22&page=2",
                format!("config:password={a}&page=2"),
            ),
            (
                "/x?set=db:password=hunter22&page=2",
                format!("/x?set=db:password={a}&page=2"),
            ),
            // Before the next one, and past a placeholder.
            (
                "a:password=hunter22:token=abcd1234",
                format!("a:password={a}:token={a}"),
            ),
            (
                "a:password=$P:token=abcd1234",
                format!("a:password=$P:token={a}"),
            ),
            // The first pair's value is still the rest of the word.
            ("password=ab:token=abcd1234", format!("password={a}")),
            // A port is no scheme; a query keeps its own pairs.
            (
                "http://localhost:8080/cb?access_token=ab#cd&page=2",
                format!("http://localhost:8080/cb?access_token={a}&page=2"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text}");
            assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
            assert!(refuse("the body", text).is_err(), "{text}");
        }
        for text in [
            "use crate:token::decode_hs256;",
            "crate::token=abcd1234",
            "std::env::var",
            "https://example.com/token",
            "https://x.io/a.token=abcd",
            "config:senha=",
            "config:senha=<valor>",
            "config:senha=$SENHA",
            "a:password=:token=",
            "f(x:token=self.token)",
            "auth.rs:12:token: Utf8String",
            "docs.md:3:senha: pede a do dono",
            "limits:max_tokens=1024",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// #739: a prefix in the word of the name, and spaces around the
    /// separator, as in what grep prints.
    #[test]
    fn assignments_with_spaces_after_a_prefix() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                r#"config.py:12:password = "riverstone""#,
                format!(r#"config.py:12:password = "{a}""#),
            ),
            (
                "config.py:12:password = hunter22",
                format!("config.py:12:password = {a}"),
            ),
            (
                "a.php:3:$db_password = 'riverstone';",
                format!("a.php:3:$db_password = '{a}';"),
            ),
            (
                "app.yml:12:password : hunter2024",
                format!("app.yml:12:password : {a}"),
            ),
            (
                r#"C:\app\config.py:12:token= "riverstone""#,
                format!(r#"C:\app\config.py:12:token= "{a}""#),
            ),
            ("a&password = hunter22", format!("a&password = {a}")),
            ("#password = hunter22", format!("#password = {a}")),
            // The pairs of the word are still read.
            (
                "a:password=hunter22:token = abcd1234",
                format!("a:password={a} = {a}"),
            ),
            (
                "a:password=$P:token = abcd1234",
                format!("a:password=$P:token = {a}"),
            ),
        ] {
            assert_eq!(mask(text), want, "{text}");
            assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
            assert!(refuse("the body", text).is_err(), "{text}");
        }
        for text in [
            "auth.rs:12:token = accessToken",
            "auth.rs:12:token = req.header(\"Authorization\")",
            "auth.rs:12:password = input.password",
            "config.py:12:password = os.environ[\"DB_PASSWORD\"]",
            "config.py:12:password = \"$DB_PASSWORD\"",
            "config.py:12:password = ",
            "auth.rs:12:token == abcd1234",
            "docs.md:3:senha : pede a do dono",
            "limits.py:3:max_tokens = 1024",
            "crate::token = abcd1234",
            "https://x.io/a.token = abcd1234",
            "x=token = abcd1234",
            "arn:aws:secretsmanager:us-east-1:123456789012:secret : db-a1B2c3",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// #772: a literal of letters in quotes, in a line of YAML as grep
    /// prints it: its name starts the line, after the place of it.
    #[test]
    fn a_yaml_value_in_quotes_in_what_grep_prints() {
        let a = "[secret: a password or token assigned to a name]";
        for (before, after) in [
            ("app.yml:12:password: \"", "\""),
            ("app.yml:12:password : \"", "\""),
            ("app.yml:12:  password: \"", "\""),
            ("app.yml:12:\tdb_password: '", "' # prod"),
            ("app.yml:12:  - password: \"", "\""),
            ("app.js:12:  password: \"", "\","),
            ("C:\\app\\app.yml:12:password: \"", "\""),
            ("src/app.yml:12:5:  password: \"", "\""),
            ("12:password: \"", "\""),
            ("12:  password: \"", "\""),
            ("found:\n- app.yml:12:  password: \"", "\"\nsee it"),
            ("app.yml:12:{user: bob, password: \"", "\", port: 5432}"),
        ] {
            let text = format!("{before}correct horse{after}");
            let want = format!("{before}{a}{after}");
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
        for text in [
            // The line goes on: a sentence.
            r#"docs.md:3:password: "expired" shows twice"#,
            r#"docs.md:3:the password: "expired""#,
            // A label of a form, as without the prefix.
            r#"docs.md:3:Password: "Required""#,
            r#"docs.md:3:  Password : "Required""#,
            // No place of a line before the name, or not at its start.
            r#"see item 3:12: password: "expired""#,
            r#"docs.md:x:password: "expired""#,
            r#"Login: password: "expired""#,
            r#"docs.md:3:password: "$DB_PASSWORD""#,
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// #772: what comes before a name is read back once, also in a line of
    /// many after a place.
    #[test]
    fn many_names_after_the_place_of_a_line_take_linear_time() {
        for unit in ["a:1:password:\"x y\",", "a:1:1:1:password:'$x':1:"] {
            assert_linear(unit, 40_000, |times| {
                let text = unit.repeat(times);
                timed(|| scan(&text)).1
            });
        }
    }

    /// #750: a word with `#`, `&` or `?` that names a secret as a whole
    /// starts its line or its entry, as before #739; a `=` glued to its value
    /// and `:=` assign as `=` does, after a prefix or not.
    #[test]
    fn assignments_with_spaces_of_a_whole_word_and_other_operators() {
        let a = "[secret: a password or token assigned to a name]";
        for (text, want) in [
            (
                "#db_password : \"riverstone\"",
                format!("#db_password : \"{a}\""),
            ),
            (
                "a&db_password : 'riverstone'",
                format!("a&db_password : '{a}'"),
            ),
            (
                "{x: 1, ?api_token : \"riverstone\"}",
                format!("{{x: 1, ?api_token : \"{a}\"}}"),
            ),
            ("password =hunter22", format!("password ={a}")),
            (
                "config.py:12:password =hunter22",
                format!("config.py:12:password ={a}"),
            ),
            ("password =\"riverstone\"", format!("password =\"{a}\"")),
            ("password := \"riverstone\"", format!("password := \"{a}\"")),
            (
                "main.go:12:password := \"riverstone\"",
                format!("main.go:12:password := \"{a}\""),
            ),
            ("token := hunter22", format!("token := {a}")),
        ] {
            assert_eq!(mask(text), want, "{text}");
            assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        }
        for text in [
            "the a&db_password : \"expired\" field",
            "if token ==abcd1234",
            "token =~ hunter22",
            "token =~hunter22",
            "password => 'riverstone'",
            "password =>hunter22",
            "o token =metade",
            "token := accessToken",
            "token := req.Header.Get(\"X-Token\")",
            "main.go:12:token := os.Getenv(\"TOKEN\")",
            "password :=",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
    }

    /// #750: the `]` of a mask left open was looked for to the end of the
    /// text at each one.
    #[test]
    fn many_masks_left_open_take_linear_time() {
        for unit in ["password=[secret: ", "password = [secret: a "] {
            assert_linear(unit, 40_000, |times| {
                let text = unit.repeat(times);
                let (found, took) = timed(|| scan(&text));
                assert!(found.len() <= times, "{unit:?}");
                took
            });
        }
    }

    #[test]
    fn the_resource_of_an_arn_is_no_assignment() {
        // The review of 938d23b: an ARN names a secret, it does not hold it.
        for text in [
            "arn:aws:secretsmanager:us-east-1:123456789012:secret:prod/db-a1B2c3",
            "arn:aws-us-gov:secretsmanager:us-gov-west-1:123456789012:secret:db-a1B2c3",
            "DB_ARN=arn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3",
            "main.tf:12:arn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3",
            r#"{"Resource":"arn:aws:secretsmanager:*:*:secret:prod/db-a1B2c3"}"#,
            "arn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3:password::",
            "arn:aws:secretsmanager:${AWS::Region}:${AWS::AccountId}:secret:db-a1B2c3",
            "arn:aws:secretsmanager:<region>:123456789012:secret:db-a1B2c3",
            // #742: placeholders with spaces and quotes, and after an escape.
            "arn:aws:secretsmanager:${{ env.AWS_REGION }}:123456789012:secret:db-a1B2c3",
            "arn:aws:secretsmanager:{{ region }}:{{ account }}:secret:db-a1B2c3",
            "arn:aws:secretsmanager:{{ lookup('env', \"REGION\") }}:123456789012:secret:db-a1B2c3",
            "arn:aws:secretsmanager:${self:custom.region, 'us-east-1'}:123456789012:secret:db-a1B2c3",
            "arn:aws:secretsmanager:<your region>:<your account>:secret:db-a1B2c3",
            r"see:\narn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3",
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
            assert!(refuse("the body", text).is_ok(), "{text}");
        }
        // Only that field, only with `:`, only in an ARN.
        for text in [
            "arn:aws:iam::123456789012:role/x:password:hunter2024",
            "arn:aws:iam::123456789012:password=hunter22",
            "arn:password:hunter2024",
            "barn:a:b:c:d:secret:hunter2024",
            "a:b:c:d:e:secret:hunter2024",
            "arn:aws:s3:::x a:secret:hunter2024",
            // A bracket that nothing opens, or opened on another line.
            "arn:aws:x -> y:z:secret:hunter2024",
            "arn:aws:{x\ny}:z:w:secret:hunter2024",
            "arn:aws:x 'y':z:w:secret:hunter2024",
        ] {
            assert_eq!(scan(text).len(), 1, "{text}: {:?}", scan(text));
        }
    }

    /// #690: each value after a prefix ends before the next one, so a word
    /// of many, none a secret, is not read to its end at each.
    #[test]
    fn many_pairs_after_a_colon_take_linear_time() {
        assert_linear("pairs after a colon", 40_000, |times| {
            let text = "a:password=$x".repeat(times);
            let (found, took) = timed(|| scan(&text));
            assert!(found.is_empty());
            took
        });
    }

    #[test]
    fn a_word_in_place_of_the_secret_is_not_one() {
        // #361: the name of a secret, or `pass`, where the value goes, as in
        // the examples of documentation and in code.
        for text in [
            "DATABASE_URL=postgres://user:password@localhost:5432/db",
            "scheme://user:password@host",
            "mysql://root:pass@localhost/app",
            "mysql://root:PASS@localhost/app.",
            "redis://:secret@localhost:6379",
            "https://USER:TOKEN@github.com/o/r.git",
            "https://oauth2:token@gitlab.com/o/r.git",
            "postgresql://admin:senha@db:5432/app",
            "ftp://me:pwd@ftp.example.com/",
            "postgres://u:Password@h/db?password=password",
            "https://u:api-key@h/",
            "amqp://guest:passwd@rabbit:5672/",
            "password=password",
            "PASSWORD=secret",
            "Client(api_key=api_key, token=token, password=pass)",
            r#"{"password": "password", "token": "token"}"#,
        ] {
            assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        }
        // A word with more to it is a password.
        let url = "[secret: a password in a URL]";
        let a = "[secret: a password or token assigned to a name]";
        let cases = [
            (
                "postgres://user:password1@localhost/db".to_string(),
                format!("postgres://user:{url}@localhost/db"),
            ),
            (
                "mysql://root:passw0rd@localhost/app".to_string(),
                format!("mysql://root:{url}@localhost/app"),
            ),
            (
                "redis://:secret22@localhost".to_string(),
                format!("redis://:{url}@localhost"),
            ),
            (
                "https://user:tokens@host/".to_string(),
                format!("https://user:{url}@host/"),
            ),
            ("password=passwords".to_string(), format!("password={a}")),
            ("PASSWORD=supersecret".to_string(), format!("PASSWORD={a}")),
            (
                r#"password = "my password""#.to_string(),
                format!(r#"password = "{a}""#),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(mask(&text), want, "{text}");
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
    }

    #[test]
    fn this_module_s_documentation_holds_no_secret() {
        // #361: the examples of what counts as a secret in the module's
        // documentation are written so as to be none, as a note or a
        // README that cites them.
        let doc = include_str!("secrets.rs")
            .lines()
            .filter_map(|l| l.strip_prefix("//!"))
            .collect::<Vec<_>>()
            .join("\n");
        let found: Vec<&str> = scan(&doc).iter().map(|s| &doc[s.start..s.end]).collect();
        assert!(found.is_empty(), "{found:?}");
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
    fn a_key_is_apart_from_what_delimits_it_and_from_accented_text() {
        // #364: each delimiter of a word, with letters of more than one
        // byte around it: the mask takes the key and nothing else.
        let gh = "[secret: a GitHub token]";
        for d in "\"'`()<>[]{},;| \t\n\r\u{a0}\u{3000}".chars() {
            let text = format!("não é{d}{GH}{d}ção");
            assert_eq!(mask(&text), format!("não é{d}{gh}{d}ção"), "{d:?}");
        }
        // A value with accents is whole, and so is the text around it.
        let a = "[secret: a password or token assigned to a name]";
        assert_eq!(
            mask("a conexão usa senha=coração22 até amanhã"),
            format!("a conexão usa senha={a} até amanhã")
        );
        assert_eq!(
            mask("vá em https://joão:coração22@bd.example.com/é"),
            "vá em https://joão:[secret: a password in a URL]@bd.example.com/é"
        );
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

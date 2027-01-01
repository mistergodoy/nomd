//! Keys known by their prefix and shape, PEM private keys, passwords in URLs,
//! and strings that look random.
//!
//! The formats: Anthropic and OpenAI-style `sk-` keys (20 characters or more
//! of base64url, with a digit but after `sk-ant-`), Helicone's (`sk-` or
//! `pk-helicone-` and four groups of 7) and Langfuse's, which its operator may
//! choose (`sk-lf-` and 8 characters with a digit, or that do not read as
//! words), but no `sk-` key after a name that is none, in any of these shapes
//! (scikit-learn's in the slug of an article, `sk-learn-…`, #483), GitHub
//! (`ghp_`, `github_pat_`...), GitLab (the routable format, with a dot before
//! its version and CRC, too), Slack (also with `xoxe.` before it, when tokens
//! are rotated), AWS access key ids, Google API keys,
//! Stripe, npm, PyPI, SendGrid, JWTs, PEM private keys (also indented, or on
//! one line with its breaks written as `\n`, as in a service account's JSON)
//! and passwords in URLs (`scheme://user:password@host`, also with its slashes
//! written `\/`, #872). A key is found also
//! inside a word: after `=`, `:`, `/`, `@`, `?`, `&`, `#` or `*`
//! (`AWS_ACCESS_KEY_ID=AKIA…`, a token as the user of a URL, `**ghp_…**`),
//! and next to an escape written in two characters, as JSON or a log pasted
//! has it: `\n`, `\r`, `\t`, `\"`, `\/` or `\u0022` (#825), as a folder of
//! a Windows path (`C:\work\ghp_…\x`, #915), or next to a character that a URL
//! writes by its code (`?next=%2Fx%3Ftoken%3Dghp_…%26b`, #924).
//!
//! Long random-looking strings: 40+ characters of base64 or base62 with
//! upper case, lower case and digits, and a high Shannon entropy; inside a
//! word too, cut at the same characters and escapes but `/` (base64 uses it,
//! and a long id in a URL path is not a key), nor after an escape in a
//! Windows path, whose folders may start with its letter (`C:\cache\n…`). A
//! long path with an id in it (`/c/Users/…/<uuid>/tasks`) is none (#871), but
//! for one with a key among its folders.

use std::borrow::Cow;

use super::Secret;
use super::escapes::{ends_escape, escape, without_written_spaces, written_break};
use super::value::placeholder;

/// The kind of a PEM private key.
pub(super) const PRIVATE_KEY: &str = "a private key";

/// Prefixes of ids that look random and are not secrets.
const NOT_SECRET_PREFIXES: &[&str] = &["toolu_", "srvtoolu_", "msg_", "req_", "agent_"];

/// The kind of an `sk-ant-` key.
const ANTHROPIC: &str = "an Anthropic API key";

/// The kind of any other `sk-` key.
const SK: &str = "an API key (sk-)";

/// The kind of a Helicone key that is not an `sk-` one (`pk-helicone-`).
const HELICONE: &str = "a Helicone key";

/// The kind of a Slack token.
const SLACK: &str = "a Slack token";

/// The kind of a long string that looks random ([`random_key`]).
pub(super) const LONG_RANDOM: &str = "a long random-looking string";

/// Names written right after `sk-` that are no key (#483): scikit-learn's
/// (`sk-learn`, which starts the slug of many an article) and those of the
/// SK group's companies that start news slugs (`sk-hynix`, `sk-telecom`,
/// `sk-innovation`). Each has 5 letters or more: with `-` or `_` after it,
/// in any case, it starts fewer than 2 in a billion random bodies.
const SK_NAMES: &[&str] = &["learn", "hynix", "telecom", "innovation"];

/// What Helicone puts between `sk-` or `pk-` and the four groups of its
/// keys, if anything: its name, a region and a kind.
const HELICONE_PARTS: &[&str] = &["helicone", "eu", "cp", "rl"];

/// The kind of key `sk-` and `tail` make, if they make one: the rule before
/// #483, `sk-ant-` and 20 characters or more of base64url, `sk-` and 20 or
/// more with a digit, but for a name that is no key ([`starts_as_name`]): the
/// slug of an article on scikit-learn (`sk-learn-tutorial-2024-intro`), alone
/// or in a URL (#280), is none. Nor is one in any other shape of key after a
/// bare `sk-`: a slug of four words of 7 letters or digits is in the shape of
/// Helicone's older keys (`sk-telecom-network-upgrade-2024_q3`, the review of
/// 0e99d2e). What it lets go is a key whose body starts with a name and `-` or
/// `_`: fewer than 2 in a billion bodies of 20 random characters of base64url,
/// and about 1 in a billion of Helicone's older keys (a first group that is
/// `telecom`, or `learn` or `hynix`, `_` and one character), if their groups
/// are of letters, digits and `_` in any case.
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
        return base64url(rest, 20).then_some(ANTHROPIC);
    }
    if starts_as_name(tail) {
        return None;
    }
    let digit = tail.contains(|c: char| c.is_ascii_digit());
    let langfuse = tail
        .strip_prefix("lf-")
        .is_some_and(|r| base64url(r, 8) && (digit || word_runs(r).is_none()));
    let taken = base64url(tail, 20) && digit;
    (taken || langfuse || helicone(tail)).then_some(SK)
}

/// Whether `rest` is `min` characters or more of base64url.
fn base64url(rest: &str, min: usize) -> bool {
    rest.len() >= min
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Whether `tail`, what follows `sk-`, starts with one of [`SK_NAMES`], in
/// any case (`sk-Learn-Python3-Tutorial`), then `-`, `_` or nothing.
fn starts_as_name(tail: &str) -> bool {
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
pub(super) fn known(t: &str) -> Option<&'static str> {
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
            return base64url(r, 30).then_some("a GitHub token");
        }
    }
    if let Some(r) = after("glpat-") {
        // The routable format (#423) has a dot: 27 characters or more, then
        // 2 of version and 7 of CRC in lowercase base36.
        let routable = r.split_once('.').is_some_and(|(body, tail)| {
            base64url(body, 27)
                && tail.len() == 9
                && tail
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        });
        return (base64url(r, 20) || routable).then_some("a GitLab token");
    }
    // With token rotation on, `xoxe.` goes before the token (#930).
    let slack = after("xoxe.").unwrap_or(t);
    for p in [
        "xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-", "xoxe-", "xwfp-",
    ] {
        if let Some(r) = slack.strip_prefix(p) {
            return base64url(r, 10).then_some(SLACK);
        }
    }
    if let Some(r) = slack.strip_prefix("xapp-") {
        // Its version comes first (`xapp-1-A…`), which the name of a folder
        // or of a project has not (`xapp-frame-python`, #932).
        let versioned = r.split_once('-').is_some_and(|(version, _)| {
            (1..=2).contains(&version.len()) && version.bytes().all(|b| b.is_ascii_digit())
        });
        return (versioned && base64url(r, 10)).then_some(SLACK);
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
        return (r.len() == 35 && base64url(r, 35)).then_some("a Google API key");
    }
    for p in ["sk_live_", "rk_live_", "sk_test_", "rk_test_"] {
        if let Some(r) = after(p) {
            return base64url(r, 16).then_some("a Stripe key");
        }
    }
    if let Some(r) = after("npm_") {
        return (r.len() == 36 && base64url(r, 36)).then_some("an npm token");
    }
    if let Some(r) = after("pypi-") {
        return base64url(r, 50).then_some("a PyPI token");
    }
    if let Some(r) = after("SG.") {
        let parts: Vec<&str> = r.split('.').collect();
        return (parts.len() == 2 && parts.iter().all(|p| base64url(p, 16)))
            .then_some("a SendGrid key");
    }
    if t.starts_with("eyJ") {
        let parts: Vec<&str> = t.split('.').collect();
        return (parts.len() == 3 && t.len() >= 40 && parts.iter().all(|p| base64url(p, 10)))
            .then_some("a JWT");
    }
    None
}

/// Where a word is cut to find a key inside it: after a name
/// (`AWS_ACCESS_KEY_ID=AKIA…`, `GitHub:ghp_…`), in a URL
/// (`https://ghp_…@github.com`, `?token=…&`, `#access_token=…`) or in
/// markdown (`**ghp_…**`).
pub(super) const INNER_SEPS: &[char] = &['=', ':', '/', '@', '?', '&', '#', '*'];

/// [`INNER_SEPS`] but `/`, which base64 uses: where a random-looking string
/// is cut. A long id in a URL path (a Google Docs link) then stays part of
/// the path, whose dots mean it is not a key.
const RANDOM_SEPS: &[char] = &['=', ':', '@', '?', '&', '#', '*'];

/// Known formats between [`INNER_SEPS`] and random-looking strings between
/// [`RANDOM_SEPS`] inside the word `t` at `pos` (#280): what a word that is
/// not a key as a whole holds after a name, in a URL, in markdown or next to
/// a written escape (#825).
///
/// After what reads as an escape in a Windows path ([`Piece::in_path`]),
/// which may be the start of a folder's name, a random-looking string is no
/// key, as in the path of a URL, nor is what reads as the rest of that name
/// ([`folder_slug`]). Any other key is. With one more folder after it, it is
/// in a path even if nothing before says so (`work\tsk-1234-login\src`, #915);
/// a `\b` or `\f` of JSON there is no folder ([`another_folder`]).
///
/// A `\` that starts no escape stays in its piece, as in the folders of a
/// Windows path, so a known format is looked for after each one too (#915:
/// `C:\work\ghp_…\x`), as after a `/`; a random-looking string is not. And
/// the letter of an escape may be the first of a key (`C:\work\npm_…`).
///
/// Nor does a character written by its code cut a piece (`%3D`, #924): only a
/// known format is looked for around it ([`between_codes`]), and a Windows path
/// goes on past it (`C:\my%20files\t…`). A random-looking string there may be
/// an id or a hash, as a link in the query of another often has. The keys next
/// to such a character are given back, apart from `found`: they say nothing of
/// the rest of the word, which may have a key of another shape.
pub(super) fn inside(t: &str, pos: usize, found: &mut Vec<Secret>) -> Vec<Secret> {
    let mut next_to_codes = Vec::new();
    for piece in pieces(t, INNER_SEPS) {
        let mut at = piece.at;
        for name in piece.text.split('\\') {
            let rest = &t[at + name.len()..piece.at + piece.text.len()];
            for (from, run) in between_codes(name) {
                let at = at + from;
                let first = at == piece.at;
                let end = at + run.trim_end_matches(['.', '!']).len();
                // Where the letter of the escape before the name is.
                let letter = at.checked_sub(1).filter(|&letter| {
                    first && t[..at].ends_with(['n', 'r', 't']) && t[..letter].ends_with('\\')
                });
                let more = letter.is_some() && another_folder(rest, piece.in_path);
                let in_path = first && (piece.in_path || more);
                let whole = known(&t[at..end])
                    .filter(|_| !(in_path && folder_slug(&t[at..end], more)))
                    .map(|kind| (at, kind));
                let key = whole.or_else(|| {
                    let letter = letter?;
                    Some((letter, known(&t[letter..end])?))
                });
                if let Some((start, kind)) = key {
                    let to = if run.len() < name.len() {
                        &mut next_to_codes
                    } else {
                        &mut *found
                    };
                    to.push(Secret {
                        start: pos + start,
                        end: pos + end,
                        kind,
                    });
                }
            }
            at += name.len() + 1;
        }
    }
    random_pieces(t, pos, RANDOM_SEPS, found);
    next_to_codes
}

/// The runs of `name` between the characters written by their code in it
/// ([`url_code`]), each with where it starts.
fn between_codes(name: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = Some(0);
    std::iter::from_fn(move || {
        let from = start?;
        let code = name[from..].match_indices('%').find_map(|(at, _)| {
            let at = from + at;
            Some((at, url_code(&name[at..])?))
        });
        start = code.map(|(at, len)| at + len);
        Some((from, &name[from..code.map_or(name.len(), |(at, _)| at)]))
    })
}

/// How long the code that `t` starts with is, if it is one of a URL: `%` and
/// two hex digits (`%3D`), its own `%` written by its code too, once or more,
/// when a URL that has it goes in another (`%253D`).
fn url_code(t: &str) -> Option<usize> {
    let code = |at: usize| {
        let digits = t.as_bytes().get(at..at + 2)?;
        digits.iter().all(u8::is_ascii_hexdigit).then_some(digits)
    };
    let mut at = 1;
    while code(at)? == b"25" && code(at + 2).is_some() {
        at += 2;
    }
    Some(at + 2)
}

/// The random-looking strings of the word `t` at `pos` that go from one
/// written escape to another: base64 with a `=` in the middle, which
/// [`inside`] cuts there, as the whole word is read when it has no escape
/// (#873).
pub(super) fn between_escapes(t: &str, pos: usize, found: &mut Vec<Secret>) {
    random_pieces(t, pos, &[], found);
}

/// The random-looking strings of the word `t` at `pos` between `seps` and the
/// escapes written in it. None after an escape in a Windows path.
fn random_pieces(t: &str, pos: usize, seps: &[char], found: &mut Vec<Secret>) {
    for piece in pieces(t, seps) {
        let trimmed = after_slashes(piece.text);
        let at = piece.at + piece.text.len() - trimmed.len();
        let text = trimmed.trim_end_matches(['/', '\\', '.', '!']);
        if !piece.in_path && random_key(&plain_slashes(text)) {
            found.push(Secret {
                start: pos + at,
                end: pos + at + text.len(),
                kind: LONG_RANDOM,
            });
        }
    }
}

/// Names of folders that start with the letter of `\b` or `\f`, which
/// [`another_folder`] would take for the escape.
const B_F_FOLDERS: &[&str] = &[
    "backend",
    "backup",
    "backups",
    "base",
    "bench",
    "benches",
    "bin",
    "blog",
    "bootstrap",
    "build",
    "bundle",
    "features",
    "files",
    "fixtures",
    "fonts",
    "forms",
    "frontend",
    "functions",
];

/// Whether `rest`, what follows a name up to the end of its piece, goes on to
/// another folder or a file of a path, and not to a `\b` or `\f` of JSON,
/// which [`written_break`] leaves in the piece (#915: a key between a `\n` and
/// a `\f`). After one of these letters it is a folder only if its name is a
/// common one ([`B_F_FOLDERS`]) or has an extension (`\build.gradle`), or if a
/// folder that starts with another letter comes later (`\foo\src`). With
/// `in_path`, in a Windows path that what comes before shows
/// ([`Piece::in_path`]), any name is one (`C:\work\tsk-1234-iOS17\foo`).
fn another_folder(rest: &str, in_path: bool) -> bool {
    let mut names = rest.split('\\').filter(|name| !name.is_empty());
    let Some(next) = names.next() else {
        return false;
    };
    if in_path || !next.starts_with(['b', 'f']) {
        return true;
    }
    let extension = |(stem, ext): (&str, &str)| {
        stem.len() > 1
            && (1..=10).contains(&ext.len())
            && ext
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    next.len() > 1
        && (B_F_FOLDERS.contains(&next)
            || next.rsplit_once('.').is_some_and(extension)
            || names.any(|name| !name.starts_with(['b', 'f'])))
}

/// Whether `t`, a key by its format, reads as the rest of a folder's name
/// after a letter taken for an escape's (`C:\work\tsk-1234-k8s-login`). After
/// `sk-`, each run between `-` and `_` is a word ([`word`]) or 7 lower-case
/// letters and digits at most (`k8s`, `https`, #873), but not the four groups
/// of a Helicone key. With `more`, another folder after it, which a key on a
/// line of its own has not, the short runs may have capitals (`XGBoost`), and
/// a UUID is a name too (#915). After the prefixes of Stripe's that end words
/// (`tsk_test_…`), every run is a word. A Langfuse key (`sk-lf-`), whose
/// operator may choose words for it, is never one: no folder is likely to be
/// named `tsk-lf-…`.
fn folder_slug(t: &str, more: bool) -> bool {
    if t.starts_with("sk-lf-") {
        return false;
    }
    if ["sk_test_", "sk_live_"]
        .iter()
        .any(|p| t.strip_prefix(p).is_some_and(|r| word_runs(r).is_some()))
    {
        return true;
    }
    let short = |r: &str| {
        r.len() <= 7
            && r.bytes().all(|b| {
                b.is_ascii_digit() || b.is_ascii_lowercase() || (more && b.is_ascii_uppercase())
            })
    };
    let uuid = |r: &str| r.split('-').map(str::len).eq([8, 4, 4, 4, 12]) && hex_id(r);
    t.strip_prefix("sk-").is_some_and(|tail| {
        word_runs(tail).is_some()
            || (more && uuid(tail))
            || (!helicone(tail) && tail.split(['-', '_']).all(|r| word(r) || short(r)))
    })
}

/// Whether `t` looks like a key of no known format: it is [`random_looking`],
/// and no path with an id in it, which has the letters, the digits and the
/// entropy of one (#825, #871).
pub(super) fn random_key(t: &str) -> bool {
    random_looking(t) && !(path_words(t) && !key_in_path(t)) && !plain_folders(t)
}

/// Whether `t` is a path, with three `/` or more, whose every folder has less
/// than 8 characters, reads as words or is hex (an id, a UUID): one of short
/// names, with too few words for [`path_words`]. Of five million random keys
/// of base64, three of 40 characters are so, and none of 44, 64 or 88. Two `/`
/// are enough with a folder that is a whole id of 32 hex digits or more, which
/// a random key has not: `t` comes without the `/` it starts with
/// ([`after_slashes`]), as `/SDK/<uuid>/MyApp` does.
fn plain_folders(t: &str) -> bool {
    let whole_id =
        |folder: &str| hex_id(folder) && folder.bytes().filter(u8::is_ascii_hexdigit).count() >= 32;
    let slashes = t.matches('/').count();
    (slashes >= 3 || (slashes == 2 && t.split('/').any(whole_id)))
        && t.split('/')
            .all(|folder| folder.len() < 8 || word_runs(folder).is_some() || hex_id(folder))
}

/// Whether `folder` has only hex digits and `-`, as an id or a UUID.
fn hex_id(folder: &str) -> bool {
    folder.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Whether `t` reads as a path, or as the name Claude Code makes of one
/// ([`path_name`]): with three `/` or more, or that start, four or more of its
/// runs between `/`, `-` and `_` are words of 4 letters or more ([`word`]). A
/// random string has hardly one, and a key with as many before its random
/// part (`prod_live_service_main_…`) has not the `/`.
fn path_words(t: &str) -> bool {
    (path_name(t) || t.matches('/').nth(2).is_some())
        && t.split(['/', '-', '_'])
            .filter(|r| r.len() >= 4 && r.bytes().all(|b| b.is_ascii_alphabetic()) && word(r))
            .nth(3)
            .is_some()
}

/// Whether `t` starts as the name Claude Code gives the folder of a project,
/// made of its path (`C--Users-ana-Documents-…`), also after the name of what
/// it is assigned to (`DIR=C--Users-…`).
fn path_name(t: &str) -> bool {
    let t = t.rsplit('=').next().unwrap_or(t);
    t.starts_with(|c: char| c.is_ascii_alphabetic()) && t[1..].starts_with("--")
}

/// Whether the path `t` has a key in it: folders in a row, as base64 may have
/// a `/`, that are random-looking without the ones around them that read as
/// words, are hex ids or UUIDs, or are named after a path ([`path_name`]). A
/// folder of 3 characters or less, or of less than 8 hex digits, is too short
/// to tell from what a random string has between two `/`, so it stays with the
/// ones around it. Short folders alone (`CLI/SDK/v2/arm/x86/…`) are no key: of
/// a million random ones of 40 characters, one has no 8 in a row without a `/`.
fn key_in_path(t: &str) -> bool {
    let short = |folder: &str| folder.len() <= 3 || (folder.len() < 8 && hex_id(folder));
    let plain = |folder: &str| {
        !short(folder)
            && (word_runs(folder).is_some()
                || hex_id(folder)
                || (path_name(folder) && path_words(folder)))
    };
    let key = |run: &str| {
        let run = run.trim_matches('/');
        random_looking(run) && run.split('/').any(|folder| folder.len() >= 8)
    };
    let (mut start, mut at) = (0, 0);
    for folder in t.split('/') {
        let end = at + folder.len();
        if plain(folder) {
            if key(&t[start..at]) {
                return true;
            }
            start = end;
        }
        at = (end + 1).min(t.len());
    }
    key(&t[start..])
}

/// `t` without the `/` it starts with, written `/` or `\/`.
fn after_slashes(t: &str) -> &str {
    let mut rest = t.trim_start_matches('/');
    while let Some((len, b'/')) = escape(rest) {
        rest = rest[len..].trim_start_matches('/');
    }
    rest
}

/// `t` with each `\/`, as some JSON writes the `/` of base64, as `/`.
fn plain_slashes(t: &str) -> Cow<'_, str> {
    if !t.contains('\\') {
        return Cow::Borrowed(t);
    }
    let parts: Vec<&str> = t.split('/').map(|p| p.trim_end_matches('\\')).collect();
    Cow::Owned(parts.join("/"))
}

/// A run of a word between separators ([`pieces`]).
struct Piece<'a> {
    /// Where it starts in the word.
    at: usize,
    text: &'a str,
    /// Whether it comes after what reads as an escape in a Windows path:
    /// after a drive (`C:\`), the server of a network path (`\\nas\repos\`)
    /// or a `\` that starts no escape (`..\cache\`). `C:\cache\nightly` may
    /// be a line break and `ightly`, or a folder.
    in_path: bool,
}

/// The non-empty runs of `t` between `seps` and between the escapes written
/// in it ([`written_break`]). The `\` of a `\"`, whose quote ended the word,
/// or before one of `seps` (`\/`) goes with it. Any other `\` is part of its
/// run.
fn pieces<'a>(t: &'a str, seps: &[char]) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let (mut start, mut in_path) = (0, false);
    // Whether a Windows path is open, up to the next of `seps`.
    let mut path = false;
    // How many `\` start the word or what follows the last of `seps`: a
    // network path has twice as many there as between its folders.
    let mut lead = 0;
    let mut from = 0;
    let mut i = 0;
    while let Some(c) = t[i..].chars().next() {
        let rest = &t[i..];
        let drive = c == ':' && rest[1..].starts_with('\\') && ends_in_drive(&t[..i]);
        let (len, escaped) = if seps.contains(&c) {
            (c.len_utf8(), false)
        } else if c != '\\' {
            path |= drive;
            i += c.len_utf8();
            continue;
        } else {
            let after = rest.trim_start_matches('\\');
            let run = rest.len() - after.len();
            if i == from {
                lead = run;
            }
            path |= lead == 2 * run;
            if let Some(len) = written_break(rest) {
                (len, true)
            } else if after.is_empty() || after.starts_with(seps) {
                (run, false)
            } else {
                path |= !after.starts_with('/');
                i += run;
                continue;
            }
        };
        if i > start {
            out.push(Piece {
                at: start,
                text: &t[start..i],
                in_path,
            });
        }
        i += len;
        if c != '\\' {
            (path, lead, from) = (drive, 0, i);
        }
        in_path = escaped && path;
        start = i;
    }
    if start < t.len() {
        out.push(Piece {
            at: start,
            text: &t[start..],
            in_path,
        });
    }
    out
}

/// Whether `before`, what comes before a `:`, ends in the letter of a drive:
/// one that stands alone (`C`, `file:///C`; not `key_a` nor `1.a`) or after a
/// written break (`\nC`).
fn ends_in_drive(before: &str) -> bool {
    let mut chars = before.chars().rev();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && (!chars
            .next()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            || ends_escape(&before[..before.len() - 1]))
}

/// The password of each `scheme://user:password@host` in the word `t`, as
/// byte ranges of it, also with its `/` written `\/`, as some JSON has them
/// (#872). A word may hold many: one in the query of another, one on each
/// line that written breaks set apart, the two sides of a `sed`. What is read
/// for each ends at the next `/`, so before the next one's host: a word of
/// many is read once. A port or a `mailto:` before the `@` of an email is no
/// password ([`port_then_more`], [`ends_in_mailto`]), nor is what a query with
/// no `/` before it holds ([`host_then_query`]), nor what comes after
/// the quotes, written by their code, of a URL without one
/// ([`ends_in_quotes_by_code`]).
pub(super) fn url_passwords(t: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let slash = |at: usize| {
        let after = t[at..].trim_start_matches('\\');
        after.starts_with('/').then(|| t.len() - after.len() + 1)
    };
    t.match_indices(':').filter_map(move |(i, _)| {
        let host = slash(i + 1).and_then(slash)?;
        let rest = &t[host..];
        let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
        let at = authority.rfind('@')?;
        let colon = authority[..at].find(':')?;
        let (user, pass) = (&authority[..colon], &authority[colon + 1..at]);
        (!pass.is_empty()
            && !placeholder(pass)
            && !host_then_query(user)
            && !port_then_more(user, pass)
            && !ends_in_mailto(user)
            && !ends_in_quotes_by_code(&t[..i], authority))
        .then_some((host + colon + 1, host + at))
    })
}

/// Whether `user:pass`, read before an `@`, is a host and its port, with no
/// `/` after them, and then a parameter or a written break (#875:
/// `localhost:3000&login_hint=` and an email, `localhost:3000\n@scope/pkg`).
/// A `?`, `&` or `#` counts only before a `name=`: a password may start with
/// digits and have one of them (`2024#abc`). Only `localhost` and an IPv4
/// address count as the host: `bob:2024&k=v@db.example` has the same shape, and
/// any other name, with dots too (`bob.smith`), may be a user.
fn port_then_more(user: &str, pass: &str) -> bool {
    let rest = pass.trim_start_matches(|c: char| c.is_ascii_digit());
    let host = user.eq_ignore_ascii_case("localhost") || user.parse::<std::net::Ipv4Addr>().is_ok();
    host && pass[..pass.len() - rest.len()].parse::<u16>().is_ok()
        && (starts_parameter(rest) || written_break(rest).is_some())
}

/// Whether `user`, read before the `:` of a URL's password, is a host and the
/// start of its query or fragment, with no `/` between them (#827:
/// `b.example?at=10:30&email=` and an email): the `:` and the `@` are of a
/// parameter. As in [`port_then_more`], only before a `name=`.
fn host_then_query(user: &str) -> bool {
    user.find(['?', '#']).is_some_and(|end| {
        let (host, query) = user.split_at(end);
        !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
            && starts_parameter(query)
    })
}

/// Whether `t` starts with a `?`, `&` or `#` and a `name=`, which may have
/// characters written by their code (`at%5B%5D=`), but no other `%`.
fn starts_parameter(t: &str) -> bool {
    t.strip_prefix(['?', '&', '#'])
        .and_then(|query| query.split_once('='))
        .is_some_and(|(name, _)| {
            // `;` is there for the `&amp;` of HTML.
            !name.is_empty()
                && name.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '_' | '-' | '.' | '[' | ']' | ';' | '%')
                })
                && name.split('%').skip(1).all(|after| {
                    let code = after.as_bytes().get(..2);
                    code.is_some_and(|code| code.iter().all(u8::is_ascii_hexdigit))
                })
        })
}

/// Whether the URL whose scheme ends `before`, and whose host starts
/// `authority`, is a string of its own, between quotes written by their code,
/// with only a host and maybe a port (#877:
/// `{\u0022http://db.example:8080\u0022:\u0022bob@b.example\u0022}`): the `@`
/// after it is of something else. A quote may be part of a password, so it ends
/// the URL only if it is written as the one right before the scheme, and if
/// what follows cannot be more of the same word: a `:` and another such quote,
/// a line break or tab, or the `>` of a tag (`\u003E`). With no host
/// (`redis://:2024\u0022\u003E…@cache.example`), the user is empty and what
/// reads as a port starts the password.
fn ends_in_quotes_by_code(before: &str, authority: &str) -> bool {
    let outside = before
        .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let slashes = outside.len() - outside.trim_end_matches('\\').len();
    let word = &before[outside.len()..];
    if slashes == 0 || !(word.starts_with("u0022") || word.starts_with("u0027")) {
        return false;
    }
    let quote = &before[outside.len() - slashes..outside.len() + 5];
    let after_host =
        authority.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !authority[..authority.len() - after_host.len()].contains(char::is_alphanumeric) {
        return false;
    }
    let after_port = after_host.strip_prefix(':').map_or(after_host, |port| {
        let rest = port.trim_start_matches(|c: char| c.is_ascii_digit());
        if port[..port.len() - rest.len()].parse::<u16>().is_ok() {
            rest
        } else {
            after_host
        }
    });
    let Some(after) = after_port.strip_prefix(quote) else {
        return false;
    };
    let next = without_spaces_by_code(after);
    next.len() < after.len()
        || next
            .strip_prefix(':')
            .is_some_and(|value| without_spaces_by_code(value).starts_with(quote))
        || escaped_code(next).is_some_and(|(_, code)| code.eq_ignore_ascii_case("003e"))
}

/// The `\u` escape `t` starts with, after one or more backslashes: its length
/// and its four digits.
fn escaped_code(t: &str) -> Option<(usize, &str)> {
    let (len, b'u') = escape(t)? else {
        return None;
    };
    Some((len + 4, t.get(len..len + 4)?))
}

/// `t` without the line breaks and tabs it starts with, written in two
/// characters (`\n`) or by their code (`\u000a`).
fn without_spaces_by_code(mut t: &str) -> &str {
    loop {
        t = without_written_spaces(t);
        match escaped_code(t) {
            Some((len, "000a" | "000A" | "000d" | "000D" | "0009")) => t = &t[len..],
            _ => return t,
        }
    }
}

/// Whether `user`, read before the `:` of a URL's password, ends in the
/// scheme of an email address that follows the URL (#875: `&to=mailto`), in
/// any case, and is not just a user of that name.
fn ends_in_mailto(user: &str) -> bool {
    let split = user.len().checked_sub("mailto".len());
    split
        .and_then(|at| user.split_at_checked(at))
        .is_some_and(|(before, scheme)| {
            scheme.eq_ignore_ascii_case("mailto")
                && (ends_escape(before)
                    || before.ends_with(|c: char| {
                        !c.is_alphanumeric() && !matches!(c, '.' | '-' | '_' | '%' | '+')
                    }))
        })
}

/// Whether `t` looks random: 40 characters or more of base64, of either
/// alphabet, with upper case, lower case and digits and a high [`entropy`],
/// but no hash, no UUID and no id known to be no secret
/// ([`NOT_SECRET_PREFIXES`]).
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
pub(super) fn private_keys(text: &str, out: &mut Vec<Secret>) {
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

#[cfg(test)]
mod tests;

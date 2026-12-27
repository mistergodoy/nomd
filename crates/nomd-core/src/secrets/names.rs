//! The names whose value is a secret (`password`, `api_key`, `clientSecret`).

use super::escapes::after_breaks;

/// Names whose value is a secret, compared lowercased with `-` as `_`;
/// `x_token`, `x.token` and `xToken` count as `token` ([`secret_name`]).
///
/// Not `credentials` (#359): what it is given is mostly the path of a file
/// (`GOOGLE_APPLICATION_CREDENTIALS=/etc/key.json`) or a mode
/// (`credentials: "include"`, of `fetch`).
pub(super) const SECRET_NAMES: &[&str] = &[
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

/// How many characters of a name, from its end, [`secret_name`] reads: more
/// than any name it knows and what comes before it to set it apart.
const NAME_TAIL: usize = 64;

/// Whether `key` names a secret: one of [`SECRET_NAMES`], alone or as the
/// last words of the name, set apart by `_`, `-`, `.` or the capitals of
/// camelCase (`dbPassword`, `clientSecret`, #359), or one of
/// [`GLUED_NAMES`] at its end (`PGPASSWORD`); but none of
/// [`NOT_SECRET_NAMES`] (`renderPass`, `nextToken`).
pub(super) fn secret_name(key: &str) -> bool {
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

/// `name` lowercased, with `-` as `_` and a `_` where camelCase starts a
/// word: at a capital after a lower case letter or a digit (`dbPassword`,
/// `oauth2Token`), and at the last of a run of capitals before a lower case
/// letter (`DBPassword`, `APIToken`).
pub(super) fn snake_case(name: &str) -> String {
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

/// Where the name that a separator after the word `tok` would assign to
/// starts in it: the word itself, or what follows its last `:`, `?`, `&` or
/// `#` (#739: `config.py:12:password = …`, `a&password = …`) or its last
/// break written in two characters (#872: `done\ntoken = …`). None after the
/// `::` of a path, the `:` of a URL's scheme or a `=`, whose value it is.
pub(super) fn last_name(tok: &str) -> Option<usize> {
    let line = after_breaks(tok).last();
    let sep = tok.rfind(['=', ':', '?', '&', '#']);
    let Some(sep_at) = sep.filter(|&at| line.is_none_or(|line| line <= at)) else {
        return Some(line.unwrap_or(0));
    };
    let (before, rest) = tok.split_at(sep_at);
    let path = rest.starts_with(':') && (before.ends_with(':') || rest.starts_with("://"));
    (!rest.starts_with('=') && !path).then_some(sep_at + 1)
}

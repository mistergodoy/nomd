//! Query strings and forms, decoded and encoded, and the links of the pages.

use std::fmt::Write as _;
use std::str::FromStr;

/// The names and values of a query string, or of a form's body (the same
/// encoding), decoded. A name given more than once keeps every value
/// (checkboxes).
#[derive(Debug, Default)]
pub(super) struct Params(pub(super) Vec<(String, String)>);

impl Params {
    pub(super) fn parse(raw: &str) -> Self {
        Params(
            raw.split('&')
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let (k, v) = p.split_once('=').unwrap_or((p, ""));
                    (decode(k), decode(v))
                })
                .collect(),
        )
    }

    /// First non-blank value of `key`, trimmed.
    pub(super) fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.trim())
            .find(|v| !v.is_empty())
    }

    /// Non-blank values of `key`, trimmed.
    pub(super) fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.0
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    }

    /// The number `key` holds; what is not one is as not given.
    pub(super) fn number<T: FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.parse().ok()
    }

    /// [`Params::number`] of a limit or a page: 0 is as not given too (#380),
    /// or the page would show nothing, as if there were nothing.
    pub(super) fn positive(&self, key: &str) -> Option<usize> {
        self.number(key).filter(|&n| n > 0)
    }

    /// The number of an item `key` holds, with its `#` or not.
    pub(super) fn item(&self, key: &str) -> Option<i64> {
        self.get(key)?.trim_start_matches('#').parse().ok()
    }

    pub(super) fn flag(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| v != "0")
    }

    /// Back to a query string, every value kept (the language link).
    pub(super) fn encoded(&self) -> String {
        self.0
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
            .collect::<Vec<_>>()
            .join("&")
    }
}

/// `application/x-www-form-urlencoded` decoding: `+` is a space, `%XX` a byte.
pub(super) fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 3 <= bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit() =>
            {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                i += 3;
                continue;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encoding for a query value.
pub(super) fn encode(s: &str) -> String {
    percent(s, b"-_.~")
}

/// `s` percent-encoded, but for ASCII letters, digits and the bytes in
/// `keep`.
fn percent(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A path of this server as the `href` of a link (#400): one slash in
/// front, and percent-encoded but for its slashes and `-_.~`. The path
/// comes decoded, and as it was it could take the link out of the site:
/// to the browser `//host/…` is another host, a `\` is a `/`, and a tab
/// or a line break is dropped anywhere (`/<tab>/host`).
pub(super) fn link_path(path: &str) -> String {
    format!("/{}", percent(path.trim_start_matches('/'), b"-_.~/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_decoding() {
        let q = Params::parse("q=sess%C3%B5es+abertas&kind=task&kind=&x");
        assert_eq!(q.get("q"), Some("sessões abertas"));
        assert_eq!(q.all("kind").collect::<Vec<_>>(), vec!["task"]);
        assert!(!q.flag("x"));
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
        assert_eq!(encode("a b/ç"), "a%20b%2F%C3%A7");
    }
}

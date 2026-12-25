//! Pieces of text more than one module writes the same way: a text on one
//! line, cut short, and a list of ids.

/// `text` on one line: its words, one space between two of them.
pub fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first `max` characters of `text` on one line ([`flat`]), with "…" if
/// cut.
pub fn cut(text: &str, max: usize) -> String {
    cut_chars(&flat(text), max)
}

/// The first `max` characters of `text`, as written, with "…" if cut.
pub fn cut_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// `ids` in a list, each after `prefix`: `#1, #2`.
pub fn ids(prefix: &str, ids: &[i64]) -> String {
    ids.iter()
        .map(|id| format!("{prefix}{id}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_by_its_characters() {
        assert_eq!(cut_chars("ação\n", 5), "ação\n");
        assert_eq!(cut_chars("ação\n", 4), "ação…");
        assert_eq!(cut_chars("ação", 0), "…");
        assert_eq!(cut_chars("", 0), "");
        assert_eq!(cut(" a  b\n\tc ", 5), "a b c");
        assert_eq!(cut(" a  b\n\tc ", 3), "a b…");
        assert_eq!(
            (ids("#", &[1, 20]), ids("", &[])),
            ("#1, #20".into(), "".into())
        );
    }
}

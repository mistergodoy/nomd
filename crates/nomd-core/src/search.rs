//! Text normalization for full-text search.
//!
//! The FTS5 tables index the `search_*` shadow columns, which the core fills
//! with [`search_text`]; queries go through the same function. Keeping the
//! normalization in Rust (instead of a custom FTS5 tokenizer) means the
//! database stays readable and repairable by any SQLite tool.

/// Normalized form stored in `search_*` columns.
///
/// Phase 1: identity. The `unicode61 remove_diacritics 2` tokenizer already
/// folds case and accents. Phase 2 adds Portuguese stemming here, followed by
/// a reindex.
pub fn search_text(text: &str) -> String {
    text.to_owned()
}

/// Builds a safe FTS5 MATCH expression from free text: every word becomes a
/// quoted term, joined with OR so BM25 ranks documents matching more words
/// higher. Returns `None` when the input has no searchable word.
pub fn fts_query(input: &str) -> Option<String> {
    let normalized = search_text(input);
    let terms: Vec<String> = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\""))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_quotes_words_and_drops_operators() {
        assert_eq!(
            fts_query("parser: NEAR(\"x\") -y").as_deref(),
            Some("\"parser\" OR \"NEAR\" OR \"x\" OR \"y\"")
        );
        assert_eq!(fts_query("  ;; "), None);
    }
}

//! A message against the items: the ids and paths it names, and the words it
//! shares with them.

use super::signal::{PATH_CHANGED, PATH_IN_PROMPT, Signal, TEXT, TEXT_MIN_RATIO};
use crate::model::{Item, Status};

pub(super) const MAX_TERMS: usize = 48;

pub(super) const TEXT_CANDIDATES: usize = 30;

/// `#12` references in free text (not `abc#12`, not `#12a`).
pub(crate) fn cited_ids(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c != '#' || (i > 0 && chars[i - 1].is_alphanumeric()) {
            continue;
        }
        let digits: String = chars[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let after = chars.get(i + 1 + digits.len());
        if digits.is_empty() || after.is_some_and(|c| c.is_alphanumeric() || *c == '_') {
            continue;
        }
        if let Ok(id) = digits.parse::<i64>()
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

/// Forward slashes, no leading `./`.
pub(super) fn normalize_path(p: &str) -> String {
    let p = p.replace('\\', "/");
    p.strip_prefix("./").unwrap_or(&p).to_owned()
}

/// Things in the prompt that look like file paths: contain a slash, or end
/// in `.ext`. The `:line` and `:line:column` suffixes (rustc, clippy and
/// test output) are dropped before the test.
pub(super) fn paths_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;".contains(c)) {
        let mut w = raw.trim_end_matches(['.', ':', '!', '?']);
        while let Some((p, n)) = w.rsplit_once(':')
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
        {
            w = p;
        }
        if w.contains("://") || w.is_empty() {
            continue;
        }
        let has_slash = w.contains('/') || w.contains('\\');
        let has_ext = w.rsplit_once('.').is_some_and(|(name, ext)| {
            !name.is_empty()
                && (1..=6).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && ext.chars().any(|c| c.is_ascii_alphabetic())
        });
        if has_slash || has_ext {
            let p = normalize_path(w);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Same file, allowing one side to be a suffix of the other
/// (`store.rs` ~ `crates/nomd-core/src/store.rs`).
fn same_file(a: &str, b: &str) -> bool {
    a == b
        || a.strip_suffix(b).is_some_and(|p| p.ends_with('/'))
        || b.strip_suffix(a).is_some_and(|p| p.ends_with('/'))
}

pub(super) fn path_score(
    value: &str,
    prompt_paths: &[String],
    changed: &[String],
) -> Option<(f64, Signal)> {
    if prompt_paths.iter().any(|p| same_file(value, p)) {
        Some((PATH_IN_PROMPT, Signal::PathInPrompt))
    } else if changed.iter().any(|p| same_file(value, &normalize_path(p))) {
        Some((PATH_CHANGED, Signal::PathChanged))
    } else {
        None
    }
}

/// Whether an item may enter a context without a citation: not archived,
/// not discarded, and not done work (a task, debt or bug). [`UNCITED_SQL`]
/// says the same in SQL.
pub(super) fn enters_uncited(item: &Item) -> bool {
    !(item.archived
        || item.status == Status::Discarded
        || (item.status == Status::Done && item.kind.is_work()))
}

/// [`enters_uncited`] as a condition on `items i`, for the full-text
/// queries (#249): what cannot enter is left out before the ranking, so it
/// neither takes the `TEXT_CANDIDATES` places nor sets the best score that
/// `TEXT_MIN_RATIO` is measured against. Closed work never leaves the
/// index and only grows.
pub(super) const UNCITED_SQL: &str = "NOT i.archived AND i.status <> 'discarded'
                    AND NOT (i.status = 'done' AND i.kind IN ('task', 'debt', 'bug'))";

/// One full-text hit: id, BM25 score (higher is better), its normalized
/// text and the terms its title writes as names ([`name_terms`](crate::search::name_terms)).
type Hit = (i64, f64, String, Vec<String>);

/// Text score per hit: `TEXT × score / best`, kept only when the ratio is
/// at least `TEXT_MIN_RATIO` and the hit matches at least two of the
/// prompt's terms (or the only one): one common word is not enough. A
/// single term is enough when the hit's title writes it as a name
/// (PostgreSQL, FTS5): then it says what the item is about.
pub(super) fn text_scores(terms: &[String], hits: &[Hit]) -> Vec<(i64, f64)> {
    let Some(best) = hits.iter().map(|h| h.1).reduce(f64::max) else {
        return Vec::new();
    };
    if best <= 0.0 {
        return Vec::new();
    }
    let need = terms.len().min(2);
    hits.iter()
        .filter_map(|(id, score, text, names)| {
            let ratio = score / best;
            let words: Vec<&str> = text.split(' ').collect();
            let matched: Vec<&String> = terms
                .iter()
                .filter(|t| words.contains(&t.as_str()))
                .collect();
            let enough = matched.len() >= need || matched.iter().any(|t| names.contains(t));
            (ratio >= TEXT_MIN_RATIO && enough).then_some((*id, TEXT * ratio))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use rusqlite::params;

    use crate::Store;
    use crate::model::Kind;

    #[test]
    fn cited() {
        assert_eq!(
            cited_ids("fix #12 and #3, not a#4 nor #5x; #12 again"),
            [12, 3]
        );
        assert_eq!(cited_ids("#7."), [7]);
    }

    #[test]
    fn paths() {
        let p = paths_in("look at `crates/nomd/src/main.rs:42` and store.rs, see https://x.y/z.");
        assert_eq!(p, ["crates/nomd/src/main.rs", "store.rs"]);
        // Line and column, as rustc, clippy and the tests write them (#302):
        // with a slash, and without one (the extension is `rs`, not `rs:120`).
        let p = paths_in("error at a.rs:1:2, src/store.rs:120:9: and store.rs:120:9.");
        assert_eq!(p, ["a.rs", "src/store.rs", "store.rs"]);
        assert_eq!(paths_in(r"see C:\x\y.rs:3:4"), ["C:/x/y.rs"]);
        assert!(paths_in("at 10:30:15 and std::fs::read").is_empty());
        assert!(paths_in("version 1.2 is out. Done.").is_empty());
        assert!(same_file("crates/nomd-core/src/store.rs", "store.rs"));
        assert!(same_file("store.rs", "src/store.rs"));
        assert!(!same_file("crates/x/restore.rs", "store.rs"));
    }

    #[test]
    fn uncited_sql_says_what_enters_uncited_says() {
        let mut s = Store::open_in_memory(crate::Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: None,
        })
        .unwrap();
        let kinds = [
            Kind::Task,
            Kind::Debt,
            Kind::Bug,
            Kind::Decision,
            Kind::Note,
        ];
        let statuses = [
            Status::Open,
            Status::InProgress,
            Status::Blocked,
            Status::Done,
            Status::Discarded,
        ];
        // Every combination the schema's CHECKs allow, the ones the state
        // triggers refuse too (a done decision, say): they step aside while
        // a branch discard restores.
        s.connection()
            .execute("INSERT INTO meta(key, value) VALUES ('restoring', '1')", [])
            .unwrap();
        let mut ids = Vec::new();
        for kind in kinds {
            for status in statuses {
                for archived in [false, true] {
                    if archived && !status.is_closed() {
                        continue; // the schema refuses it
                    }
                    let id = s.create_item(crate::NewItem::new(kind, "an item")).unwrap();
                    s.connection()
                        .execute(
                            "UPDATE items SET status = ?2, archived = ?3,
                                    blocked_reason = iif(?2 = 'blocked', 'outside', NULL),
                                    closed_at = iif(?2 IN ('done', 'discarded'), updated_at, NULL)
                              WHERE id = ?1",
                            params![id, status.as_str(), archived],
                        )
                        .unwrap();
                    ids.push(id);
                }
            }
        }
        let mut stmt = s
            .connection()
            .prepare(&format!("SELECT i.id FROM items i WHERE {UNCITED_SQL}"))
            .unwrap();
        let by_sql: BTreeSet<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let by_rust: BTreeSet<i64> = ids
            .into_iter()
            .filter(|&id| enters_uncited(&s.get_item(id).unwrap()))
            .collect();
        assert_eq!(by_sql, by_rust);
        // Work neither done nor discarded, decisions and notes not
        // discarded; none archived.
        assert_eq!(by_rust.len(), 3 * 3 + 2 * 4);
    }
}

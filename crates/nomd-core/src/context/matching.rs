//! A message against the items: the ids and paths it names, and the words it
//! shares with them.

use rusqlite::{Connection, params};

use super::signal::{PATH_CHANGED, PATH_IN_PROMPT, Signal, TEXT, TEXT_MIN_RATIO};
use crate::Result;
use crate::db;
use crate::model::{Item, Status};
use crate::search::{ITEMS_RANK, any_of, name_terms, terms};

/// Words of a text the full-text search looks for, at most.
const MAX_TERMS: usize = 48;

/// Hits of the full-text search that are scored, best first.
const TEXT_CANDIDATES: usize = 30;

/// A message, and what it names.
pub(super) struct Message<'a> {
    /// What the user wrote, its secrets masked (#389).
    pub(super) text: &'a str,
    /// The ids it cites (`#N`).
    pub(super) cited: Vec<i64>,
    /// The paths it writes.
    pub(super) paths: Vec<String>,
    /// The worktree's changed files.
    pub(super) changed: &'a [String],
}

impl<'a> Message<'a> {
    pub(super) fn read(text: &'a str, changed: &'a [String]) -> Self {
        Self {
            text,
            cited: cited_ids(text),
            paths: paths_in(text),
            changed,
        }
    }
}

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
/// in `.ext`. Where in the file they point ([`without_position`]) is dropped
/// before the test. A `#` may belong to a file's name, so a path with a line
/// anchor gives the whole name too, before the one without it (#856).
fn paths_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;".contains(c)) {
        let whole = raw.trim_end_matches(['.', ':', '!', '?']);
        let w = without_position(whole);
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
            let anchored = whole[w.len()..].starts_with('#').then_some(whole);
            for p in anchored.into_iter().chain([w]).map(normalize_path) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// `path` without the place in the file at its end: `:line` and
/// `:line:column` (rustc, clippy and test output), a range of lines
/// (`:120-140`), or the anchor of a GitHub or VS Code link (`#L10`,
/// `#L10-L20`, `#L10C5-L20C3`).
fn without_position(path: &str) -> &str {
    let number = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit());
    // One place, or two joined by a hyphen.
    let place = |s: &str, one: &dyn Fn(&str) -> bool| match s.split_once('-') {
        Some((from, to)) => one(from) && one(to),
        None => one(s),
    };
    let line = |s: &str| {
        let s = s.strip_prefix('L').unwrap_or(s);
        s.split_once('C')
            .map_or_else(|| number(s), |(l, c)| number(l) && number(c))
    };
    if let Some((p, anchor)) = path.rsplit_once('#')
        && anchor.starts_with('L')
        && place(anchor, &line)
    {
        return p;
    }
    let mut path = path;
    while let Some((p, n)) = path.rsplit_once(':')
        && place(n, &number)
    {
        path = p;
    }
    path
}

/// Same file, allowing one side to be a suffix of the other
/// (`store.rs` ~ `crates/nomd-core/src/store.rs`).
pub(super) fn same_file(a: &str, b: &str) -> bool {
    a == b
        || a.strip_suffix(b).is_some_and(|p| p.ends_with('/'))
        || b.strip_suffix(a).is_some_and(|p| p.ends_with('/'))
}

/// What a path that `matches` gives, and its points: one the message writes
/// (`written`), else one changed in the worktree.
pub(super) fn path_signal(
    written: &[String],
    changed: &[String],
    matches: impl Fn(&str) -> bool,
) -> Option<(f64, Signal)> {
    if written.iter().any(|p| matches(p)) {
        Some((PATH_IN_PROMPT, Signal::PathInPrompt))
    } else if changed.iter().any(|p| matches(&normalize_path(p))) {
        Some((PATH_CHANGED, Signal::PathChanged))
    } else {
        None
    }
}

/// What an item's reference to `file` (normalized) gives, its points and the
/// path that brings it, as [`path_signal`]. Of the paths that match, the
/// longest: a message that writes `parser.rs` beside `src/a/parser.rs` and
/// `src/b/parser.rs` still names two files (#823). Of two as long, the first
/// in alphabetical order, not in the message's: the same paths written in
/// another order bring the same items. `None` too when it is
/// another spelling of a path in `counted`, those that already gave the item
/// their points; the item's longest references go first.
pub(super) fn file_signal<'a>(
    file: &str,
    written: &'a [String],
    changed: &'a [String],
    counted: &[&str],
) -> Option<(f64, Signal, &'a str)> {
    let (points, signal) = path_signal(written, changed, |p| same_file(file, p))?;
    let among = if signal == Signal::PathInPrompt {
        written
    } else {
        // Git gives whole paths: `README.md` is the one at the root, not a
        // short name of `docs/README.md`.
        if let Some(p) = changed.iter().find(|p| normalize_path(p) == file) {
            return (!counted.contains(&p.as_str())).then_some((points, signal, p));
        }
        changed
    };
    let mut best: Option<&'a str> = None;
    for p in among.iter().map(String::as_str) {
        if !same_file(file, &normalize_path(p)) {
            continue;
        }
        if p.len() >= file.len() && counted.contains(&p) {
            return None;
        }
        if best.is_none_or(|b| (p.len(), b) > (b.len(), p)) {
            best = Some(p);
        }
    }
    best.filter(|p| !counted.contains(p))
        .map(|p| (points, signal, p))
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

/// The items whose text matches `text`, with their points, among those that
/// may enter uncited (#249): a cited item enters by its citation, and the
/// rest would take the candidates' places and set the best score the ratios
/// are measured against. With `related_to`, an item, only decisions and
/// notes, that item left out: either would be the best hit and squeeze every
/// ratio.
pub(super) fn text_items(
    conn: &Connection,
    text: &str,
    related_to: Option<i64>,
) -> Result<Vec<(i64, f64)>> {
    // These go first: SQLite tests the conditions in the order written, and an
    // item's status is stored after its body, so testing it reads the body.
    let among = related_to.map_or(String::new(), |id| {
        format!("i.id <> {id} AND i.kind IN ('decision', 'note') AND")
    });
    text_search(
        conn,
        text,
        &format!(
            "SELECT i.id, {ITEMS_RANK},
                    i.search_title || ' ' || coalesce(i.search_body, ''), i.title
               FROM items_fts JOIN items i ON i.id = items_fts.rowid
              WHERE items_fts MATCH ?1 AND {among} {UNCITED_SQL}
              ORDER BY 2, i.id LIMIT ?2"
        ),
    )
}

/// The rules whose text matches `text`, with their points, among those that
/// are not `always`.
pub(super) fn text_rules(conn: &Connection, text: &str) -> Result<Vec<(i64, f64)>> {
    text_search(
        conn,
        text,
        "SELECT r.id, bm25(rules_fts), r.search_text, r.text
           FROM rules_fts JOIN rules r ON r.id = rules_fts.rowid
          WHERE rules_fts MATCH ?1 AND r.active = 1 AND r.always = 0
          ORDER BY 2, r.id LIMIT ?2",
    )
}

/// Runs the full-text query `sql` for the words of `text` (`?1` the query,
/// `?2` how many hits), whose columns are those of a [`Hit`], and scores
/// what it finds.
fn text_search(conn: &Connection, text: &str, sql: &str) -> Result<Vec<(i64, f64)>> {
    let terms = terms(text, MAX_TERMS);
    let Some(q) = any_of(&terms) else {
        return Ok(Vec::new());
    };
    let hits = db::rows(conn, sql, params![q, TEXT_CANDIDATES as i64], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            -r.get::<_, f64>(1)?,
            r.get::<_, String>(2)?,
            name_terms(&r.get::<_, String>(3)?),
        ))
    })?;
    Ok(text_scores(&terms, &hits))
}

/// One full-text hit: id, BM25 score (higher is better), its normalized
/// text and the terms its title writes as names ([`name_terms`]).
type Hit = (i64, f64, String, Vec<String>);

/// Text score per hit: `TEXT × score / best`, kept only when the ratio is
/// at least `TEXT_MIN_RATIO` and the hit matches at least two of the
/// prompt's terms (or the only one): one common word is not enough. A
/// single term is enough when the hit's title writes it as a name
/// (PostgreSQL, FTS5): then it says what the item is about.
fn text_scores(terms: &[String], hits: &[Hit]) -> Vec<(i64, f64)> {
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
        // A range of lines, and the anchor of a link (#856).
        for at in [":120-140", ":120:5-140:9"] {
            let p = paths_in(&format!("see src/store.rs{at}, and store.rs{at}."));
            assert_eq!(p, ["src/store.rs", "store.rs"], "{at}");
        }
        // The anchor may be part of the file's name: both are tried.
        for at in ["#L10", "#L10-L20", "#L10-20", "#L10C5-L20C3"] {
            let p = paths_in(&format!("see src/store.rs{at}, and store.rs{at}."));
            let whole = [format!("src/store.rs{at}"), format!("store.rs{at}")];
            assert_eq!(
                p,
                [whole[0].as_str(), "src/store.rs", &whole[1], "store.rs"],
                "{at}"
            );
        }
        // A line of a file so named: only the line is dropped.
        assert_eq!(paths_in("docs/notes#L10:5"), ["docs/notes#L10"]);
        assert!(paths_in("https://x.y/z/store.rs#L10-L20").is_empty());
        assert!(paths_in("from 10:30-11:45, #L10 and #L10-L20").is_empty());
        // Not a place in the file: the name keeps it.
        assert_eq!(
            paths_in("docs/a-1.md docs/x#Lab docs/y:1-b"),
            ["docs/a-1.md", "docs/x#Lab", "docs/y:1-b"]
        );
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

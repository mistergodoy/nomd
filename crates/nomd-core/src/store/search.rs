//! Full-text search, and the items and rules whose words are close to a text.

use rusqlite::params;
use rusqlite::types::Value;

use super::Store;
use super::items::{ITEM_COLUMN_COUNT, ITEM_COLUMNS, item_from_row};
use super::rules::{RULE_COLUMNS, rule_from_row};
use crate::Result;
use crate::model::{Kind, Rule, SearchHit};
use crate::search::{any_of, fts_query, terms};

/// Terms of a new item [`Store::similar_items`] and [`Store::related_items`]
/// look for, at most.
const SIMILAR_TERMS: usize = 48;
/// Hits [`Store::similar_items`] reads before keeping those that share
/// enough terms.
const SIMILAR_CANDIDATES: usize = 30;
/// Terms an item shares with the new one to be a candidate.
const SIMILAR_MIN_TERMS: usize = 3;

impl Store {
    /// Full-text search over title, body and resolution (#288), most
    /// relevant first.
    /// Includes closed and archived items.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_tagged(query, &[], false, limit)
    }

    /// [`Store::search`] over the items tagged with any of `tags` (topics or
    /// their aliases), or with every one of them if `all`. Empty `tags`:
    /// every item.
    pub fn search_tagged(
        &self,
        query: &str,
        tags: &[String],
        all: bool,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let Some(q) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let mut values = vec![Value::Text(q), Value::Integer(limit as i64)];
        let tag_clause = if tags.is_empty() {
            String::new()
        } else {
            format!("AND {}", self.tag_clause(tags, all, &mut values)?)
        };
        let sql = format!(
            "SELECT {ITEM_COLUMNS}, bm25(items_fts, 10.0, 1.0) AS rank
               FROM items_fts JOIN items i ON i.id = items_fts.rowid
              WHERE items_fts MATCH ?1 {tag_clause}
              ORDER BY rank, i.id
              LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |r| {
            Ok(SearchHit {
                item: item_from_row(r)?,
                score: -r.get::<_, f64>(ITEM_COLUMN_COUNT)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Live items of `kind` whose text is close to `title` and `body`
    /// (#237): the candidates for "this is already recorded, complement it"
    /// when an item is created. Close in words only, most alike first, at
    /// most `max`; a judge decides whether one is the same subject. Live:
    /// not archived, not discarded, and work not done. An item shares at
    /// least three of the new one's terms (one common word is not a
    /// subject), its title counting ten times its body.
    pub fn similar_items(
        &self,
        kind: Kind,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        self.alike(&[kind], false, title, body, exclude, max)
    }

    /// Items of any kind whose text is close to `title` and `body`, the
    /// candidates for a `related` link when an item is created (#238):
    /// done work included (a bug bears on the task that built what
    /// breaks), discarded and archived items left out. Close in words as
    /// [`Store::similar_items`]; a judge decides whether one bears on it.
    pub fn related_items(
        &self,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        self.alike(&[], true, title, body, exclude, max)
    }

    /// Live items of `kinds` whose text is close to `title` and `body`:
    /// what a new decision or note (decisions and notes) or a new rule
    /// (decisions) may diverge from or contradict (#494, #515). Close in
    /// words as [`Store::similar_items`]; a judge decides whether one
    /// contradicts it.
    pub fn conflict_items(
        &self,
        kinds: &[Kind],
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        self.alike(kinds, false, title, body, exclude, max)
    }

    /// Active rules whose text is close to `title` and `body`, most alike
    /// first, at most `max`: the rules a new decision, note or rule may
    /// contradict (#494, #515). A rule shares at least three of the new text's terms, as an
    /// item does in [`Store::similar_items`].
    pub fn conflict_rules(&self, title: &str, body: Option<&str>, max: usize) -> Result<Vec<Rule>> {
        let terms = terms(&format!("{title} {}", body.unwrap_or("")), SIMILAR_TERMS);
        let Some(q) = any_of(&terms) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT r.id, r.search_text
               FROM rules_fts JOIN rules r ON r.id = rules_fts.rowid
              WHERE rules_fts MATCH ?1 AND r.active = 1
              ORDER BY bm25(rules_fts), r.id
              LIMIT ?2",
        )?;
        let hits = stmt
            .query_map(params![q, SIMILAR_CANDIDATES as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for (id, text) in hits {
            let words: std::collections::HashSet<&str> = text.split(' ').collect();
            let shared = terms.iter().filter(|t| words.contains(t.as_str())).count();
            if shared >= SIMILAR_MIN_TERMS.min(terms.len()) {
                out.push(self.conn.query_row(
                    &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
                    [id],
                    rule_from_row,
                )?);
                if out.len() == max {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Items of `kinds` (any kind when empty) close in words to `title`
    /// and `body`, for [`Store::similar_items`] and its siblings.
    fn alike(
        &self,
        kinds: &[Kind],
        done_too: bool,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        let terms = terms(&format!("{title} {}", body.unwrap_or("")), SIMILAR_TERMS);
        let Some(q) = any_of(&terms) else {
            return Ok(Vec::new());
        };
        // The kinds are this crate's own names, never input.
        let kind_clause = if kinds.is_empty() {
            String::new()
        } else {
            let names: Vec<String> = kinds.iter().map(|k| format!("'{}'", k.as_str())).collect();
            format!("AND i.kind IN ({})", names.join(", "))
        };
        let sql = format!(
            "SELECT {ITEM_COLUMNS}, bm25(items_fts, 10.0, 1.0) AS rank,
                    i.search_title || ' ' || coalesce(i.search_body, '')
               FROM items_fts JOIN items i ON i.id = items_fts.rowid
              WHERE items_fts MATCH ?1 {kind_clause} AND i.id <> ?2
                AND NOT i.archived AND i.status <> 'discarded'
                AND (?4 OR i.status <> 'done')
              ORDER BY rank, i.id
              LIMIT ?3"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![q, exclude.unwrap_or(0), SIMILAR_CANDIDATES as i64, done_too],
            |r| {
                Ok((
                    SearchHit {
                        item: item_from_row(r)?,
                        score: -r.get::<_, f64>(ITEM_COLUMN_COUNT)?,
                    },
                    r.get::<_, String>(ITEM_COLUMN_COUNT + 1)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (hit, text) = row?;
            let words: std::collections::HashSet<&str> = text.split(' ').collect();
            let shared = terms.iter().filter(|t| words.contains(t.as_str())).count();
            if shared >= SIMILAR_MIN_TERMS.min(terms.len()) {
                out.push(hit);
                if out.len() == max {
                    break;
                }
            }
        }
        Ok(out)
    }
}

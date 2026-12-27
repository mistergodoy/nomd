//! The database itself: what SQLite's own checks and the search index say.

use super::checks::Run;
use super::finding::{FOREIGN_KEYS, Finding, INTEGRITY, Repair, SEARCH_INDEX, Severity};
use crate::search::{FTS_TABLES, StaleRows, index_broken, search_body, search_text, unreadable};
use crate::{Result, Store, db};

impl Store {
    pub(super) fn check_integrity(&self, run: &mut Run) -> Result<()> {
        let pragma = if run.full {
            "integrity_check"
        } else {
            "quick_check"
        };
        run.found.extend(self.integrity(pragma)?);
        run.found.extend(self.foreign_keys()?);
        Ok(())
    }

    pub(super) fn check_search_index(&mut self, run: &mut Run) -> Result<()> {
        if let Some(problem) = self.search_problem()? {
            let repair = Repair::run(run.fix, || self.repair_search(&problem));
            run.found.push(problem.finding(repair));
        }
        Ok(())
    }

    /// What SQLite's own check `pragma` found, if anything, less what FTS5
    /// says in it of a search index: that is made anew from the rows, with no
    /// backup, and is for [`Store::search_problem`] (#890).
    pub(super) fn integrity(&self, pragma: &str) -> Result<Option<Finding>> {
        let conn = self.connection();
        let mut problems: Vec<String> =
            match db::rows(conn, &format!("PRAGMA {pragma}"), [], |r| r.get(0)) {
                Ok(problems) => problems,
                Err(e) => {
                    let mut index = false;
                    for table in FTS_TABLES {
                        index |= unreadable(conn, table)?;
                    }
                    if !index {
                        return Err(e);
                    }
                    self.integrity_by_table(pragma)?
                }
            };
        problems.retain(|p| p != "ok" && !of_search_index(p));
        Ok((!problems.is_empty()).then(|| {
            let message = format!(
                "{pragma}: {}; restore a backup (nomd backup --list)",
                problems.join("; ")
            );
            Finding::new(Severity::Error, INTEGRITY, message, Repair::None)
        }))
    }

    /// What `pragma` says of each table but the virtual ones: a search
    /// index in a format FTS5 does not read fails the check of the whole
    /// database (#884). That index is for [`Store::search_problem`].
    fn integrity_by_table(&self, pragma: &str) -> Result<Vec<String>> {
        let conn = self.connection();
        let tables: Vec<String> = db::rows(
            conn,
            "SELECT name FROM sqlite_schema
              WHERE type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL TABLE%' ORDER BY name",
            [],
            |r| r.get(0),
        )?;
        let mut problems = Vec::new();
        for table in tables {
            let of: Vec<String> =
                db::rows(conn, &format!("PRAGMA {pragma}(\"{table}\")"), [], |r| {
                    r.get(0)
                })?;
            problems.extend(of);
        }
        Ok(problems)
    }

    /// The rows that point to others that do not exist, if any.
    pub(super) fn foreign_keys(&self) -> Result<Option<Finding>> {
        let fk: i64 = self.connection().query_row(
            "SELECT count(*) FROM pragma_foreign_key_check",
            [],
            |r| r.get(0),
        )?;
        Ok((fk > 0).then(|| {
            let message = format!("{fk} row(s) point to rows that do not exist");
            Finding::new(Severity::Error, FOREIGN_KEYS, message, Repair::None)
        }))
    }

    /// What is wrong with the search index, if anything. FTS5's check is a
    /// write: what kept it from running (another process holding the lock, a
    /// read-only database) says nothing of the index, and is an error (#831).
    pub(super) fn search_problem(&self) -> Result<Option<SearchProblem>> {
        let mut broken = Vec::new();
        for table in FTS_TABLES {
            let r = self.connection().execute(
                &format!("INSERT INTO {table}({table}, rank) VALUES ('integrity-check', 1)"),
                [],
            );
            match r {
                Ok(_) => {}
                Err(e) if index_broken(&e) => broken.push(table),
                Err(e) => return Err(e.into()),
            }
        }
        let stale = self.stale_search_rows()?;
        Ok((!broken.is_empty() || stale.len() > 0).then_some(SearchProblem { broken, stale }))
    }

    /// Rows whose `search_*` columns differ from what the current
    /// normalization gives (an item's body with its resolution, #288).
    fn stale_search_rows(&self) -> Result<StaleRows> {
        let conn = self.connection();
        let mut stale = StaleRows::default();
        let mut stmt = conn
            .prepare("SELECT title, body, resolution, search_title, search_body, id FROM items")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (title, body, resolution): (String, Option<String>, Option<String>) =
                (r.get(0)?, r.get(1)?, r.get(2)?);
            let (st, sb): (String, Option<String>) = (r.get(3)?, r.get(4)?);
            if st != search_text(&title)
                || sb != search_body(body.as_deref(), resolution.as_deref())
            {
                stale.items.push((r.get(5)?, title, body, resolution));
            }
        }
        let mut stmt = conn.prepare("SELECT text, search_text, id FROM rules")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let (text, st): (String, String) = (r.get(0)?, r.get(1)?);
            if st != search_text(&text) {
                stale.rules.push((r.get(2)?, text));
            }
        }
        Ok(stale)
    }
}

/// Whether `problem`, a line of SQLite's own check, is what FTS5 says of one
/// of the search indexes. What the check says of the ordinary tables an index
/// is kept in (a damaged page) is not: that is the database file itself.
fn of_search_index(problem: &str) -> bool {
    FTS_TABLES.iter().any(|table| {
        (problem.starts_with("fts5: ") && problem.ends_with(&format!(" table \"{table}\"")))
            || problem == format!("malformed inverted index for FTS5 table main.{table}")
    })
}

/// What [`Store::search_problem`] found.
pub(crate) struct SearchProblem {
    /// The indexes that do not match their tables.
    pub(crate) broken: Vec<&'static str>,
    pub(crate) stale: StaleRows,
}

impl SearchProblem {
    /// As a finding, with what was done about it.
    pub(super) fn finding(&self, repair: Repair) -> Finding {
        let mut what = Vec::new();
        if !self.broken.is_empty() {
            what.push(format!("{} out of sync", self.broken.join(" and ")));
        }
        if self.stale.len() > 0 {
            what.push(format!(
                "{} row(s) with outdated search columns",
                self.stale.len()
            ));
        }
        let message = format!("{}; nomd reindex rebuilds it", what.join(", "));
        Finding::new(Severity::Warning, SEARCH_INDEX, message, repair)
    }
}

#[cfg(test)]
mod tests {
    use super::of_search_index;

    /// #890: only what FTS5 says of nomd's own indexes is left out.
    #[test]
    fn what_the_check_says_of_a_search_index_is_told_apart() {
        for of_index in [
            "fts5: corruption found reading blob 10 from table \"items_fts\"",
            "fts5: corruption on page 2, segment 1, table \"rules_fts\"",
            "malformed inverted index for FTS5 table main.items_fts",
        ] {
            assert!(of_search_index(of_index), "{of_index}");
        }
        for other in [
            "CHECK constraint failed in items",
            "row 1 missing from index items_fts",
            "NULL value in items_fts_data.block",
            "Tree 40 page 41: btreeInitPage() returns error code 11",
            "fts5: corruption found reading blob 10 from table \"other_fts\"",
            "malformed inverted index for FTS5 table main.items_fts_other",
        ] {
            assert!(!of_search_index(other), "{other}");
        }
    }
}

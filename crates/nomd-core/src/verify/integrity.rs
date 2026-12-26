//! The database itself: what SQLite's own checks and the search index say.

use super::checks::Run;
use super::finding::{FOREIGN_KEYS, Finding, INTEGRITY, Repair, SEARCH_INDEX, Severity};
use crate::search::{StaleRows, search_body, search_text};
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

    /// What SQLite's own check `pragma` found, if anything.
    pub(super) fn integrity(&self, pragma: &str) -> Result<Option<Finding>> {
        let problems: Vec<String> =
            db::rows(self.connection(), &format!("PRAGMA {pragma}"), [], |r| {
                r.get(0)
            })?;
        Ok((problems != ["ok"]).then(|| {
            let message = format!(
                "{pragma}: {}; restore a backup (nomd backup --list)",
                problems.join("; ")
            );
            Finding::new(Severity::Error, INTEGRITY, message, Repair::None)
        }))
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

    /// What is wrong with the search index, if anything.
    pub(super) fn search_problem(&self) -> Result<Option<SearchProblem>> {
        let mut broken = Vec::new();
        for table in ["items_fts", "rules_fts"] {
            let r = self.connection().execute(
                &format!("INSERT INTO {table}({table}, rank) VALUES ('integrity-check', 1)"),
                [],
            );
            if r.is_err() {
                broken.push(table);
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

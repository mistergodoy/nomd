//! What the schema cannot say of the items, their links and the rules:
//! cycles, tags that are no topics, rules no path brings, work gone quiet,
//! states and links that contradict each other, claims.

use super::checks::Run;
use super::finding::{Repair, Severity};
use crate::store::ago;
use crate::text::ids;
use crate::{LinkKind, Result, Store, db};

const STALE_IN_PROGRESS_DAYS: i64 = 14;
/// Work waits in review this long before verify names it (#553): finished
/// work that no one approves is not done.
const STALE_REVIEW_DAYS: i64 = 3;
const STALE_CLAIM_DAYS: i64 = 3;

impl Store {
    /// Cycles of `blocks` and of parents: the core refuses them; this
    /// catches outside edits.
    pub(super) fn check_cycles(&self, run: &mut Run) -> Result<()> {
        let blocks: Vec<i64> = db::rows(
            self.connection(),
            "WITH RECURSIVE r(start, id) AS (
                 SELECT src_id, dst_id FROM links WHERE kind = 'blocks'
                 UNION
                 SELECT r.start, l.dst_id FROM r
                   JOIN links l ON l.src_id = r.id AND l.kind = 'blocks')
             SELECT DISTINCT start FROM r WHERE start = id ORDER BY start",
            [],
            |r| r.get(0),
        )?;
        if !blocks.is_empty() {
            run.push(
                Severity::Error,
                "cycles",
                format!("items in a blocks cycle: {}", ids("#", &blocks)),
                Repair::None,
            );
        }
        let parents: Vec<i64> = db::rows(
            self.connection(),
            "WITH RECURSIVE up(start, id) AS (
                 SELECT id, parent_id FROM items WHERE parent_id IS NOT NULL
                 UNION
                 SELECT up.start, i.parent_id FROM up
                   JOIN items i ON i.id = up.id WHERE i.parent_id IS NOT NULL)
             SELECT DISTINCT start FROM up WHERE start = id ORDER BY start",
            [],
            |r| r.get(0),
        )?;
        if !parents.is_empty() {
            run.push(
                Severity::Error,
                "cycles",
                format!("items that are their own ancestor: {}", ids("#", &parents)),
                Repair::None,
            );
        }
        Ok(())
    }

    /// Tags from before topics (or written outside the core).
    pub(super) fn check_tags(&self, run: &mut Run) -> Result<()> {
        let loose: Vec<String> = db::rows(
            self.connection(),
            "SELECT t.name, count(*) FROM tags t
              WHERE NOT EXISTS (SELECT 1 FROM topics p WHERE p.name = t.name)
              GROUP BY t.name ORDER BY t.name",
            [],
            |r| {
                let (tag, n): (String, i64) = (r.get(0)?, r.get(1)?);
                Ok(format!("{tag} ({n})"))
            },
        )?;
        if !loose.is_empty() {
            run.push(
                Severity::Warning,
                "topics",
                format!(
                    "tags that are not topics: {}. Register them (nomd topic add) or merge \
                     them into one (nomd topic merge after registering)",
                    loose.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// Rules no path can bring (#308); an always rule needs none.
    pub(super) fn check_scopes(&self, run: &mut Run) -> Result<()> {
        for r in self.list_rules(false)?.iter().filter(|r| !r.always) {
            if let Err(e) = crate::context::scope_matcher(&r.scope) {
                run.push(
                    Severity::Warning,
                    "rules",
                    format!(
                        "the scope of R{id} is not a valid path glob, so no path brings \
                         the rule: {e}. Fix it: nomd rule edit {id} --scope GLOB",
                        id = r.id
                    ),
                    Repair::None,
                );
            }
        }
        Ok(())
    }

    /// Work in progress or in review that no one has changed for days.
    pub(super) fn check_quiet_work(&self, run: &mut Run) -> Result<()> {
        let quiet = self.unchanged("in_progress", STALE_IN_PROGRESS_DAYS)?;
        if !quiet.is_empty() {
            run.push(
                Severity::Warning,
                "stale work",
                format!(
                    "in progress with no change for {STALE_IN_PROGRESS_DAYS}+ days: {}",
                    ids("#", &quiet)
                ),
                Repair::None,
            );
        }
        let unreviewed = self.unchanged("review", STALE_REVIEW_DAYS)?;
        if !unreviewed.is_empty() {
            run.push(
                Severity::Warning,
                "stale review",
                format!(
                    "in review with no change for {STALE_REVIEW_DAYS}+ days: {}; another \
                     conversation reviews it (start with review), or the owner",
                    ids("#", &unreviewed)
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// The items in `status` not changed in the last `days`.
    fn unchanged(&self, status: &str, days: i64) -> Result<Vec<i64>> {
        db::rows(
            self.connection(),
            &format!(
                "SELECT id FROM items WHERE status = ?1 AND updated_at < {} ORDER BY id",
                ago(days, "days")
            ),
            [status],
            |r| r.get(0),
        )
    }

    /// States that contradict what the item is, or a link to it. Which is
    /// wrong is for whoever reads them to say, so they are only reported.
    pub(super) fn check_states(&self, run: &mut Run) -> Result<()> {
        // Knowledge in a state of work (#295): the triggers of v18 check
        // new writes only.
        let knowledge: Vec<String> = db::rows(
            self.connection(),
            "SELECT id, kind, status FROM items
              WHERE kind IN ('decision','note') AND status NOT IN ('open','discarded')
              ORDER BY id",
            [],
            |r| {
                let (id, kind, status): (i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(format!("#{id} ({kind}, {status})"))
            },
        )?;
        if !knowledge.is_empty() {
            run.push(
                Severity::Warning,
                "item states",
                format!(
                    "decisions or notes neither open nor discarded: {}; set each one open \
                     if it still holds, discarded if not (set_status)",
                    knowledge.join(", ")
                ),
                Repair::None,
            );
        }
        // Replaced and open (#322): until v41 only making the link checked
        // it.
        let replaced: Vec<String> = db::rows(
            self.connection(),
            "SELECT l.src_id, l.kind, l.dst_id FROM links l
               JOIN items i ON i.id = CASE l.kind WHEN 'supersedes' THEN l.dst_id
                                                  ELSE l.src_id END
              WHERE l.kind IN ('supersedes','duplicates')
                AND i.status NOT IN ('done','discarded')
              ORDER BY i.id, l.src_id, l.dst_id",
            [],
            |r| {
                let (src, kind, dst): (i64, String, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(format!("#{src} {kind} #{dst}"))
            },
        )?;
        if !replaced.is_empty() {
            run.push(
                Severity::Warning,
                "item states",
                format!(
                    "superseded items or duplicates still open: {}; close the one replaced \
                     (set_status), or remove the link if it still holds",
                    replaced.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// Links made both ways round (#331). `related` has no direction: the
    /// later one says nothing more, and goes. Of two items that replace each
    /// other, which one holds is for whoever reads them to say.
    pub(super) fn check_mirrored_links(&mut self, run: &mut Run) -> Result<()> {
        let mirrors: Vec<(i64, LinkKind, i64)> = db::rows(
            self.connection(),
            "SELECT l.src_id, l.kind, l.dst_id FROM links l
               JOIN links m ON m.src_id = l.dst_id AND m.dst_id = l.src_id
                           AND m.kind = l.kind
              WHERE l.kind <> 'blocks'
                AND (l.created_at, l.src_id) > (m.created_at, m.src_id)
              ORDER BY l.src_id, l.dst_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let (twice, both): (Vec<_>, Vec<_>) = mirrors
            .into_iter()
            .partition(|(_, kind, _)| *kind == LinkKind::Related);
        if !twice.is_empty() {
            let pair = |(src, _, dst): &(i64, LinkKind, i64)| format!("#{dst} and #{src}");
            let list: Vec<String> = twice.iter().map(pair).collect();
            let repair = Repair::each(run.fix, &twice, pair, |&(src, _, dst)| {
                self.unlink_twin_for_upkeep(src, dst)
            });
            run.push(
                Severity::Warning,
                "links",
                format!(
                    "items linked as related twice, once each way: {}",
                    list.join(", ")
                ),
                repair,
            );
        }
        if !both.is_empty() {
            let list: Vec<String> = both
                .iter()
                .map(|(src, kind, dst)| format!("#{dst} {kind} #{src} and #{src} {kind} #{dst}"))
                .collect();
            run.push(
                Severity::Warning,
                "links",
                format!(
                    "items that replace each other: {}; remove the link that is wrong (link \
                     with remove; nomd unlink)",
                    list.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// Claims on what holds none, claims whose session ended, and the old
    /// ones: each claim under the first that takes it.
    pub(super) fn check_claims(&mut self, run: &mut Run) -> Result<()> {
        // On what holds none (#295): until v17 a claim left the item open,
        // and 0018 kept those rows; its trigger then refuses a change of
        // their kind. Released and not started: a claim that old says
        // nothing of work going on. The test is that of the trigger
        // `items_claim_on_started_work`.
        let misplaced = self.claims(
            "SELECT id, claimed_by FROM items
              WHERE claimed_by IS NOT NULL
                AND (kind NOT IN ('task','bug','debt')
                     OR status NOT IN ('in_progress','blocked','review','awaiting_owner'))
              ORDER BY id",
        )?;
        let mut named = claimed_items(&misplaced);
        if !misplaced.is_empty() {
            let repair = self.release_all(run.fix, &misplaced);
            run.push(
                Severity::Warning,
                "claims",
                format!(
                    "claims on items that are not started work: {}",
                    ids("#", &named)
                ),
                repair,
            );
        }
        let mut orphan = self.claims(
            "SELECT i.id, i.claimed_by FROM items i JOIN sessions s
                ON i.claimed_by = 'session-' || s.id
                OR i.claimed_by LIKE 'session-' || s.id || '/%'
             WHERE s.ended_at IS NOT NULL ORDER BY i.id",
        )?;
        orphan.retain(|(id, _)| !named.contains(id));
        if !orphan.is_empty() {
            let repair = self.release_all(run.fix, &orphan);
            let list = claimed_items(&orphan);
            run.push(
                Severity::Warning,
                "claims",
                format!("claimed by sessions that ended: {}", ids("#", &list)),
                repair,
            );
            named.extend(list);
        }
        let mut old = self.claims(&format!(
            "SELECT id, claimed_by FROM items WHERE claimed_at < {} ORDER BY id",
            ago(STALE_CLAIM_DAYS, "days")
        ))?;
        old.retain(|(id, _)| !named.contains(id));
        if !old.is_empty() {
            let list: Vec<String> = old.iter().map(|(i, h)| format!("#{i} ({h})")).collect();
            run.push(
                Severity::Warning,
                "claims",
                format!(
                    "claimed for {STALE_CLAIM_DAYS}+ days: {}; release with nomd release",
                    list.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// The claims `sql` gives, each an item and its holder.
    fn claims(&self, sql: &str) -> Result<Vec<(i64, String)>> {
        db::rows(self.connection(), sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    /// Releases `claims`, with `fix`.
    fn release_all(&mut self, fix: bool, claims: &[(i64, String)]) -> Repair {
        Repair::each(
            fix,
            claims,
            |(id, _)| format!("#{id}"),
            |(id, holder)| self.release_for_upkeep(*id, holder),
        )
    }
}

fn claimed_items(claims: &[(i64, String)]) -> Vec<i64> {
    claims.iter().map(|(id, _)| *id).collect()
}

#[cfg(test)]
mod tests {
    /// The orphan-claims query builds holder names as `'session-' || id`.
    #[test]
    fn holder_format_matches_the_query() {
        assert_eq!(crate::session_holder(7), "session-7");
    }
}

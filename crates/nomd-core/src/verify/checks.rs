//! The checks of [`Store::verify`], in their order.

use std::path::Path;

use super::VerifyOptions;
use super::finding::{About, Finding, Repair, Severity};
use super::open_sessions::{
    GONE_TRANSCRIPT_MINUTES, OPEN_SESSION_DAYS, SEEN, minutes_ago, transcript_deleted,
};
use super::stored_secrets::{FIX_MASKS, REWRITE, UNWRITABLE, WRITTEN};
use crate::branch::Verdict;
use crate::text::ids;
use crate::{LinkKind, Result, Store, git};

/// Which checks a run makes (#706).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// Every one: `nomd verify`.
    All,
    /// The ones a session's start waits for: queries of the database, no
    /// reading of every row's text, and git only for the base.
    Light,
    /// The others.
    Slow,
}

const STALE_IN_PROGRESS_DAYS: i64 = 14;
/// Work waits in review this long before verify names it (#553): finished
/// work that no one approves is not done.
const STALE_REVIEW_DAYS: i64 = 3;
const STALE_CLAIM_DAYS: i64 = 3;

fn ago(days: i64) -> String {
    format!("strftime('%Y-%m-%dT%H:%M:%SZ','now','-{days} days')")
}

impl Store {
    /// Releases the claims, each an item and its holder, with `fix`.
    fn release_all(&mut self, fix: bool, claims: &[(i64, String)]) -> Repair {
        Repair::each(
            fix,
            claims,
            |(id, _)| format!("#{id}"),
            |(id, holder)| self.release_for_upkeep(*id, holder),
        )
    }

    /// The `part` of [`Store::verify`], with `current` the session it never
    /// ends. With each finding about one branch, its message and that
    /// branch.
    pub(super) fn checks(
        &mut self,
        repo: Option<&Path>,
        opts: VerifyOptions,
        current: Option<i64>,
        part: Part,
    ) -> Result<(Vec<Finding>, About)> {
        // Its integrity checks of the search index and `PRAGMA optimize`
        // go around the Store's writes.
        self.check_atomic()?;
        let (light, slow) = (part != Part::Slow, part != Part::Light);
        let mut out = Vec::new();
        let mut about = Vec::new();
        let mut push = |severity, check, message: String, repair: Repair| {
            out.push(Finding {
                severity,
                check,
                message,
                fixable: !matches!(repair, Repair::None),
                fixed: repair.made(),
                repair_error: match repair {
                    Repair::Failed(why) => Some(why),
                    _ => None,
                },
            });
        };

        if slow {
            // ---- SQLite integrity
            let pragma = if opts.full {
                "integrity_check"
            } else {
                "quick_check"
            };
            if let Some(message) = self.integrity_message(pragma)? {
                push(Severity::Error, "integrity", message, Repair::None);
            }
            if let Some(message) = self.foreign_keys_message()? {
                push(Severity::Error, "foreign keys", message, Repair::None);
            }

            // ---- search index
            if let Some(problem) = self.search_problem()? {
                let repair = Repair::run(opts.fix, || self.repair_search(&problem));
                push(Severity::Warning, "search index", problem.message(), repair);
            }
        }

        if light {
            // ---- cycles (the core refuses them; this catches outside edits)
            let blocks: Vec<i64> = self
                .connection()
                .prepare(
                    "WITH RECURSIVE r(start, id) AS (
                     SELECT src_id, dst_id FROM links WHERE kind = 'blocks'
                     UNION
                     SELECT r.start, l.dst_id FROM r
                       JOIN links l ON l.src_id = r.id AND l.kind = 'blocks')
                 SELECT DISTINCT start FROM r WHERE start = id ORDER BY start",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !blocks.is_empty() {
                push(
                    Severity::Error,
                    "cycles",
                    format!("items in a blocks cycle: {}", ids("#", &blocks)),
                    Repair::None,
                );
            }
            let parents: Vec<i64> = self
                .connection()
                .prepare(
                    "WITH RECURSIVE up(start, id) AS (
                     SELECT id, parent_id FROM items WHERE parent_id IS NOT NULL
                     UNION
                     SELECT up.start, i.parent_id FROM up
                       JOIN items i ON i.id = up.id WHERE i.parent_id IS NOT NULL)
                 SELECT DISTINCT start FROM up WHERE start = id ORDER BY start",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !parents.is_empty() {
                push(
                    Severity::Error,
                    "cycles",
                    format!("items that are their own ancestor: {}", ids("#", &parents)),
                    Repair::None,
                );
            }

            // ---- tags from before topics (or written outside the core)
            let loose: Vec<(String, i64)> = self
                .connection()
                .prepare(
                    "SELECT t.name, count(*) FROM tags t
                  WHERE NOT EXISTS (SELECT 1 FROM topics p WHERE p.name = t.name)
                  GROUP BY t.name ORDER BY t.name",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            if !loose.is_empty() {
                let list: Vec<String> = loose.iter().map(|(t, n)| format!("{t} ({n})")).collect();
                push(
                    Severity::Warning,
                    "topics",
                    format!(
                        "tags that are not topics: {}. Register them (nomd topic add) or merge \
                     them into one (nomd topic merge after registering)",
                        list.join(", ")
                    ),
                    Repair::None,
                );
            }

            // ---- rules no path can bring (#308; an always rule needs none)
            for r in self.list_rules(false)?.iter().filter(|r| !r.always) {
                if let Err(e) = crate::context::scope_matcher(&r.scope) {
                    push(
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

            // ---- images whose file is gone from files/
            let missing = self.missing_images()?;
            if !missing.is_empty() {
                let list: Vec<String> = missing.iter().map(|(i, n)| format!("#{i} {n}")).collect();
                push(
                    Severity::Warning,
                    "images",
                    format!(
                        "image references without their file in files/ (next to the database): {}. \
                     Attach the image again (nomd attach) or copy the file back",
                        list.join(", ")
                    ),
                    Repair::None,
                );
            }

            // ---- work that went quiet
            let quiet: Vec<i64> = self
                .connection()
                .prepare(&format!(
                    "SELECT id FROM items WHERE status = 'in_progress' AND updated_at < {}
                 ORDER BY id",
                    ago(STALE_IN_PROGRESS_DAYS)
                ))?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !quiet.is_empty() {
                push(
                    Severity::Warning,
                    "stale work",
                    format!(
                        "in progress with no change for {STALE_IN_PROGRESS_DAYS}+ days: {}",
                        ids("#", &quiet)
                    ),
                    Repair::None,
                );
            }

            let unreviewed: Vec<i64> = self
                .connection()
                .prepare(&format!(
                    "SELECT id FROM items WHERE status = 'review' AND updated_at < {}
                 ORDER BY id",
                    ago(STALE_REVIEW_DAYS)
                ))?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !unreviewed.is_empty() {
                push(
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

            // ---- knowledge in a state of work (#295): the triggers of v18
            // check new writes only. Whether it still holds is for whoever
            // reads it to say, so it is only reported.
            let knowledge: Vec<String> = self
                .connection()
                .prepare(
                    "SELECT id, kind, status FROM items
                  WHERE kind IN ('decision','note') AND status NOT IN ('open','discarded')
                  ORDER BY id",
                )?
                .query_map([], |r| {
                    let (id, kind, status): (i64, String, String) =
                        (r.get(0)?, r.get(1)?, r.get(2)?);
                    Ok(format!("#{id} ({kind}, {status})"))
                })?
                .collect::<rusqlite::Result<_>>()?;
            if !knowledge.is_empty() {
                push(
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

            // ---- replaced and open (#322): until v41 only making the link
            // checked it. Which of the two is wrong is for whoever reads
            // them to say.
            let replaced: Vec<String> = self
                .connection()
                .prepare(
                    "SELECT l.src_id, l.kind, l.dst_id FROM links l
                       JOIN items i ON i.id = CASE l.kind WHEN 'supersedes' THEN l.dst_id
                                                          ELSE l.src_id END
                  WHERE l.kind IN ('supersedes','duplicates')
                    AND i.status NOT IN ('done','discarded')
                  ORDER BY i.id, l.src_id, l.dst_id",
                )?
                .query_map([], |r| {
                    let (src, kind, dst): (i64, String, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
                    Ok(format!("#{src} {kind} #{dst}"))
                })?
                .collect::<rusqlite::Result<_>>()?;
            if !replaced.is_empty() {
                push(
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

            // ---- links made both ways round (#331). `related` has no
            // direction: the later one says nothing more, and goes. Of two
            // items that replace each other, which one holds is for whoever
            // reads them to say.
            let mirrors: Vec<(i64, LinkKind, i64)> = self
                .connection()
                .prepare(
                    "SELECT l.src_id, l.kind, l.dst_id FROM links l
                       JOIN links m ON m.src_id = l.dst_id AND m.dst_id = l.src_id
                                   AND m.kind = l.kind
                      WHERE l.kind <> 'blocks'
                        AND (l.created_at, l.src_id) > (m.created_at, m.src_id)
                      ORDER BY l.src_id, l.dst_id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let (twice, both): (Vec<_>, Vec<_>) = mirrors
                .into_iter()
                .partition(|(_, kind, _)| *kind == LinkKind::Related);
            if !twice.is_empty() {
                let repair = Repair::each(
                    opts.fix,
                    &twice,
                    |(src, _, dst)| format!("#{dst} and #{src}"),
                    |&(src, _, dst)| self.unlink_twin_for_upkeep(src, dst),
                );
                let list: Vec<String> = twice
                    .iter()
                    .map(|(src, _, dst)| format!("#{dst} and #{src}"))
                    .collect();
                push(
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
                    .map(|(src, kind, dst)| {
                        format!("#{dst} {kind} #{src} and #{src} {kind} #{dst}")
                    })
                    .collect();
                push(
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

            // ---- sessions left open
            let open: Vec<i64> = self
                .connection()
                .prepare(&format!(
                    "SELECT id FROM sessions
                  WHERE ended_at IS NULL AND {SEEN} < {}
                    AND id IS NOT ?1 ORDER BY id",
                    ago(OPEN_SESSION_DAYS)
                ))?
                .query_map([current], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if !open.is_empty() {
                let repair = self.end_sessions(opts.fix, &open);
                push(
                    Severity::Info,
                    "sessions",
                    format!(
                        "{} session(s) quiet for a day and never ended (no SessionEnd): {}",
                        open.len(),
                        open.iter()
                            .map(|i| i.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    repair,
                );
            }
            // Open, quiet for a moment, and its transcript is gone: the session
            // was deleted (the desktop app removes the file) after it stopped
            // without SessionEnd (the app quit). Only once it had a prompt, so
            // the file had time to be written.
            let candidates: Vec<(i64, String)> = self
                .connection()
                .prepare(&format!(
                    "SELECT id, transcript FROM sessions
                  WHERE ended_at IS NULL AND transcript IS NOT NULL AND last_prompt IS NOT NULL
                    AND {SEEN} < {} AND {SEEN} >= {}
                    AND id IS NOT ?1 ORDER BY id",
                    minutes_ago(GONE_TRANSCRIPT_MINUTES),
                    ago(OPEN_SESSION_DAYS)
                ))?
                .query_map([current], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let gone: Vec<i64> = candidates
                .into_iter()
                .filter(|(_, t)| transcript_deleted(Path::new(t)))
                .map(|(id, _)| id)
                .collect();
            if !gone.is_empty() {
                let repair = self.end_sessions(opts.fix, &gone);
                push(
                    Severity::Info,
                    "sessions",
                    format!(
                        "{} session(s) never ended whose transcript was deleted: {}",
                        gone.len(),
                        gone.iter()
                            .map(|i| i.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    repair,
                );
            }

            // ---- claims
            // On what holds none (#295): until v17 a claim left the item
            // open, and 0018 kept those rows; its trigger then refuses a
            // change of their kind. Released and not started: a claim that
            // old says nothing of work going on. The test is that of the
            // trigger `items_claim_on_started_work`. Before the other two,
            // which leave these out.
            let misplaced: Vec<(i64, String)> = self
                .connection()
                .prepare(
                    "SELECT id, claimed_by FROM items
                  WHERE claimed_by IS NOT NULL
                    AND (kind NOT IN ('task','bug','debt')
                         OR status NOT IN ('in_progress','blocked','review','awaiting_owner'))
                  ORDER BY id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let misplaced_ids: Vec<i64> = misplaced.iter().map(|m| m.0).collect();
            if !misplaced.is_empty() {
                let repair = self.release_all(opts.fix, &misplaced);
                push(
                    Severity::Warning,
                    "claims",
                    format!(
                        "claims on items that are not started work: {}",
                        ids("#", &misplaced_ids)
                    ),
                    repair,
                );
            }
            let orphan: Vec<(i64, String)> = self
                .connection()
                .prepare(
                    "SELECT i.id, i.claimed_by FROM items i JOIN sessions s
                    ON i.claimed_by = 'session-' || s.id
                    OR i.claimed_by LIKE 'session-' || s.id || '/%'
                 WHERE s.ended_at IS NOT NULL ORDER BY i.id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let orphan: Vec<_> = orphan
                .into_iter()
                .filter(|(id, _)| !misplaced_ids.contains(id))
                .collect();
            if !orphan.is_empty() {
                let repair = self.release_all(opts.fix, &orphan);
                let list: Vec<i64> = orphan.iter().map(|o| o.0).collect();
                push(
                    Severity::Warning,
                    "claims",
                    format!("claimed by sessions that ended: {}", ids("#", &list)),
                    repair,
                );
            }
            let old: Vec<(i64, String)> = self
                .connection()
                .prepare(&format!(
                    "SELECT id, claimed_by FROM items WHERE claimed_at < {} ORDER BY id",
                    ago(STALE_CLAIM_DAYS)
                ))?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let old: Vec<_> = old
                .into_iter()
                .filter(|(id, _)| !misplaced_ids.contains(id) && !orphan.iter().any(|o| o.0 == *id))
                .collect();
            if !old.is_empty() {
                let list: Vec<String> = old.iter().map(|(i, h)| format!("#{i} ({h})")).collect();
                push(
                    Severity::Warning,
                    "claims",
                    format!(
                        "claimed for {STALE_CLAIM_DAYS}+ days: {}; release with nomd release",
                        list.join(", ")
                    ),
                    Repair::None,
                );
            }
        }

        // ---- worktrees gone (#192): moved, removed or deleted by hand.
        if let (Some(repo), true) = (repo, slow) {
            self.check_worktrees(repo, opts.fix, current, &mut push)?;
        }

        // ---- file references to paths gone (#197): a `git mv` is
        // followed (with --fix), a `git rm` only reported. Full run only:
        // one git call per missing path.
        if let (Some(repo), true) = (repo, opts.full) {
            self.check_file_refs(repo, opts.fix, &mut push)?;
        }

        // ---- branches
        // The base registered as a branch (#330), by a binary from before
        // #269: no git needed to tell, nor to take it out. Before a rename
        // of the base is followed, which would leave the row as a branch
        // of the old name.
        if light && let Some(base) = self.registered_base()? {
            let repair = Repair::run(opts.fix, || self.unregister_base());
            push(
                Severity::Info,
                "branches",
                format!(
                    "the base branch {base} was registered as a branch with pending writes \
                     (by a process opened before the base was set){}",
                    if repair.made() {
                        ": taken out, its writes are definitive"
                    } else {
                        "; nomd verify --fix takes it out"
                    }
                ),
                repair,
            );
        }
        // First the base (#269): a rename is followed here, so the review
        // below compares with the branch it became. A start on the base
        // needs no git to tell that it is there.
        if light
            && let Some(repo) = repo
            && (part == Part::All
                || self.base_branch().is_none()
                || self.actor().branch.as_deref() != self.base_branch())
        {
            self.check_base(repo, opts.fix, &mut push)?;
        }
        if let (Some(repo), true) = (repo, slow) {
            for (b, verdict) in self.review_branches(repo)? {
                match verdict {
                    Verdict::Merged { commit } => {
                        let repair = Repair::run(opts.fix, || self.merge_branch(&b.name));
                        push(
                            Severity::Info,
                            "branches",
                            format!(
                                "{} is merged into the base (at {})",
                                b.name,
                                &commit[..commit.len().min(10)]
                            ),
                            repair,
                        );
                    }
                    Verdict::Landed { commit } => {
                        let repair = Repair::run(opts.fix, || self.merge_branch(&b.name));
                        push(
                            Severity::Info,
                            "branches",
                            format!(
                                "{}'s work is in the base by content (squash or rebase \
                                 merge, at {})",
                                b.name,
                                &commit[..commit.len().min(10)]
                            ),
                            repair,
                        );
                    }
                    Verdict::Pending => {}
                    Verdict::Renamed { to } => push(
                        Severity::Info,
                        "branches",
                        format!(
                            "{} was renamed to {to}: its writes stay pending until {to} \
                             is merged (to discard them, discard both names: nomd branch \
                             discard {0}, then {to})",
                            b.name
                        ),
                        Repair::None,
                    ),
                    Verdict::Gone { .. } => {
                        let message = if b.name.starts_with(git::DETACHED) {
                            format!(
                                "{} pending event(s) were written with a detached HEAD ({}): \
                                 ask whether to keep them (nomd branch merged {2}) or revert \
                                 them (nomd branch discard {2})",
                                b.events, b.name, b.name
                            )
                        } else {
                            format!(
                                "{} is gone and not contained in the base: squash-merged, \
                                 renamed without a reflog, or abandoned? Ask, then run nomd \
                                 branch merged {0} or nomd branch discard {0}",
                                b.name
                            )
                        };
                        about.push((message.clone(), b.name));
                        push(Severity::Warning, "branches", message, Repair::None);
                    }
                }
            }
        }
        if light {
            // A review round's writes are no branch's work (`nomd_core::rounds`):
            // they leave a resolved branch resolved, and are not late.
            let late: Vec<String> = self
                .connection()
                .prepare(
                    "SELECT DISTINCT b.name FROM branches b JOIN events e ON e.branch = b.name
                  WHERE b.state <> 'active' AND e.at > b.resolved_at
                    AND e.reverted_at IS NULL
                    AND e.target_type NOT IN ('branch', 'session', 'round', 'round_batch',
                                              'round_candidate')
                  ORDER BY b.name",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for name in late {
                push(
                    Severity::Warning,
                    "branches",
                    format!("{name} got writes after it was resolved"),
                    Repair::None,
                );
            }
        }

        // ---- the markdown archive against its rows (#415). Full run only:
        // every copy is read.
        if opts.full
            && let Ok(archive) = self.md_archive_dir()
        {
            let check = self.md_archive_check(&archive)?;
            if !check.missing.is_empty() {
                push(
                    Severity::Warning,
                    "md archive",
                    format!(
                        "archived file(s) whose copy is gone from {}: {}",
                        archive.display(),
                        check.missing.join(", ")
                    ),
                    Repair::None,
                );
            }
            if !check.changed.is_empty() {
                push(
                    Severity::Warning,
                    "md archive",
                    format!(
                        "archived copy(ies) that no longer match their checksum, so md read \
                         refuses them: {}",
                        check.changed.join(", ")
                    ),
                    Repair::None,
                );
            }
            if !check.unrecorded.is_empty() {
                push(
                    Severity::Warning,
                    "md archive",
                    format!(
                        "file(s) in {} with no row in the inventory, left by an archive that \
                         stopped: {}; to convert one, put it back at its path (what follows \
                         the first folder) if it is not there, and run nomd md scan --apply",
                        archive.display(),
                        check.unrecorded.join(", ")
                    ),
                    Repair::None,
                );
            }
        }

        // ---- secrets stored before #169 (or written outside the core)
        if slow {
            if let Some(message) = self.secrets_message(WRITTEN, REWRITE)? {
                push(Severity::Warning, "secrets", message, Repair::None);
            }
            // The quick run only says what the full one masks.
            let fix = opts.fix && opts.full;
            let what = if fix { "masked" } else { FIX_MASKS };
            if let Some(message) = self.secrets_message(UNWRITABLE, what)? {
                let repair = Repair::run(fix, || self.mask_unwritable());
                push(Severity::Warning, "secrets", message, repair);
            }
        }
        // The captured text, larger: in the full run only (not at
        // SessionStart).
        if opts.full {
            let captured = self.secrets_captured(opts.fix)?;
            if captured > 0 {
                push(
                    Severity::Warning,
                    "secrets",
                    format!(
                        "{captured} captured message(s), injected text(s), logged call(s) or \
                         review round text(s) hold a possible secret{}",
                        if opts.fix {
                            ": masked"
                        } else {
                            "; nomd verify --fix masks them"
                        }
                    ),
                    Repair::done(opts.fix),
                );
            }
            let history = self.secrets_in_history(opts.fix)?;
            if history > 0 {
                push(
                    Severity::Warning,
                    "secrets",
                    format!(
                        "{history} value(s) of the history hold a possible secret{}",
                        if opts.fix {
                            ": masked (older backups still hold them)"
                        } else {
                            "; nomd verify --fix masks them"
                        }
                    ),
                    Repair::done(opts.fix),
                );
            }
        }

        if slow && opts.fix {
            self.connection().execute_batch("PRAGMA optimize")?;
        }
        out.sort_by_key(|f| f.severity);
        Ok((out, about))
    }
}

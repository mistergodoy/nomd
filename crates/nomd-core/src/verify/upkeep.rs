//! The checks a session's start makes, and the slow ones it leaves running.
//!
//! A session's start does not wait for all of it (#706): `quick_check`,
//! the search index, git (worktrees, base, branches) and the scan for
//! secrets were 50 to 75% of the SessionStart hook, 2 to 5 s. The checks
//! are in two parts: the light ones, queries of the database alone and
//! whether the base is still in the repository, run in the start
//! ([`Store::verify_start`]), and the slow ones after it, in the
//! background, with the daily backup ([`Store::run_upkeep`]), as a quick
//! run with `fix`. The base is among the light ones because the session's
//! first writes go by it: on a base renamed and not followed yet they
//! would be pending. What the slow ones leave as a warning or error is kept
//! in `meta` for the next start ([`Store::upkeep_notes`]), which gives it
//! under "needs attention" with what it found itself (for example, asking
//! the user about a branch that disappeared).

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use super::VerifyOptions;
use super::checks::Part;
use super::finding::{Finding, REPAIR_FAILED, Severity, note};
use super::stored_secrets::{FIX_MASKS, REWRITE, UNWRITABLE, WRITTEN};
use crate::{Result, Store, git};

/// The keys of `meta` where the slow checks after a start (#706) leave
/// what the next one gives: when the last run was asked for, in seconds
/// since the epoch, until it ends; and what the last one that ended left
/// for a person, a line each ([`UpkeepNote::line`]).
const UPKEEP_SINCE: &str = "upkeep_since";
const UPKEEP_NOTES: &str = "upkeep_notes";

/// What the slow checks left for a person.
struct UpkeepNote {
    check: String,
    /// The branch it is about: resolved since, the note no longer holds.
    branch: Option<String>,
    text: String,
}

impl UpkeepNote {
    /// The check, the branch (empty without one) and the text, separated
    /// by tabs.
    fn line(&self) -> String {
        let flat = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        format!(
            "{}\t{}\t{}",
            flat(&self.check),
            flat(self.branch.as_deref().unwrap_or_default()),
            flat(&self.text)
        )
    }

    fn read(line: &str) -> Option<UpkeepNote> {
        let mut parts = line.splitn(3, '\t');
        let (check, branch, text) = (parts.next()?, parts.next()?, parts.next()?);
        Some(UpkeepNote {
            check: check.to_owned(),
            branch: (!branch.is_empty()).then(|| branch.to_owned()),
            text: text.to_owned(),
        })
    }
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// Whether the slow checks were asked for and did not end, and if so,
/// whether they still run: asked for a moment ago, or their process holds
/// the lock ([`UpkeepRound`]), however long it takes.
fn upkeep_running(conn: &Connection) -> Result<Option<bool>> {
    let Some(since) = meta(conn, UPKEEP_SINCE)?.and_then(|v| v.parse::<i64>().ok()) else {
        return Ok(None);
    };
    let starting = (0..UPKEEP_SECONDS).contains(&(epoch(conn)? - since));
    Ok(Some(starting || UpkeepRound::lock(conn).is_none()))
}

/// The right to run the slow checks on a database (#706), one process at a
/// time: a lock of the system on a file beside it, which goes with the
/// process however it ends.
#[derive(Debug)]
pub struct UpkeepRound {
    /// `None` in memory, or where files cannot be locked: then only when
    /// they were asked for keeps two apart.
    _lock: Option<std::fs::File>,
}

impl UpkeepRound {
    /// `None` when another process has it.
    fn lock(conn: &Connection) -> Option<UpkeepRound> {
        let free = UpkeepRound { _lock: None };
        let Some(path) = conn.path().filter(|p| !p.is_empty()) else {
            return Some(free);
        };
        let Ok(file) = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(format!("{path}{UPKEEP_LOCK}"))
        else {
            return Some(free);
        };
        match file.try_lock() {
            Ok(()) => Some(UpkeepRound { _lock: Some(file) }),
            Err(std::fs::TryLockError::WouldBlock) => None,
            Err(std::fs::TryLockError::Error(_)) => Some(free),
        }
    }
}

/// Added to the database's file name, the file [`UpkeepRound`] locks.
const UPKEEP_LOCK: &str = "-upkeep";

/// A start that looks whether a round still runs holds the lock for an
/// instant: the round that begins just then tries again for this long.
const UPKEEP_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Now, by the database's clock.
fn epoch(conn: &Connection) -> Result<i64> {
    Ok(
        conn.query_row("SELECT CAST(strftime('%s', 'now') AS INTEGER)", [], |r| {
            r.get(0)
        })?,
    )
}

/// A run of the slow checks asked for less than this ago and not ended is
/// taken as running, its process maybe still starting: no other is started
/// beside it (sessions opened together). After it, only if it holds the
/// lock ([`UpkeepRound`]): otherwise it was killed or failed to start.
const UPKEEP_SECONDS: i64 = 120;

impl Store {
    /// The light checks, with their repairs (#706): what a session's start
    /// waits for, on the actor's worktree. The daily backup comes after the
    /// start, but not after a repair: when it is due and there is one to
    /// make, it is taken here first (0.4 s for 30 MB, once a day).
    pub fn verify_start(&mut self) -> Result<Vec<Finding>> {
        let current = self.actor().session_id;
        let repo = self.actor().worktree.clone().map(std::path::PathBuf::from);
        let light = |s: &mut Self, fix| {
            let opts = VerifyOptions { full: false, fix };
            s.upkeep(|s| s.checks(repo.as_deref(), opts, current, Part::Light))
                .map(|(found, _)| found)
        };
        let mut failed = None;
        if crate::db::daily_backup_due(self.connection())?
            && light(self, false)?.iter().any(|f| f.fixable)
            && let Err(e) = crate::db::daily_backup(self.connection())
        {
            failed = Some(Finding {
                severity: Severity::Warning,
                check: "backup",
                message: format!("daily backup failed: {e}"),
                fixable: false,
                fixed: false,
                repair_error: None,
            });
        }
        let mut found = light(self, true)?;
        found.extend(failed);
        Ok(found)
    }

    /// Whether the slow checks are to be started now, and notes that they
    /// are (#706): not while a run asked for before still runs.
    pub fn take_upkeep(&mut self) -> Result<bool> {
        self.write_with(false, |w| {
            if upkeep_running(w.conn)? == Some(true) {
                return Ok(false);
            }
            set_meta(w.conn, UPKEEP_SINCE, &epoch(w.conn)?.to_string())?;
            Ok(true)
        })
    }

    /// Begins a run of the slow checks, for [`Store::run_upkeep`]: `None`
    /// while another process runs them, or, `asked` for by
    /// [`Store::take_upkeep`], when another has run them since.
    pub fn begin_upkeep(&self, asked: bool) -> Result<Option<UpkeepRound>> {
        let from = std::time::Instant::now();
        let round = loop {
            if let Some(round) = UpkeepRound::lock(self.connection()) {
                break round;
            }
            if from.elapsed() >= UPKEEP_LOCK_WAIT {
                return Ok(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let done = asked && meta(self.connection(), UPKEEP_SINCE)?.is_none();
        Ok((!done).then_some(round))
    }

    /// What a session's start does not wait for (#706): the daily backup
    /// and the slow checks, with their repairs, on the worktree `repo`.
    /// What is left for a person, failures included, is kept for the next
    /// start ([`Store::upkeep_notes`]), in place of the last run's, but for
    /// what this one could not look at: the branches outside git, and all
    /// of it when the checks failed.
    pub fn run_upkeep(&mut self, round: UpkeepRound, repo: Option<&Path>) -> Result<()> {
        let failed = |check: &str, text: String| UpkeepNote {
            check: check.to_owned(),
            text,
            branch: None,
        };
        let mut notes = Vec::new();
        if let Err(e) = crate::db::daily_backup(self.connection()) {
            notes.push(failed("backup", format!("daily backup failed: {e}")));
        }
        let current = self.actor().session_id;
        let opts = VerifyOptions {
            full: false,
            fix: true,
        };
        let checked = self.upkeep(|s| s.checks(repo, opts, current, Part::Slow));
        let unseen = |n: &UpkeepNote| match &checked {
            Ok(_) => repo.is_none() && n.check == "branches",
            Err(_) => !matches!(n.check.as_str(), "backup" | "verify"),
        };
        let kept = meta(self.connection(), UPKEEP_NOTES)?.unwrap_or_default();
        notes.extend(kept.lines().filter_map(UpkeepNote::read).filter(unseen));
        match checked {
            Ok((found, branches)) => {
                notes.extend(found.into_iter().filter(Finding::needs_attention).map(|f| {
                    UpkeepNote {
                        text: f.note(),
                        branch: branches
                            .iter()
                            .find(|(message, _)| *message == f.message)
                            .map(|(_, name)| name.clone()),
                        check: f.check.to_owned(),
                    }
                }))
            }
            Err(e) => notes.push(failed("verify", format!("verify failed: {e}"))),
        }
        self.write_with(false, |w| {
            let lines: Vec<String> = notes.iter().map(UpkeepNote::line).collect();
            set_meta(w.conn, UPKEEP_NOTES, &lines.join("\n"))?;
            w.conn
                .execute("DELETE FROM meta WHERE key = ?1", [UPKEEP_SINCE])?;
            Ok(())
        })?;
        drop(round);
        Ok(())
    }

    /// What the last slow checks left for a person (#706), less what was
    /// settled since: a branch resolved or back in the repository, a backup
    /// made, and what is looked at again because it was noted (integrity,
    /// search index, secrets: slow, but only while there is such a note).
    /// And that the last run never ended, if so: no backup or check is
    /// missed in silence.
    pub fn upkeep_notes(&self) -> Result<Vec<String>> {
        let conn = self.connection();
        let kept = meta(conn, UPKEEP_NOTES)?.unwrap_or_default();
        let mut out = Vec::new();
        // Read once, and only with a note about a branch.
        let mut branches: Option<Vec<String>> = None;
        for n in kept.lines().filter_map(UpkeepNote::read) {
            if let Some(name) = &n.branch {
                let pending: bool = conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM branches WHERE name = ?1 AND state = 'active')",
                    [name],
                    |r| r.get(0),
                )?;
                if !pending {
                    continue;
                }
                let branches = branches.get_or_insert_with(|| {
                    let repo = self.actor().worktree.as_deref();
                    repo.map(|r| git::local_branches(Path::new(r)))
                        .unwrap_or_default()
                });
                if branches.contains(name) {
                    continue;
                }
            }
            let again = |severity, check, message: Option<String>| {
                message.map(|m| note(severity, check, &m))
            };
            out.extend(match n.check.as_str() {
                "backup" if crate::db::backed_up_today(conn)? => None,
                "integrity" => again(
                    Severity::Error,
                    "integrity",
                    self.integrity_message("quick_check")?,
                ),
                "foreign keys" => again(
                    Severity::Error,
                    "foreign keys",
                    self.foreign_keys_message()?,
                ),
                "search index" => again(
                    Severity::Warning,
                    "search index",
                    self.search_problem()?.map(|p| p.message()),
                )
                // With why its repair failed, as noted (#585).
                .map(|now| match n.text.find(REPAIR_FAILED) {
                    Some(at) => now + &n.text[at..],
                    None => now,
                }),
                "secrets" if n.text.ends_with(FIX_MASKS) => again(
                    Severity::Warning,
                    "secrets",
                    self.secrets_message(UNWRITABLE, FIX_MASKS)?,
                ),
                "secrets" => again(
                    Severity::Warning,
                    "secrets",
                    self.secrets_message(WRITTEN, REWRITE)?,
                ),
                _ => Some(n.text),
            });
        }
        if upkeep_running(conn)? == Some(false) {
            out.push(
                "the daily backup and the slow checks started after an earlier session's start \
                 did not finish; they are tried again now. If this comes back, run nomd verify \
                 --fix and nomd backup"
                    .to_owned(),
            );
        }
        Ok(out)
    }
}

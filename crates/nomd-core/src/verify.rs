//! `nomd verify`: integrity, invariants the schema cannot express, and
//! things that need a person.
//!
//! It is the fourth of the layers that keep the database consistent: the
//! schema refuses the invalid (CHECK, foreign keys, triggers), the single
//! write path in [`crate::Store`] dates, checks cycles and records events,
//! migrations are versioned by `PRAGMA user_version`, and this module
//! catches what got past them. Backups (`VACUUM INTO`, in `db.rs`) and
//! hygiene (`PRAGMA optimize`) come after.
//!
//! Checks: `integrity_check` (`quick_check` with `--quick`),
//! `foreign_key_check`, `integrity-check` of both FTS tables, stale
//! `search_*` columns, cycles in `blocks` and `parent_id`, items
//! `in_progress` untouched for 14+ days, sessions never ended (no hook
//! and no call for more than a day, or their transcript deleted: a client
//! of the MCP server with no hooks shows it is alive only by its calls,
//! #296), claims on what holds none (an open item claimed before v18) and
//! decisions or notes neither open nor discarded, which the triggers of v18
//! refuse only in new writes (#295), superseded items or duplicates open
//! (reopened before v41 refused it, #322), links made both ways round before
//! that was refused (#331), claims of ended sessions, claims 3+
//! days old, the base branch
//! registered as a branch with pending writes (#330), the base branch
//! gone from the repository (renamed, it is followed; #269), branches to
//! resolve (`branch.rs`), branches written to after being resolved,
//! worktrees gone (the focus of one that was moved follows it, by its
//! branch; sessions left open in one that was removed are ended), tags
//! that are not topics, active rules whose scope is not a valid glob, which
//! no path brings (stored before they were refused, #308), and
//! keys, tokens or passwords stored before nomd refused them ([`crate::secrets`]):
//! in what was written on purpose always (reported, to be written again
//! without the value; the texts no command writes again, `UNWRITABLE`, are
//! masked by `--fix` in the full run, #769), in the captured messages, injected
//! texts, log of calls, review rounds and history only in the full run (`--fix` masks them; for the
//! history, append-only by a trigger, the trigger is dropped and created
//! again around the masking, in one transaction, #177; older backups keep
//! the values).
//! In the full run, file references of open items whose file is gone:
//! one renamed by `git mv`, staged or committed, is moved to the new path
//! with `--fix`; one removed is only reported (#197). Also in the full
//! run, the markdown archive against `md_files` (#415): a row whose copy
//! is gone or changed, and a file in the archive with no row, which
//! nothing else finds; only reported.
//! It fails only if an `error` is left.
//!
//! A session ends at `SessionEnd`, which does not run when the desktop app
//! quits: the app stops the CLI at once. Deleting the session afterwards
//! removes its transcript, so an open session that had a prompt, has been
//! quiet (no hook, no call) for a minute and whose transcript file is
//! gone (its folder still there) is ended without waiting the day. A run
//! with `--no-session-persistence` never writes the file: if it outlasts
//! that minute without a hook or a call, it is ended too, and its next
//! prompt reopens it.
//!
//! With `fix`, only safe repairs are made:
//!
//! - in any run: rebuilding the search index, ending those sessions (and
//!   releasing their claims), releasing claims of ended sessions and those
//!   on what holds none, taking the base out of the branches, and removing
//!   the later of two `related` links between the same items;
//! - with a repository to read: making the branch the base was renamed to
//!   the base, marking branches the repository shows as merged, moving or
//!   dropping the focus of a worktree that is gone, and ending the sessions
//!   left open in one;
//! - in the full run (not with `--quick`): masking secrets in the captured
//!   text and the review rounds (`CAPTURED`), in the summary of an item and
//!   the distinctions of a topic (`UNWRITABLE`) and in the history
//!   (`HISTORY`), which rewrites those values, and, with a repository,
//!   moving file references to a renamed file.
//!
//! The rest is reported. Each finding says whether `fix`
//! has a repair for it ([`Finding::fixable`], #383), so `nomd verify`
//! points to `--fix` only when it would change something, and a repair
//! that failed is told apart from a finding with none, with why it failed
//! ([`Finding::repair_error`], #585): a session's start gives it whatever
//! the severity.
//! The repairs are nomd's upkeep, signed by no session (#285): the session
//! that runs them, at its start or by hand, did not work by them, and they
//! are not in its draft nor make the Stop hook ask it for a handoff.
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

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use crate::branch::Verdict;
use crate::search::{StaleRows, search_body, search_text};
use crate::{LinkKind, Result, Store, git};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        })
    }
}

/// One thing a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub check: &'static str,
    pub message: String,
    /// `fix` has a repair for it (#383): a run without `fix` can point to
    /// it, and a run with `fix` that left it unrepaired failed. The others
    /// are for a person (the message says what to run) or only reported.
    pub fixable: bool,
    /// Repaired by this run (`fix`). Only a fixable finding is.
    pub fixed: bool,
    /// Why this run (`fix`) did not repair it (#585): the repair was tried
    /// and failed, for all or some of what the finding names.
    pub repair_error: Option<String>,
}

/// What a run did about a finding.
enum Repair {
    /// `fix` has no repair for it.
    None,
    /// It has, and this run was not to make it.
    Offered,
    Made,
    /// Tried, and why it was not made.
    Failed(String),
}

impl Repair {
    /// Makes the repair, with `fix`.
    fn run(fix: bool, repair: impl FnOnce() -> Result<()>) -> Repair {
        if !fix {
            return Repair::Offered;
        }
        match repair() {
            Ok(()) => Repair::Made,
            Err(e) => Repair::Failed(e.to_string()),
        }
    }

    /// With `fix`, makes the repair of each of `all`: one that fails keeps
    /// no other from being made, and each reason is given once, after the
    /// ones it is of (`name`).
    fn each<T>(
        fix: bool,
        all: &[T],
        name: impl Fn(&T) -> String,
        mut repair: impl FnMut(&T) -> Result<()>,
    ) -> Repair {
        if !fix {
            return Repair::Offered;
        }
        let mut failed: Vec<(String, Vec<String>)> = Vec::new();
        for one in all {
            if let Err(e) = repair(one) {
                let why = e.to_string();
                match failed.iter_mut().find(|(w, _)| *w == why) {
                    Some((_, of)) => of.push(name(one)),
                    None => failed.push((why, vec![name(one)])),
                }
            }
        }
        if failed.is_empty() {
            return Repair::Made;
        }
        let failed: Vec<String> = failed
            .into_iter()
            .map(|(why, of)| format!("{}: {why}", of.join(", ")))
            .collect();
        Repair::Failed(failed.join("; "))
    }

    /// Of a repair whose failure ends the run.
    fn done(fix: bool) -> Repair {
        if fix { Repair::Made } else { Repair::Offered }
    }

    fn made(&self) -> bool {
        matches!(self, Repair::Made)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyOptions {
    /// `integrity_check` instead of the faster `quick_check`, and the
    /// checks only the full run makes: file references, the markdown
    /// archive, and secrets in the captured text and the history.
    pub full: bool,
    /// Make the safe repairs.
    pub fix: bool,
}

impl Finding {
    /// Left for a person: not repaired, and more than information or its
    /// repair failed (#585).
    pub fn needs_attention(&self) -> bool {
        !self.fixed && (self.severity != Severity::Info || self.repair_error.is_some())
    }

    /// As a session's start gives it.
    pub fn note(&self) -> String {
        let note = note(self.severity, self.check, &self.message);
        match &self.repair_error {
            Some(why) => format!("{note}{REPAIR_FAILED}{why})"),
            None => note,
        }
    }
}

/// Before why the repair failed, at the end of a finding's note.
const REPAIR_FAILED: &str = " (repair failed: ";

fn note(severity: Severity, check: &str, message: &str) -> String {
    format!("{severity} [{check}]: {message}")
}

/// Messages of findings about one branch, each with the branch.
type About = Vec<(String, String)>;

/// Which checks a run makes (#706).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Every one: `nomd verify`.
    All,
    /// The ones a session's start waits for: queries of the database, no
    /// reading of every row's text, and git only for the base.
    Light,
    /// The others.
    Slow,
}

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

/// A column of text written on purpose, as [`WRITTEN`] gives it.
type Written = (&'static str, &'static str, &'static str, &'static str);

/// The text written on purpose that no command writes again as it is (#769),
/// as [`WRITTEN`] gives it: the summary of closed work, short of reopening
/// it, and what tells a topic from another, which stays when its description
/// changes. A secret is reported by name in any run, as in those, and masked
/// by `--fix` in the full one ([`Store::mask_unwritable`]): not by the quick
/// one that follows a session's start, which nobody asked for.
const UNWRITABLE: &[Written] = &[
    ("items", "resolution", "'item #' || id", "summary"),
    ("topics", "distinctions", "'topic ' || name", "distinctions"),
];

/// What is said, short of `--fix`, of a secret in [`UNWRITABLE`].
const FIX_MASKS: &str = "nomd verify --fix masks it";

/// The text written on purpose that can be written again without the value,
/// where a secret is reported ([`Store::secrets_written`]): table, column,
/// the SQL that names the row (NULL: a row that is not such text) and what
/// the column is called there.
///
/// Every text column of the schema is here, in [`UNWRITABLE`], in
/// [`CAPTURED`], in [`HISTORY`] or in the test's list of those left out, with why (#733).
const WRITTEN: &[Written] = &[
    ("items", "title", "'item #' || id", "title"),
    ("items", "body", "'item #' || id", "body"),
    (
        "items",
        "blocked_reason",
        "'item #' || id",
        "blocked reason",
    ),
    ("items", "review_note", "'item #' || id", "review note"),
    ("items", "choices", "'item #' || id", "choices"),
    ("refs", "value", "'item #' || item_id", "reference"),
    ("rules", "text", "'rule R' || id", "text"),
    ("rules", "scope", "'rule R' || id", "scope"),
    ("rules", "triggers", "'rule R' || id", "triggers"),
    (
        "meta",
        "value",
        "CASE key WHEN 'brief' THEN 'the brief' WHEN 'objective' THEN 'the objective' END",
        "",
    ),
    ("sessions", "summary", "'session ' || id", "handoff summary"),
    (
        "sessions",
        "next_step",
        "'session ' || id",
        "handoff next step",
    ),
    ("topics", "description", "'topic ' || name", "description"),
    ("md_files", "summary", "'md #' || id", "summary"),
    ("md_files", "note", "'md #' || id", "note"),
];

/// The text a secret is masked in, by `--fix` ([`Store::secrets_captured`]):
/// what nomd captured, and the texts of the review rounds, which were
/// written on purpose but have no command that writes them again.
const CAPTURED: &[(&str, &str)] = &[
    ("injections", "message"),
    ("injections", "text"),
    ("sessions", "last_prompt"),
    ("calls", "args"),
    ("calls", "error"),
    ("calls", "judge_error"),
    ("calls", "commits"),
    ("rounds", "title"),
    // The units of its candidates, joined (#749).
    ("round_batches", "label"),
    ("round_candidates", "title"),
    ("round_candidates", "body"),
    ("round_candidates", "category"),
    ("round_candidates", "evidence"),
    ("round_candidates", "scenario"),
    ("round_candidates", "unit"),
    ("round_candidates", "verdict_note"),
];

/// The texts of the append-only tables, by table
/// ([`Store::secrets_in_history`]): each has a trigger `TABLE_append_only`.
/// Of the targets, only a reference's holds text: its value (#325).
const HISTORY: &[(&str, &[&str])] = &[
    ("events", &["old_value", "new_value", "target_id"]),
    ("review_returns", &["why"]),
];

/// What to do with a secret in [`WRITTEN`].
const REWRITE: &str = "rewrite it without the value";

const STALE_IN_PROGRESS_DAYS: i64 = 14;
/// Work waits in review this long before verify names it (#553): finished
/// work that no one approves is not done.
const STALE_REVIEW_DAYS: i64 = 3;
const STALE_CLAIM_DAYS: i64 = 3;
const OPEN_SESSION_DAYS: i64 = 1;

const GONE_TRANSCRIPT_MINUTES: i64 = 1;

fn ago(days: i64) -> String {
    format!("strftime('%Y-%m-%dT%H:%M:%SZ','now','-{days} days')")
}

fn minutes_ago(minutes: i64) -> String {
    format!("strftime('%Y-%m-%dT%H:%M:%SZ','now','-{minutes} minutes')")
}

/// When the session of a `sessions` row was last seen, in SQL: its last
/// hook (`activity_at`, or its start before any) or its last call
/// (`calls`, #499), whichever came later. A client of the MCP server with
/// no hooks leaves only calls: by the hooks alone, its session was dead a
/// day after it opened, however busy (#296).
pub(crate) const SEEN: &str = "max(coalesce(activity_at, started_at),
                        coalesce((SELECT max(c.at) FROM calls c
                                   WHERE c.session_id = sessions.id), ''))";

/// The transcript was there and is not: an absolute path (one written on
/// another system, such as a Windows path read from WSL, is not judged)
/// whose folder still exists and the file does not.
fn transcript_deleted(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_some_and(Path::is_dir) && !path.exists()
}

fn ids(v: &[i64]) -> String {
    v.iter()
        .map(|i| format!("#{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Two worktree roots are the same folder: git writes them with forward
/// slashes; Windows paths ignore case.
fn same_root(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_owned();
    let (a, b) = (norm(a), norm(b));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// A worktree root that was removed: absolute, its parent folder still
/// there, itself gone (not a drive that is just not mounted).
fn root_gone(root: &str) -> bool {
    let p = Path::new(root);
    p.is_absolute() && p.parent().is_some_and(Path::is_dir) && !p.exists()
}

impl Store {
    /// File references of open items whose path is not in the worktree of
    /// `repo` (#197). One renamed by `git mv`, staged or committed, is moved
    /// to the new path with `fix`; one with no rename to a file that exists
    /// is only reported.
    fn check_file_refs(
        &mut self,
        repo: &Path,
        fix: bool,
        push: &mut impl FnMut(Severity, &'static str, String, Repair),
    ) -> Result<()> {
        let Some(root) = git::info(repo).map(|g| g.toplevel) else {
            return Ok(());
        };
        let refs: Vec<(i64, String)> = self
            .connection()
            .prepare(
                "SELECT r.item_id, r.value FROM refs r JOIN items i ON i.id = r.item_id
                  WHERE r.kind = 'file' AND i.status NOT IN ('done','discarded')
                  ORDER BY r.item_id, r.value",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut moved = Vec::new();
        let mut gone = Vec::new();
        for (id, path) in refs {
            if root.join(&path).exists() {
                continue;
            }
            // A new path that reads as a secret would be refused (#325): the
            // reference is reported, not moved.
            let new = git::renamed_to(&root, &path)
                .filter(|n| root.join(n).exists() && crate::secrets::scan(n).is_empty());
            let shown = crate::secrets::mask(&path);
            match new {
                Some(new) => {
                    if fix {
                        self.move_file_ref(id, &path, &new)?;
                    }
                    moved.push(format!("#{id} {shown} -> {new}"));
                }
                None => gone.push(format!("#{id} {shown}")),
            }
        }
        if !moved.is_empty() {
            push(
                Severity::Warning,
                "files",
                format!(
                    "file reference(s) to a renamed file: {}{}",
                    moved.join(", "),
                    if fix {
                        ": moved"
                    } else {
                        "; nomd verify --fix moves them"
                    }
                ),
                Repair::done(fix),
            );
        }
        if !gone.is_empty() {
            push(
                Severity::Info,
                "files",
                format!(
                    "open item(s) name file(s) no longer in the worktree: {}",
                    gone.join(", ")
                ),
                Repair::None,
            );
        }
        Ok(())
    }

    /// The base is in the repository (#269). `init` records it once, and a
    /// base renamed afterwards (`git branch -M main` after an init on
    /// `master`, the flow GitHub suggests) left every write on the main
    /// line pending and no merge detected. Renamed, by the new branch's
    /// reflog (as #182 reads it for the other branches), the base follows
    /// it with `fix`: the new name's pending writes become definitive.
    /// Gone with no rename, or renamed to more than one branch, it is
    /// reported with the command that sets it. Deleted only locally, its
    /// remote branch still counts and nothing is said; nor before the
    /// first commit, when no branch exists yet.
    fn check_base(
        &mut self,
        repo: &Path,
        fix: bool,
        push: &mut impl FnMut(Severity, &'static str, String, Repair),
    ) -> Result<()> {
        let Some(base) = self.base_branch().map(str::to_owned) else {
            return Ok(());
        };
        if git::commit_of(repo, &format!("refs/heads/{base}")).is_some()
            || git::head_commit(repo).is_none()
        {
            return Ok(());
        }
        let mut to: Vec<String> = git::renames(repo)
            .into_iter()
            .filter(|r| r.from == base)
            .map(|r| r.to)
            .collect();
        to.sort();
        to.dedup();
        if let [new] = to.as_slice() {
            let repair = Repair::run(fix, || self.set_base_branch(new));
            push(
                Severity::Warning,
                "branches",
                format!(
                    "the base branch {base} was renamed to {new}{}",
                    if repair.made() {
                        format!(": {new} is the base now")
                    } else {
                        format!("; nomd verify --fix (or nomd branch base {new}) makes it the base")
                    }
                ),
                repair,
            );
            return Ok(());
        }
        if to.is_empty() && !self.base_commits(repo).is_empty() {
            return Ok(());
        }
        let hint = if to.is_empty() {
            match (git::origin_head(repo), git::local_branches(repo).as_slice()) {
                (Some(h), _) if h != base => format!(" (origin/HEAD is {h})"),
                (_, [only]) => format!(" (the only local branch is {only})"),
                _ => String::new(),
            }
        } else {
            format!(" (it was renamed to {})", to.join(" and to "))
        };
        push(
            Severity::Warning,
            "branches",
            format!(
                "the base branch {base} is not in the repository: every write on the main line \
                 stays pending and no merge is detected. Set the base: nomd branch base \
                 NAME{hint}"
            ),
            Repair::None,
        );
        Ok(())
    }

    /// Worktrees gone (#192), from `git worktree list` read in `repo`. The
    /// focus of one is kept by its root (#167): after `git worktree move`
    /// it follows the branch the worktree's last session was on to the
    /// worktree now on it (unless that one has a focus of its own);
    /// otherwise it is dropped. A session left open in a worktree removed
    /// (`git worktree remove`, the folder deleted) is ended.
    fn check_worktrees(
        &mut self,
        repo: &Path,
        fix: bool,
        current: Option<i64>,
        push: &mut impl FnMut(Severity, &'static str, String, Repair),
    ) -> Result<()> {
        let live = git::worktrees(repo);
        if live.is_empty() {
            return Ok(());
        }
        let exists = |root: &str| live.iter().any(|(w, _)| same_root(w, root));
        let focused = self.focused_worktrees()?;
        for (root, topics) in &focused {
            if root.is_empty() || exists(root) || !root_gone(root) {
                continue;
            }
            let branch: Option<String> = self
                .connection()
                .query_row(
                    "SELECT branch FROM sessions WHERE worktree = ?1 AND branch IS NOT NULL
                      ORDER BY id DESC LIMIT 1",
                    [root],
                    |r| r.get(0),
                )
                .optional()?;
            let to = branch.and_then(|b| {
                live.iter()
                    .find(|(w, lb)| {
                        lb.as_deref() == Some(b.as_str())
                            && !focused.iter().any(|(f, _)| same_root(f, w))
                    })
                    .map(|(w, _)| w.clone())
            });
            let repair = Repair::run(fix, || self.move_focus(root, to.as_deref()));
            let message = match &to {
                Some(w) => format!(
                    "the worktree {root} is gone; its focus ({topics}) follows its branch to {w}"
                ),
                None => format!("the worktree {root} is gone; its focus ({topics}) is dropped"),
            };
            push(Severity::Info, "worktrees", message, repair);
        }

        let open: Vec<(i64, String)> = self
            .connection()
            .prepare(&format!(
                "SELECT id, worktree FROM sessions
                  WHERE ended_at IS NULL AND worktree IS NOT NULL
                    AND {SEEN} < {}
                    AND id IS NOT ?1 ORDER BY id",
                minutes_ago(GONE_TRANSCRIPT_MINUTES)
            ))?
            .query_map([current], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let gone: Vec<i64> = open
            .into_iter()
            .filter(|(_, w)| !exists(w) && root_gone(w))
            .map(|(id, _)| id)
            .collect();
        if !gone.is_empty() {
            let repair = self.end_sessions(fix, &gone);
            push(
                Severity::Info,
                "sessions",
                format!(
                    "{} session(s) never ended in a worktree that was removed: {}",
                    gone.len(),
                    gone.iter()
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                repair,
            );
        }
        Ok(())
    }

    /// Ends the sessions `open`, with `fix`: the repair of each finding of
    /// sessions never ended.
    fn end_sessions(&mut self, fix: bool, open: &[i64]) -> Repair {
        Repair::each(fix, open, i64::to_string, |&id| {
            self.close_session(id, None)
        })
    }

    /// Releases the claims, each an item and its holder, with `fix`.
    fn release_all(&mut self, fix: bool, claims: &[(i64, String)]) -> Repair {
        Repair::each(
            fix,
            claims,
            |(id, _)| format!("#{id}"),
            |(id, holder)| self.release_for_upkeep(*id, holder),
        )
    }

    /// Runs every check. `repo` is the worktree to read branches from
    /// (`None`: branch checks are skipped). The actor's session is never
    /// ended by it, and its repairs are signed by no session (#285).
    pub fn verify(&mut self, repo: Option<&Path>, opts: VerifyOptions) -> Result<Vec<Finding>> {
        let current = self.actor().session_id;
        self.upkeep(|s| s.checks(repo, opts, current, Part::All))
            .map(|(found, _)| found)
    }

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

    /// What SQLite's own check `pragma` found, if anything.
    fn integrity_message(&self, pragma: &str) -> Result<Option<String>> {
        let problems: Vec<String> = self
            .connection()
            .prepare(&format!("PRAGMA {pragma}"))?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok((problems != ["ok"]).then(|| {
            format!(
                "{pragma}: {}; restore a backup (nomd backup --list)",
                problems.join("; ")
            )
        }))
    }

    fn foreign_keys_message(&self) -> Result<Option<String>> {
        let fk: i64 = self.connection().query_row(
            "SELECT count(*) FROM pragma_foreign_key_check",
            [],
            |r| r.get(0),
        )?;
        Ok((fk > 0).then(|| format!("{fk} row(s) point to rows that do not exist")))
    }

    /// What is wrong with the search index, if anything.
    fn search_problem(&self) -> Result<Option<SearchProblem>> {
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

    /// The `part` of [`Store::verify`], with `current` the session it never
    /// ends. With each finding about one branch, its message and that
    /// branch.
    fn checks(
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
                    format!("items in a blocks cycle: {}", ids(&blocks)),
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
                    format!("items that are their own ancestor: {}", ids(&parents)),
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
                        ids(&quiet)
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
                        ids(&unreviewed)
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
                        ids(&misplaced_ids)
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
                    format!("claimed by sessions that ended: {}", ids(&list)),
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

    /// What is said of the secrets in what was written on purpose, in
    /// `columns` ([`Store::secrets_written`]), if any, and `what` to do or done
    /// about them.
    fn secrets_message(&self, columns: &[Written], what: &str) -> Result<Option<String>> {
        let written = self.secrets_written(columns)?;
        Ok((!written.is_empty()).then(|| {
            format!(
                "possible key, token or password in {}: {what}",
                written.join(", ")
            )
        }))
    }

    /// Masks the secrets in [`UNWRITABLE`]. What an item is searched by holds
    /// its summary (#288), and is written with it. A text changed since it
    /// was read is left for the next run.
    fn mask_unwritable(&self) -> Result<()> {
        use std::borrow::Cow;

        let conn = self.connection();
        let summaries: Vec<(i64, Option<String>, String)> = conn
            .prepare("SELECT id, body, resolution FROM items WHERE resolution IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, body, text) in summaries {
            if let Cow::Owned(masked) = crate::secrets::mask(&text) {
                let searched = search_body(body.as_deref(), Some(&masked));
                conn.execute(
                    "UPDATE items SET resolution = ?1, search_body = ?2
                      WHERE id = ?3 AND resolution = ?4 AND body IS ?5",
                    rusqlite::params![masked, searched, id, text, body],
                )?;
            }
        }
        let distinctions: Vec<(String, String)> = conn
            .prepare("SELECT name, distinctions FROM topics WHERE distinctions IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (name, text) in distinctions {
            if let Cow::Owned(masked) = crate::secrets::mask(&text) {
                conn.execute(
                    "UPDATE topics SET distinctions = ?1 WHERE name = ?2 AND distinctions = ?3",
                    [masked, name, text],
                )?;
            }
        }
        Ok(())
    }

    /// Where text written on purpose, in `columns`, holds a secret: `item
    /// #12 body (a GitHub token)`. Never the value.
    fn secrets_written(&self, columns: &[Written]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for (table, column, place, field) in columns {
            let rows: Vec<(String, String)> = self
                .connection()
                .prepare(&format!(
                    "SELECT {place}, {column} FROM {table}
                      WHERE {column} IS NOT NULL AND {place} IS NOT NULL"
                ))?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (place, text) in rows {
                if let Some(s) = crate::secrets::scan(&text).first() {
                    let place = if field.is_empty() {
                        place
                    } else {
                        format!("{place} {field}")
                    };
                    out.push(format!("{place} ({})", s.kind));
                }
            }
        }
        Ok(out)
    }

    /// Values of [`CAPTURED`] with a secret (masked or refused when
    /// recorded, but by the detector of that version, #677); masked with
    /// `fix`. Returns how many. The arguments of an MCP call are JSON,
    /// masked string by string ([`crate::secrets::mask_json`]).
    fn secrets_captured(&self, fix: bool) -> Result<usize> {
        let conn = self.connection();
        let mut n = 0;
        for (table, column) in CAPTURED {
            let json = if *column == "args" {
                "via = 'mcp'"
            } else {
                "0"
            };
            let rows: Vec<(i64, String, bool)> = conn
                .prepare(&format!(
                    "SELECT rowid, {column}, {json} FROM {table} WHERE {column} IS NOT NULL"
                ))?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (rowid, text, json) in rows {
                let masked = if json {
                    crate::secrets::mask_json(&text)
                } else {
                    crate::secrets::mask(&text)
                };
                if let std::borrow::Cow::Owned(masked) = masked {
                    n += 1;
                    if fix {
                        conn.execute(
                            &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                            rusqlite::params![masked, rowid],
                        )?;
                    }
                }
            }
        }
        // The files of a candidate: a table with no rowid, its value in the
        // key, so two files under one mask become one.
        let files: Vec<(i64, String)> = conn
            .prepare("SELECT candidate, value FROM round_refs WHERE kind = 'file'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (candidate, file) in files {
            if let std::borrow::Cow::Owned(masked) = crate::secrets::mask(&file) {
                n += 1;
                if fix {
                    conn.execute(
                        "UPDATE OR REPLACE round_refs SET value = ?1
                          WHERE candidate = ?2 AND kind = 'file' AND value = ?3",
                        rusqlite::params![masked, candidate, file],
                    )?;
                }
            }
        }
        Ok(n)
    }

    /// Values of [`HISTORY`] with a secret; masked with `fix` (#177). Returns
    /// how many. These tables are append-only by a trigger: masking drops it
    /// and creates it again from its own SQL, in one transaction that
    /// changes nothing else, so no migration is needed and the rule holds
    /// for every other write.
    fn secrets_in_history(&self, fix: bool) -> Result<usize> {
        let conn = self.connection();
        let mut n = 0;
        for (table, columns) in HISTORY {
            let mut changes = Vec::new();
            for column in *columns {
                let target = *column == "target_id";
                let of = if target { "target_type = 'ref'" } else { "1" };
                let mut stmt = conn.prepare(&format!(
                    "SELECT rowid, {column} FROM {table} WHERE {column} IS NOT NULL AND {of}"
                ))?;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    let text: String = r.get(1)?;
                    let masked = if target {
                        crate::render::masked_target("ref", &text)
                    } else {
                        crate::secrets::mask(&text)
                    };
                    if let std::borrow::Cow::Owned(masked) = masked {
                        changes.push((*column, r.get::<_, i64>(0)?, masked));
                    }
                }
            }
            n += changes.len();
            if !fix || changes.is_empty() {
                continue;
            }
            let trigger = format!("{table}_append_only");
            let sql: String = conn.query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                [&trigger],
                |r| r.get(0),
            )?;
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(&format!("DROP TRIGGER {trigger}"))?;
            for (column, rowid, masked) in &changes {
                tx.execute(
                    &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                    rusqlite::params![masked, rowid],
                )?;
            }
            tx.execute_batch(&sql)?;
            tx.commit()?;
        }
        Ok(n)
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
    fn message(&self) -> String {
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
        format!("{}; nomd reindex rebuilds it", what.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::{CAPTURED, HISTORY, UNWRITABLE, WRITTEN};

    /// The text columns no secret is looked for in, by why.
    const LEFT_OUT: &[(&str, &[&str])] = &[
        (
            "made from other columns of the row",
            &[
                "items.search_title",
                "items.search_body",
                "rules.search_text",
            ],
        ),
        (
            "a command the hook records already checked, gone in ten minutes",
            &["shell_calls.command"],
        ),
        (
            "looked at apart from the lists, its table having no rowid (`secrets_captured`)",
            &["round_refs.value"],
        ),
        (
            "paths, branches and commits",
            &[
                "branches.name",
                "branches.worktree",
                "branches.start_commit",
                "items.origin_branch",
                "rules.origin_branch",
                "events.branch",
                "sessions.branch",
                "sessions.worktree",
                "sessions.commit_hash",
                "sessions.start_commit",
                "sessions.start_files",
                "sessions.files",
                "sessions.transcript",
                "sessions.handoff_commit",
                "sessions.commit_worktree",
                "sessions.branch_commit",
                "sessions.handoff_files",
                "md_files.path",
                "md_files.archive_path",
                "md_files.sha256",
                "md_files.worktree",
                "tool_calls.dir",
            ],
        ),
        (
            "dates",
            &[
                "branches.created_at",
                "branches.resolved_at",
                "calls.at",
                "compactions.at",
                "events.at",
                "events.reverted_at",
                "injections.at",
                "items.claimed_at",
                "items.closed_at",
                "items.created_at",
                "items.due",
                "items.updated_at",
                "links.created_at",
                "md_files.archived_at",
                "md_files.done_at",
                "md_reads.at",
                "round_batches.taken_at",
                "round_candidates.added_at",
                "round_candidates.verdict_at",
                "rounds.closed_at",
                "rounds.opened_at",
                "rules.created_at",
                "rules.updated_at",
                "sessions.activity_at",
                "sessions.context_reset_at",
                "sessions.ended_at",
                "sessions.started_at",
                "sessions.summarized_at",
                "sessions.taken_over_at",
                "shell_calls.at",
                "tool_calls.at",
                "topics.created_at",
                "topics.updated_at",
            ],
        ),
        (
            "ids and names (of agents, reviewers and topics)",
            &[
                "calls.agent",
                "compactions.token",
                "events.agent",
                "injections.agent",
                "items.claimed_by",
                "md_reads.agent",
                "meta.key",
                "round_batches.holder",
                "round_candidates.added_by",
                "round_candidates.verdict_by",
                "rounds.opened_by",
                "sessions.external_id",
                "shell_calls.agent_id",
                "tags.name",
                "tool_calls.agent_id",
                "tool_calls.agent_type",
                "tool_calls.tool_use_id",
                "topic_aliases.alias",
                "topic_aliases.topic",
                "topics.name",
            ],
        ),
        (
            "values nomd chooses",
            &[
                "branches.state",
                "calls.judge",
                "calls.name",
                "calls.via",
                "events.action",
                "events.field",
                "events.target_type",
                "injections.origin",
                "injections.piece",
                "injections.signals",
                "injections.target_type",
                "injections.via",
                "items.kind",
                "items.status",
                "links.kind",
                "md_files.category",
                "md_files.parts_read",
                "md_files.status",
                "refs.kind",
                "review_returns.decided_by",
                "round_candidates.confidence",
                "round_candidates.kind",
                "round_candidates.severity",
                "round_candidates.verdict",
                "round_refs.kind",
                "sessions.ended_by",
                "sessions.handoff_source",
                "sessions.harness",
                "sessions.opened_by",
                "shell_calls.shell",
            ],
        ),
    ];

    /// #733: a text column added to the schema says whether a secret is
    /// looked for in it: in [`WRITTEN`], [`UNWRITABLE`], [`CAPTURED`] or
    /// [`HISTORY`], or left out here.
    #[test]
    fn every_text_column_is_looked_at_or_left_out() {
        let s = crate::Store::open_in_memory(crate::Actor::default()).unwrap();
        let schema: Vec<String> = s
            .connection()
            .prepare(
                "SELECT t.name || '.' || c.name
                   FROM pragma_table_list t JOIN pragma_table_info(t.name) c
                  WHERE t.schema = 'main' AND t.type = 'table'
                    AND t.name NOT LIKE 'sqlite_%' AND c.type = 'TEXT'
                  ORDER BY 1",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let mut known: Vec<String> = WRITTEN
            .iter()
            .chain(UNWRITABLE)
            .map(|(t, c, ..)| format!("{t}.{c}"))
            .chain(CAPTURED.iter().map(|(t, c)| format!("{t}.{c}")))
            .chain(
                HISTORY
                    .iter()
                    .flat_map(|(t, columns)| columns.iter().map(move |c| format!("{t}.{c}"))),
            )
            .chain(
                LEFT_OUT
                    .iter()
                    .flat_map(|(_, columns)| columns.iter().map(|c| (*c).to_owned())),
            )
            .collect();
        known.sort();
        let missing: Vec<_> = schema.iter().filter(|c| !known.contains(c)).collect();
        assert!(
            missing.is_empty(),
            "text columns in none of WRITTEN, UNWRITABLE, CAPTURED, HISTORY and LEFT_OUT: {missing:#?}"
        );
        let gone: Vec<_> = known.iter().filter(|c| !schema.contains(c)).collect();
        assert!(gone.is_empty(), "not text columns of the schema: {gone:?}");
        let twice: Vec<_> = known.windows(2).filter(|w| w[0] == w[1]).collect();
        assert!(twice.is_empty(), "listed twice: {twice:?}");
    }

    /// The orphan-claims query builds holder names as `'session-' || id`.
    #[test]
    fn holder_format_matches_the_query() {
        assert_eq!(crate::session_holder(7), "session-7");
    }
}

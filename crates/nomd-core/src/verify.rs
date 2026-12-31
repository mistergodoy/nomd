//! `nomd verify`: integrity, invariants the schema cannot express, and
//! things that need a person.
//!
//! It is the fourth of the layers that keep the database consistent: the
//! schema refuses the invalid (CHECK, foreign keys, triggers), the single
//! write path in [`crate::Store`] dates, checks cycles and records events,
//! migrations are versioned by `PRAGMA user_version`, and this module
//! catches what got past them. Backups (`VACUUM INTO`, `db/copies.rs`) and
//! hygiene (`PRAGMA optimize`) come after.
//!
//! Checks: `integrity_check` (`quick_check` with `--quick`),
//! `foreign_key_check`, `integrity-check` of both FTS tables, stale `search_*`
//! columns, cycles in `blocks` and `parent_id`, items `in_progress` untouched
//! for 14+ days, items in review untouched for 3+ days (#553), sessions never
//! ended (no hook and no call for more than a day, or their transcript
//! deleted: a client of the MCP server with no hooks shows it is alive only by
//! its calls, #296), claims on what holds none (an open item claimed before
//! v18) and decisions or notes neither open nor discarded, which the triggers
//! of v18 refuse only in new writes (#295), superseded items or duplicates
//! open (reopened before v41 refused it, #322), links made both ways round
//! before that was refused (#331), claims of ended sessions, claims 3+ days
//! old, the base branch registered as a branch with pending writes (#330), the
//! base branch gone from the repository (renamed, it is followed; #269),
//! branches to resolve (`branch/review.rs`), branches written to after being
//! resolved, worktrees gone (the focus of one that was moved follows it, by
//! its branch; sessions left open in one that was removed are ended), tags
//! that are not topics, active rules whose scope is not a valid glob, which no
//! path brings (stored before they were refused, #308), images whose file is
//! gone from `files/`, and keys, tokens or passwords stored before nomd
//! refused them ([`crate::secrets`]): in what was written on purpose always
//! (reported, to be written again without the value; the texts no command
//! writes again, `UNWRITABLE`, are masked by `--fix` in the full run, #769),
//! in the captured messages, injected texts, log of calls, review rounds and
//! history only in the full run (`--fix` masks them; for the history,
//! append-only by a trigger, the trigger is dropped and created again around
//! the masking, in one transaction, #177; older backups keep the values).
//!
//! In the full run, file references of open items whose file is gone: one
//! renamed by `git mv`, staged or committed, is moved to the new path with
//! `--fix`; one removed is only reported (#197). Also in the full run, the
//! markdown archive against `md_files` (#415): a row whose copy is gone or
//! changed, and a file in the archive with no row, which nothing else finds;
//! only reported.
//!
//! It fails only if an `error` is left.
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
//!   text and the review rounds (`CAPTURED`), in the summary of an item, the
//!   distinctions of a topic and the handoff of an ended session
//!   (`UNWRITABLE`) and in the history (`HISTORY`), which rewrites those
//!   values, and, with a repository, moving file references to a renamed
//!   file.
//!
//! The rest is reported. Each finding says whether `fix` has a repair for it
//! ([`Finding::fixable`], #383), so `nomd verify` points to `--fix` only when
//! it would change something, and a repair that failed is told apart from a
//! finding with none, with why it failed ([`Finding::repair_error`], #585): a
//! session's start gives it whatever the severity. The repairs are nomd's
//! upkeep, signed by no session (#285): the session that runs them, at its
//! start or by hand, did not work by them, and they are not in its draft nor
//! make the Stop hook ask it for a handoff.

use std::path::Path;

use crate::{Result, Store};

mod checks;
mod files;
mod finding;
mod integrity;
mod open_sessions;
mod records;
mod repository;
mod stored_secrets;
mod upkeep;

pub use finding::{Finding, Severity};
pub(crate) use integrity::SearchProblem;
pub(crate) use open_sessions::SEEN;
pub use upkeep::UpkeepRound;

use checks::Part;

/// Whether `path`, of a file or folder that was there, was removed: its folder
/// is there and it is not. Not one whose folder is missing too (a drive that
/// is just not mounted), nor one written on another system, such as a Windows
/// path read from WSL, which is not absolute here.
fn gone(path: &str) -> bool {
    let path = Path::new(path);
    path.is_absolute() && path.parent().is_some_and(Path::is_dir) && !path.exists()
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

impl Store {
    /// Runs every check. `repo` is the worktree the repository is read from
    /// (`None`: what needs it is skipped: worktrees, file references, the base
    /// and the branches to resolve). The actor's session is never ended by it,
    /// and its repairs are signed by no session (#285).
    pub fn verify(&mut self, repo: Option<&Path>, opts: VerifyOptions) -> Result<Vec<Finding>> {
        let current = self.actor().session_id;
        self.as_upkeep(|s| s.checks(repo, opts, current, Part::All))
    }
}

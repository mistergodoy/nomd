//! Sessions left open, and when one is taken as over.
//!
//! A session ends at `SessionEnd`, which does not run when the desktop app
//! quits: the app stops the CLI at once. Deleting the session afterwards
//! removes its transcript, so an open session that had a prompt, has been
//! quiet (no hook, no call) for a minute and whose transcript file is
//! gone (its folder still there) is ended without waiting the day. A run
//! with `--no-session-persistence` never writes the file: if it outlasts
//! that minute without a hook or a call, it is ended too, and its next
//! prompt reopens it.

use std::path::Path;

use super::checks::Run;
use super::finding::{Repair, Severity};
use crate::store::ago;
use crate::text::ids;
use crate::{Result, Store, db};

const OPEN_SESSION_DAYS: i64 = 1;

/// How long a session is quiet before what is gone (its transcript, its
/// worktree) says that it is over.
pub(super) const GONE_MINUTES: i64 = 1;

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

impl Store {
    pub(super) fn check_open_sessions(&mut self, run: &mut Run) -> Result<()> {
        let open: Vec<i64> = db::rows(
            self.connection(),
            &format!(
                "SELECT id FROM sessions
                  WHERE ended_at IS NULL AND {SEEN} < {}
                    AND id IS NOT ?1 ORDER BY id",
                ago(OPEN_SESSION_DAYS, "days")
            ),
            [run.current],
            |r| r.get(0),
        )?;
        self.end_sessions(run, &open, |n| {
            format!("{n} session(s) quiet for a day and never ended (no SessionEnd)")
        });
        // Open, quiet for a moment, and its transcript is gone: the session
        // was deleted (the desktop app removes the file) after it stopped
        // without SessionEnd (the app quit). Only once it had a prompt, so
        // the file had time to be written.
        let candidates: Vec<(i64, String)> = db::rows(
            self.connection(),
            &format!(
                "SELECT id, transcript FROM sessions
                  WHERE ended_at IS NULL AND transcript IS NOT NULL AND last_prompt IS NOT NULL
                    AND {SEEN} < {} AND {SEEN} >= {}
                    AND id IS NOT ?1 ORDER BY id",
                ago(GONE_MINUTES, "minutes"),
                ago(OPEN_SESSION_DAYS, "days")
            ),
            [run.current],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let gone: Vec<i64> = candidates
            .into_iter()
            .filter(|(_, t)| transcript_deleted(Path::new(t)))
            .map(|(id, _)| id)
            .collect();
        self.end_sessions(run, &gone, |n| {
            format!("{n} session(s) never ended whose transcript was deleted")
        });
        Ok(())
    }

    /// Reports the sessions `open`, `what` they are given how many, and ends
    /// them, with `fix`.
    pub(super) fn end_sessions(
        &mut self,
        run: &mut Run,
        open: &[i64],
        what: impl FnOnce(usize) -> String,
    ) {
        if open.is_empty() {
            return;
        }
        let repair = Repair::each(run.fix, open, i64::to_string, |&id| {
            self.close_session(id, None)
        });
        run.push(
            Severity::Info,
            "sessions",
            format!("{}: {}", what(open.len()), ids("", open)),
            repair,
        );
    }
}

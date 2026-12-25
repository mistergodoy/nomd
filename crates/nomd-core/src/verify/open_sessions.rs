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

use super::finding::Repair;
use crate::Store;

pub(super) const OPEN_SESSION_DAYS: i64 = 1;

pub(super) const GONE_TRANSCRIPT_MINUTES: i64 = 1;

pub(super) fn minutes_ago(minutes: i64) -> String {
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
pub(super) fn transcript_deleted(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_some_and(Path::is_dir) && !path.exists()
}

impl Store {
    /// Ends the sessions `open`, with `fix`: the repair of each finding of
    /// sessions never ended.
    pub(super) fn end_sessions(&mut self, fix: bool, open: &[i64]) -> Repair {
        Repair::each(fix, open, i64::to_string, |&id| {
            self.close_session(id, None)
        })
    }
}

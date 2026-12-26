//! What the hooks keep of a session as it goes: its last message, the files
//! changed, HEAD, and whether a turn is open.
//!
//! The files are what `git status` shows at each hook, so `git restore`,
//! `git reset` (#189) and `git stash` (#191: they leave with the stash and
//! come back with pop or apply) are followed; a draft names only what is
//! there at its last hook, and never calls stashed work lost. The Stop hook
//! asks for the handoff again when HEAD moved past the commit it names; a
//! `git commit --amend` of that commit rewrites it, and the handoff follows
//! it (`Store::note_amend`, #190).
//!
//! The session keeps the files already changed when it opened
//! (`start_files`, the baseline) and, at each hook, those changed then
//! that are not in it (`files`), both whole: only what the draft shows is
//! cut (`SHOWN_FILES`). Each list was once cut to its first 50 when kept,
//! and past 50 changed files the two stopped being comparable: a file
//! sorting after the 50th never counted, and files of the baseline
//! counted as the session's once others left the status (#284).
//!
//! HEAD and files that moved while the session was idle, between its turns,
//! were moved by someone else (another session in the same folder, the
//! person): they are not the session's work, in the draft or for the Stop
//! hook (`Store::note_idle`, #222). Idle is "no turn open"
//! (`sessions.turn_open`): the UserPromptSubmit hook opens a turn; the Stop
//! hook that lets it end, and the start and the end of the session's
//! process, close it (the start only one opened before it began: its first
//! message may open one while it runs, #700). So whichever hook first sees
//! what moved while idle
//! leaves it out, not only the next message: a resume, a `/compact` and the
//! end of the session record HEAD before any message (#262). A turn that
//! ends without the Stop hook (interrupted with Esc) stays open: what moved
//! until the next message is the session's (#263), as is what moves while
//! a message comes in the middle of a turn. The opposite limit: what
//! someone else commits during the session's turn, or after a turn that
//! was interrupted, counts as the session's.
//!
//! Each hook reads HEAD in the folder of its event, which follows the
//! session's `cd` and EnterWorktree, and keeps the worktree it read it in
//! (`commit_worktree`). A handoff names the HEAD of that worktree, not
//! that of the folder of whoever records it (#261): the MCP server stays
//! in the folder it started in, and in another worktree the two HEADs
//! never matched, so the Stop hook asked at the end of every turn. A
//! session that moves to another worktree during a turn may be asked once
//! more (the handoff names where the hooks last read HEAD); the next
//! handoff names the new place.
//!
//! HEAD read with the worktree on the branch the session started on is
//! also kept apart (`branch_commit`): what verify knows that branch
//! reached once it is deleted (#266, [`crate::branch`]). `commit_hash`
//! follows HEAD wherever the session goes: one that left its branch for
//! the base would have the base's tip there, which made a branch deleted
//! unmerged read as merged.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};

use crate::store::NOW;
use crate::text::cut;
use crate::{Result, Store};

/// How much of the user's last message is kept.
pub(super) const PROMPT_CHARS: usize = 300;

/// What a hook saw now.
#[derive(Debug, Default, Clone)]
pub struct Activity<'a> {
    /// The user's message (UserPromptSubmit).
    pub prompt: Option<&'a str>,
    /// The worktree's changed files (git).
    pub files: &'a [String],
    /// HEAD.
    pub head: Option<&'a str>,
    /// The branch HEAD is on; `None` when it is detached
    /// (`git::head_and_branch`).
    pub branch: Option<&'a str>,
    /// Claude Code's transcript file.
    pub transcript: Option<&'a str>,
}

/// The changed files a hook saw, as the session keeps them: sorted, once
/// each, all of them. A list cut here is not comparable with another
/// (#284): the cut belongs to what is shown.
fn file_list(files: &[String]) -> Vec<&str> {
    let mut files: Vec<&str> = files.iter().map(String::as_str).collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// `at` as Unix time, in milliseconds (`sessions.turn_opened_at`,
/// `sessions.missed_start_at`).
pub(crate) fn unix_ms(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The user's message as kept (`sessions.last_prompt`), which nomd cannot
/// refuse: its secrets masked, then cut to [`PROMPT_CHARS`]. `None` when it
/// says nothing.
fn kept_prompt(prompt: Option<&str>) -> Option<String> {
    prompt
        .map(|p| cut(&crate::secrets::mask(p), PROMPT_CHARS))
        .filter(|p| !p.is_empty())
}

/// `text` trimmed; `None` when nothing is left.
fn filled(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

impl Store {
    /// Records what a hook saw for the actor's session. Telemetry, not an
    /// audited write: no event. The first call sets the baseline (HEAD and
    /// the files already changed); each keeps the files changed now that
    /// are not in it (#284). HEAD and the files are those of the
    /// actor's worktree, which is kept with HEAD (`commit_worktree`): a
    /// handoff names the HEAD of that worktree (#261). With HEAD on the
    /// branch the session started on, it is also what that branch reached
    /// (`branch_commit`, #266).
    ///
    /// A write around the Store's: it asks `Store::check_atomic` before it
    /// reads the baseline (review of 55f359a). Asked after, it read the
    /// baseline a transaction left stranded (its `ROLLBACK` failed) had
    /// set: once the check undid it, no baseline was set and the files of
    /// that baseline were counted as the session's.
    pub fn note_activity(&mut self, a: &Activity<'_>) -> Result<()> {
        let Some(id) = self.session_to_write()? else {
            return Ok(());
        };
        let now = file_list(a.files);
        let base: Option<String> = self
            .connection()
            .query_row(
                "SELECT start_files FROM sessions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        // With no baseline yet, this call sets it: nothing is the
        // session's.
        let own = match &base {
            None => String::new(),
            Some(base) => {
                let base: BTreeSet<&str> = base.lines().collect();
                now.iter()
                    .filter(|f| !base.contains(*f))
                    .copied()
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        let start = base.is_none().then(|| now.join("\n"));
        let worktree = self.actor().worktree.clone();
        self.connection().execute(
            &format!(
                "UPDATE sessions SET activity_at = {NOW},
                        last_prompt = coalesce(?1, last_prompt),
                        start_files = coalesce(start_files, ?2),
                        files = ?8,
                        start_commit = coalesce(start_commit, ?3),
                        commit_hash = coalesce(?3, commit_hash),
                        commit_worktree = CASE WHEN ?3 IS NULL THEN commit_worktree
                                               ELSE ?6 END,
                        branch_commit = CASE WHEN ?3 IS NOT NULL AND ?7 = branch THEN ?3
                                             ELSE branch_commit END,
                        transcript = coalesce(?4, transcript)
                  WHERE id = ?5"
            ),
            params![
                kept_prompt(a.prompt),
                start,
                filled(a.head),
                filled(a.transcript),
                id,
                worktree,
                a.branch,
                own
            ],
        )?;
        Ok(())
    }

    /// [`Store::note_activity`] of a hook whose git did not end in time
    /// (#629, [`crate::git::cut_short`]): the message and the transcript.
    /// What it read of HEAD and the files is no sign of what they are: an
    /// empty list would take from the session the files it changed, or make
    /// every change of the worktree its own. They wait for the next hook.
    pub fn note_without_git(
        &mut self,
        prompt: Option<&str>,
        transcript: Option<&str>,
    ) -> Result<()> {
        let Some(id) = self.session_to_write()? else {
            return Ok(());
        };

        self.connection().execute(
            &format!(
                "UPDATE sessions SET activity_at = {NOW},
                        last_prompt = coalesce(?1, last_prompt),
                        transcript = coalesce(?2, transcript)
                  WHERE id = ?3"
            ),
            params![kept_prompt(prompt), filled(transcript), id],
        )?;
        Ok(())
    }

    /// HEAD is `head`, made by `git commit --amend` from each of `amended`
    /// in turn (newest first, `git::amended_from`): if the handoff named one
    /// of them, it names `head` now (#190). The commit was rewritten, not
    /// added: the Stop hook does not ask for the handoff again for it.
    pub fn note_amend(&mut self, head: &str, amended: &[String]) -> Result<()> {
        let Some(id) = self.session_to_write()? else {
            return Ok(());
        };
        for old in amended {
            self.connection().execute(
                "UPDATE sessions SET handoff_commit = ?1 WHERE id = ?2 AND handoff_commit = ?3",
                params![head, id, old],
            )?;
        }
        Ok(())
    }

    /// What moved while the actor's session was idle (#222, #262). A hook
    /// that can run between the session's turns (UserPromptSubmit,
    /// SessionStart, PreCompact, SessionEnd) calls it with what it sees,
    /// before [`Store::note_activity`] records that. With no turn open
    /// ([`Store::set_turn_open`]), HEAD and the files that moved since the
    /// session's last hook were moved by someone else: another session in
    /// the same folder, or the person. A handoff that was up to date (or a
    /// session that had not committed yet) then counts from the new HEAD,
    /// the files changed since join those already changed when the
    /// session started, and the handoff's files that left the status leave
    /// what it names (#362): neither the Stop hook nor the draft counts
    /// them as its work. With a turn open they are the session's, also when
    /// the turn ended without the Stop hook (interrupted) or a message came
    /// in the middle of it (#263). It asks `Store::check_atomic` before it
    /// reads the session, as [`Store::note_activity`] does.
    pub fn note_idle(&mut self, a: &Activity<'_>) -> Result<()> {
        let Some(id) = self.session_to_write()? else {
            return Ok(());
        };
        type Row = (bool, Option<String>, Option<String>, Option<String>);
        let row: Option<Row> = self
            .connection()
            .query_row(
                "SELECT turn_open, start_files, files, handoff_files FROM sessions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        // A turn is open, or no hook has seen the session yet (its first
        // one sets the baseline).
        let Some((false, Some(start_files), last_files, named)) = row else {
            return Ok(());
        };
        if let Some(head) = filled(a.head) {
            self.connection().execute(
                "UPDATE sessions
                    SET handoff_commit = CASE WHEN handoff_commit = commit_hash THEN ?1
                                              ELSE handoff_commit END,
                        start_commit = CASE WHEN handoff_commit IS NULL
                                             AND start_commit = commit_hash
                                            THEN ?1 ELSE start_commit END
                  WHERE id = ?2 AND commit_hash IS NOT NULL AND commit_hash <> ?1",
                params![head, id],
            )?;
        }
        // A file changed now that is neither in the baseline nor among the
        // session's own at its last hook (`files`) moved since then. A row
        // written before #284 has every changed file in `files`: the same
        // test, as those also in the baseline are there already.
        let own: BTreeSet<&str> = last_files.as_deref().unwrap_or("").lines().collect();
        let now = file_list(a.files);
        let mut base: BTreeSet<&str> = start_files.lines().collect();
        let before = base.len();
        base.extend(now.iter().copied().filter(|f| !own.contains(f)));
        if base.len() > before {
            let base = base.into_iter().collect::<Vec<_>>().join("\n");
            self.connection().execute(
                "UPDATE sessions SET start_files = ?1 WHERE id = ?2",
                params![base, id],
            )?;
        }
        // A file the handoff names that was the session's at its last hook
        // and is no longer changed left the status since then (committed or
        // restored by someone else): the handoff names it no more, and the
        // end does not take that for the session's work (#362). One that
        // left in a turn of the session's is its own doing, and stays.
        if let Some(named) = named {
            let now: BTreeSet<&str> = now.into_iter().collect();
            let kept: Vec<&str> = named
                .lines()
                .filter(|f| now.contains(f) || !own.contains(f))
                .collect();
            if kept.len() < named.lines().count() {
                self.connection().execute(
                    "UPDATE sessions SET handoff_files = ?1 WHERE id = ?2",
                    params![kept.join("\n"), id],
                )?;
            }
        }
        Ok(())
    }

    /// A turn of the actor's session opens (`true`: the UserPromptSubmit
    /// hook, with the time) or ends (`false`: the Stop hook that lets it
    /// end, and the end of the session's process; its start,
    /// [`Store::close_turn_before`]), for [`Store::note_idle`]. Telemetry,
    /// not an audited write.
    pub fn set_turn_open(&mut self, open: bool) -> Result<()> {
        let Some(id) = self.session_to_write()? else {
            return Ok(());
        };
        self.connection().execute(
            "UPDATE sessions
                SET turn_open = ?1,
                    turn_opened_at = CASE WHEN ?1 THEN ?3 ELSE turn_opened_at END
              WHERE id = ?2",
            params![open, id, unix_ms(SystemTime::now())],
        )?;
        Ok(())
    }

    /// Ends the turn of the actor's session that an earlier process of it
    /// left open, for the start of a process that began at `began` (#700,
    /// #716): a turn opened since then is of a message that came while the
    /// start ran, and stays as that message, or the Stop hook after it,
    /// left it. Read and written in one statement, so never against a turn
    /// opened in between.
    pub fn close_turn_before(&mut self, began: SystemTime) -> Result<()> {
        let Some(id) = self.session_to_write()? else {
            return Ok(());
        };
        self.connection().execute(
            "UPDATE sessions SET turn_open = 0
              WHERE id = ?1 AND turn_open = 1
                AND (turn_opened_at IS NULL OR turn_opened_at < ?2)",
            params![id, unix_ms(began)],
        )?;
        Ok(())
    }
}

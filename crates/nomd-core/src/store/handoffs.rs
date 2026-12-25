//! Handoffs: what a session leaves to the next one, pending until a session
//! takes it over, within the budget of a start.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::items::clean_opt;
use super::project::project_text;
use super::sessions::{SESSION_COLUMNS, session_from_row};
use super::{Actor, NOW, Store, Writer};
use crate::model::Session;
use crate::{Error, Result, secrets};

/// SQL condition: the delivery `j` (an alias of `injections`) holds the
/// handoff of session `id` (an SQL expression) as its text is now, with
/// no change to it after the read; one before the last change did not see
/// it (#211, #223). By event id, as the rest of the context (#132, #252):
/// `j.seen_event` is the last event before the text was read, and ids never
/// tie. Rows recorded without it compare by time, where a rewrite in the
/// same second as the delivery counts as seen.
///
/// A model's rewrite of a draft handoff is not a change (#333): it tells
/// what the draft told, as for `taken_over` (#211), and it may land after
/// the next session got the draft (the summary runs detached, after the
/// end). Its events are those past `handoff_event`, which only the agent's
/// handoff and the draft move (`Writer::auto_handoff`), while the handoff
/// is the model's. A model's rewrite from before #333 moved it too, and
/// counts as a change.
pub(crate) fn handoff_seen(j: &str, id: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM events e
                      WHERE e.target_type = 'session' AND e.target_id = CAST({id} AS TEXT)
                        AND e.field IN ('summary', 'next_step')
                        AND (CASE WHEN {j}.seen_event IS NULL THEN e.at > {j}.at
                                  ELSE e.id > {j}.seen_event END)
                        AND e.id <= coalesce((SELECT h.handoff_event FROM sessions h
                                               WHERE h.id = {id} AND h.handoff_source = 'model'),
                                             e.id))"
    )
}

/// Tokens the start of a session reads whole from what was recorded: the
/// brief with the objective and the pending handoffs, as it shows them
/// (#172), leaving out session `skip`'s handoff.
pub(crate) fn start_budget_used(conn: &Connection, skip: Option<i64>) -> Result<usize> {
    use crate::context::{DEFAULT_COUNTER, TokenCounter};
    let project = project_text(conn)?;
    let mut used = project.map_or(0, |b| DEFAULT_COUNTER.tokens(&format!("{b}\n")));
    for s in pending_sessions(conn, skip)? {
        used += handoff_tokens(&s);
    }
    Ok(used)
}

/// The sessions whose handoff is pending, oldest first, but `skip`'s.
pub(crate) fn pending_sessions(conn: &Connection, skip: Option<i64>) -> Result<Vec<Session>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SESSION_COLUMNS} FROM sessions
          WHERE summary IS NOT NULL AND taken_over_at IS NULL AND id IS NOT ?1
          ORDER BY id"
    ))?;
    let rows = stmt.query_map([skip], session_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Tokens the handoff of `s` takes at the start of a session, as it shows
/// it.
pub(crate) fn handoff_tokens(s: &Session) -> usize {
    use crate::context::{DEFAULT_COUNTER, TokenCounter};
    DEFAULT_COUNTER.tokens(&crate::render::handoff(s))
}

impl Writer<'_> {
    /// [`start_budget_used`] in the write's transaction.
    pub(crate) fn start_budget_used(&self, skip: Option<i64>) -> Result<usize> {
        start_budget_used(self.conn, skip)
    }

    /// Refuses the write (its transaction rolls back) if the brief, the
    /// objective and the pending handoffs now go past
    /// [`START_BUDGET`](crate::context::START_BUDGET): the start of every
    /// session reads them whole (#172). `what` names what is being
    /// written, `own` the session writing its handoff.
    pub(crate) fn within_start_budget(&self, what: &str, own: Option<i64>) -> Result<()> {
        use crate::context::{DEFAULT_COUNTER, START_BUDGET};
        let used = self.start_budget_used(None)?;
        if used <= START_BUDGET {
            return Ok(());
        }
        let over = used - START_BUDGET;
        let others: Vec<String> = pending_sessions(self.conn, own)?
            .iter()
            .map(|s| format!("session {}", s.id))
            .collect();
        let close = if others.is_empty() {
            String::new()
        } else {
            format!(
                ", or close with close_handoff the pending handoffs whose next step is done ({})",
                others.join(", ")
            )
        };
        Err(Error::invalid(format!(
            "the brief, the objective and the pending handoffs would take {used} tokens, past \
             the {START_BUDGET} the start of every session reads whole: shorten {what} by \
             about {over} tokens (~{} characters){close}",
            (over as f64 * DEFAULT_COUNTER.0).ceil() as usize
        )))
    }

    /// Marks a pending handoff as taken over by session `by` (`None`:
    /// closed outside a session). One already taken over stays as it is,
    /// with no event: nothing changed (#321).
    pub(crate) fn take_over(&self, id: i64, by: Option<i64>) -> Result<()> {
        let at: String = self
            .conn
            .query_row(&format!("SELECT {NOW}"), [], |r| r.get(0))?;
        let n = self.conn.execute(
            "UPDATE sessions SET taken_over_at = ?1, taken_over_by = ?2
              WHERE id = ?3 AND taken_over_at IS NULL",
            params![at, by, id],
        )?;
        if n == 0 {
            return Ok(());
        }
        let by = by.map(|b| b.to_string());
        self.event(
            "session",
            &id.to_string(),
            "update",
            Some("taken_over"),
            None,
            Some(by.as_deref().unwrap_or("closed")),
        )
    }
}

/// What a summary and a next step become once checked: both trimmed and
/// required, and neither carrying a secret.
fn handoff_texts<'a>(summary: &'a str, next_step: &'a str) -> Result<(&'a str, &'a str)> {
    let (Some(summary), Some(next_step)) = (clean_opt(Some(summary)), clean_opt(Some(next_step)))
    else {
        return Err(Error::invalid("summary and next step are both required"));
    };
    secrets::refuse("the summary", summary)?;
    secrets::refuse("the next step", next_step)?;
    Ok((summary, next_step))
}

impl Writer<'_> {
    /// Writes session `id`'s handoff (see [`Store::record_session`]), with
    /// `head` the commit it names. Refused past the start budget (#172).
    fn record_handoff(
        &self,
        id: i64,
        summary: &str,
        next_step: &str,
        head: Option<&str>,
    ) -> Result<()> {
        self.write_handoff(id, summary, next_step, head)?;
        self.within_start_budget("this handoff", Some(id))
    }

    /// [`Writer::record_handoff`] without the start budget: the caller
    /// checks it before the transaction ends.
    fn write_handoff(
        &self,
        id: i64,
        summary: &str,
        next_step: &str,
        head: Option<&str>,
    ) -> Result<()> {
        type Old = (Option<String>, Option<String>, Option<String>, Option<i64>);
        let (old_summary, old_next, taken_at, taken_by): Old = self.conn.query_row(
            "SELECT summary, next_step, taken_over_at, taken_over_by
               FROM sessions WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        self.conn.execute(
            "UPDATE sessions SET summary = ?1, next_step = ?2, handoff_source = NULL
              WHERE id = ?3",
            params![summary, next_step, id],
        )?;
        let sid = id.to_string();
        // Taken over, then written again with something new (#211): who
        // took it over saw an older version, so this one is pending again
        // for the next session. The same text again stays taken over.
        let changed =
            old_summary.as_deref() != Some(summary) || old_next.as_deref() != Some(next_step);
        if taken_at.is_some() && changed {
            self.conn.execute(
                "UPDATE sessions SET taken_over_at = NULL, taken_over_by = NULL WHERE id = ?1",
                [id],
            )?;
            let by = taken_by.map_or_else(|| "closed".to_owned(), |b| b.to_string());
            self.event(
                "session",
                &sid,
                "update",
                Some("taken_over"),
                Some(&by),
                Some("pending"),
            )?;
        }
        if old_summary.as_deref() != Some(summary) {
            self.event(
                "session",
                &sid,
                "update",
                Some("summary"),
                old_summary.as_deref(),
                Some(summary),
            )?;
        }
        if old_next.as_deref() != Some(next_step) {
            self.event(
                "session",
                &sid,
                "update",
                Some("next_step"),
                old_next.as_deref(),
                Some(next_step),
            )?;
        }
        // The pending handoffs this session received are carried on by
        // the one it just recorded. On a branch other than the base,
        // only those of the same branch (#149): a session on a side
        // branch does not carry on the base's work, and the next
        // session there must still get its handoff. Received means
        // given since its text last changed (#211): a session that got
        // an older version did not see what was added after, even in
        // the same second (#252); a model's rewrite of a draft is no
        // change (#333). And given to the conversation that records
        // (#258), as `handoff_given` counts it: one only a subagent read
        // never was in the main conversation, which cannot carry it on.
        let base = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'base_branch'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        let received: Vec<i64> = self
            .conn
            .prepare(&format!(
                "SELECT s.id FROM sessions s
                  WHERE s.id <> ?1 AND s.summary IS NOT NULL AND s.taken_over_at IS NULL
                    AND EXISTS (SELECT 1 FROM injections j
                                 WHERE j.session_id = ?1 AND j.target_type = 'session'
                                   AND j.target_id = s.id AND j.title_only = 0
                                   AND j.agent IS ?4 AND {})
                    AND (?2 IS NULL OR ?3 IS NULL OR ?2 = ?3 OR s.branch IS ?2)
                  ORDER BY s.id",
                handoff_seen("j", "s.id")
            ))?
            .query_map(
                params![id, self.actor.branch, base, self.actor.agent],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        for other in received {
            self.take_over(other, Some(id))?;
        }
        self.conn.execute(
            "UPDATE sessions SET handoff_event = (SELECT max(id) FROM events),
                    handoff_commit = coalesce(?2, commit_hash), handoff_files = files
              WHERE id = ?1",
            params![id, head],
        )?;
        Ok(())
    }
}

impl Store {
    /// Whether the actor's session wrote something, or committed, after its
    /// last handoff (what the Stop hook asks a summary for). The commit is
    /// the HEAD the hooks last saw (`commit_hash`), against the one at the
    /// handoff, or at the start without one. What a subagent still running
    /// wrote counts once it stops (#703).
    pub fn needs_handoff(&self) -> Result<bool> {
        let Some(id) = self.actor.session_id else {
            return Ok(false);
        };
        crate::draft::handoff_due(&self.conn, id)
    }

    /// Records the handoff of the current session: what was done and what
    /// comes next. Replaces any previous summary of the same session.
    /// Refused if the brief and the pending handoffs would then go past
    /// [`START_BUDGET`](crate::context::START_BUDGET) (#172).
    pub fn record_session(&mut self, summary: &str, next_step: &str) -> Result<i64> {
        let (summary, next_step) = handoff_texts(summary, next_step)?;
        let id = self.ensure_session()?;
        let head = self.handoff_head(id)?;
        self.write(|w| w.record_handoff(id, summary, next_step, head.as_deref()))?;
        Ok(id)
    }

    /// The HEAD a handoff of session `id` names: that of the worktree its
    /// hooks last read HEAD in (`commit_worktree`), which the Stop hook
    /// compares with (#261). Not the recorder's: the MCP server stays in
    /// the folder it started in while the session goes to another
    /// worktree. Before any hook read HEAD, the actor's worktree.
    fn handoff_head(&self, id: i64) -> Result<Option<String>> {
        Ok(match self.hooks_worktree(id)? {
            Some(w) => crate::git::head_commit(Path::new(&w)),
            None => self.head(),
        })
    }

    /// Records a handoff in a session of its own, ended as soon as it is
    /// written, and returns that session: a handoff from outside the
    /// sessions the hooks opened, such as a person at a terminal (#260),
    /// which must not take the place of the handoff of an agent's session
    /// open in the same worktree, or one imported from a HANDOFF.md (with
    /// its `external_id`). The next session gets it as pending. All or
    /// nothing: refused (see [`Store::record_session`]), it leaves no
    /// session behind. The actor's session is left as it was.
    pub fn record_handoff_apart(
        &mut self,
        external_id: Option<&str>,
        summary: &str,
        next_step: &str,
    ) -> Result<i64> {
        self.handoff_apart(external_id, summary, next_step, &mut false)
    }

    /// [`Store::record_handoff_apart`] for a handoff that may be too long
    /// for the start of a session, one an import takes from a file: past
    /// [`START_BUDGET`](crate::context::START_BUDGET) it is not refused but
    /// left out, nothing written, and `None` comes back (the import keeps
    /// it as a note, #279).
    pub(crate) fn record_handoff_apart_if_fits(
        &mut self,
        external_id: Option<&str>,
        summary: &str,
        next_step: &str,
    ) -> Result<Option<i64>> {
        let mut over = false;
        match self.handoff_apart(external_id, summary, next_step, &mut over) {
            Err(_) if over => Ok(None),
            written => written.map(Some),
        }
    }

    /// [`Store::record_handoff_apart`]; on an error, `over` says whether
    /// it was the start budget's refusal.
    fn handoff_apart(
        &mut self,
        external_id: Option<&str>,
        summary: &str,
        next_step: &str,
        over: &mut bool,
    ) -> Result<i64> {
        use crate::context::START_BUDGET;
        let (summary, next_step) = handoff_texts(summary, next_step)?;
        let external_id = clean_opt(external_id);
        let head = self.head();
        self.write(|w| {
            let id = w.insert_session(external_id, None)?;
            // What follows is that session's own doing.
            let actor = Actor {
                session_id: Some(id),
                ..w.actor.clone()
            };
            let w = Writer {
                conn: w.conn,
                actor: &actor,
            };
            w.write_handoff(id, summary, next_step, head.as_deref())?;
            w.close_session(id, None, None, None)?;
            *over = w.start_budget_used(None)? > START_BUDGET;
            w.within_start_budget("this handoff", Some(id))?;
            Ok(id)
        })
    }

    /// The HEAD of the actor's worktree now: a handoff from a session no
    /// hook read HEAD for names it (`Store::handoff_head`), and the Stop
    /// hook asks again once the session commits past it.
    fn head(&self) -> Option<String> {
        self.actor
            .worktree
            .as_deref()
            .and_then(|w| crate::git::head_commit(Path::new(w)))
    }

    /// Handoffs not taken over yet, newest first: what the start of a
    /// session shows.
    pub fn pending_handoffs(&self) -> Result<Vec<Session>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions
              WHERE summary IS NOT NULL AND taken_over_at IS NULL ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map([], session_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Closes a pending handoff by hand (its next step was done or dropped),
    /// on behalf of the current session, if any. Checked and closed in one
    /// write transaction (#321): one that another session takes over
    /// meanwhile is refused, not reported as closed here.
    pub fn close_handoff(&mut self, id: i64) -> Result<()> {
        self.atomically(|s| s.close_handoff_locked(id))
    }

    /// [`Store::close_handoff`] under the write lock.
    fn close_handoff_locked(&mut self, id: i64) -> Result<()> {
        let s = self
            .get_session(id)?
            .filter(|s| s.summary.is_some())
            .ok_or_else(|| Error::invalid(format!("session {id} left no handoff")))?;
        if s.taken_over_at.is_some() {
            let by = s
                .taken_over_by
                .map(|b| format!(" by session {b}"))
                .unwrap_or_default();
            return Err(Error::invalid(format!(
                "the handoff of session {id} was already taken over{by}"
            )));
        }
        let by = self.actor.session_id;
        self.write(|w| w.take_over(id, by))
    }

    /// Most recent session that left a summary (the latest handoff).
    pub fn last_handoff(&self) -> Result<Option<Session>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {SESSION_COLUMNS} FROM sessions WHERE summary IS NOT NULL
                     ORDER BY id DESC LIMIT 1"
                ),
                [],
                session_from_row,
            )
            .optional()?)
    }

    /// Sessions that left a summary (the handoffs), newest first.
    pub fn handoffs(&self, limit: usize) -> Result<Vec<Session>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE summary IS NOT NULL
              ORDER BY id DESC LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit as i64], session_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The session read these handoffs outside the start context (`todo`,
    /// `nomd handoff`): recording its own will take them over, as if they
    /// had been injected, when the same conversation records it (#258): a
    /// read by a subagent does not count for the main one. `read` is the
    /// handoffs as they were read, when `mark` was the last event
    /// ([`Store::event_mark`], taken before the read): a rewrite after it
    /// is not in what was read, even in the same second, and the next
    /// reading brings it (#252). `via` is the tool or command that read
    /// them (`MCP todo`, `nomd handoff`). Telemetry; the metrics count
    /// items only. No-op without a session.
    pub fn record_handoffs_read(&mut self, read: &[Session], via: &str, mark: i64) -> Result<()> {
        if let Some(sid) = self.actor.session_id {
            self.check_interrupt()?;
            self.check_atomic()?;
            for s in read.iter().filter(|s| s.id != sid) {
                // What `todo` and `nomd handoff` printed, without the age.
                let text = crate::render::handoff(s);
                let text = secrets::mask(text.trim_end());
                self.conn.execute(
                    "INSERT INTO injections(session_id, origin, target_type, target_id, epoch, via, text,
                                            seen_event, agent, tokens)
                     VALUES (?1, 'pulled', 'session', ?2,
                             (SELECT context_epoch FROM sessions WHERE id = ?1), ?3, ?4, ?5, ?6, ?7)",
                    params![
                        sid,
                        s.id,
                        via,
                        text,
                        mark,
                        self.actor.agent,
                        crate::metrics::entry_tokens(None, Some(text.as_ref()))
                    ],
                )?;
            }
        }
        Ok(())
    }
}

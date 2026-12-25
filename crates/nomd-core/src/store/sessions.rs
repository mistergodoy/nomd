//! Sessions: who opens and ends one, which one a process joins, its context
//! epoch and compactions, and what it read.

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::claims::{conversation_holder, session_holder};
use super::items::clean_opt;
use super::{NOW, Store, Writer};
use crate::model::Session;
use crate::{Result, secrets};

/// Where a nomd tool call comes from, as the PreToolUse hook recorded it
/// ([`Store::call_origin`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallOrigin {
    /// The session whose conversation made the call (#254).
    pub session: i64,
    /// Its subagent, if one made it; `None` for the main conversation
    /// (#146).
    pub agent: Option<String>,
    /// The folder it was made from (#454): the event's `cwd`, or the
    /// worktree whose database knows the session (#261). `None` when the
    /// hook did not record it.
    pub dir: Option<String>,
}

/// Who opens a session, and so who ends it (#644): kept with it
/// (`sessions.harness`, `sessions.opened_by`, schema v30). Who ended it is
/// kept too (`sessions.ended_by`, [`SessionSeen::ended_by`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opener<'a> {
    /// The harness, as `nomd hook --harness` and `nomd mcp --harness` name
    /// it: `claude`, `codex`, `kimi`, `opencode`, `zcode`.
    pub harness: &'a str,
    pub by: OpenedBy,
}

impl Opener<'static> {
    /// Claude Code's hooks: what opens a session without `--harness`.
    pub const CLAUDE_HOOK: Opener<'static> = Opener {
        harness: "claude",
        by: OpenedBy::Hook,
    };
}

/// What opened a session ([`Opener`]), or ended it
/// ([`SessionSeen::ended_by`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenedBy {
    /// The harness's hooks, which end it (SessionEnd), or `verify --fix`
    /// once it is quiet. Only such a session is joined by a process that
    /// does not know its conversation's ([`Store::join_or_start_session`]).
    Hook,
    /// An MCP server, under the id a tool call's `_meta` named or with none
    /// (its own): the servers that work in it end it, the last of them to
    /// stop (`nomd mcp`, #317, #644).
    Mcp,
}

impl OpenedBy {
    fn as_str(self) -> &'static str {
        match self {
            OpenedBy::Hook => "hook",
            OpenedBy::Mcp => "mcp",
        }
    }

    fn from_db(s: &str) -> Option<Self> {
        match s {
            "hook" => Some(OpenedBy::Hook),
            "mcp" => Some(OpenedBy::Mcp),
            _ => None,
        }
    }
}

/// A session as one read finds it ([`Store::see_session`]): whether it is
/// open, what opened it and what ended it, read together (#644). Two reads,
/// one for each, let a session end between them: the MCP server took one
/// its last server ended meanwhile for a hook's, and worked in it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSeen {
    pub id: i64,
    pub external_id: Option<String>,
    pub open: bool,
    pub opened_by: Option<OpenedBy>,
    /// What ended it (`sessions.ended_by`, schema v30, review of 650dd97):
    /// [`OpenedBy::Hook`], its harness's SessionEnd hook
    /// ([`Store::end_session_by_hook`]), whatever opened it;
    /// [`OpenedBy::Mcp`], the last MCP server that worked in it
    /// ([`Store::close_session_opened_by`]). `None` while it is open, and
    /// when anything else ended it: `verify --fix`, a handoff recorded
    /// apart, a session ended before v30.
    pub ended_by: Option<OpenedBy>,
}

/// Which session [`Store::see_session`] reads.
#[derive(Debug, Clone, Copy)]
pub enum SessionKey<'a> {
    Id(i64),
    External(&'a str),
}

/// The session with an external id, as [`Store::open_session`] finds it.
struct Found {
    id: i64,
    ended: Option<String>,
    harness: Option<String>,
    by: Option<OpenedBy>,
}

impl Found {
    /// The session with external id `ext`, if there is one.
    fn read(conn: &Connection, ext: &str) -> Result<Option<Self>> {
        Ok(conn
            .query_row(
                "SELECT id, ended_at, harness, opened_by FROM sessions WHERE external_id = ?1",
                [ext],
                |r| {
                    Ok(Found {
                        id: r.get(0)?,
                        ended: r.get(1)?,
                        harness: r.get(2)?,
                        by: r
                            .get::<_, Option<String>>(3)?
                            .as_deref()
                            .and_then(OpenedBy::from_db),
                    })
                },
            )
            .optional()?)
    }

    /// Whether `opener` opening it changes it: it ended (reopened, it is
    /// `opener`'s), or a hook goes on with one its harness's hooks did not
    /// open (taken over).
    fn taken_by(&self, opener: Opener<'_>) -> bool {
        self.ended.is_some()
            || (opener.by == OpenedBy::Hook
                && (self.by != Some(OpenedBy::Hook)
                    || self.harness.as_deref() != Some(opener.harness)))
    }
}

/// What [`Store::take_compaction`] did with a compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compaction {
    /// It opened its session's new context window, now.
    Opened,
    /// It was taken before: its window is already open.
    Taken,
    /// No session of this database has that id: nothing was given to its
    /// conversation before the compaction (sessions are never deleted),
    /// so the compaction has no window to open.
    NoSession,
}

/// Advances the context epoch of session `?1`: its conversation lost what
/// was injected ([`Store::reset_context`], [`Store::take_compaction`]).
const RESET_CONTEXT: &str = "UPDATE sessions SET context_epoch = context_epoch + 1,
        context_reset_at = strftime('%Y-%m-%dT%H:%M:%SZ','now'),
        context_reset_event = (SELECT COALESCE(MAX(id), 0) FROM events)
  WHERE id = ?1";

impl Store {
    /// A subagent of the actor's session finished: its claims go (#150),
    /// and the record of its tool calls (#336) and of its shell commands
    /// that run nomd, whose nomd never ran (#525). Of the last, one marked
    /// ambiguous stays, as the main conversation's: the nomd of another
    /// conversation may have yet to find it (#720).
    pub fn end_agent(&mut self, agent_id: &str) -> Result<()> {
        let Some(id) = self.actor.session_id else {
            return Ok(());
        };
        let holder = conversation_holder(id, Some(agent_id));
        self.write(|w| {
            w.conn.execute(
                "DELETE FROM tool_calls WHERE session_id = ?1 AND agent_id = ?2",
                params![id, agent_id],
            )?;
            w.conn.execute(
                "UPDATE shell_calls SET agent_id = NULL
                  WHERE session_id = ?1 AND agent_id = ?2 AND ambiguous = 1",
                params![id, agent_id],
            )?;
            w.conn.execute(
                "DELETE FROM shell_calls WHERE session_id = ?1 AND agent_id = ?2",
                params![id, agent_id],
            )?;
            w.release_claims(&holder)
        })
    }

    /// Records that the nomd tool call `tool_use_id` comes from the actor's
    /// session, made by its subagent `agent_id` or, with `None`, by its
    /// main conversation (the PreToolUse hook, #146, #254), from the
    /// folder `dir` (#454). No-op without a session.
    pub fn record_call(
        &mut self,
        tool_use_id: &str,
        agent_id: Option<&str>,
        agent_type: Option<&str>,
        dir: Option<&str>,
    ) -> Result<()> {
        let Some(session) = self.actor.session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        self.conn.execute(
            "INSERT OR REPLACE INTO tool_calls(tool_use_id, session_id, agent_id, agent_type, dir)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tool_use_id, session, agent_id, agent_type, dir],
        )?;
        Ok(())
    }

    /// The conversation that made the tool call `tool_use_id`, and where,
    /// as the PreToolUse hook recorded it. `None` without a record (no
    /// hook).
    pub fn call_origin(&self, tool_use_id: &str) -> Result<Option<CallOrigin>> {
        Ok(self
            .conn
            .query_row(
                "SELECT session_id, agent_id, dir FROM tool_calls WHERE tool_use_id = ?1",
                [tool_use_id],
                |r| {
                    Ok(CallOrigin {
                        session: r.get(0)?,
                        agent: r.get(1)?,
                        dir: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// The worktree the hooks of session `id` last read HEAD in
    /// (`commit_worktree`, #261): where the session was at the last hook
    /// that reads git (not the ones before each tool call). `None` before
    /// any hook read HEAD.
    pub fn hooks_worktree(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT commit_worktree FROM sessions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }
}

pub(crate) const SESSION_COLUMNS: &str = "id, external_id, started_at, ended_at, summary, \
    next_step, branch, worktree, commit_hash, taken_over_at, taken_over_by, last_prompt, \
    activity_at, handoff_source";

pub(crate) fn session_from_row(r: &Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        external_id: r.get(1)?,
        started_at: r.get(2)?,
        ended_at: r.get(3)?,
        summary: r.get(4)?,
        next_step: r.get(5)?,
        branch: r.get(6)?,
        worktree: r.get(7)?,
        commit_hash: r.get(8)?,
        taken_over_at: r.get(9)?,
        taken_over_by: r.get(10)?,
        last_prompt: r.get(11)?,
        activity_at: r.get(12)?,
        handoff_source: r.get(13)?,
    })
}

impl Writer<'_> {
    /// [`Store::open_session`] in the write's transaction, what it finds
    /// read again under the write lock; the session is not made the
    /// actor's.
    fn open_session(&self, external_id: Option<&str>, opener: Opener<'_>) -> Result<i64> {
        let Some(ext) = external_id else {
            return self.insert_session(None, Some(opener));
        };
        let Some(found) = Found::read(self.conn, ext)? else {
            return self.insert_session(Some(ext), Some(opener));
        };
        let id = found.id;
        if !found.taken_by(opener) {
            return Ok(id);
        }
        if let Some(ended) = &found.ended {
            // Who ended it goes with the end (`SessionSeen::ended_by`).
            self.conn.execute(
                "UPDATE sessions SET ended_at = NULL, ended_by = NULL WHERE id = ?1",
                [id],
            )?;
            self.event(
                "session",
                &id.to_string(),
                "update",
                Some("ended_at"),
                Some(ended),
                None,
            )?;
        }
        // Bookkeeping of who ends it, as `turn_open`: no event.
        self.conn.execute(
            "UPDATE sessions SET harness = ?1, opened_by = ?2 WHERE id = ?3",
            params![opener.harness, opener.by.as_str(), id],
        )?;
        Ok(id)
    }

    /// Inserts a session in the actor's branch and worktree, opened by
    /// `opener` (`None`: a handoff recorded apart), and returns its id. It
    /// is not made the actor's.
    pub(super) fn insert_session(
        &self,
        external_id: Option<&str>,
        opener: Option<Opener<'_>>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO sessions(external_id, branch, worktree, harness, opened_by)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                external_id,
                self.actor.branch,
                self.actor.worktree,
                opener.map(|o| o.harness),
                opener.map(|o| o.by.as_str()),
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.event(
            "session",
            &id.to_string(),
            "create",
            None,
            None,
            external_id,
        )?;
        Ok(id)
    }

    /// Ends session `id` (see [`Store::end_session`]), only if `opener`
    /// opened it when given; says whether it ended it. Who opened it is
    /// read by the update itself, in the transaction that ends it: nothing
    /// else that it does (its claims released, its draft made a handoff)
    /// happens to a session another opener took over (#644). Who ends it,
    /// `by`, is kept with the end (`SessionSeen::ended_by`).
    pub(super) fn close_session(
        &self,
        id: i64,
        commit: Option<&str>,
        opener: Option<OpenedBy>,
        by: Option<OpenedBy>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            &format!(
                "UPDATE sessions
                    SET ended_at = {NOW}, ended_by = ?4, commit_hash = coalesce(?1, commit_hash)
                  WHERE id = ?2 AND ended_at IS NULL AND (?3 IS NULL OR opened_by = ?3)"
            ),
            params![
                commit,
                id,
                opener.map(OpenedBy::as_str),
                by.map(OpenedBy::as_str)
            ],
        )?;
        if n == 0 {
            return Ok(false);
        }
        self.event(
            "session",
            &id.to_string(),
            "update",
            Some("ended_at"),
            None,
            commit,
        )?;
        // Before the claims go: the draft names what it still held.
        self.handoff_from_draft(id)?;
        // Its tool calls were read when they were made (#336); what is left
        // of its shell commands that run nomd never ran (#525).
        self.conn
            .execute("DELETE FROM tool_calls WHERE session_id = ?1", [id])?;
        self.conn
            .execute("DELETE FROM shell_calls WHERE session_id = ?1", [id])?;
        self.release_claims(&session_holder(id))?;
        Ok(true)
    }
}

impl Store {
    /// Starts a session as Claude Code's hooks open one
    /// ([`Opener::CLAUDE_HOOK`]): see [`Store::open_session`].
    pub fn start_session(&mut self, external_id: Option<&str>) -> Result<i64> {
        self.open_session(external_id, Opener::CLAUDE_HOOK)
    }

    /// Starts a session opened by `opener` and makes it the actor's: every
    /// later event carries it. With `external_id`, an existing session with
    /// that id is resumed (and reopened if it had ended). Whoever reopens
    /// it becomes who opened it, and so does a hook that goes on with a
    /// session an MCP server opened: from then on its hooks end it (#644).
    ///
    /// What it finds is read again, and changed, in the transaction that
    /// changes it: an MCP server that ends the session meanwhile
    /// ([`Store::close_session_opened_by`]) ends it before, and the session
    /// is reopened here, or finds it taken over, after; never a session
    /// taken over that ended under the hook, nor one ended that the hook
    /// goes on with as open. A session that goes on as it is (open, and
    /// this opener's), the case of every hook after the first, needs no
    /// write.
    pub fn open_session(&mut self, external_id: Option<&str>, opener: Opener<'_>) -> Result<i64> {
        self.open_session_then(external_id, opener, |_| Ok(()))
            .map(|(id, ())| id)
    }

    /// [`Store::open_session`], with `then` run on the session in the
    /// transaction that opens or reopens it, before it commits: what `then`
    /// refuses leaves nothing opened nor reopened (#644). The MCP server
    /// notes itself so among the owners of a session it opens: noted after,
    /// a failure left the session open with no server to end it. On a
    /// session that goes on as it is, which needs no write, `then` runs with
    /// no transaction; refused, the session is not made the actor's.
    pub fn open_session_then<T>(
        &mut self,
        external_id: Option<&str>,
        opener: Opener<'_>,
        then: impl FnOnce(i64) -> Result<T>,
    ) -> Result<(i64, T)> {
        let external_id = clean_opt(external_id);
        if let Some(ext) = external_id
            && let Some(found) = Found::read(&self.conn, ext)?
            && !found.taken_by(opener)
        {
            let out = then(found.id)?;
            self.actor.session_id = Some(found.id);
            return Ok((found.id, out));
        }
        let (id, out) = self.write(|w| {
            let id = w.open_session(external_id, opener)?;
            Ok((id, then(id)?))
        })?;
        self.actor.session_id = Some(id);
        Ok((id, out))
    }

    /// What opened session `id` ([`Opener`]); `None` when nothing did (a
    /// handoff recorded apart) or there is no such session.
    pub fn opened_by(&self, id: i64) -> Result<Option<OpenedBy>> {
        let by: Option<Option<String>> = self
            .conn
            .query_row("SELECT opened_by FROM sessions WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(by.flatten().as_deref().and_then(OpenedBy::from_db))
    }

    /// Makes the session with `external_id` the actor's, without creating
    /// or reopening it. Returns its id, if it exists.
    pub fn attach_session(&mut self, external_id: &str) -> Result<Option<i64>> {
        let id = self
            .conn
            .query_row(
                "SELECT id FROM sessions WHERE external_id = ?1",
                [external_id.trim()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if id.is_some() {
            self.actor.session_id = id;
        }
        Ok(id)
    }

    /// Makes the session with `external_id` the actor's if it exists and
    /// has not ended (a CLI command or the MCP server run by the agent of
    /// that Claude Code session). Returns its id when it joined.
    pub fn join_open_session(&mut self, external_id: &str) -> Result<Option<i64>> {
        let external_id = external_id.trim();
        if external_id.is_empty() {
            return Ok(None);
        }
        let id = self
            .conn
            .query_row(
                "SELECT id FROM sessions WHERE external_id = ?1 AND ended_at IS NULL",
                [external_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if id.is_some() {
            self.actor.session_id = id;
        }
        Ok(id)
    }

    /// Which of `external_ids` leads to the session opened last among those
    /// still open, without joining it (#655): an agent whose environment
    /// names several sessions, its own and those inherited from the harness
    /// it was started from. An id is a session's, or a subagent's that the
    /// hooks recorded as the origin of its calls ([`Store::call_origin`],
    /// #651). `None` when none leads to an open session. A session resumed
    /// keeps its place: it was opened when it first started.
    pub fn newest_open_among<'a>(&self, external_ids: &'a [String]) -> Result<Option<&'a str>> {
        let mut newest: Option<(i64, &str)> = None;
        for ext in external_ids {
            let id: Option<i64> = self.conn.query_row(
                "SELECT COALESCE(
                    (SELECT id FROM sessions WHERE external_id = ?1 AND ended_at IS NULL),
                    (SELECT s.id FROM tool_calls c JOIN sessions s ON s.id = c.session_id
                      WHERE c.tool_use_id = ?1 AND s.ended_at IS NULL))",
                [ext.trim()],
                |r| r.get(0),
            )?;
            if let Some(id) = id
                && newest.is_none_or(|(n, _)| id > n)
            {
                newest = Some((id, ext));
            }
        }
        Ok(newest.map(|(_, ext)| ext))
    }

    /// The actor's session. If it has none, or its session has ended, it
    /// joins the newest open session Claude Code's hooks started for the
    /// same worktree; failing that, it starts a new one: see
    /// [`Store::join_or_start_session`].
    pub fn ensure_session(&mut self) -> Result<i64> {
        self.join_or_start_session(Opener::CLAUDE_HOOK.harness)
            .map(|(id, _)| id)
    }

    /// The actor's session, for a process of `harness` (as `--harness`
    /// names it) that does not know its conversation's session: if it has
    /// none, or its session has ended, the newest open session the hooks of
    /// `harness` started for the same worktree; failing that, a new one,
    /// opened by an MCP server of `harness`. Also says whether it started
    /// the session (`true`) instead of finding one open: the MCP server ends
    /// the session it started itself when it stops (#317).
    ///
    /// A guess: with two conversations of the harness open in the worktree
    /// it may take the other's (#254). Never another harness's, nor one an
    /// MCP server opened under the id of another conversation (#644).
    pub fn join_or_start_session(&mut self, harness: &str) -> Result<(i64, bool)> {
        if let Some(id) = self.actor.session_id {
            let ended: Option<Option<String>> = self
                .conn
                .query_row("SELECT ended_at FROM sessions WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?;
            if matches!(ended, Some(None)) {
                return Ok((id, false));
            }
        }
        match self.newest_open_session(Some(harness))? {
            Some(id) => {
                self.actor.session_id = Some(id);
                Ok((id, false))
            }
            None => {
                let opener = Opener {
                    harness,
                    by: OpenedBy::Mcp,
                };
                Ok((self.open_session(None, opener)?, true))
            }
        }
    }

    /// The newest open session a hook started for the actor's worktree,
    /// one of `harness`'s hooks when given (what
    /// [`Store::join_or_start_session`] joins), without joining it.
    pub fn newest_open_session(&self, harness: Option<&str>) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM sessions
                  WHERE ended_at IS NULL AND external_id IS NOT NULL AND opened_by = 'hook'
                    AND worktree IS ?1 AND (?2 IS NULL OR harness = ?2)
                  ORDER BY id DESC LIMIT 1",
                params![self.actor.worktree, harness],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Ends the actor's session: records when and at which commit, and
    /// releases the claims it still holds. No-op without a session or if
    /// it already ended.
    pub fn end_session(&mut self, commit: Option<&str>) -> Result<()> {
        match self.actor.session_id {
            Some(id) => self.close_session(id, commit),
            None => Ok(()),
        }
    }

    /// Ends the actor's session as [`Store::end_session`] does, as its
    /// harness's SessionEnd hook: whatever opened it, and kept as the
    /// hooks' end (`SessionSeen::ended_by`). An MCP server that found the
    /// session open an instant before does not reopen it, as it does one
    /// its last server ended (`nomd mcp`, review of 650dd97).
    pub fn end_session_by_hook(&mut self, commit: Option<&str>) -> Result<()> {
        let Some(id) = self.actor.session_id else {
            return Ok(());
        };
        self.write(|w| w.close_session(id, commit, None, Some(OpenedBy::Hook)))
            .map(drop)
    }

    /// Ends session `id` (see [`Store::end_session`]).
    pub fn close_session(&mut self, id: i64, commit: Option<&str>) -> Result<()> {
        self.write(|w| w.close_session(id, commit, None, None))
            .map(drop)
    }

    /// Ends session `id` as [`Store::close_session`] does, only if it is
    /// open and `by` opened it; says whether it ended it, kept as `by`'s
    /// end (`SessionSeen::ended_by`). The MCP server ends so the sessions
    /// it works in (#317, #644), the last of their servers: a hook that
    /// took one over is its opener by the time the server's transaction
    /// reads it, or takes it over after it ended, reopening it. Nothing in
    /// between: who opened it is read by the update that ends it, in the
    /// one `BEGIN IMMEDIATE` transaction, and its claims are released only
    /// if that update ended it.
    pub fn close_session_opened_by(
        &mut self,
        id: i64,
        commit: Option<&str>,
        by: OpenedBy,
    ) -> Result<bool> {
        self.write(|w| w.close_session(id, commit, Some(by), Some(by)))
    }

    /// The session `key` names, as one read finds it ([`SessionSeen`]);
    /// `None` when there is none. Not made the actor's.
    pub fn see_session(&self, key: SessionKey<'_>) -> Result<Option<SessionSeen>> {
        let row = |r: &Row<'_>| {
            Ok(SessionSeen {
                id: r.get(0)?,
                external_id: r.get(1)?,
                open: r.get(2)?,
                opened_by: r
                    .get::<_, Option<String>>(3)?
                    .as_deref()
                    .and_then(OpenedBy::from_db),
                ended_by: r
                    .get::<_, Option<String>>(4)?
                    .as_deref()
                    .and_then(OpenedBy::from_db),
            })
        };
        const SEEN: &str =
            "SELECT id, external_id, ended_at IS NULL, opened_by, ended_by FROM sessions";
        Ok(match key {
            SessionKey::Id(id) => self
                .conn
                .query_row(&format!("{SEEN} WHERE id = ?1"), [id], row),
            SessionKey::External(ext) => {
                self.conn
                    .query_row(&format!("{SEEN} WHERE external_id = ?1"), [ext.trim()], row)
            }
        }
        .optional()?)
    }

    /// Context epoch of the actor's session (0 without one).
    pub fn context_epoch(&self) -> Result<i64> {
        let Some(id) = self.actor.session_id else {
            return Ok(0);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT context_epoch FROM sessions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// The conversation lost what was injected (compaction): everything
    /// relevant may be injected again. Telemetry, not an audited write.
    pub fn reset_context(&mut self) -> Result<()> {
        if let Some(id) = self.actor.session_id {
            self.check_atomic()?;
            self.conn.execute(RESET_CONTEXT, [id])?;
        }
        Ok(())
    }

    /// Opens the new context window of Claude Code session `external_id`
    /// for the compaction `token` names (#449), once: in one transaction,
    /// the token goes into `compactions` and the epoch advances (as
    /// [`Store::reset_context`]), unless the token is already there. Any
    /// number of processes may take the same compaction, at the same time
    /// or one after another: the epoch advances for the first only. One
    /// taken before is known without the write lock: a token, once in,
    /// never leaves. What it reads first decides the write: read with
    /// nothing stranded (`Store::check_atomic`, review of edfadf8), not
    /// a session or a token that the next write of the store undoes.
    pub fn take_compaction(&mut self, external_id: &str, token: &str) -> Result<Compaction> {
        self.check_atomic()?;
        let Some(id) = self
            .conn
            .query_row(
                "SELECT id FROM sessions WHERE external_id = ?1",
                [external_id.trim()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        else {
            return Ok(Compaction::NoSession);
        };
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM compactions WHERE session_id = ?1 AND token = ?2)",
            params![id, token],
            |r| r.get(0),
        )?;
        if taken {
            return Ok(Compaction::Taken);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let new = tx.execute(
            "INSERT INTO compactions(session_id, token) VALUES (?1, ?2)
             ON CONFLICT(session_id, token) DO NOTHING",
            params![id, token],
        )? == 1;
        if new {
            tx.execute(RESET_CONTEXT, [id])?;
        }
        tx.commit()?;
        Ok(if new {
            Compaction::Opened
        } else {
            Compaction::Taken
        })
    }

    /// The actor's session, for a write about it around the Store's; `None`
    /// without one. It asks `Store::check_atomic` before the caller reads
    /// anything (review of 55f359a): what a transaction left stranded wrote
    /// would be read as if it stayed.
    pub(crate) fn session_to_write(&mut self) -> Result<Option<i64>> {
        let session = self.actor.session_id;
        if session.is_some() {
            self.check_atomic()?;
        }
        Ok(session)
    }

    pub fn get_session(&self, id: i64) -> Result<Option<Session>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1"),
                [id],
                session_from_row,
            )
            .optional()?)
    }

    /// Telemetry: the agent pulled an item it was not necessarily given
    /// (a miss in [`crate::metrics`]). `via` is the tool or command that
    /// read it (`MCP show`, `nomd show`). No-op without a session. The
    /// mark is read once a transaction left stranded is undone
    /// (`Store::check_atomic`, review of 55f359a): read before, it
    /// counted events that the check then undid.
    pub fn record_pull(&mut self, item_id: i64, via: &str, text: &str) -> Result<()> {
        if self.session_to_write()?.is_none() {
            return Ok(());
        }
        let mark = self.event_mark()?;
        self.record_pull_seen(item_id, via, text, mark)
    }

    /// [`Store::record_pull`] of a text read when `mark` was the last event
    /// ([`Store::event_mark`], taken before the read): a change after it
    /// is not in the text, even in the same second.
    pub fn record_pull_seen(
        &mut self,
        item_id: i64,
        via: &str,
        text: &str,
        mark: i64,
    ) -> Result<()> {
        if let Some(sid) = self.actor.session_id {
            self.check_interrupt()?;
            self.check_atomic()?;
            self.record_pulled(sid, "item", item_id, via, text, mark)?;
        }
        Ok(())
    }

    /// The conversation of session `sid` read `text` itself, that of the
    /// `kind` (`item`, `session`) `id`, when `mark` was the last event.
    pub(super) fn record_pulled(
        &self,
        sid: i64,
        kind: &str,
        id: i64,
        via: &str,
        text: &str,
        mark: i64,
    ) -> Result<()> {
        let text = secrets::mask(text.trim_end());
        self.conn.execute(
            "INSERT INTO injections(session_id, origin, target_type, target_id, epoch, via, text,
                                    seen_event, agent, tokens)
             VALUES (?1, 'pulled', ?8, ?2,
                     (SELECT context_epoch FROM sessions WHERE id = ?1), ?3, ?4, ?5, ?6, ?7)",
            params![
                sid,
                id,
                via,
                text,
                mark,
                self.actor.agent,
                crate::metrics::entry_tokens(None, Some(text.as_ref())),
                kind
            ],
        )?;
        Ok(())
    }

    /// The id of the last event: everything up to it is what a read now
    /// sees. Event ids follow the commit order and never tie, unlike the
    /// times, which have one-second resolution.
    pub fn event_mark(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))?)
    }
}

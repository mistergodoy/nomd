//! A session's log (#499): everything that happened in a session, in
//! order, for its page in `nomd web`, so a case can be followed there
//! without going to the database. Three tables make it:
//!
//! - `calls`: each call of the session. A nomd tool over MCP, a command
//!   its agent ran in the shell (the CLI joins the session by
//!   `CLAUDE_CODE_SESSION_ID`, and a subagent's conversation by what the
//!   hook before the command recorded, [`crate::shell_calls`]), and each
//!   hook run but the one before every
//!   tool call: the start (with its source), the message (with its start),
//!   the end of a turn, a compaction, a subagent's start and end, the end
//!   of the session. A call that reads without writing or giving context
//!   (`search`, `list_items`, a `show` of what had not changed) is only
//!   here. With its arguments, what it failed with, what its answer
//!   weighed (MCP) and, for a hook, the commits HEAD moved by since the
//!   session's previous hook. For a message, what the relevance judge did
//!   on it ([`JudgeRun`], #503), its answer that kept nothing included,
//!   which no injection tells.
//! - `injections`: everything nomd put into the session's conversations
//!   ([`crate::metrics::Injection`]).
//! - `events`: everything the session wrote, and the claims nomd released
//!   for it when it or one of its subagents ended, which are signed by no
//!   session (#285).
//!
//! **Order.** Times have one-second resolution; ids follow the commit
//! order of their table and never tie. An injection keeps the last event
//! when its text was read (`seen_event`), and a call the last event and
//! the last injection when it started (`seen_event`, `seen_injection`):
//! each goes after that event and before the next, and a call after that
//! injection and before the next, so before what it gave and wrote, which
//! a call that only reads and gives nothing tells by nothing else. The log
//! is sorted by time, then by that event (an event's own id, before
//! whatever came after it), then a call between the injections around it,
//! then by id. Injections recorded before `seen_event` was kept go after
//! the events of their second. Calls of different conversations made in
//! the same second may interleave: each entry says whose it is.
//!
//! A call is recorded when it is over ([`Store::log_call`]), with the time
//! and the last event and injection of when it started
//! ([`Store::call_mark`], taken before its work), so it comes before what
//! it did. What the call is
//! given is the caller's: `mcp.rs` (the tool and its arguments as JSON),
//! `main.rs` (the command line) and `hook.rs`. Telemetry, not audited
//! data: no events; nothing for a call outside a session.

use std::borrow::Cow;

use rusqlite::params;

use crate::context::{Context, DEFAULT_COUNTER, TokenCounter};
use crate::draft::cut;
use crate::metrics::Injection;
use crate::{Event, Result, Store, secrets, session_holder};

/// How much of a call's arguments is kept.
pub const ARGS_CHARS: usize = 600;
/// How much of what a call failed with is kept.
pub const ERROR_CHARS: usize = 600;
/// How many commits a hook keeps of a move of HEAD.
pub const COMMITS_MAX: usize = 20;

/// What made a call: a tool over MCP, a CLI command, a hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallVia {
    Mcp,
    Cli,
    Hook,
}

impl CallVia {
    pub fn as_str(self) -> &'static str {
        match self {
            CallVia::Mcp => "mcp",
            CallVia::Cli => "cli",
            CallVia::Hook => "hook",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "mcp" => CallVia::Mcp,
            "cli" => CallVia::Cli,
            _ => CallVia::Hook,
        }
    }
}

/// When a call started ([`Store::call_mark`]): what places it in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallMark {
    pub at: String,
    pub seen_event: i64,
    pub seen_injection: i64,
}

crate::model::str_enum!(
    /// What the relevance judge did on a message (`calls.judge`).
    JudgeOutcome {
        /// No judge runs: turned off, or with no key.
        NoJudge => "none",
        /// Nothing weak the conversation had not got: not asked.
        Idle => "idle",
        Answered => "answered",
        /// The selection went in unfiltered.
        Failed => "failed",
        /// Not asked, with too little time left: unfiltered too.
        Declined => "declined",
    }
);

/// The relevance judge on one message, as its hook's call keeps it (#503).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeRun {
    pub outcome: JudgeOutcome,
    /// Entries sent to it, those of them it kept, and those left out by
    /// its answer, past the cap of what it reads included.
    pub asked: i64,
    pub kept: i64,
    pub dropped: i64,
    /// How long the message waited for it, when it was asked.
    pub ms: Option<i64>,
    /// Why it failed, or was not asked with entries to ask about.
    pub error: Option<String>,
}

impl JudgeRun {
    /// What the judge did for `ctx`, a message's context; `judge`: whether
    /// there was one.
    pub fn of(ctx: &Context, judge: bool) -> Self {
        let outcome = if ctx.judge_error.is_some() {
            JudgeOutcome::Failed
        } else if ctx.judge_declined.is_some() {
            JudgeOutcome::Declined
        } else if ctx.judge_took.is_some() {
            JudgeOutcome::Answered
        } else if judge {
            JudgeOutcome::Idle
        } else {
            JudgeOutcome::NoJudge
        };
        Self {
            outcome,
            asked: ctx.judged.len() as i64,
            kept: ctx.kept.len() as i64,
            dropped: ctx.dropped.len() as i64,
            ms: ctx
                .judge_took
                .map(|t| i64::try_from(t.as_millis()).unwrap_or(i64::MAX)),
            error: ctx.judge_error.clone().or(ctx.judge_declined.clone()),
        }
    }
}

/// A call as its caller saw it, for [`Store::log_call`].
#[derive(Debug, Clone, Copy)]
pub struct NewCall<'a> {
    pub via: CallVia,
    /// The tool, the command (`rule add`) or the hook with its source
    /// (`SessionStart startup`).
    pub name: &'a str,
    /// Its arguments: masked and cut ([`ARGS_CHARS`]) when kept.
    pub args: Option<&'a str>,
    /// What it failed with; `None` when it answered.
    pub error: Option<&'a str>,
    /// Its answer, which only its weight is kept of.
    pub answer: Option<&'a str>,
    /// A hook: the commits HEAD moved by, one per line.
    pub commits: Option<&'a str>,
    /// The message hook: what the relevance judge did.
    pub judge: Option<&'a JudgeRun>,
}

impl<'a> NewCall<'a> {
    pub fn new(via: CallVia, name: &'a str) -> Self {
        Self {
            via,
            name,
            args: None,
            error: None,
            answer: None,
            commits: None,
            judge: None,
        }
    }
}

/// One row of `calls`.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: i64,
    pub via: CallVia,
    pub name: String,
    pub args: Option<String>,
    pub error: Option<String>,
    /// What its answer weighed (MCP).
    pub tokens: Option<i64>,
    pub commits: Option<String>,
    /// For a message: what the relevance judge did. `None` for any other
    /// call, a message no context was built for (one the harness wrote by
    /// itself, or whose hook failed before) and one from before v43.
    pub judge: Option<JudgeRun>,
    /// The subagent that made it; `None` for the main conversation.
    pub agent: Option<String>,
    pub seen_event: i64,
    pub seen_injection: i64,
    pub at: String,
}

/// One event of the session's.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub event: Event,
    /// The subagent that wrote it; `None` for the main conversation.
    pub agent: Option<String>,
    /// Written by nomd for the session, signed by none: a claim released
    /// when the session or one of its subagents ended (#285).
    pub by_nomd: bool,
}

/// One entry of the log.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Call(Call),
    Change(Change),
    Context(Injection),
}

impl Entry {
    pub fn at(&self) -> &str {
        match self {
            Entry::Call(c) => &c.at,
            Entry::Change(c) => &c.event.at,
            Entry::Context(j) => &j.at,
        }
    }

    /// The subagent whose entry it is; `None` for the main conversation.
    pub fn agent(&self) -> Option<&str> {
        match self {
            Entry::Call(c) => c.agent.as_deref(),
            Entry::Change(c) => c.agent.as_deref(),
            Entry::Context(j) => j.agent.as_deref(),
        }
    }

    /// Where it goes (see the module docs): the time, the last event before
    /// it, then among what came after that event, injection `j` at `2j +
    /// 1` and a call that started after injection `j` at `2j + 2`.
    fn key(&self) -> (&str, i64, i64, i64) {
        match self {
            Entry::Change(c) => (&c.event.at, c.event.id, 0, c.event.id),
            Entry::Call(c) => (&c.at, c.seen_event, 2 * c.seen_injection + 2, c.id),
            Entry::Context(j) => (&j.at, j.seen_event.unwrap_or(i64::MAX), 2 * j.id + 1, j.id),
        }
    }
}

/// What the relevance judge did, in the six columns from `at` on; `None`
/// when the first is NULL.
pub(crate) fn judge_run(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Option<JudgeRun>> {
    let Some(outcome) = r.get(at)? else {
        return Ok(None);
    };
    Ok(Some(JudgeRun {
        outcome,
        asked: r.get(at + 1)?,
        kept: r.get(at + 2)?,
        dropped: r.get(at + 3)?,
        ms: r.get(at + 4)?,
        error: r.get(at + 5)?,
    }))
}

impl Store {
    /// The time, the last event and the last injection now: taken when a call
    /// starts, before its work, and given to [`Store::log_call`] when it is
    /// over.
    pub fn call_mark(&self) -> Result<CallMark> {
        Ok(self.connection().query_row(
            &format!(
                "SELECT {}, (SELECT COALESCE(MAX(id), 0) FROM events),
                        (SELECT COALESCE(MAX(id), 0) FROM injections)",
                crate::store::NOW
            ),
            [],
            |r| {
                Ok(CallMark {
                    at: r.get(0)?,
                    seen_event: r.get(1)?,
                    seen_injection: r.get(2)?,
                })
            },
        )?)
    }

    /// Records a call of the actor's conversation that started at `mark`.
    /// No-op without a session.
    pub fn log_call(&mut self, mark: &CallMark, call: &NewCall<'_>) -> Result<()> {
        let Some(session) = self.actor().session_id else {
            return Ok(());
        };
        let kept =
            |s: Option<Cow<'_, str>>, max: usize| s.map(|s| cut(&s, max)).filter(|s| !s.is_empty());
        // A tool's arguments are JSON: masked as running text, a value in
        // quotes in one of their texts took the JSON's own with it (#677).
        let args = call.args.map(|a| match call.via {
            CallVia::Mcp => secrets::mask_json(a),
            CallVia::Cli | CallVia::Hook => secrets::mask(a),
        });
        let commits = call
            .commits
            .map(|c| secrets::mask(c.trim()).into_owned())
            .filter(|c| !c.is_empty());
        let judge = call.judge;
        self.check_atomic()?;
        self.connection().execute(
            "INSERT INTO calls(session_id, agent, via, name, args, error, tokens, commits,
                               seen_event, seen_injection, at, judge, judge_asked, judge_kept,
                               judge_dropped, judge_ms, judge_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                session,
                self.actor().agent,
                call.via.as_str(),
                call.name,
                kept(args, ARGS_CHARS),
                kept(secrets::mask_opt(call.error), ERROR_CHARS),
                call.answer.map(|a| DEFAULT_COUNTER.tokens(a) as i64),
                commits,
                mark.seen_event,
                mark.seen_injection,
                mark.at,
                judge.map(|j| j.outcome),
                judge.map(|j| j.asked),
                judge.map(|j| j.kept),
                judge.map(|j| j.dropped),
                judge.and_then(|j| j.ms),
                kept(
                    secrets::mask_opt(judge.and_then(|j| j.error.as_deref())),
                    ERROR_CHARS
                ),
            ],
        )?;
        Ok(())
    }

    /// The calls of session `id`, in the order they were recorded.
    pub fn session_calls(&self, id: i64) -> Result<Vec<Call>> {
        let mut stmt = self.connection().prepare(
            "SELECT id, via, name, args, error, tokens, commits, agent, seen_event,
                    seen_injection, at, judge, judge_asked, judge_kept, judge_dropped,
                    judge_ms, judge_error
               FROM calls WHERE session_id = ?1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(Call {
                    id: r.get(0)?,
                    via: CallVia::parse(&r.get::<_, String>(1)?),
                    name: r.get(2)?,
                    args: r.get(3)?,
                    error: r.get(4)?,
                    tokens: r.get(5)?,
                    commits: r.get(6)?,
                    judge: judge_run(r, 11)?,
                    agent: r.get(7)?,
                    seen_event: r.get(8)?,
                    seen_injection: r.get(9)?,
                    at: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// What session `id` wrote, and the claims nomd released for it when
    /// it or one of its subagents ended, oldest first.
    pub fn session_changes(&self, id: i64) -> Result<Vec<Change>> {
        let mut stmt = self.connection().prepare(
            "SELECT id, target_type, target_id, action, field, old_value, new_value,
                    session_id, branch, at, reverted_at, agent
               FROM events
              WHERE session_id = ?1
                 OR (session_id IS NULL AND target_type = 'item' AND field = 'claimed_by'
                     AND new_value IS NULL AND (old_value = ?2 OR old_value LIKE ?2 || '/%'))
              ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![id, session_holder(id)], |r| {
                let event = Event {
                    id: r.get(0)?,
                    target_type: r.get(1)?,
                    target_id: r.get(2)?,
                    action: r.get(3)?,
                    field: r.get(4)?,
                    old_value: r.get(5)?,
                    new_value: r.get(6)?,
                    session_id: r.get(7)?,
                    branch: r.get(8)?,
                    at: r.get(9)?,
                    reverted_at: r.get(10)?,
                };
                Ok(Change {
                    by_nomd: event.session_id.is_none(),
                    agent: match r.get::<_, Option<String>>(11)? {
                        // A claim released for a subagent is its own.
                        None if event.session_id.is_none() => event
                            .old_value
                            .as_deref()
                            .and_then(|h| h.split_once('/'))
                            .map(|(_, a)| a.to_owned()),
                        a => a,
                    },
                    event,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The whole log of session `id`, in order (see the module docs).
    pub fn session_log(&self, id: i64) -> Result<Vec<Entry>> {
        let mut log: Vec<Entry> = self
            .session_calls(id)?
            .into_iter()
            .map(Entry::Call)
            .chain(self.session_changes(id)?.into_iter().map(Entry::Change))
            .chain(self.injection_log(id)?.into_iter().map(Entry::Context))
            .collect();
        log.sort_by(|a, b| a.key().cmp(&b.key()));
        Ok(log)
    }
}

//! The single write path of what the project records. Each public write is one
//! `BEGIN IMMEDIATE` transaction that validates, writes and records events;
//! [`Store::atomically`] runs several, and the reads that decide them, in
//! one (each write a savepoint of it).
//!
//! What nomd only counts or notes (the tool calls, what a conversation was
//! given, its compactions, what the hooks note of a session, the search index)
//! is written around it, with no event, each such write asking
//! `Store::check_atomic` first.
//!
//! The store itself (opening it, and who writes) is here, and each subject of
//! it in a part:
//!
//! - `atomic`: one transaction per write, and several in one;
//! - `items`: creating, changing and reading an item;
//! - `status`: an item's status, and closing its work;
//! - `claims`: who works on an item: claiming, starting and releasing it;
//! - `review`: work that another conversation approves or returns;
//! - `owner`: what only the owner decides;
//! - `plans`: a plan recorded with its steps, and how far it is;
//! - `links`: links between items, parents and `#N` citations;
//! - `lists`: the listings and the to-do list, and `focus` the topics a
//!   worktree works on;
//! - `search`: full-text search, and the items close to a text;
//! - `sessions`: sessions and their context epochs, and `handoffs` what one
//!   leaves to the next;
//! - `project`: the name, the brief, the objective and the base branch;
//! - `rules`: the project's rules;
//! - `upkeep`: what nomd writes by itself, for no session;
//! - `versions`: the newest nomd that opened the database.

use std::fmt::Display;
use std::path::Path;

use rusqlite::{Connection, params};

use crate::{Result, db, secrets};

mod atomic;
mod claims;
mod focus;
mod handoffs;
mod items;
mod links;
mod lists;
mod owner;
mod plans;
mod project;
mod review;
mod rules;
mod search;
mod sessions;
mod status;
mod upkeep;
mod versions;
mod workflows;

pub use atomic::Interrupt;
pub(crate) use atomic::check_interrupt;
pub use claims::{conversation_holder, session_holder};
pub(crate) use handoffs::{handoff_seen, start_budget_used};
pub use items::item_version;
pub(crate) use items::{
    EVENT_COLUMN_COUNT, EVENT_COLUMNS, ITEM_COLUMN_COUNT, ITEM_COLUMNS, clean_opt, clean_title,
    event_from_row, get_item, item_from_row,
};
pub(crate) use links::{
    blocks_cycle, check_reparent, link_exists, link_id, mirrored, refuse_mirrored,
    refuse_open_replaced, refuse_reopening_replaced, replaced_by_link, replacing_links,
};
pub use lists::TodoView;
pub use owner::{Answered, AskOwner, OwnerQuestion, WAIT_MARK, choice_line};
pub use plans::{PlanCreated, PlanStep, Progress};
pub use project::{
    BRIEF_MAX_CHARS, NAME_MAX_CHARS, OBJECTIVE_MAX_CHARS, objective_heading, objective_version,
};
pub use review::{CHANGED_WHILE_READ, JudgedPriority, ReturnCheck, ReturnPriority};
pub use sessions::{CallOrigin, Compaction, Opener, SessionBy, SessionKey, SessionSeen};
pub(crate) use sessions::{SESSION_COLUMNS, session_from_row, session_named};
pub use status::Kept;
pub(crate) use status::{closed_at_after, waiting_reason};
pub use workflows::{WORKFLOW_MAX_CHARS, WORKFLOW_NAME_MAX_CHARS, Workflow};

use atomic::Atomic;
use project::base_branch_of;

/// SQL expression for "now" in the stored format.
pub(crate) const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";

/// SQL expression for `n` of `unit` (`days`, `minutes`, `seconds`) before
/// now, in the stored format.
pub(crate) fn ago(n: i64, unit: &str) -> String {
    format!("strftime('%Y-%m-%dT%H:%M:%SZ','now','-{n} {unit}')")
}

/// Who is writing: recorded on every event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    /// Row in `sessions` (agent sessions; `None` for plain CLI use).
    pub session_id: Option<i64>,
    /// The subagent of the session whose conversation this is: Claude
    /// Code's `agent_id`; `None` for the session's main conversation
    /// (#146). Recorded on every event and delivery.
    pub agent: Option<String>,
    /// Git branch the write is made on.
    pub branch: Option<String>,
    /// Worktree root, recorded when a new branch is first seen.
    pub worktree: Option<String>,
}

pub struct Store {
    conn: Connection,
    actor: Actor,
    base_branch: Option<String>,
    /// What brings the context built next (`injections.via`).
    context_via: Option<String>,
    /// Says when the caller gave up ([`Store::set_interrupt`]).
    interrupt: Option<Interrupt>,
    /// Inside [`Store::atomically`], the transaction it holds: each write
    /// is a savepoint of it.
    atomic: Option<Atomic>,
    /// What it writes comes from a form of `nomd web`
    /// ([`Store::set_on_web`]).
    on_web: bool,
    /// The conversation may be another ([`Store::set_guessed`]).
    pub(crate) guessed: bool,
}

/// Write access inside one transaction.
pub(crate) struct Writer<'a> {
    pub(crate) conn: &'a Connection,
    pub(crate) actor: &'a Actor,
}

impl Store {
    /// Opens (creating if needed) the database at `path` and migrates it.
    pub fn open(path: &Path, actor: Actor) -> Result<Self> {
        Self::from_connection(db::open(path)?, actor)
    }

    /// [`Store::open`] that waits for the locks of other connections never
    /// past `until` ([`db::open_until`]): a hook's. Its own read after the
    /// database opens, the base branch, too (#476). After it, the waits of
    /// all its statements together, the hook's writes, last no more than
    /// what was left of `until` then, by the clock (`db::wait_in_all`);
    /// time spent between them (git, the relevance judge) takes nothing
    /// from it. Before, each statement waited up to 5 s, as one of
    /// [`Store::open`]'s does: a hook whose writes met a lock held long
    /// waited that many times over, past its time limit.
    pub fn open_until(path: &Path, actor: Actor, until: std::time::Instant) -> Result<Self> {
        let mut store = Self::open_within(path, actor, until)?;
        let left = until.saturating_duration_since(std::time::Instant::now());
        db::wait_in_all(&mut store.conn, left)?;
        Ok(store)
    }

    /// [`Store::open_until`] whose every later wait for a lock, each
    /// statement's, ends by `until` too ([`db::open_within`]): a hook whose
    /// time limit covers all its work (Codex's SessionEnd).
    pub fn open_within(path: &Path, actor: Actor, until: std::time::Instant) -> Result<Self> {
        let conn = db::open_within(path, until)?;
        db::meanwhile("opened");
        Self::from_connection(conn, actor)
    }

    /// Opens an existing database for reading only (see
    /// [`db::open_read_only`]): every write method fails.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        Self::from_connection(db::open_read_only(path)?, Actor::default())
    }

    pub fn open_in_memory(actor: Actor) -> Result<Self> {
        Self::from_connection(db::open_in_memory()?, actor)
    }

    fn from_connection(conn: Connection, actor: Actor) -> Result<Self> {
        let base_branch = base_branch_of(&conn)?;
        Ok(Self {
            conn,
            actor,
            base_branch,
            context_via: None,
            interrupt: None,
            atomic: None,
            on_web: false,
            guessed: false,
        })
    }

    /// Refuses to go on if a newer binary migrated the database since this
    /// store opened it (see [`db::check_version`]): for long-running
    /// processes, before every operation.
    pub fn check_version(&self) -> Result<()> {
        db::check_version(&self.conn)
    }

    /// The connection, for the reads of the other modules and of the tests,
    /// and for what is only counted or noted, written around the write path
    /// with no event: such a write asks `Store::check_atomic` first, before
    /// the reads that decide it. A write that changes what the project
    /// recorded goes through `Store::write`.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// The connection, for the unit tests that hook into it: rusqlite takes
    /// the hooks only with `&mut`.
    #[cfg(test)]
    pub(crate) fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Runs `run`, and `meanwhile` in the middle of it: before the statement
    /// that follows the first that holds `sql`, as another process would write
    /// between two reads (#417). Gives what each gave, no second one if `run`
    /// never came to that point.
    #[cfg(test)]
    pub(crate) fn run_with_meanwhile<T, M: Send + 'static>(
        &mut self,
        sql: &'static str,
        meanwhile: impl FnOnce() -> M + Send + 'static,
        run: impl FnOnce(&mut Self) -> T,
    ) -> (T, Option<M>) {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        let (tell, told) = std::sync::mpsc::channel();
        let mut meanwhile = Some(meanwhile);
        let mut read = false;
        let trace = move |event: TraceEvent<'_>| {
            let TraceEvent::Stmt(_, statement) = event else {
                return;
            };
            if read && let Some(meanwhile) = meanwhile.take() {
                tell.send(meanwhile()).unwrap();
            }
            read |= statement.contains(sql);
        };
        self.conn
            .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(trace))
            .unwrap();
        let ran = run(self);
        self.conn
            .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
            .unwrap();
        (ran, told.try_recv().ok())
    }

    /// What this store writes comes from a form of `nomd web`: an approval
    /// says so, instead of a terminal with no session (#593).
    pub fn set_on_web(&mut self) {
        self.on_web = true;
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// Updates where writes are made from. Long-lived processes (the MCP
    /// server) call it before each write: the branch can change under them.
    pub fn set_location(&mut self, branch: Option<String>, worktree: Option<String>) {
        self.actor.branch = branch;
        self.actor.worktree = worktree;
    }

    /// Names what brings the context built from now on, recorded with each
    /// injection (`injections.via`): the hook and its source, such as
    /// `SessionStart startup` or `UserPromptSubmit`.
    pub fn set_context_via(&mut self, via: &str) {
        self.context_via = Some(via.to_owned());
    }

    pub(crate) fn context_via(&self) -> Option<&str> {
        self.context_via.as_deref()
    }

    /// Sets the session later events are recorded with (`None`: none).
    pub fn set_session(&mut self, session_id: Option<i64>) {
        self.actor.session_id = session_id;
    }

    /// Sets the conversation of the session that reads and writes from now
    /// on: a subagent's `agent_id`, or `None` for the main one (#146).
    pub fn set_agent(&mut self, agent: Option<String>) {
        self.actor.agent = agent;
    }

    /// Whether the conversation set ([`Store::set_agent`]) is a guess that
    /// may be wrong ([`crate::shell_calls::ShellCall::ambiguous`]): from now
    /// on [`Store::show_text`] gives every item whole, even one that
    /// conversation already has (#720), and what is read
    /// ([`Store::record_pull`], [`Store::record_handoffs_read`]) is not
    /// recorded as given to it (#819).
    pub fn set_guessed(&mut self, guessed: bool) {
        self.guessed = guessed;
    }

    /// Recomputes every search column and rebuilds the FTS indexes.
    /// Happens on its own when the normalization version changes; this
    /// forces it (repair). Its own transaction, around the Store's: a
    /// transaction left stranded is undone first (`Store::check_atomic`),
    /// not left to refuse its `BEGIN`.
    pub fn reindex(&mut self) -> Result<()> {
        self.check_atomic()?;
        crate::search::reindex(&mut self.conn)
    }

    /// Repairs what verify found wrong with the search index, holding the
    /// write lock as little as it can ([`crate::search::repair`]).
    pub(crate) fn repair_search(&mut self, found: &crate::verify::SearchProblem) -> Result<()> {
        self.check_atomic()?;
        crate::search::repair(&mut self.conn, &found.stale, !found.broken.is_empty())
    }
}

impl Writer<'_> {
    /// Records that `field` of the `target_type` with this id, or name, went
    /// from `old` to `new`.
    pub(crate) fn changed(
        &self,
        target_type: &str,
        target_id: impl Display,
        field: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.event(target_type, target_id, "update", Some(field), old, new)
    }

    /// Records what this write did, signed by the actor.
    pub(crate) fn event(
        &self,
        target_type: &str,
        target_id: impl Display,
        action: &str,
        field: Option<&str>,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO events(target_type, target_id, action, field, old_value, new_value,
                                session_id, branch, agent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                target_type,
                target_id.to_string(),
                action,
                field,
                // The history keeps no secret, even one stored before #169.
                secrets::mask_opt(old),
                secrets::mask_opt(new),
                self.actor.session_id,
                self.actor.branch,
                self.actor.agent
            ],
        )?;
        Ok(())
    }
}

/// A flag of an item or of a rule, as the history keeps it.
pub(crate) fn flag(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

//! The session's draft: what the hooks see as a session goes (its last
//! message, the files it changed, the commit) plus what it wrote to the
//! database. A session that ends without a handoff, or dies, leaves one
//! made from it, which `nomd summarize-session` may then rewrite.
//!
//! What the session wrote is what its events say: those signed by it that
//! are not about sessions. What nomd writes on its own is signed by no
//! session (#285): the claims released when a session or a subagent ends,
//! and the repairs of the `verify --fix` the start of each session runs
//! (closing a dead session, a merge detected, a focus moved). Signed by the
//! session that ran them, they made one that only answered questions leave
//! a handoff, and a session resumed with nothing new asked for one again
//! and lost, in its new draft, the items it still held.
//!
//! What the hooks keep of a session as it goes is in `activity`, and the handoff
//! made from its draft in `automatic`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use rusqlite::Connection;

use crate::model::{EventTarget, Session};
use crate::store::{SESSION_COLUMNS, session_from_row};
use crate::text::{cut, ids};
use crate::verify::SEEN;
use crate::{Result, Store, db, git, session_holder};

mod activity;
mod automatic;

pub use activity::Activity;
pub(crate) use activity::unix_ms;
pub use automatic::SummaryJob;
pub(crate) use automatic::handoff_due;

use activity::PROMPT_CHARS;

/// How many changed files the draft names.
const SHOWN_FILES: usize = 12;

/// What a session did, as the hooks and its events tell it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// When it was last seen: its last hook or its last call, whichever
    /// came later (`SEEN`, in `verify`). A client of the MCP server
    /// with no hooks leaves only calls (#530).
    pub seen: String,
    pub last_prompt: Option<String>,
    /// Items it created, changed (and did not close) and closed.
    pub created: Vec<i64>,
    pub changed: Vec<i64>,
    pub closed: Vec<i64>,
    /// Items it still holds.
    pub claimed: Vec<i64>,
    /// Items it submitted for review that are still in review (#553).
    pub in_review: Vec<i64>,
    /// Items it put to the owner that still wait on them (#554).
    pub asked: Vec<i64>,
    /// Writes that are not about items (rules, topics, the brief, the
    /// objective).
    pub other_writes: usize,
    /// Files changed in the worktree that were not changed when it opened.
    pub files: Vec<String>,
    pub start_commit: Option<String>,
    pub commit: Option<String>,
}

impl Draft {
    /// Whether there is anything to hand over: it wrote to the database,
    /// changed files or committed. A session that only answered questions
    /// leaves no automatic handoff.
    pub fn did_something(&self) -> bool {
        !(self.created.is_empty() && self.changed.is_empty() && self.closed.is_empty())
            || self.other_writes > 0
            || !self.files.is_empty()
            || self.moved()
    }

    fn moved(&self) -> bool {
        matches!((&self.start_commit, &self.commit), (Some(a), Some(b)) if a != b)
    }

    /// Every item it touched, in order.
    pub fn items(&self) -> Vec<i64> {
        let all: BTreeSet<i64> = self
            .created
            .iter()
            .chain(&self.changed)
            .chain(&self.closed)
            .chain(&self.claimed)
            .copied()
            .collect();
        all.into_iter().collect()
    }

    /// The draft as a handoff summary.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(p) = &self.last_prompt {
            parts.push(format!("last request: \"{}\"", cut(p, PROMPT_CHARS)));
        }
        let mut items = Vec::new();
        if !self.created.is_empty() {
            items.push(format!("created {}", ids("#", &self.created)));
        }
        if !self.changed.is_empty() {
            items.push(format!("changed {}", ids("#", &self.changed)));
        }
        if !self.closed.is_empty() {
            items.push(format!("closed {}", ids("#", &self.closed)));
        }
        if !self.in_review.is_empty() {
            items.push(format!("left in review {}", ids("#", &self.in_review)));
        }
        if !self.asked.is_empty() {
            items.push(format!(
                "left waiting on the owner {}",
                ids("#", &self.asked)
            ));
        }
        if !items.is_empty() {
            parts.push(format!("items: {}", items.join("; ")));
        }
        if self.other_writes > 0 {
            parts.push(format!(
                "{} other database change(s) (rules, topics, brief)",
                self.other_writes
            ));
        }
        if !self.files.is_empty() {
            let mut f = self
                .files
                .iter()
                .take(SHOWN_FILES)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if self.files.len() > SHOWN_FILES {
                let _ = write!(f, " (+{} more)", self.files.len() - SHOWN_FILES);
            }
            parts.push(format!("files changed, not committed: {f}"));
        }
        if self.moved()
            && let (Some(a), Some(b)) = (&self.start_commit, &self.commit)
        {
            parts.push(format!("commits: {}..{}", git::short(a), git::short(b)));
        }
        if parts.is_empty() {
            "nothing recorded".to_owned()
        } else {
            parts.join("; ")
        }
    }

    /// The draft's next step: what it still held, then the last request.
    pub fn next_step(&self) -> String {
        let held: Vec<i64> = self
            .claimed
            .iter()
            .filter(|i| !self.closed.contains(i) && !self.asked.contains(i))
            .copied()
            .collect();
        let mut steps = Vec::new();
        if !held.is_empty() {
            steps.push(format!(
                "continue {} (still claimed when the session ended)",
                ids("#", &held)
            ));
        }
        if !self.asked.is_empty() {
            steps.push(format!(
                "the owner answers {} (nomd web, or in chat)",
                ids("#", &self.asked)
            ));
        }
        if !self.in_review.is_empty() {
            steps.push(format!(
                "another conversation reviews {} (start with review)",
                ids("#", &self.in_review)
            ));
        }
        steps.push("check whether the last request was finished".to_owned());
        steps.join("; ")
    }

    /// One line for an open session: the items it touched, its last
    /// request.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        let items = self.items();
        if !items.is_empty() {
            parts.push(ids("#", &items));
        }
        if !self.files.is_empty() {
            parts.push(format!("{} file(s) changed", self.files.len()));
        }
        if let Some(p) = &self.last_prompt {
            parts.push(format!("last request: \"{}\"", cut(p, 80)));
        }
        if parts.is_empty() {
            "nothing recorded yet".to_owned()
        } else {
            parts.join("; ")
        }
    }
}

/// The session's own files in `files` (one per line, as `sessions.files`
/// and `handoff_files` keep them): those not in its baseline
/// `start_files`. `files` leaves the baseline out since #284; a row
/// written before it has every changed file there, and the baseline may
/// have grown since (`note_idle`).
fn own_files(start_files: Option<&str>, files: Option<&str>) -> Vec<String> {
    let before: BTreeSet<&str> = start_files.unwrap_or_default().lines().collect();
    files
        .unwrap_or_default()
        .lines()
        .filter(|f| !before.contains(f))
        .map(str::to_owned)
        .collect()
}

/// The draft of session `id`.
pub(crate) fn load(conn: &Connection, id: i64) -> Result<Draft> {
    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let (seen, last_prompt, start_commit, commit, start_files, files): Row = conn.query_row(
        &format!(
            "SELECT {SEEN}, last_prompt, start_commit, commit_hash, start_files, files
               FROM sessions WHERE id = ?1"
        ),
        [id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )?;
    let Touched {
        created,
        changed,
        closed,
        other_writes,
    } = Touched::read(conn, id)?;
    let claimed: Vec<i64> = db::rows(
        conn,
        "SELECT id FROM items WHERE claimed_by = ?1 OR claimed_by LIKE ?1 || '/%' ORDER BY id",
        [session_holder(id)],
        |r| r.get(0),
    )?;
    // What it left waiting on someone else: in review, on the owner.
    let left = |status: &str| -> Result<Vec<i64>> {
        db::rows(
            conn,
            "SELECT DISTINCT i.id FROM events e JOIN items i ON i.id = e.target_id
                  WHERE e.session_id = ?1 AND e.target_type = 'item' AND e.field = 'status'
                    AND e.new_value = ?2 AND e.reverted_at IS NULL AND i.status = ?2
                  ORDER BY i.id",
            rusqlite::params![id, status],
            |r| r.get(0),
        )
    };
    Ok(Draft {
        seen,
        last_prompt,
        in_review: left("review")?,
        asked: left("awaiting_owner")?,
        changed: changed
            .into_iter()
            .filter(|i| !created.contains(i) && !closed.contains(i))
            .collect(),
        created: created.into_iter().collect(),
        closed: closed.into_iter().collect(),
        claimed,
        other_writes,
        files: own_files(start_files.as_deref(), files.as_deref()),
        start_commit,
        commit,
    })
}

/// What a session wrote, as its events say: the items it created, changed
/// and closed, and how many writes were not about items.
#[derive(Default)]
struct Touched {
    created: BTreeSet<i64>,
    changed: BTreeSet<i64>,
    closed: BTreeSet<i64>,
    other_writes: usize,
}

impl Touched {
    fn read(conn: &Connection, session: i64) -> Result<Self> {
        let mut touched = Self::default();
        let mut stmt = conn.prepare(
            "SELECT target_type, target_id, action, field, new_value FROM events
              WHERE session_id = ?1 AND target_type <> 'session' ORDER BY id",
        )?;
        let rows = stmt.query_map([session], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (target, tid, action, field, new) = row?;
            let Some(item) = EventTarget::parse(&target, &tid).map(EventTarget::item) else {
                touched.other_writes += 1;
                continue;
            };
            if target == "item" && action == "create" {
                touched.created.insert(item);
            } else if target == "item"
                && field.as_deref() == Some("status")
                && matches!(new.as_deref(), Some("done" | "discarded"))
            {
                touched.closed.insert(item);
            } else {
                if target == "item" && field.as_deref() == Some("status") && new.is_some() {
                    // Reopened: no longer closed by this session.
                    touched.closed.remove(&item);
                }
                touched.changed.insert(item);
            }
        }
        Ok(touched)
    }
}

impl Store {
    /// The draft of session `id`.
    pub fn draft(&self, id: i64) -> Result<Draft> {
        load(self.connection(), id)
    }

    /// Sessions still open with no handoff yet, other than the actor's,
    /// oldest first: running in parallel, or dead before SessionEnd (until
    /// `verify` closes them). One that recorded a handoff shows as that.
    pub fn open_sessions(&self) -> Result<Vec<Session>> {
        db::rows(
            self.connection(),
            &format!(
                "SELECT {SESSION_COLUMNS} FROM sessions
              WHERE ended_at IS NULL AND summary IS NULL AND id IS NOT ?1 ORDER BY id"
            ),
            [self.actor().session_id],
            session_from_row,
        )
    }
}

//! The session's draft: what the hooks see as a session goes (its last
//! message, the files it changed, the commit) plus what it wrote to the
//! database. A session that ends without a handoff, or dies, leaves one
//! made from it, which `nomd summarize-session` may then rewrite.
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
//!
//! A session resumed after nomd wrote its automatic handoff gets a new one
//! at its end when it did something since, as [`Draft::did_something`]
//! counts work (#362): it wrote, committed (as the Stop hook counts both),
//! or its own changed files are not those the handoff named
//! (`handoff_files`). Only a write counted before, and one that only
//! edited files and committed kept the handoff of before the resume. The
//! files of the handoff that leave the status while the session is idle
//! leave what it names, as HEAD moved while idle moves the commit it names
//! (`Store::note_idle`). Names, not contents: more changes to a file the
//! handoff already named are not seen.
//!
//! What the session wrote is what its events say: those signed by it that
//! are not about sessions. What nomd writes on its own is signed by no
//! session (#285): the claims released when a session or a subagent ends,
//! and the repairs of the `verify --fix` the start of each session runs
//! (closing a dead session, a merge detected, a focus moved). Signed by the
//! session that ran them, they made one that only answered questions leave
//! a handoff, and a session resumed with nothing new asked for one again
//! and lost, in its new draft, the items it still held.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::context::{DEFAULT_COUNTER, START_BUDGET, TokenCounter};
use crate::model::Session;
use crate::store::{NOW, SESSION_COLUMNS, Writer, session_from_row};
use crate::verify::SEEN;
use crate::{Result, Store, session_holder};

/// How much of the user's last message is kept.
pub const PROMPT_CHARS: usize = 300;
/// How many changed files the draft names.
const SHOWN_FILES: usize = 12;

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

/// What a session did, as the hooks and its events tell it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub session: i64,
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

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

fn ids(v: &[i64]) -> String {
    v.iter()
        .map(|i| format!("#{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The first `max` characters of `text` on one line, with "…" if cut.
pub fn cut(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        return one;
    }
    let mut s: String = one.chars().take(max).collect();
    s.push('…');
    s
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
            items.push(format!("created {}", ids(&self.created)));
        }
        if !self.changed.is_empty() {
            items.push(format!("changed {}", ids(&self.changed)));
        }
        if !self.closed.is_empty() {
            items.push(format!("closed {}", ids(&self.closed)));
        }
        if !self.in_review.is_empty() {
            items.push(format!("left in review {}", ids(&self.in_review)));
        }
        if !self.asked.is_empty() {
            items.push(format!("left waiting on the owner {}", ids(&self.asked)));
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
            parts.push(format!("commits: {}..{}", short(a), short(b)));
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
                ids(&held)
            ));
        }
        if !self.asked.is_empty() {
            steps.push(format!(
                "the owner answers {} (nomd web, or in chat)",
                ids(&self.asked)
            ));
        }
        if !self.in_review.is_empty() {
            steps.push(format!(
                "another conversation reviews {} (start with review)",
                ids(&self.in_review)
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
            parts.push(ids(&items));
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

/// The changed files a hook saw, as the session keeps them: sorted, once
/// each, all of them. A list cut here is not comparable with another
/// (#284): the cut belongs to what is shown.
fn file_list(files: &[String]) -> Vec<&str> {
    let mut files: Vec<&str> = files.iter().map(String::as_str).collect();
    files.sort_unstable();
    files.dedup();
    files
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
    let files = own_files(start_files.as_deref(), files.as_deref());

    let mut created = BTreeSet::new();
    let mut changed = BTreeSet::new();
    let mut closed = BTreeSet::new();
    let mut other_writes = 0;
    let mut stmt = conn.prepare(
        "SELECT target_type, target_id, action, field, new_value FROM events
          WHERE session_id = ?1 AND target_type <> 'session' ORDER BY id",
    )?;
    let rows = stmt.query_map([id], |r| {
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
        let item = match target.as_str() {
            "item" | "tag" | "ref" | "link" => tid.split(':').next().and_then(|n| n.parse().ok()),
            _ => None,
        };
        let Some(item) = item else {
            other_writes += 1;
            continue;
        };
        if target == "item" && action == "create" {
            created.insert(item);
        } else if target == "item"
            && field.as_deref() == Some("status")
            && matches!(new.as_deref(), Some("done" | "discarded"))
        {
            closed.insert(item);
        } else if target == "item" && field.as_deref() == Some("status") && new.is_some() {
            // Reopened: no longer closed by this session.
            closed.remove(&item);
            changed.insert(item);
        } else {
            changed.insert(item);
        }
    }
    let changed: Vec<i64> = changed
        .into_iter()
        .filter(|i| !created.contains(i) && !closed.contains(i))
        .collect();
    let closed: Vec<i64> = closed.into_iter().collect();
    let claimed: Vec<i64> = conn
        .prepare(
            "SELECT id FROM items WHERE claimed_by = ?1 OR claimed_by LIKE ?1 || '/%' ORDER BY id",
        )?
        .query_map([session_holder(id)], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    // What it left waiting on someone else: in review, on the owner.
    let left = |status: &str| -> Result<Vec<i64>> {
        Ok(conn
            .prepare(
                "SELECT DISTINCT i.id FROM events e JOIN items i ON i.id = e.target_id
                  WHERE e.session_id = ?1 AND e.target_type = 'item' AND e.field = 'status'
                    AND e.new_value = ?2 AND e.reverted_at IS NULL AND i.status = ?2
                  ORDER BY i.id",
            )?
            .query_map(rusqlite::params![id, status], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    };
    let in_review = left("review")?;
    let asked = left("awaiting_owner")?;
    Ok(Draft {
        seen,
        session: id,
        last_prompt,
        created: created.into_iter().collect(),
        changed,
        closed,
        claimed,
        in_review,
        asked,
        other_writes,
        files,
        start_commit,
        commit,
    })
}

impl Writer<'_> {
    /// Writes a handoff nomd made (`source` 'draft' or 'model'). One from
    /// the draft is pending again and will be asked of a model again; a
    /// model's only rewrites it: taken over or not as the draft was, and
    /// the same version for whoever got the draft (#333). Written when a
    /// session ends, it cannot be refused like the agent's: it is cut to
    /// the room the brief and the other pending handoffs leave in
    /// `START_BUDGET` (#172). When that room cannot hold `FIT_MIN_CHARS` of
    /// each part (#286), a draft is written whole but closed at once, taken
    /// over by no session: in the history and on the web page, not at the
    /// start; and a model's text is not written (`false`): the pending
    /// draft keeps its place. Before #286 each one kept 200 + 200
    /// characters however full the budget was, and sessions ending in a
    /// row without a handoff piled them up past it.
    pub(crate) fn auto_handoff(
        &self,
        id: i64,
        summary: &str,
        next_step: &str,
        source: &str,
    ) -> Result<bool> {
        let mut session = self.conn.query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1"),
            [id],
            session_from_row,
        )?;
        let (old_summary, old_next) = (session.summary.take(), session.next_step.take());
        // Made by nomd, not the agent: masked, never refused (#169).
        let summary = crate::secrets::mask(summary).into_owned();
        let next_step = crate::secrets::mask(next_step).into_owned();
        // A draft is pending again; a model's text only takes the place of
        // the draft it rewrites, pending or not.
        let fitted = if source == "draft" || session.taken_over_at.is_none() {
            let room = START_BUDGET.saturating_sub(self.start_budget_used(Some(id))?);
            session.handoff_source = Some(source.to_owned());
            fit_handoff(&session, &summary, &next_step, room)
        } else {
            Some((summary.clone(), next_step.clone()))
        };
        if fitted.is_none() && source != "draft" {
            return Ok(false);
        }
        // No room: the draft is written whole, closed below.
        let no_room = fitted.is_none();
        let (summary, next_step) = fitted.unwrap_or((summary, next_step));
        let (summary, next_step) = (summary.as_str(), next_step.as_str());
        self.conn.execute(
            "UPDATE sessions SET summary = ?1, next_step = ?2, handoff_source = ?3,
                    taken_over_at = CASE WHEN ?3 = 'draft' THEN NULL ELSE taken_over_at END,
                    taken_over_by = CASE WHEN ?3 = 'draft' THEN NULL ELSE taken_over_by END,
                    summarized_at = CASE WHEN ?3 = 'draft' THEN NULL ELSE summarized_at END
              WHERE id = ?4",
            params![summary, next_step, source, id],
        )?;
        let sid = id.to_string();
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
        if no_room {
            self.conn.execute(
                &format!(
                    "UPDATE sessions SET taken_over_at = {NOW}, taken_over_by = NULL
                      WHERE id = ?1"
                ),
                [id],
            )?;
            // Not "closed": no one closed it, and discarding the branch
            // does not make it pending again (`branch::plan`).
            self.event(
                "session",
                &sid,
                "update",
                Some("taken_over"),
                None,
                Some(NO_ROOM),
            )?;
        }
        // A model's text covers what the draft it rewrites covered, up to
        // the same event, commit and files (#333): a session that got the
        // draft has this handoff as it is now (`store::handoff_seen`), and
        // what the session wrote, committed or changed after the draft
        // (resumed meanwhile) is still after its handoff.
        if source == "draft" {
            self.conn.execute(
                "UPDATE sessions SET handoff_event = (SELECT max(id) FROM events),
                        handoff_commit = commit_hash, handoff_files = files
                  WHERE id = ?1",
                [id],
            )?;
        }
        Ok(true)
    }

    /// When session `id` ends: if it left no handoff (or only an automatic
    /// one, and did something since: [`worked_since_handoff`]), and did
    /// something, its draft becomes one.
    pub(crate) fn handoff_from_draft(&self, id: i64) -> Result<bool> {
        let (summary, source): (Option<String>, Option<String>) = self.conn.query_row(
            "SELECT summary, handoff_source FROM sessions WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let due = match (&summary, &source) {
            (None, _) => true,
            (Some(_), None) => false,
            // An automatic handoff is made again if the session (resumed)
            // did something after it (#362).
            (Some(_), Some(_)) => worked_since_handoff(self.conn, id)?,
        };
        if !due {
            return Ok(false);
        }
        let d = load(self.conn, id)?;
        if !d.did_something() {
            return Ok(false);
        }
        self.auto_handoff(id, &d.summary(), &d.next_step(), "draft")?;
        Ok(true)
    }
}

/// Session `s`'s automatic handoff cut to `room` tokens, counted as
/// `start_budget_used` counts it (#172): the next step keeps up to a third
/// of what fits, or more if the summary needs less, and the summary the
/// rest. `None` when that would leave a part with fewer than
/// `FIT_MIN_CHARS` characters, or than the whole of a shorter one: a
/// handoff too short to say anything helps no one (#286).
fn fit_handoff(s: &Session, summary: &str, next: &str, room: usize) -> Option<(String, String)> {
    let shown = |summary: &str, next: &str| {
        let mut s = s.clone();
        s.summary = Some(summary.to_owned());
        s.next_step = Some(next.to_owned());
        crate::render::handoff(&s)
    };
    if DEFAULT_COUNTER.tokens(&shown(summary, next)) <= room {
        return Some((summary.to_owned(), next.to_owned()));
    }
    let len = |t: &str| t.chars().count();
    let (summary_len, next_len) = (len(summary), len(next));
    let (summary_min, next_min) = (summary_len.min(FIT_MIN_CHARS), next_len.min(FIT_MIN_CHARS));
    // What the header line, "done: ", "next: ", the line ends and the two
    // "…" leave of the room.
    let fixed = len(&shown("", "")) + 2;
    let mut chars = ((room as f64 * DEFAULT_COUNTER.0) as usize).saturating_sub(fixed);
    // The estimate is exact but for rounding: checked, one less at a time.
    loop {
        if chars < summary_min + next_min {
            return None;
        }
        let next_max = next_len
            .min((chars / 3).max(chars.saturating_sub(summary_len)))
            .clamp(next_min, chars - summary_min);
        let cut = (
            cut_chars(summary, chars - next_max),
            cut_chars(next, next_max),
        );
        if DEFAULT_COUNTER.tokens(&shown(&cut.0, &cut.1)) <= room {
            return Some(cut);
        }
        chars = chars.checked_sub(1)?;
    }
}

/// What an automatic handoff must keep of each part (or all of a shorter
/// one) to be pending for the start: with less room, a draft is recorded
/// closed and a model's text is not written (#286).
const FIT_MIN_CHARS: usize = 200;

/// The `taken_over` value of an automatic handoff recorded closed, with
/// no room at the start (#286).
const NO_ROOM: &str = "no room at the start";

fn cut_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut s: String = text.chars().take(max).collect();
    s.push('…');
    s
}

/// Whether session `id` wrote something, or committed, after its last
/// handoff, its subagents' writes included. The commit is the HEAD the
/// hooks last saw (`commit_hash`), against the one at the handoff, or at
/// the start without one.
fn wrote_or_committed_since_handoff(conn: &Connection, id: i64) -> Result<bool> {
    changed_since_handoff(conn, id, "")
}

/// What the Stop hook asks a handoff for ([`Store::needs_handoff`]): as
/// [`wrote_or_committed_since_handoff`], but the writes of a subagent
/// still running wait for its end (#703). The agent that started it gets
/// a turn then, with its report, and that turn's Stop asks once for all of
/// them; asked before, it asked again at each turn that ended meanwhile.
///
/// A subagent runs from its SubagentStart, which a resumed one has again,
/// to its SubagentStop, as the session's log (`calls`) has them. One that
/// left no SubagentStop because the harness's process died does not run
/// after the session is resumed in another.
pub(crate) fn handoff_due(conn: &Connection, id: i64) -> Result<bool> {
    changed_since_handoff(
        conn,
        id,
        "AND (e.agent IS NULL OR e.agent NOT IN (
             SELECT c.agent FROM calls c
              WHERE c.session_id = ?1 AND c.agent IS NOT NULL AND c.via = 'hook'
              GROUP BY c.agent
             HAVING max(CASE WHEN c.name = 'SubagentStart' THEN c.id END)
                    > max(coalesce(max(CASE WHEN c.name = 'SubagentStop' THEN c.id END), 0),
                          coalesce((SELECT max(p.id) FROM calls p
                                     WHERE p.session_id = ?1 AND p.via = 'hook'
                                       AND p.name IN ('SessionStart startup',
                                                      'SessionStart resume')), 0))))",
    )
}

/// Whether session `id` has, after its last handoff, a commit or an event
/// `e` that `only` (SQL, `?1` the session) lets count.
fn changed_since_handoff(conn: &Connection, id: i64, only: &str) -> Result<bool> {
    Ok(conn.query_row(
        &format!(
            "SELECT EXISTS (
             SELECT 1 FROM events e
              WHERE e.session_id = ?1
                AND e.id > coalesce((SELECT handoff_event FROM sessions WHERE id = ?1), 0)
                AND e.target_type <> 'session' {only})
             OR EXISTS (
             SELECT 1 FROM sessions
              WHERE id = ?1 AND commit_hash IS NOT NULL
                AND coalesce(handoff_commit, start_commit) IS NOT NULL
                AND commit_hash <> coalesce(handoff_commit, start_commit))"
        ),
        [id],
        |r| r.get(0),
    )?)
}

/// Whether session `id` did something after its last handoff, as
/// [`Draft::did_something`] counts work (#362): it wrote or committed
/// ([`wrote_or_committed_since_handoff`]), or its own changed files are
/// not those the handoff named (`handoff_files`). Names only: more
/// changes to a file the handoff named are not seen. Files alone do not
/// make the Stop hook ask for a handoff: only the end counts them, whose
/// draft takes the place of an automatic handoff.
fn worked_since_handoff(conn: &Connection, id: i64) -> Result<bool> {
    if wrote_or_committed_since_handoff(conn, id)? {
        return Ok(true);
    }
    type Row = (Option<String>, Option<String>, Option<String>);
    let (start, now, named): Row = conn.query_row(
        "SELECT start_files, files, handoff_files FROM sessions WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let own = |files: Option<&str>| -> BTreeSet<String> {
        own_files(start.as_deref(), files).into_iter().collect()
    };
    Ok(own(now.as_deref()) != own(named.as_deref()))
}

/// What the summarizer needs: the transcript, and the draft handoff it
/// replaces.
#[derive(Debug, Clone)]
pub struct SummaryJob {
    pub session: i64,
    pub transcript: String,
    pub draft: String,
}

/// `at` in milliseconds since the epoch (`sessions.turn_opened_at`,
/// `sessions.missed_start_at`).
pub(crate) fn epoch_ms(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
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
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        // The user's message, which nomd cannot refuse: its secrets masked.
        let prompt = a
            .prompt
            .map(|p| cut(&crate::secrets::mask(p), PROMPT_CHARS))
            .filter(|p| !p.is_empty());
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
        let head = a.head.map(str::trim).filter(|h| !h.is_empty());
        let transcript = a.transcript.map(str::trim).filter(|t| !t.is_empty());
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
            params![prompt, start, head, transcript, id, worktree, a.branch, own],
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
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        let prompt = prompt
            .map(|p| cut(&crate::secrets::mask(p), PROMPT_CHARS))
            .filter(|p| !p.is_empty());
        let transcript = transcript.map(str::trim).filter(|t| !t.is_empty());
        self.connection().execute(
            &format!(
                "UPDATE sessions SET activity_at = {NOW},
                        last_prompt = coalesce(?1, last_prompt),
                        transcript = coalesce(?2, transcript)
                  WHERE id = ?3"
            ),
            params![prompt, transcript, id],
        )?;
        Ok(())
    }

    /// HEAD is `head`, made by `git commit --amend` from each of `amended`
    /// in turn (newest first, `git::amended_from`): if the handoff named one
    /// of them, it names `head` now (#190). The commit was rewritten, not
    /// added: the Stop hook does not ask for the handoff again for it.
    pub fn note_amend(&mut self, head: &str, amended: &[String]) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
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
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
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
        if let Some(head) = a.head.map(str::trim).filter(|h| !h.is_empty()) {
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
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        self.connection().execute(
            "UPDATE sessions
                SET turn_open = ?1,
                    turn_opened_at = CASE WHEN ?1 THEN ?3 ELSE turn_opened_at END
              WHERE id = ?2",
            params![open, id, epoch_ms(SystemTime::now())],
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
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        self.connection().execute(
            "UPDATE sessions SET turn_open = 0
              WHERE id = ?1 AND turn_open = 1
                AND (turn_opened_at IS NULL OR turn_opened_at < ?2)",
            params![id, epoch_ms(began)],
        )?;
        Ok(())
    }

    /// The draft of session `id`.
    pub fn draft(&self, id: i64) -> Result<Draft> {
        load(self.connection(), id)
    }

    /// Sessions still open with no handoff yet, other than the actor's,
    /// oldest first: running in parallel, or dead before SessionEnd (until
    /// `verify` closes them). One that recorded a handoff shows as that.
    pub fn open_sessions(&self) -> Result<Vec<Session>> {
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions
              WHERE ended_at IS NULL AND summary IS NULL AND id IS NOT ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map([self.actor().session_id], session_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The sessions whose handoff nomd recorded closed, with no room for it
    /// at the start (#286), and which no one took over since: the start
    /// never showed it. A handoff closed by hand is not one (#489).
    pub fn handoffs_without_room(&self) -> Result<BTreeSet<i64>> {
        let mut stmt = self.connection().prepare(
            "SELECT s.id FROM sessions s
              WHERE s.taken_over_at IS NOT NULL AND s.taken_over_by IS NULL
                AND (SELECT e.new_value FROM events e
                      WHERE e.target_type = 'session' AND e.target_id = CAST(s.id AS TEXT)
                        AND e.field = 'taken_over'
                      ORDER BY e.id DESC LIMIT 1) = ?1",
        )?;
        let rows = stmt.query_map([NO_ROOM], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Those of [`Store::handoffs_without_room`] whose session opened after
    /// that of the oldest handoff still pending, oldest first: the pending
    /// ones took the room. With these closed or taken over it is of the past,
    /// and there is none (#489).
    pub fn handoffs_crowded_out(&self) -> Result<Vec<i64>> {
        let Some(oldest) = self.pending_handoffs()?.last().map(|s| s.id) else {
            return Ok(Vec::new());
        };
        Ok(self
            .handoffs_without_room()?
            .range(oldest..)
            .copied()
            .collect())
    }

    /// Ended sessions whose handoff came from the draft and was never
    /// given to a model.
    pub fn sessions_to_summarize(&self) -> Result<Vec<i64>> {
        Ok(self
            .connection()
            .prepare(
                "SELECT id FROM sessions
                  WHERE handoff_source = 'draft' AND summarized_at IS NULL
                    AND transcript IS NOT NULL AND ended_at IS NOT NULL
                  ORDER BY id",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Takes session `id`'s summary job: `None` if another process took it,
    /// or it has none. Once per session (until a new draft handoff).
    pub fn take_summary_job(&mut self, id: i64) -> Result<Option<SummaryJob>> {
        self.check_atomic()?;
        let n = self.connection().execute(
            &format!(
                "UPDATE sessions SET summarized_at = {NOW}
                  WHERE id = ?1 AND handoff_source = 'draft' AND summarized_at IS NULL
                    AND transcript IS NOT NULL"
            ),
            [id],
        )?;
        if n == 0 {
            return Ok(None);
        }
        Ok(self
            .connection()
            .query_row(
                "SELECT transcript, summary, next_step FROM sessions WHERE id = ?1",
                [id],
                |r| {
                    Ok(SummaryJob {
                        session: id,
                        transcript: r.get(0)?,
                        draft: format!(
                            "{}\nnext: {}",
                            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                            r.get::<_, Option<String>>(2)?.unwrap_or_default()
                        ),
                    })
                },
            )
            .optional()?)
    }

    /// Replaces a draft handoff with a model's summary. `false` if it is no
    /// longer a draft (the agent recorded one meanwhile), or if the draft
    /// is pending and the summary does not fit in its room at the start
    /// even cut (#286): the draft stays.
    pub fn set_model_handoff(&mut self, id: i64, summary: &str, next_step: &str) -> Result<bool> {
        let (summary, next_step) = (summary.trim(), next_step.trim());
        if summary.is_empty() || next_step.is_empty() {
            return Ok(false);
        }
        self.write(|w| {
            let draft: bool = w.conn.query_row(
                "SELECT handoff_source IS 'draft' FROM sessions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )?;
            Ok(draft && w.auto_handoff(id, summary, next_step, "model")?)
        })
    }
}

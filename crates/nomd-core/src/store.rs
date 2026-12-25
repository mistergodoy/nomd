//! The single write path. Each public write is one `BEGIN IMMEDIATE`
//! transaction that validates, writes and records events;
//! [`Store::atomically`] runs several, and the reads that decide them, in
//! one (each write a savepoint of it).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, TransactionBehavior, params};

use crate::model::{
    Choice, Event, Item, ItemDetail, ItemFilter, ItemPatch, Kind, LinkInfo, LinkKind, NewItem,
    OwnerAnswer, PriorityBy, RefKind, ReturnedPriority, Rule, RulePatch, RuleTrigger, SearchHit,
    Session, Status, Waiting,
};
use crate::search::{any_of, fts_query, search_body, search_text, terms};
use crate::{Error, Result, db, secrets};

/// SQL expression for "now" in the stored format.
pub(crate) const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";

/// The columns [`item_from_row`] reads. The one before the last lists
/// the active branches that wrote to the item (`Item::pending_on`, #148):
/// never the base branch, and none while the base is unknown (`nullif`
/// makes the comparison NULL for both). It goes from the item's own events
/// to their branches, never from every active branch to its events (#816:
/// with 85 active, `nomd ls` ran for over a minute): `CROSS JOIN` keeps
/// SQLite to that order, and the tags and references (`id:...`) come by
/// range (`;` follows `:`), since a `LIKE` on an expression uses no index.
/// The last one is `Item::unapproved`
/// (#619): the status of the write that gave the item the resolution it
/// has. A branch discard may put back the resolution and keep the status,
/// changed elsewhere, or the reverse, so the status events alone do not
/// tell. A write records its resolution (`r`) right after its status (`s`),
/// before the next status event (`until`), and only when it changed: one
/// that kept the text stands by its status event. It counts while not
/// reverted and with the text the item has now, that of the last event
/// (`c`). What a discard itself writes (`branch::DISCARD`) puts text back
/// and submits or finishes nothing.
pub(crate) const ITEM_COLUMNS: &str = "i.id, i.kind, i.title, i.body, i.status, i.blocked_reason, \
    i.priority, i.parent_id, i.archived, i.permanent, i.origin_branch, i.claimed_by, \
    i.claimed_at, i.created_at, i.updated_at, i.closed_at, i.due, i.every, i.resolution, \
    i.review_note, i.choices, i.owner_wait, \
    (SELECT group_concat(p.name, ',') FROM \
      (SELECT b.name FROM \
        (SELECT DISTINCT e.branch AS name FROM events e \
          WHERE e.reverted_at IS NULL \
            AND ((e.target_type = 'item' AND e.target_id = CAST(i.id AS TEXT)) \
              OR (e.target_type IN ('tag', 'ref') \
                AND e.target_id > i.id || ':' AND e.target_id < i.id || ';')) \
            AND e.id > coalesce((SELECT max(x.id) FROM events x \
                                  WHERE x.target_type = 'branch' AND x.target_id = e.branch \
                                    AND x.field = 'state' AND x.new_value <> 'active'), 0)) w \
        CROSS JOIN branches b ON b.name = w.name \
        WHERE b.state = 'active' \
          AND b.name = (SELECT nullif(b.name, value) FROM meta WHERE key = 'base_branch') \
        ORDER BY b.name) p), \
    (i.resolution IS NOT NULL AND i.status NOT IN ('done', 'review') \
      AND coalesce((SELECT s.new_value = 'review' \
        FROM (SELECT e.id, e.new_value, e.reverted_at, \
                coalesce((SELECT min(n.id) FROM events n \
                  WHERE n.target_type = 'item' AND n.target_id = e.target_id \
                    AND n.field = 'status' AND n.id > e.id), 9223372036854775807) AS until \
              FROM events e \
              WHERE e.target_type = 'item' AND e.target_id = CAST(i.id AS TEXT) \
                AND e.field = 'status' AND e.new_value IN ('done', 'review') \
                AND coalesce(e.branch, '') NOT GLOB 'discard:*') s \
        LEFT JOIN events r ON r.id = (SELECT max(x.id) FROM events x \
          WHERE x.target_type = 'item' AND x.target_id = CAST(i.id AS TEXT) \
            AND x.field = 'resolution' AND x.id < s.until \
            AND (x.id < s.id OR coalesce(x.branch, '') NOT GLOB 'discard:*')) \
        WHERE CASE WHEN r.id > s.id THEN r.reverted_at ELSE s.reverted_at END IS NULL \
          AND r.new_value IS (SELECT c.new_value FROM events c \
            WHERE c.target_type = 'item' AND c.target_id = CAST(i.id AS TEXT) \
              AND c.field = 'resolution' ORDER BY c.id DESC LIMIT 1) \
        ORDER BY s.id DESC LIMIT 1), 0))";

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

/// How many columns [`ITEM_COLUMNS`] has: the index of the first one a
/// query adds after them.
pub(crate) const ITEM_COLUMN_COUNT: usize = 24;

/// Most urgent first (#178): by priority; inside one, bugs, then debts,
/// then tasks, then the rest (`Kind::rank`); then the oldest.
const ORDER: &str = "ORDER BY i.priority, \
     CASE i.kind WHEN 'bug' THEN 0 WHEN 'debt' THEN 1 WHEN 'task' THEN 2 ELSE 3 END, \
     i.created_at, i.id";

/// The brief is read at the start of every session (~700 tokens at most).
pub const BRIEF_MAX_CHARS: usize = 2000;

/// The objective is read at the start of every session too, below the
/// brief (#668): where the project wants to go, in a few lines (~350
/// tokens at most).
pub const OBJECTIVE_MAX_CHARS: usize = 1000;

/// What opens `objective` below the brief, at the start of a session and
/// in `todo` ([`Store::project_text`]): its version ([`objective_version`]),
/// which the reading of a decision against it names, and what it is for,
/// so an agent with no judge to check a decision knows what to do.
pub fn objective_heading(objective: &str) -> String {
    format!(
        "Objective, version {} (where the project is going; a new decision that diverges from it \
         goes to the owner as a question):",
        objective_version(objective)
    )
}

/// The version of the objective `text` (#668): the first 8 hex digits of
/// its SHA-256. An agent's own reading of a decision against the
/// objective names the version it read, and is refused when the objective
/// is no longer that one: the reading is of another objective (review of
/// fab0c21). Equal texts have one version: an objective changed and then
/// changed back still takes a reading of it.
pub fn objective_version(text: &str) -> String {
    let mut hex = crate::mdarchive::sha256_hex(text.trim().as_bytes());
    hex.truncate(8);
    hex
}

/// The version of an item's `title` and `body` (#668), as
/// [`objective_version`] is the objective's: the first 8 hex digits of
/// their SHA-256, each trimmed, with no body and an empty one alike. An
/// agent's own reading of an item an update makes a decision names the
/// version of the text it read, and is refused when another write changed
/// it since (review of abed461: with no judge, the reading of a note
/// rewritten before the update made a decision of a text the agent never
/// read).
pub fn item_version(title: &str, body: Option<&str>) -> String {
    let text = format!("{}\n\n{}", title.trim(), body.unwrap_or("").trim());
    let mut hex = crate::mdarchive::sha256_hex(text.as_bytes());
    hex.truncate(8);
    hex
}

/// A question put to the owner about an item being created, in the same
/// write ([`Store::create_item_asking_owner`], #668).
#[derive(Debug, Clone)]
pub struct OwnerQuestion {
    /// The title of the task that carries it, one line.
    pub title: String,
    /// Its body: what was found, and what to do after each answer.
    pub body: String,
    /// The question, one line: the task's reason.
    pub question: String,
    /// The alternatives, two to [`Choice::MAX`].
    pub choices: Vec<Choice>,
}

/// What makes the [`OwnerQuestion`] about an item once it exists, given its
/// id ([`Store::create_checked_decision`]).
pub type AskOwner<'a> = Box<dyn FnOnce(i64) -> OwnerQuestion + 'a>;

/// The to-do list as `todo` shows it ([`Store::todo_view`]).
#[derive(Debug, Clone, Default)]
pub struct TodoView {
    pub items: Vec<Item>,
    /// The worktree's focus, when it filtered the list.
    pub focus: Vec<String>,
    /// To-do items the focus left out.
    pub outside: usize,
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

impl Actor {
    /// The claim holder this actor works as: its conversation's in a
    /// session ([`conversation_holder`]), `cli` without one.
    pub fn holder(&self) -> String {
        match self.session_id {
            Some(id) => conversation_holder(id, self.agent.as_deref()),
            None => "cli".to_owned(),
        }
    }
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
    /// Items are shown whole ([`Store::set_whole_items`]).
    pub(crate) whole_items: bool,
}

/// The transaction [`Store::atomically`] holds (the outermost one, when
/// one runs inside another).
struct Atomic {
    /// The base branch the database had when it began: what it has again
    /// once SQLite undoes all of it by itself (an interrupt, a full disk, a
    /// trigger's `RAISE(ROLLBACK)`), even under one inside another, whose
    /// savepoint may have begun after the outer one set another base.
    began_with: Option<String>,
    /// What the commit hook it sets answers (review of 64b70c2): true, it
    /// refuses the commit, which SQLite then undoes. False only for its
    /// own `COMMIT`, and once it ends: every other commit while it runs is
    /// a write that SQLite would commit apart from the transaction, which
    /// it undid by itself (a write made by `self.conn` directly, in
    /// autocommit, that did not ask [`Store::check_atomic`] first). Set
    /// before the `BEGIN` (review of 94dcce8).
    refusing: Arc<AtomicBool>,
    /// A rollback of it, or of a savepoint of it, failed even when tried
    /// again (review of cdc5fd9: SQLite could not even prepare the
    /// `ROLLBACK`, out of memory): its transaction is still open, with
    /// writes that must not stay. What is left of it is refused, as once
    /// SQLite undid it, and its end undoes it all.
    doomed: bool,
    /// The outermost ended with its transaction still open, its
    /// `ROLLBACK` failed ([`Atomic::doomed`]): no `atomically` runs, but
    /// the transaction holds the write lock until the next write of the
    /// store, or the next `atomically`, undoes it before it begins (each
    /// is refused while it cannot), or until the store is dropped (closing
    /// the connection undoes it).
    stranded: bool,
    /// Savepoints begun in it so far, one per `atomically` inside it: each
    /// is named by its number (review of 94dcce8). With one name for all, a
    /// savepoint left open inside another, its rollback failed, was the one
    /// the other's `ROLLBACK TO` undid, and the other's stayed in the
    /// transaction with what it wrote.
    savepoints: u64,
}

/// Times [`Store::try_undo`] runs a `ROLLBACK` that fails with the
/// transaction still open, in all.
const UNDO_TRIES: usize = 3;

/// Says whether the caller gave up on what the store is doing for it: the
/// MCP server's, when the client cancelled the call (#314).
pub type Interrupt = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// [`Error::Cancelled`] once `interrupt` says the caller gave up.
pub(crate) fn check_interrupt(interrupt: Option<&Interrupt>) -> Result<()> {
    match interrupt {
        Some(gave_up) if gave_up() => Err(Error::Cancelled),
        _ => Ok(()),
    }
}

/// The base branch as `conn` reads it now ([`Store::base_branch`] keeps
/// it).
fn base_branch_of(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT value FROM meta WHERE key = 'base_branch'",
        [],
        |r| r.get(0),
    )
    .optional()
}

/// Write access inside one transaction.
pub(crate) struct Writer<'a> {
    pub(crate) conn: &'a Connection,
    pub(crate) actor: &'a Actor,
}

/// Terms of a new item [`Store::similar_items`] and [`Store::related_items`]
/// look for, at most.
const SIMILAR_TERMS: usize = 48;
/// Hits [`Store::similar_items`] reads before keeping those that share
/// enough terms.
const SIMILAR_CANDIDATES: usize = 30;
/// Terms an item shares with the new one to be a candidate.
const SIMILAR_MIN_TERMS: usize = 3;

/// What closing a piece of work leaves to remember (#236), for
/// [`Store::finish_item`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// The notes recorded from the work: findings, measurements, how
    /// something was seen to behave, the cause of a defect.
    Notes(Vec<i64>),
    /// Why nothing in it is worth keeping once it is closed.
    Nothing(String),
}

const KEPT_NEEDED: &str = "done on a task, bug or debt also says what it leaves to remember: \
before closing, look at what this work found that is worth keeping once it is closed (a \
measurement, how something was seen to behave, the cause of a defect, a reference, a \
limit met). Record each as a note (create_item with kind note; a note already on the \
subject is complemented instead, with update_item, or nomd update --append in the CLI) and \
pass their ids in notes (--note in the CLI); or, if there is nothing, say why in no_notes \
(--no-notes)";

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
            whole_items: false,
        })
    }

    /// Runs `f` with all it reads and writes in one transaction (#667):
    /// it takes the write lock first (`BEGIN IMMEDIATE`), each write of
    /// `f` is a savepoint of it, and it commits only if `f` succeeds;
    /// otherwise nothing `f` wrote stays. For a caller that checks what an
    /// item is before changing it (a form made from a page, which is
    /// refused when the item changed since): no other connection writes
    /// between the check and the write. Inside another, it is a savepoint
    /// of that one: `f` failing undoes what `f` wrote, not what the outer
    /// one wrote before, and the outer one decides whether it all stays.
    /// `f` must not wait on anything outside the database (a judge on the
    /// network): every other writer waits for it.
    ///
    /// Undone, it leaves the store as the transaction found it (review of
    /// 63415ea): the base branch the store keeps
    /// ([`Store::base_branch`]) goes back to the one the database has
    /// again, not the one `f` set and the rollback took away; and a panic
    /// in `f` rolls it back too, before it goes on to the caller, so a
    /// caller that catches it does not keep the write lock, nor a store
    /// whose every later write is a savepoint of a transaction that never
    /// ends.
    ///
    /// SQLite may undo the whole transaction by itself (an interrupt, a
    /// full disk, a trigger's `RAISE(ROLLBACK)`), also under one inside
    /// another (review of 52bda82). Then the base the store keeps, and
    /// says it has to the rest of `f` ([`Store::base_branch`]), is the one
    /// the outermost began with (review of 64b70c2), and every later write
    /// of the outer `f`, and the outer one's end, are refused
    /// ([`rusqlite::ffi::SQLITE_ABORT_ROLLBACK`]): otherwise a write after
    /// it, with no transaction around, would be one of its own, committed
    /// apart from the rest, which was undone. The writes of the Store
    /// refuse before they begin; any other, one that `self.conn` makes
    /// directly in autocommit (the record of a tool call) or in a
    /// transaction of its own, is refused when it would commit: while it
    /// runs, the outermost sets a commit hook on the connection that lets
    /// through only its own `COMMIT` (the connection's only commit hook).
    ///
    /// A rollback that fails (review of cdc5fd9: SQLite could not even
    /// prepare the `ROLLBACK`, out of memory) is tried again after freeing
    /// what memory the connection can (its prepared statements, its page
    /// cache). One inside another that still cannot undo its savepoint
    /// undoes the whole transaction, which can no longer commit without
    /// what it wrote: the outer one goes on as when SQLite undoes it all.
    /// If even that, or the outermost's `ROLLBACK`, keeps failing, the
    /// transaction is refused all that is left of it and, once the
    /// outermost ends, stranded, still open: the base the store says it has is
    /// the one the connection reads in it, and the next write of the store
    /// undoes it before it begins, or is refused. A write that goes around
    /// the Store's (the record of a tool call, what the hooks note of a
    /// session, what is recorded as given to the conversation: a context,
    /// a text, review of edfadf8) asks first too (`Store::check_atomic`,
    /// review of 94dcce8), before it reads what decides it (review of 55f359a):
    /// refused while the transaction is doomed and, stranded, it undoes it
    /// before it reads and writes, or is refused; it never writes, and
    /// says it wrote, in what is undone after it, nor writes what it read
    /// there. A long-running process undoes a stranded one before each
    /// operation reads anything ([`Store::settle`]). The commit hook is set
    /// before the `BEGIN`: a transaction stranded before `f`, at its first
    /// read, is under it too. Each savepoint has a name of its own: one
    /// left open inside another, its rollback failed, is undone with the
    /// other, not in its place. And nothing `f` returns is dropped before
    /// the transaction and the store are put back: a value whose `Drop`
    /// panics would skip that.
    pub fn atomically<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.check_interrupt()?;
        // Inside one SQLite undid, a savepoint would begin a transaction;
        // one stranded is undone first.
        self.check_atomic()?;
        // From here on whatever undoes it finds it.
        let savepoint = self.begin_transaction()?;
        let (sp, nested) = (savepoint.as_deref(), savepoint.is_some());
        let base = match self.begin_atomically(nested) {
            Ok(base) => base,
            Err(e) => {
                let kept = self.base_branch.clone();
                self.undo_atomically(sp, kept);
                if !nested {
                    self.leave_atomically();
                }
                return Err(e);
            }
        };
        let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))) {
            Ok(out) => out,
            Err(panic) => {
                self.undo_atomically(sp, base);
                if !nested {
                    self.leave_atomically();
                }
                std::panic::resume_unwind(panic)
            }
        };
        let ended = match &out {
            Ok(_) => self.end_atomically(sp),
            Err(_) => Ok(()),
        };
        if out.is_err() || ended.is_err() {
            // A commit that failed may leave the transaction open.
            self.undo_atomically(sp, base);
        }
        if !nested {
            self.leave_atomically();
        }
        // What `f` returned, refused at the end, is dropped only now.
        ended.and(out)
    }

    /// Begins what [`Store::atomically`] holds. Inside another, a
    /// savepoint of its transaction, with a name no other savepoint of it
    /// has ([`Atomic::savepoints`]), which it returns. Outermost, the
    /// transaction (`None`), its commit hook set before the `BEGIN`
    /// (review of 94dcce8): from then on no commit goes by that the hook
    /// does not let through, also when the transaction is stranded before
    /// it read anything (the base, at its first read, and the `ROLLBACK`
    /// both failing). A hook not set leaves no transaction begun; a
    /// `BEGIN` that fails takes the hook off.
    fn begin_transaction(&mut self) -> Result<Option<String>> {
        if let Some(outermost) = &mut self.atomic {
            outermost.savepoints += 1;
            let name = format!("atomically{}", outermost.savepoints);
            self.conn.execute_batch(&format!("SAVEPOINT {name}"))?;
            return Ok(Some(name));
        }
        let refusing = Arc::new(AtomicBool::new(true));
        let refuses = Arc::clone(&refusing);
        self.conn
            .commit_hook(Some(move || refuses.load(Ordering::SeqCst)))?;
        if let Err(e) = self.conn.execute_batch("BEGIN IMMEDIATE") {
            refusing.store(false, Ordering::SeqCst);
            let _ = self.conn.commit_hook(None::<fn() -> bool>);
            return Err(e.into());
        }
        self.atomic = Some(Atomic {
            began_with: self.base_branch.clone(),
            refusing,
            doomed: false,
            stranded: false,
            savepoints: 0,
        });
        Ok(None)
    }

    /// What [`Store::atomically`] does once its transaction (or its
    /// savepoint, when `nested`) began: reads the base as the database has
    /// it now, which undoing it puts back.
    fn begin_atomically(&mut self, nested: bool) -> Result<Option<String>> {
        let base = base_branch_of(&self.conn)?;
        self.base_branch = base.clone();
        if !nested && let Some(outermost) = &mut self.atomic {
            outermost.began_with = base.clone();
        }
        Ok(base)
    }

    /// Commits what [`Store::atomically`] began (releases its savepoint,
    /// `savepoint`, inside another), unless SQLite undid it already. The
    /// outermost's `COMMIT` is the one commit its commit hook lets
    /// through.
    fn end_atomically(&mut self, savepoint: Option<&str>) -> Result<()> {
        self.check_atomic()?;
        if let Some(name) = savepoint {
            self.conn.execute_batch(&format!("RELEASE {name}"))?;
            return Ok(());
        }
        let refusing = self.atomic.as_ref().map(|a| Arc::clone(&a.refusing));
        let let_through = |refuse: bool| {
            if let Some(r) = &refusing {
                r.store(refuse, Ordering::SeqCst);
            }
        };
        let_through(false);
        let committed = self.conn.execute_batch("COMMIT");
        let_through(true);
        committed?;
        Ok(())
    }

    /// The outermost [`Store::atomically`] ended, its transaction committed
    /// or undone: its commit hook goes. If taking it off fails, the hook
    /// stays but lets every commit through. With its transaction still
    /// open (its `ROLLBACK` failed: review of cdc5fd9), it stays instead,
    /// stranded, its hook refusing every commit.
    fn leave_atomically(&mut self) {
        let Some(outermost) = &mut self.atomic else {
            return;
        };
        if !self.conn.is_autocommit() {
            outermost.doomed = true;
            outermost.stranded = true;
            return;
        }
        outermost.refusing.store(false, Ordering::SeqCst);
        self.atomic = None;
        let _ = self.conn.commit_hook(None::<fn() -> bool>);
    }

    /// Undoes what [`Store::atomically`] began (its transaction, or its
    /// savepoint, `savepoint`, inside another) and puts back the base
    /// branch the database has once it is undone: `base`, the one it found
    /// when it began; or, when the whole transaction is undone (by SQLite
    /// itself, or by one inside another that could not undo only its
    /// savepoint), the one the outermost began with, since under one
    /// inside another `base` may be one the outer set and the rollback took
    /// away (review of 52bda82). Not undone (review of cdc5fd9), the
    /// transaction is doomed and the base is the one the connection reads
    /// in it. Its savepoint undone takes with it any begun after it that
    /// was left open, its rollback failed (review of 94dcce8).
    fn undo_atomically(&mut self, savepoint: Option<&str>, base: Option<String>) {
        let undone = self.conn.is_autocommit()
            || self
                .try_undo(&match savepoint {
                    Some(name) => format!("ROLLBACK TO {name}; RELEASE {name}"),
                    None => "ROLLBACK".to_owned(),
                })
                .is_ok()
            || (savepoint.is_some() && self.try_undo("ROLLBACK").is_ok());
        if self.conn.is_autocommit() {
            // Some errors end the whole transaction themselves.
            self.base_branch = match &self.atomic {
                Some(outermost) => outermost.began_with.clone(),
                None => base,
            };
        } else if undone {
            self.base_branch = base;
        } else {
            if let Some(outermost) = &mut self.atomic {
                outermost.doomed = true;
            }
            // Each write keeps it as the connection reads it; read again
            // when it can be.
            if let Ok(read) = base_branch_of(&self.conn) {
                self.base_branch = read;
            }
        }
    }

    /// Runs `sql`, which undoes the transaction or a savepoint of it; while
    /// it fails with the transaction still open (SQLite could not even
    /// prepare it, out of memory: review of cdc5fd9), again, [`UNDO_TRIES`]
    /// times in all, each after freeing what memory the connection can
    /// (its prepared statements, its page cache). Ok once it ran, or once
    /// SQLite undid the whole transaction by itself; the last error, if it
    /// never did.
    fn try_undo(&self, sql: &str) -> rusqlite::Result<()> {
        let mut tries = 1;
        loop {
            match self.conn.execute_batch(sql) {
                Ok(()) => return Ok(()),
                Err(_) if self.conn.is_autocommit() => return Ok(()),
                Err(e) if tries == UNDO_TRIES => return Err(e),
                Err(_) => {
                    tries += 1;
                    self.conn.flush_prepared_statement_cache();
                    let _ = self.conn.release_memory();
                }
            }
        }
    }

    /// Refuses to go on inside [`Store::atomically`] once SQLite undid its
    /// whole transaction by itself (review of 52bda82): with no transaction
    /// around, a write would be one of its own, committed apart from the
    /// rest, which was undone; and so would one inside it, and the end of
    /// the outermost would say it all stayed. A write that does not ask
    /// here is refused by the commit hook when it would commit. So with
    /// one doomed (review of cdc5fd9), whose transaction is still open with
    /// what must not stay. One stranded, with no `atomically` running, is
    /// undone first ([`Store::undo_stranded`]).
    ///
    /// Every write that goes around the Store's write path, made with the
    /// connection directly (the record of a tool call, what the hooks note
    /// of a session, the reads counted, the parts of an archived file
    /// read, the contexts and texts recorded as given, a compaction taken,
    /// the search index rebuilt),
    /// asks here before it writes (review of 94dcce8): otherwise it
    /// would write in the transaction doomed or stranded, say it wrote, and
    /// be undone with it. And before it reads what decides the write
    /// (review of 55f359a): a read in a transaction stranded sees what the
    /// transaction wrote, which this check then undoes; the write decided
    /// by it went on as if that had stayed (a part of an archived file
    /// counted as read, a file closed without `force`, a session's
    /// baseline left unset).
    pub(crate) fn check_atomic(&mut self) -> Result<()> {
        match &self.atomic {
            None => Ok(()),
            Some(outermost) if outermost.stranded => self.undo_stranded(),
            Some(outermost) if outermost.doomed || self.conn.is_autocommit() => {
                Err(Error::undone_atomically())
            }
            Some(_) => Ok(()),
        }
    }

    /// Undoes the transaction a [`Store::atomically`] left open, its
    /// `ROLLBACK` failed, before the caller reads anything (review of
    /// 55f359a): what a read sees in it is undone by the next write of the
    /// store, and what was read from it (shown, or recorded as read, as
    /// `show` does with its text) would no longer be there. Still not
    /// undone, refused with the error of the `ROLLBACK`. For long-running
    /// processes (the MCP server), before every operation, as
    /// [`Store::check_version`]: one whose write stranded its transaction
    /// leaves it to the next. Out of [`Store::atomically`] and with nothing
    /// stranded, it does nothing.
    pub fn settle(&mut self) -> Result<()> {
        self.check_atomic()
    }

    /// Undoes the transaction a [`Store::atomically`] left open, its
    /// `ROLLBACK` failed ([`Atomic::stranded`]), before the store does
    /// anything more (review of cdc5fd9): undone, or found undone by SQLite
    /// itself, the store goes on as before it, with the base it began with;
    /// still not, refused with the error of the `ROLLBACK`.
    fn undo_stranded(&mut self) -> Result<()> {
        if !self.conn.is_autocommit() {
            self.try_undo("ROLLBACK")?;
        }
        if let Some(outermost) = &self.atomic {
            self.base_branch = outermost.began_with.clone();
        }
        self.leave_atomically();
        Ok(())
    }

    /// Whether a [`Store::atomically`] is under way: what the store writes
    /// around its own writes (a context recorded as given) goes in its
    /// transaction, not in one of its own, which would not begin.
    pub(crate) fn in_atomically(&self) -> bool {
        self.atomic.is_some()
    }

    /// Whether SQLite undid by itself the whole transaction of the
    /// [`Store::atomically`] under way.
    fn undone_atomically(&self) -> bool {
        self.atomic.is_some() && self.conn.is_autocommit()
    }

    /// What says the caller gave up on the operation under way (#314):
    /// the MCP server's, when the client cancels the call while a judge
    /// is being waited for. Once it does, no write transaction starts and
    /// nothing more is recorded as given to the conversation (the
    /// injections): [`Error::Cancelled`]. What was written before stands.
    /// `None` takes it off.
    pub fn set_interrupt(&mut self, interrupt: Option<Interrupt>) {
        self.interrupt = interrupt;
    }

    /// [`Error::Cancelled`] once the interrupt ([`Store::set_interrupt`])
    /// says the caller gave up.
    pub fn check_interrupt(&self) -> Result<()> {
        check_interrupt(self.interrupt.as_ref())
    }

    /// The interrupt set with [`Store::set_interrupt`].
    pub(crate) fn interrupt(&self) -> Option<&Interrupt> {
        self.interrupt.as_ref()
    }

    /// Refuses to go on if a newer binary migrated the database since this
    /// store opened it (see [`db::check_version`]): for long-running
    /// processes, before every operation.
    pub fn check_version(&self) -> Result<()> {
        db::check_version(&self.conn)
    }

    /// Read-only inspection (tests, diagnostics). Writes must go through `Store`.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// The connection, for the unit tests that hook into it (a trace that
    /// writes from another connection between two statements of this one,
    /// #417): rusqlite takes the hooks only with `&mut`.
    #[cfg(test)]
    pub(crate) fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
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
    pub fn set_context_via(&mut self, via: Option<String>) {
        self.context_via = via;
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

    /// Whether [`Store::show_text`] gives every item whole from now on, even
    /// one the conversation already has: which conversation this is may be
    /// wrong ([`crate::shell_calls::ShellCall::ambiguous`], #720).
    pub fn set_whole_items(&mut self, whole: bool) {
        self.whole_items = whole;
    }

    /// Runs `f` with what it writes signed by no session nor subagent:
    /// nomd's upkeep, such as the repairs of `verify --fix` that the start
    /// of every session runs, is not the work of the conversation that runs
    /// it (#285). What a session's events say it wrote is what its draft
    /// and the Stop hook count.
    pub(crate) fn upkeep<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let session = self.actor.session_id.take();
        let agent = self.actor.agent.take();
        let out = f(self);
        self.actor.session_id = session;
        self.actor.agent = agent;
        out
    }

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

    /// The base branch (see [`crate::branch`]) as the store last read it
    /// or set it. Inside [`Store::atomically`], once SQLite undid its whole
    /// transaction by itself, the one the outermost began with, which the
    /// database has again (review of 64b70c2): not one that `f` set before
    /// and SQLite took away, which the store keeps until the transaction
    /// ends. With its transaction still open, a `ROLLBACK` failed (review
    /// of cdc5fd9), the one the connection reads in it.
    pub fn base_branch(&self) -> Option<&str> {
        match &self.atomic {
            Some(outermost) if self.undone_atomically() => outermost.began_with.as_deref(),
            _ => self.base_branch.as_deref(),
        }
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

    /// Branch whose writes are definitive (see [`crate::branch`]). Set by
    /// `init`; changed by `nomd branch base` or by verify when the base was
    /// renamed (#269). What the new base wrote while it was pending becomes
    /// definitive. The old one is marked resolved (a `branch`/`state` event
    /// to `merged`, the mark a resumed branch counts from): what it wrote
    /// as the base stays definitive if a branch of that name comes back,
    /// instead of counting as that branch's pending work.
    pub fn set_base_branch(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::invalid("base branch name is empty"));
        }
        // Not `write`: that would register the branch as pending before it
        // becomes the base.
        self.write_with(false, |w| {
            // Under the lock: another process may have changed it.
            let old = base_branch_of(w.conn)?;
            if old.as_deref() == Some(name) {
                return Ok(());
            }
            w.conn.execute(
                "INSERT INTO meta(key, value) VALUES ('base_branch', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [name],
            )?;
            // The base is never pending.
            w.conn
                .execute("DELETE FROM branches WHERE name = ?1", [name])?;
            w.event(
                "branch",
                name,
                "update",
                Some("base"),
                old.as_deref(),
                Some(name),
            )?;
            match old {
                Some(old) => w.event(
                    "branch",
                    &old,
                    "update",
                    Some("state"),
                    Some("base"),
                    Some("merged"),
                ),
                None => Ok(()),
            }
        })?;
        self.base_branch = Some(name.to_owned());
        Ok(())
    }

    pub(crate) fn write<T>(&mut self, f: impl FnOnce(&Writer<'_>) -> Result<T>) -> Result<T> {
        self.write_with(true, f)
    }

    /// One transaction (a savepoint of the one [`Store::atomically`]
    /// holds, inside it). With `register_branch`, a non-base branch the
    /// actor writes on is recorded in `branches` (its writes are pending).
    /// None once the caller gave up ([`Store::set_interrupt`]).
    ///
    /// Its transaction is an `atomically`'s (review of cdc5fd9): undone
    /// the same way, its own or a savepoint of the one under way, a
    /// `ROLLBACK` that fails included, which a savepoint of rusqlite's
    /// would leave with what the write did before it failed, for the outer
    /// one to commit. And the base it compares the branch with is the one
    /// `atomically` reads under the lock, not kept from the open: another
    /// process (the start of a session, `nomd branch base`) may have
    /// changed it since this store opened, and a long-lived one (the MCP
    /// server) would go on registering the new base as a pending branch
    /// (#269).
    pub(crate) fn write_with<T>(
        &mut self,
        register_branch: bool,
        f: impl FnOnce(&Writer<'_>) -> Result<T>,
    ) -> Result<T> {
        self.atomically(|s| s.write_locked(register_branch, f))
    }

    /// [`Store::write_with`], in its transaction.
    fn write_locked<T>(
        &mut self,
        register_branch: bool,
        f: impl FnOnce(&Writer<'_>) -> Result<T>,
    ) -> Result<T> {
        let Store {
            conn,
            actor,
            base_branch,
            ..
        } = self;
        let tx = &*conn;
        if register_branch
            && let Some(b) = actor.branch.as_deref()
            && Some(b) != base_branch.as_deref()
        {
            let known: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM branches WHERE name = ?1)",
                [b],
                |r| r.get(0),
            )?;
            if !known {
                let dir = actor.worktree.as_deref().map(Path::new);
                // A renamed branch (#182) keeps tracking from where its
                // old name started: its HEAD now may be past the base.
                let inherited = match dir {
                    Some(d) => {
                        let mut found = None;
                        for old in crate::git::renamed_from(d, b) {
                            found = tx
                                .query_row(
                                    "SELECT start_commit FROM branches WHERE name = ?1",
                                    [&old],
                                    |r| r.get::<_, Option<String>>(0),
                                )
                                .optional()?
                                .flatten();
                            if found.is_some() {
                                break;
                            }
                        }
                        found
                    }
                    None => None,
                };
                let start = inherited.or_else(|| dir.and_then(crate::git::head_commit));
                tx.execute(
                    "INSERT INTO branches(name, worktree, start_commit) VALUES (?1, ?2, ?3)",
                    params![b, actor.worktree, start],
                )?;
            }
        }
        let mark: i64 =
            tx.query_row("SELECT coalesce(max(id), 0) FROM events", [], |r| r.get(0))?;
        let w = Writer {
            conn: tx,
            actor: &*actor,
        };
        let out = f(&w)?;
        if register_branch
            && let Some(b) = actor.branch.as_deref()
            && Some(b) != base_branch.as_deref()
        {
            crate::branch::resume_if_resolved(&w, b, mark)?;
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- writes

    /// What [`Store::create_item`] refuses, checked without writing: the
    /// title (empty, or with a line break: #363), the priority, a secret in
    /// the title, the body or a reference, the due date and its period, the
    /// parent, the tags and the references. Run it
    /// before the item goes anywhere else (#245): the judge of what is
    /// already recorded sends the title and the body out of the machine,
    /// and a secret has to be refused before that, not after.
    pub fn check_new_item(&self, new: &NewItem) -> Result<()> {
        self.checked_new(new).map(|_| ())
    }

    /// [`Store::check_new_item`], returning the title, the body and the due
    /// date as they are stored.
    fn checked_new<'a>(
        &self,
        new: &'a NewItem,
    ) -> Result<(&'a str, Option<&'a str>, Option<String>)> {
        let title = clean_title(&new.title)?;
        check_priority(new.priority)?;
        let body = clean_opt(new.body.as_deref());
        secrets::refuse("the title", title)?;
        secrets::refuse_opt("the body", body)?;
        let due = new
            .due
            .as_deref()
            .map(|d| check_due(&self.conn, d))
            .transpose()?;
        check_every(due.as_deref(), new.every)?;
        if let Some(p) = new.parent_id {
            check_parent(&self.conn, new.kind, p)?;
        }
        let mut topics = std::collections::BTreeSet::new();
        for tag in &new.tags {
            if tag.trim().is_empty() {
                return Err(Error::invalid("tag is empty"));
            }
            topics.insert(crate::topics::resolve_tag(&self.conn, tag)?);
        }
        if topics.len() > crate::topics::MAX_TAGS_PER_ITEM {
            return Err(Error::invalid(format!(
                "{} topics given: an item is about one to {} subjects",
                topics.len(),
                crate::topics::MAX_TAGS_PER_ITEM
            )));
        }
        for (_, value) in &new.refs {
            checked_reference(value)?;
        }
        Ok((title, body, due))
    }

    pub fn create_item(&mut self, new: NewItem) -> Result<i64> {
        self.create_item_with(new, |_, _| Ok(()))
    }

    /// [`Store::create_item`], with `also` written in the same transaction
    /// once the item exists (its id given): a refusal there creates
    /// nothing. The promotion of a review round's candidate keeps the
    /// item's id on it this way (`rounds`), so a promotion cut midway
    /// never leaves an item its candidate does not know.
    pub(crate) fn create_item_with(
        &mut self,
        new: NewItem,
        also: impl FnOnce(&Writer<'_>, i64) -> Result<()>,
    ) -> Result<i64> {
        let (title, body, due) = self.checked_new(&new)?;
        self.write(|w| {
            // Again under the lock: the parent may have closed since.
            if let Some(p) = new.parent_id {
                check_parent(w.conn, new.kind, p)?;
            }
            let id = w.insert_item(&new, title, body, due.as_deref())?;
            also(w, id)?;
            Ok(id)
        })
    }

    /// [`Store::create_item`], and in the same write the question `ask`
    /// makes of it, given its id, put to the owner (#668): a task that
    /// waits on them (`awaiting_owner`, its reason the question, its
    /// alternatives the choices), with the item's priority and topics,
    /// linked to it as related. A refusal of either creates neither.
    /// Returns the item's id and the task's.
    pub fn create_item_asking_owner(
        &mut self,
        new: NewItem,
        ask: impl FnOnce(i64) -> OwnerQuestion,
    ) -> Result<(i64, i64)> {
        let mut task = 0;
        let (priority, tags) = (new.priority, new.tags.clone());
        let id = self.create_item_with(new, |w, id| {
            task = w.put_owner_question(id, priority, tags, ask(id))?;
            Ok(())
        })?;
        Ok((id, task))
    }

    /// [`Store::create_item`] for a decision a judge checked against the
    /// project objective (#668), `read` being the objective it was given
    /// (`None`: there was none). In one transaction: refused, nothing
    /// created, when the objective is no longer that one (it changed while
    /// the judge read the decision, and the reading is of another
    /// objective); with `ask` (the judge read it as diverging), created
    /// with that question to the owner, as
    /// [`Store::create_item_asking_owner`] does. Returns the item's id and
    /// the question's task, if any.
    pub fn create_checked_decision(
        &mut self,
        new: NewItem,
        read: Option<&str>,
        ask: Option<AskOwner<'_>>,
    ) -> Result<(i64, Option<i64>)> {
        self.create_decision_with(new, |now| {
            if now != read {
                return Err(Error::invalid(
                    "the project objective changed while the decision was being checked against \
                     it: nothing was created. Try again: it is checked against the objective as \
                     it is now",
                ));
            }
            Ok(ask)
        })
    }

    /// [`Store::create_item`] for a decision, with what `decide` makes of
    /// the project objective (#668), read in the transaction that writes
    /// it (`None`: there is none): an error refuses the decision, nothing
    /// created; `None` writes it alone; a question writes it with that
    /// question to the owner, as [`Store::create_item_asking_owner`] does.
    /// Read and written in one transaction (review of 64f7f76): an
    /// objective another connection sets or clears just before or just
    /// after the write is not the one `decide` was given. What a decision
    /// no judge checked takes: the agent's own reading of it against the
    /// objective (the owner's answer of 20/12/2026). Returns the item's id
    /// and the question's task, if any.
    pub fn create_decision_with<'a>(
        &mut self,
        new: NewItem,
        decide: impl FnOnce(Option<&str>) -> Result<Option<AskOwner<'a>>>,
    ) -> Result<(i64, Option<i64>)> {
        self.atomically(|s| {
            let objective = s.objective()?;
            match decide(objective.as_deref())? {
                Some(ask) => s
                    .create_item_asking_owner(new, ask)
                    .map(|(id, task)| (id, Some(task))),
                None => s.create_item(new).map(|id| (id, None)),
            }
        })
    }

    /// [`Store::update_item`], with what `decide` makes of the project
    /// objective when `patch` sets item `id`'s kind to decision (#668,
    /// review of aff91a9: an item made a decision is a new decision, and is
    /// checked as one created is). The objective is read in the
    /// transaction that writes, as [`Store::create_decision_with`] reads
    /// it, and `decide` is given it with the item as that transaction
    /// reads it, before the patch (review of 39a57ad: what was checked may
    /// have been rewritten since by another write): an error refuses the
    /// whole patch, nothing changed; a question is put to the owner in the
    /// same write, a task waiting on them linked to the item, with its
    /// priority and topics. `decide` is not called for a patch that does
    /// not set the kind to decision.
    ///
    /// `decide` is called for an item that is a decision already too
    /// (review of abed461: one another write made a decision while the
    /// caller checked it as becoming one was patched with no word of the
    /// check, its text included; review of fc18780: one another write made
    /// a decision before the caller read it was patched as an edit, the
    /// agent's reading of it as becoming one taken by nothing): the item it
    /// is given says so, and the caller, which knows what it checked and
    /// what the patch says, tells whether the patch holds.
    ///
    /// A discarded item is not made a decision (review of 39a57ad, and of
    /// fc18780 with no objective too): discarded, the decision would not
    /// hold, and nothing would check it when a status change reopens it, so
    /// it would come to hold unchecked, against the objective as it is then
    /// (one set after the change, when there was none, included). Reopened
    /// first, it is made a decision as any other item is, checked.
    ///
    /// The web's edit form does not come here: its edits are the owner's,
    /// who would answer the question. Returns whether anything changed and
    /// the question's task, if any.
    pub fn update_decision_with<'a>(
        &mut self,
        id: i64,
        patch: ItemPatch,
        decide: impl FnOnce(&Item, Option<&str>) -> Result<Option<AskOwner<'a>>>,
    ) -> Result<(bool, Option<i64>)> {
        self.atomically(|s| {
            let cur = s.get_item(id)?;
            let ask = if patch.kind == Some(Kind::Decision) {
                let objective = s.objective()?;
                if cur.kind != Kind::Decision && cur.status == Status::Discarded {
                    return Err(Error::invalid(format!(
                        "not changed: item {id} is discarded (#668): a decision made of it would \
                         not hold, and reopened it would hold with no check against the project \
                         objective as it is then. Reopen it first, and then make it a decision: \
                         it is checked then"
                    )));
                }
                decide(&cur, objective.as_deref())?
            } else {
                None
            };
            let changed = s.update_item(id, patch)?;
            let Some(ask) = ask else {
                return Ok((changed, None));
            };
            let task = s.write(|w| {
                let item = get_item(w.conn, id)?;
                let tags: Vec<String> = w
                    .conn
                    .prepare("SELECT name FROM tags WHERE item_id = ?1 ORDER BY name")?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                w.put_owner_question(id, item.priority, tags, ask(id))
            })?;
            Ok((changed, Some(task)))
        })
    }

    /// Applies the fields set in `patch`, then its references and tags
    /// (removals first), in one transaction: a refusal anywhere leaves the
    /// item as it was (#253). Returns `false` when nothing changed. A field
    /// changed moves `updated_at`; a reference or a tag does not.
    pub fn update_item(&mut self, id: i64, patch: ItemPatch) -> Result<bool> {
        let title = patch.title.as_deref().map(clean_title).transpose()?;
        secrets::refuse_opt("the title", title)?;
        secrets::refuse_opt("the body", patch.body.clone().flatten().as_deref())?;
        if let Some(p) = patch.priority {
            check_priority(p)?;
        }
        if patch.reviewed && (patch.due.is_some() || patch.every.is_some()) {
            return Err(Error::invalid(
                "reviewed moves the due date itself: not with due or every",
            ));
        }
        let new_due = match &patch.due {
            Some(Some(d)) => Some(Some(check_due(&self.conn, d)?)),
            other => other.clone(),
        };
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let mut changed = false;

            // A due date cleared takes its period with it.
            let due = new_due.clone().unwrap_or_else(|| cur.due.clone());
            let every = match patch.every {
                Some(e) => e,
                None if due.is_none() => None,
                None => cur.every,
            };
            // A period stored before the limit (#328) and left as it is does
            // not refuse the change of another field.
            let checked = if every == cur.every {
                every.map(|n| n.min(MAX_EVERY))
            } else {
                every
            };
            check_every(due.as_deref(), checked)?;
            // A period never stands without a date, not even between the
            // two writes (the database checks each): it goes first when the
            // date is cleared and after when the date is set.
            let put_every = |w: &Writer<'_>| -> Result<()> {
                let (old, new) = (
                    cur.every.map(|n| n.to_string()),
                    every.map(|n| n.to_string()),
                );
                w.set_field(id, "every", &every, old.as_deref(), new.as_deref())
            };
            let every_first = due.is_none();
            if every_first && every != cur.every {
                put_every(w)?;
            }
            if due != cur.due {
                w.set_field(id, "due", &due, cur.due.as_deref(), due.as_deref())?;
                changed = true;
            }
            if !every_first && every != cur.every {
                put_every(w)?;
            }
            changed |= every != cur.every;
            // Reviewed with the other fields (#316): the date moves in this
            // write, and a refusal anywhere leaves it where it was.
            if patch.reviewed {
                w.review(id, &cur)?;
                changed = true;
            }

            if let Some(kind) = patch.kind
                && kind != cur.kind
            {
                if !kind.is_work() && !matches!(cur.status, Status::Open | Status::Discarded) {
                    return Err(Error::invalid(format!(
                        "item {id} is {}: a decision or note is open while it holds and \
                         discarded when it no longer does. Close or reopen it first",
                        cur.status
                    )));
                }
                w.set_field(
                    id,
                    "kind",
                    &kind,
                    Some(cur.kind.as_str()),
                    Some(kind.as_str()),
                )?;
                changed = true;
            }
            if let Some(title) = title
                && title != cur.title
            {
                w.set_field(id, "title", &title, Some(&cur.title), Some(title))?;
                w.conn.execute(
                    "UPDATE items SET search_title = ?1 WHERE id = ?2",
                    params![search_text(title), id],
                )?;
                changed = true;
            }
            if let Some(body) = &patch.body {
                let body = clean_opt(body.as_deref());
                if body != cur.body.as_deref() {
                    w.set_field(id, "body", &body, cur.body.as_deref(), body)?;
                    w.conn.execute(
                        "UPDATE items SET search_body = ?1 WHERE id = ?2",
                        params![search_body(body, cur.resolution.as_deref()), id],
                    )?;
                    changed = true;
                }
            }
            if let Some(p) = patch.priority
                && p != cur.priority
            {
                let (old, new) = (cur.priority.to_string(), p.to_string());
                w.set_field(id, "priority", &p, Some(&old), Some(&new))?;
                changed = true;
            }
            if let Some(parent) = patch.parent_id
                && parent != cur.parent_id
            {
                if let Some(p) = parent {
                    check_reparent(w.conn, id, p)?;
                }
                let (old, new) = (
                    cur.parent_id.map(|x| x.to_string()),
                    parent.map(|x| x.to_string()),
                );
                w.set_field(id, "parent_id", &parent, old.as_deref(), new.as_deref())?;
                changed = true;
            }
            if let Some(perm) = patch.permanent
                && perm != cur.permanent
            {
                w.set_field(
                    id,
                    "permanent",
                    &perm,
                    Some(flag(cur.permanent)),
                    Some(flag(perm)),
                )?;
                changed = true;
            }
            if changed {
                w.touch(id)?;
            }
            for (kind, value) in &patch.remove_refs {
                changed |= w.remove_ref(id, *kind, value)?;
            }
            for (kind, value) in &patch.add_refs {
                changed |= w.add_ref(id, *kind, value)?;
            }
            for tag in &patch.remove_tags {
                changed |= w.remove_tag(id, tag)?;
            }
            for tag in &patch.add_tags {
                changed |= w.add_tag(id, tag)?;
            }
            Ok(changed)
        })
    }

    /// What [`Store::update_item`] refuses, with nothing changed: the
    /// patch is applied and undone, so that no refusal of the write is left
    /// out. Run it before the text goes to a judge (#809), as
    /// [`Store::check_new_item`] is for a new item. It takes the write lock
    /// for that long.
    pub fn check_update(&mut self, id: i64, patch: &ItemPatch) -> Result<()> {
        let mut taken = false;
        let undone: Result<()> = self.atomically(|s| {
            s.update_item(id, patch.clone())?;
            taken = true;
            // An error is what undoes it.
            Err(Error::invalid("checked, not written"))
        });
        if taken { Ok(()) } else { undone }
    }

    /// A recurring item was reviewed: its due date moves by its period
    /// until it is after today (local date), so a late review keeps the
    /// schedule (#122). Returns the new due date. With other fields in
    /// the same write: [`ItemPatch::reviewed`].
    pub fn reviewed(&mut self, id: i64) -> Result<String> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let next = w.review(id, &cur)?;
            w.touch(id)?;
            Ok(next)
        })
    }

    /// Changes the status. `blocked` requires a reason, of one line (#363),
    /// and so does `awaiting_owner`, whose reason is the question for the
    /// owner ([`Store::ask_owner`] gives the alternatives too). Returning
    /// work from review to in_progress or open requires one too: what the
    /// review found missing (#553); [`Store::return_review`] takes with it
    /// the priority of what is left (#659). `discarded` may take one, why
    /// (#711), also later, on an item already discarded; any other change
    /// refuses it.
    /// Closing releases a claim; reopening unarchives.
    /// A task, bug or debt moved to in_progress is claimed for the actor
    /// if no one holds it, and one closed as done goes through
    /// [`Store::finish_item`], with what was done (#225); one submitted for
    /// review, through [`Store::submit_review`].
    ///
    /// Work returned from review with in_progress goes back in progress to
    /// the main conversation that submitted it while that one is open and
    /// the work waits on no other item, and to open otherwise: when a
    /// subagent submitted it (#625), when that conversation is over, or
    /// when it waits on another item (a task, bug or debt, neither done
    /// nor discarded, that blocks it or is under it:
    /// [`Store::waiting_reason`]), the main conversation's work included.
    /// Returned with open, it is open whoever submitted it: the main
    /// conversation's work too, with its session open and nothing to wait
    /// on. Open, it is in the to-do list, which `todo` and `start` without
    /// an id read within the worktree's focus (one with a focus leaves out
    /// an item with none of its topics: [`Store::focus_leaving_out`]), or
    /// out of it while it waits:
    /// while any task, bug or debt, neither done nor discarded, blocks it
    /// or is under it ([`Store::waiting_reason`]). The list reads the
    /// links, parents, kinds and statuses as they are now, all at once: an
    /// item that both blocks it and is under it still holds it with one of
    /// the two relations left, but only while it is a task, bug or debt,
    /// neither done nor discarded; done, discarded, or made a decision or
    /// note, it no longer holds it, both relations intact.
    pub fn set_status(&mut self, id: i64, status: Status, reason: Option<&str>) -> Result<()> {
        self.set_status_with(id, status, reason, false)
    }

    /// [`Store::set_status`] for a change [`Store::return_check`] found is
    /// no return from review (#691): refused, nothing changed, when the
    /// write finds the item in review, submitted after the check. Taken as
    /// a return, it would go back without the judge's pick for the
    /// priority of what is left and without a word on why; checked again,
    /// it goes to the judge.
    pub fn set_status_not_returning(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
    ) -> Result<()> {
        self.set_status_with(id, status, reason, true)
    }

    /// [`Store::set_status`], or [`Store::set_status_not_returning`] with
    /// `not_returning`.
    fn set_status_with(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
        not_returning: bool,
    ) -> Result<()> {
        let cur = get_item(&self.conn, id)?;
        if status == Status::Done && cur.kind.is_work() {
            return Err(Error::invalid(
                "done on a task, bug or debt needs a summary: what was done, fixed or \
                 implemented, with commits and files",
            ));
        }
        if status == Status::AwaitingOwner {
            // The alternatives go with the question: refused without them.
            return self.ask_owner(id, reason.unwrap_or_default(), &[]);
        }
        if status == Status::Review && cur.status != Status::Review {
            return Err(Error::invalid(
                "review on a task, bug or debt needs a summary, as done does: what was done, \
                 fixed or implemented, with commits and files, and the notes it leaves (or why \
                 none)",
            ));
        }
        self.apply_status(
            id,
            status,
            StatusChange {
                reason,
                not_returning,
                ..StatusChange::default()
            },
        )
        .map(drop)
    }

    /// Returns work from review (#553) to `status`, in_progress or open,
    /// with what the review found missing in `reason`, as
    /// [`Store::set_status`] does, and with `priority`, what it leaves to
    /// the priority of what is left (#659): the urgent part is often what
    /// was fixed, and what the review found missing may be worth less (or
    /// more). Since the owner's change of 20/12/2026 (#691) Jev, the
    /// judge, picks it ([`ReturnPriority::Judged`]), unless whoever returns
    /// the work gives one ([`ReturnPriority::Given`]); with neither
    /// ([`ReturnPriority::Kept`]: no judge, its failure), the item keeps
    /// the one it has. Jev's pick of an item another write changed while
    /// it read ([`JudgedPriority::read_as`]) is not taken: the priority
    /// stays, and the return says why ([`CHANGED_WHILE_READ`]).
    ///
    /// A new priority is written in the same write as the return, its
    /// change recorded in the history right after the status. Either way
    /// the return records the one it found, the one it left and who
    /// decided it, for [`Store::returned_priority`] and the history
    /// (`review_returns`). Returns them as this write found and wrote
    /// them, not read again after it: another write may have changed the
    /// priority since. Refused for an item not in review: the priority
    /// otherwise changes with [`Store::update_item`].
    ///
    /// For a return decided outside the write lock (the judge's read),
    /// [`Store::return_checked`], which also refuses it for a submission
    /// other than the one checked.
    pub fn return_review(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
        priority: ReturnPriority,
    ) -> Result<ReturnedPriority> {
        self.return_of(id, status, reason, priority, None)
    }

    /// [`Store::return_review`] of the return `check` read
    /// ([`Store::return_check`]) before the judge picked the priority of
    /// what is left (#691), outside the write lock: refused, nothing
    /// changed, when the item is not in the submission it read any more.
    /// While the judge read it, another reviewer may have returned it and
    /// its author submitted it again, with the same text and priority:
    /// what this review found missing is of the submission before, and
    /// would return the new one with it.
    pub fn return_checked(
        &mut self,
        check: &ReturnCheck,
        status: Status,
        reason: Option<&str>,
        priority: ReturnPriority,
    ) -> Result<ReturnedPriority> {
        self.return_of(
            check.item.id,
            status,
            reason,
            priority,
            Some(check.submission),
        )
    }

    /// [`Store::return_review`], of `submission` when it is given
    /// ([`Store::return_checked`]).
    fn return_of(
        &mut self,
        id: i64,
        status: Status,
        reason: Option<&str>,
        priority: ReturnPriority,
        submission: Option<i64>,
    ) -> Result<ReturnedPriority> {
        if !matches!(status, Status::InProgress | Status::Open) {
            return Err(Error::invalid(format!(
                "work returns from review to in_progress or open, not {status}"
            )));
        }
        match &priority {
            ReturnPriority::Given(p) => check_priority(*p)?,
            ReturnPriority::Judged(j) => check_priority(j.priority)?,
            ReturnPriority::Kept(_) => {}
        }
        let (_, returned) = self.change_status(
            id,
            status,
            StatusChange {
                reason,
                priority: Some(priority),
                submission,
                ..StatusChange::default()
            },
        )?;
        Ok(returned)
    }

    /// The return changing item `id` to `status` with `reason` makes of
    /// work in review (#691): the item as it is, what the judge reads for
    /// the priority of what is left, and the submission it returns, for
    /// [`Store::return_checked`] to write after the judge, outside the
    /// write lock. `None` when it is not a return (the item is not in
    /// review, or `status` is neither in_progress nor open): the change is
    /// any other, made with [`Store::set_status_not_returning`]. Refused,
    /// as the return would be, without what the review found missing, with
    /// a reason of more than one line or with a secret in it, and for an
    /// item another session holds: nothing goes to the judge for a return
    /// that would not be written.
    pub fn return_check(
        &self,
        id: i64,
        status: Status,
        reason: Option<&str>,
    ) -> Result<Option<ReturnCheck>> {
        // The submission before the item, outside a transaction: a
        // submission made between the two reads leaves the older one,
        // which the write refuses, never the newer one with the item
        // before it.
        let submission = submission(&self.conn, id)?;
        let cur = get_item(&self.conn, id)?;
        if cur.status != Status::Review || !matches!(status, Status::InProgress | Status::Open) {
            return Ok(None);
        }
        let reason = clean_opt(reason);
        secrets::refuse_opt("the reason", reason)?;
        match reason {
            Some(r) => check_reason(r)?,
            None => return Err(return_without_reason(id)),
        }
        held_elsewhere(&self.actor, &cur)?;
        Ok(Some(ReturnCheck {
            submission,
            item: cur,
        }))
    }

    /// The priority of item `id` around its last return from review
    /// (#659): the one it had then and the one the return left it with
    /// ([`Store::return_review`]), whatever it is now. `None` for work never
    /// returned. A return undone, or the status a discard puts back
    /// ([`crate::branch::DISCARD`]), is not a return.
    ///
    /// Both as the return recorded them, in its own write
    /// (`review_returns`, keyed by its status event): nothing is inferred
    /// from the events around it, which keep no id of the write that
    /// recorded them (a change of the priority the same actor made right
    /// after the return, in the same second, reads in the history as the
    /// return's own).
    ///
    /// A return recorded before that record existed (schema 31) reads as
    /// having kept the priority it found, the one in force at the return:
    /// the `old_value` of the first change to the priority after it,
    /// undone or not (a discarded branch's change was in force until the
    /// discard, whose own change puts it back: the `old_value` of neither
    /// is what the priority was at the return), and the current one when
    /// nothing changed it since. No released nomd gave a priority with a
    /// return: the one some builds gave (16418dc to 28f5eb9, in the
    /// databases they were tested on) is that first change, and reads as
    /// a change made after the return. Who decided it (#691) comes from
    /// schema 36 on; before, `by` is `None`.
    pub fn returned_priority(&self, id: i64) -> Result<Option<ReturnedPriority>> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT {RETURN_COLUMNS},
                            (SELECT e.old_value FROM events e
                              WHERE e.target_type = 'item' AND e.target_id = r.target_id
                                AND e.field = 'priority' AND e.id > r.id
                              ORDER BY e.id LIMIT 1)
                       FROM events r LEFT JOIN review_returns x ON x.event = r.id
                      WHERE r.target_type = 'item' AND r.target_id = ?1 AND r.field = 'status'
                        AND r.old_value = 'review' AND r.new_value IN ('open', 'in_progress')
                        AND r.reverted_at IS NULL AND coalesce(r.branch, '') NOT GLOB ?2
                      ORDER BY r.id DESC LIMIT 1"
                ),
                params![id.to_string(), format!("{}*", crate::branch::DISCARD)],
                |r| Ok((returned_from_row(r)?, r.get::<_, Option<String>>(5)?)),
            )
            .optional()?;
        let Some((recorded, was)) = row else {
            return Ok(None);
        };
        if recorded.is_some() {
            return Ok(recorded);
        }
        let before = match was.and_then(|p| p.parse::<u8>().ok()) {
            Some(p) => p,
            None => get_item(&self.conn, id)?.priority,
        };
        Ok(Some(ReturnedPriority {
            before,
            given: before,
            by: None,
        }))
    }

    /// What each return of item `id` from review recorded of the priority
    /// (`review_returns`, #659, #691), by the id of its status event,
    /// oldest first: the history says it with that event. Undone returns
    /// too, as the history shows their events.
    fn return_records(&self, id: i64) -> Result<Vec<(i64, ReturnedPriority)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RETURN_COLUMNS}, r.id
               FROM events r JOIN review_returns x ON x.event = r.id
              WHERE r.target_type = 'item' AND r.target_id = ?1 AND r.field = 'status'
              ORDER BY r.id"
        ))?;
        let rows = stmt.query_map([id.to_string()], |r| {
            Ok((r.get::<_, i64>(5)?, returned_from_row(r)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            if let (event, Some(returned)) = row? {
                out.push((event, returned));
            }
        }
        Ok(out)
    }

    /// Changes the status with what goes with it, in one write: see
    /// [`StatusChange`]. Returns the status the item is left in, which is
    /// not the one asked for work returned from review to a subagent or a
    /// conversation that is over (see [`Store::set_status`]).
    pub(crate) fn apply_status(
        &mut self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<Status> {
        self.change_status(id, status, ch).map(|(s, _)| s)
    }

    /// [`Store::apply_status`], with what it did to the priority too, as
    /// the write found and left it (who decided it only for a return).
    fn change_status(
        &mut self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<(Status, ReturnedPriority)> {
        self.write(|w| w.change_status(id, status, ch))
    }

    /// Archives a closed item (hides it from default listings).
    pub fn archive(&mut self, id: i64) -> Result<()> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            if cur.archived {
                return Err(Error::invalid(format!("item {id} is already archived")));
            }
            if !cur.status.is_closed() {
                return Err(Error::invalid(format!(
                    "item {id} is {}: only done or discarded items can be archived",
                    cur.status
                )));
            }
            w.set_field(id, "archived", &true, Some("0"), Some("1"))?;
            w.touch(id)
        })
    }

    /// `src <kind> dst`. Refuses a `blocks` link that would close a cycle,
    /// or one from a decision or note (#323), and a link of another kind
    /// that is already there the other way round (#331).
    pub fn link(&mut self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        self.write(|w| w.link(src, kind, dst))
    }

    pub fn unlink(&mut self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        self.write(|w| {
            let n = w.conn.execute(
                "DELETE FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3",
                params![src, dst, kind],
            )?;
            if n == 0 {
                return Err(Error::invalid(format!(
                    "link {src} {kind} {dst} does not exist"
                )));
            }
            w.event("link", &link_id(src, kind, dst), "delete", None, None, None)
        })
    }

    /// Atomically reserves a task, bug or debt for `by` (an agent/session
    /// name). A claim is held on started work only, so claiming an open
    /// item moves it to in_progress (refused while it waits on another).
    /// Claiming again by the same holder is a no-op. Refused for a
    /// conversation of a session that has ended, as every claim is (#644).
    pub fn claim(&mut self, id: i64, by: &str) -> Result<()> {
        let by = holder_given(by)?;
        self.write(|w| w.claim(id, by))
    }

    /// Starts work on an item (#215): `id`, or the first of the to-do
    /// list (the worktree's focus applies) that no other holder has
    /// ([`Store::start_next`] with no topic). Claims it for `by` and moves
    /// it to in_progress. Returns its id.
    ///
    /// The item is read, claimed and moved in one write transaction
    /// (#321): checked first and claimed after, an item another process
    /// put to the owner in between was started over the question; and a
    /// status change that failed left the item claimed and not started.
    pub fn start_item(&mut self, id: Option<i64>, by: &str) -> Result<i64> {
        match id {
            Some(id) => self.atomically(|s| s.start_locked(id, by)),
            None => self.start_next(by, &[], false, false),
        }
    }

    /// [`Store::start_item`] of item `id`, under the write lock.
    fn start_locked(&mut self, id: i64, by: &str) -> Result<i64> {
        // Nothing is claimed for work that cannot start.
        let cur = self.get_item(id)?;
        match cur.status {
            Status::Review => {
                return Err(Error::invalid(format!(
                    "item {id} is in review: start it with review to review it (another \
                     conversation than the one that submitted it); to work on it again, \
                     return it from review (set_status in_progress with what is missing)"
                )));
            }
            Status::AwaitingOwner => {
                return Err(Error::invalid(format!(
                    "item {id} waits on the owner: {}. Show them the question and its \
                     alternatives, and record the answer (set_status in_progress with choice, \
                     or answer)",
                    cur.blocked_reason.as_deref().unwrap_or("")
                )));
            }
            Status::InProgress => {}
            _ => waiting_error(&self.conn, id)?,
        }
        self.claim(id, by)?;
        if self.get_item(id)?.status != Status::InProgress {
            self.set_status(id, Status::InProgress, None)?;
        }
        Ok(id)
    }

    /// Starts the first item of the to-do list as `todo` lists it with the
    /// same filter ([`Store::todo_view`], #635) that no other holder has:
    /// with `tags`, of any of those topics (every one with `all_tags`),
    /// whatever the worktree's focus; without, of the focus unless
    /// `all_topics`. Claims it for `by` and moves it to in_progress, as
    /// [`Store::start_item`] does. Returns its id.
    ///
    /// The list is read and its first item claimed in one write
    /// transaction (review of #635): read first and claimed after, two
    /// sessions took the same first item and the one that lost was
    /// refused with a second one there; and a tag or focus changed in
    /// between let an item that had left the list be taken.
    pub fn start_next(
        &mut self,
        by: &str,
        tags: &[String],
        all_tags: bool,
        all_topics: bool,
    ) -> Result<i64> {
        let by = holder_given(by)?;
        self.write(|w| {
            let view = todo_view_of(
                w.conn,
                w.actor.worktree.as_deref(),
                tags,
                all_tags,
                all_topics,
            )?;
            let next = view
                .items
                .iter()
                // What another conversation holds is its work. Open work
                // has no claim (the database holds one on started work
                // only): the first is taken.
                .find(|i| i.claimed_by.as_deref().is_none_or(|h| h == by))
                .map(|i| i.id);
            let Some(id) = next else {
                return Err(nothing_to_do(&view, tags, all_tags));
            };
            // Open, unheld and waiting on nothing (the list's test), under
            // the same lock: the claim moves it to in_progress.
            w.claim(id, by)?;
            Ok(id)
        })
    }

    /// Closes an item as done with what was done (#215): `summary` (what
    /// was implemented or fixed, commits, files) becomes its resolution
    /// (#225), so the item says how it ended. Required on a task, bug or
    /// debt (the database refuses one without it), which must be in
    /// progress (#229: started first). A decision or note is refused, with
    /// or without one: it is never done (#228).
    ///
    /// Work also says what it leaves to remember (#236): `kept`, the notes
    /// recorded from it (linked to it as `related`), or why there is
    /// nothing. The item closes, and a finding written only in it no
    /// longer reaches later work. Both go into the resolution.
    ///
    /// Work of a kind whose review is required ([`Store::review_kinds`])
    /// is not done from in progress: it is submitted
    /// ([`Store::submit_review`]). Work in review is approved here (#553):
    /// by another conversation than the one that submitted it, or by a
    /// person (no session). `summary` is then what the review checked,
    /// added to the resolution with who reviewed; `kept` is optional, the
    /// notes the review itself recorded. Without a session, who reviewed
    /// is the owner and where from (#593): an agent's `nomd` run without
    /// its session's variable passes for them, so the item says it came
    /// from a terminal ([`Event::AT_TERMINAL`]) and not from the web page.
    pub fn finish_item(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        self.finish(id, summary, kept, false)
    }

    /// [`Store::finish_item`]; `unreviewed`, for an import closing what a
    /// file checks as done, skips the review its kind may require.
    ///
    /// The way it goes (approved, done, or refused for the review it
    /// needs) is chosen from the item as it is under the write lock, in
    /// one transaction with the write (review of 63415ea): read before
    /// the lock, another connection could submit the item for review in
    /// between, and done closed it over the submission, without the
    /// approval.
    pub(crate) fn finish(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
        unreviewed: bool,
    ) -> Result<()> {
        self.atomically(|s| s.finish_locked(id, summary, kept, unreviewed))
    }

    /// [`Store::finish`], inside [`Store::atomically`].
    fn finish_locked(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
        unreviewed: bool,
    ) -> Result<()> {
        let summary = clean_opt(summary);
        let cur = get_item(&self.conn, id)?;
        let Some(summary) = summary else {
            if cur.kind.is_work() {
                return Err(Error::invalid(if cur.status == Status::Review {
                    "approving work in review needs a summary: what the review checked"
                } else {
                    "done on a task, bug or debt needs a summary: what was done, fixed or \
                     implemented, with commits and files"
                }));
            }
            return self
                .apply_status(id, Status::Done, StatusChange::default())
                .map(drop);
        };
        secrets::refuse("the summary", summary)?;
        if !cur.kind.is_work() {
            // Refused there: a decision or note is never done.
            return self
                .apply_status(
                    id,
                    Status::Done,
                    StatusChange {
                        resolution: Some(summary),
                        ..StatusChange::default()
                    },
                )
                .map(drop);
        }
        if cur.status == Status::Review {
            return self.approve(id, summary, kept);
        }
        // Step by step (#229): work is done from in_progress, which says
        // who did it and since when. The database refuses it too.
        if !matches!(cur.status, Status::InProgress | Status::Done) {
            return Err(Error::invalid(format!(
                "item {id} is {}: a task, bug or debt is done only from in_progress. \
                 Start it first (start {id}), then close it",
                cur.status
            )));
        }
        if cur.status == Status::InProgress
            && !unreviewed
            && review_kinds(&self.conn)?.contains(&cur.kind)
        {
            return Err(Error::invalid(format!(
                "review is required for a {kind} in this project (nomd review): #{id} goes \
                 to review with this summary and its notes (set_status review; nomd status \
                 {id} review in the CLI), and another conversation approves it (start with \
                 review), or the owner",
                kind = cur.kind
            )));
        }
        // The status and the links to the notes in one write: a refusal of
        // either leaves the item as it was.
        self.write(|w| {
            let (resolution, notes) = kept_resolution(w.conn, id, summary, kept)?;
            w.change_status(
                id,
                Status::Done,
                StatusChange {
                    resolution: Some(&resolution),
                    unreviewed,
                    ..StatusChange::default()
                },
            )?;
            w.link_notes(id, &notes)
        })
    }

    /// Approves work in review (#553): see [`Store::finish_item`]. All in
    /// one write: the item is read again under its lock (refused if it
    /// left review since), and its status and the links to the notes go
    /// together, so a refusal of either leaves it in review.
    fn approve(&mut self, id: i64, summary: &str, kept: Option<&Kept>) -> Result<()> {
        let from = if self.on_web {
            "web"
        } else {
            Event::AT_TERMINAL
        };
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            if cur.status != Status::Review {
                return Err(Error::invalid(format!(
                    "#{id} is {} now, no longer in review: someone moved it in the meantime",
                    cur.status
                )));
            }
            let by = w.actor.holder();
            if w.actor.session_id.is_some() && submitter(w.conn, id)?.as_deref() == Some(&by) {
                return Err(Error::invalid(format!(
                    "#{id} was submitted for review by this conversation: another one approves \
                     it (start with review, in another conversation or a reviewer subagent), or \
                     the owner (nomd status {id} done in a terminal)"
                )));
            }
            let notes = match kept {
                Some(Kept::Notes(ids)) => checked_notes(w.conn, id, ids)?,
                _ => Vec::new(),
            };
            let who = if w.actor.session_id.is_some() {
                by
            } else {
                format!("the owner ({from})")
            };
            let mut resolution = cur.resolution.clone().unwrap_or_default();
            resolution.push_str(&format!("\n\nReviewed by {who}: {summary}"));
            if !notes.is_empty() {
                let list: Vec<String> = notes.iter().map(|n| format!("#{n}")).collect();
                resolution.push_str(&format!("\nReview notes: {}", list.join(", ")));
            }
            w.change_status(
                id,
                Status::Done,
                StatusChange {
                    resolution: Some(resolution.trim()),
                    ..StatusChange::default()
                },
            )?;
            w.link_notes(id, &notes)
        })
    }

    /// Submits work in progress for review (#553): it goes to `review`
    /// with `summary` and `kept` as its proposed resolution, as done takes
    /// them, and the submitter lets go of it. Another conversation
    /// approves it ([`Store::finish_item`]) or returns it with what is
    /// missing ([`Store::set_status`] with a reason), and the owner may
    /// do either. Open for any task, bug or debt, required for the kinds
    /// in [`Store::review_kinds`]. The item is read under the write lock,
    /// in one transaction with the write, as [`Store::finish_item`] reads
    /// it: work closed by another connection meanwhile is not sent to
    /// review.
    pub fn submit_review(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        self.atomically(|s| s.submit_review_locked(id, summary, kept))
    }

    /// [`Store::submit_review`], inside [`Store::atomically`].
    fn submit_review_locked(
        &mut self,
        id: i64,
        summary: Option<&str>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        let cur = get_item(&self.conn, id)?;
        if !cur.kind.is_work() {
            return Err(Error::invalid(format!(
                "item {id} is a {}: only a task, bug or debt is reviewed (a decision or note \
                 is never done)",
                cur.kind
            )));
        }
        match cur.status {
            Status::InProgress => {}
            Status::Review => {
                return Err(Error::invalid(format!("item {id} is already in review")));
            }
            s => {
                return Err(Error::invalid(format!(
                    "item {id} is {s}: work goes to review from in_progress. Start it first \
                     (start {id})"
                )));
            }
        }
        let Some(summary) = clean_opt(summary) else {
            return Err(Error::invalid(
                "review on a task, bug or debt needs a summary, as done does: what was done, \
                 fixed or implemented, with commits and files",
            ));
        };
        secrets::refuse("the summary", summary)?;
        // The status and the links to the notes in one write, as done.
        self.write(|w| {
            let (resolution, notes) = kept_resolution(w.conn, id, summary, kept)?;
            w.change_status(
                id,
                Status::Review,
                StatusChange {
                    resolution: Some(&resolution),
                    claim: ClaimTo::Release,
                    ..StatusChange::default()
                },
            )?;
            w.link_notes(id, &notes)
        })
    }

    /// Takes work in review to review it (#553): `id`, or the first in
    /// review that no one holds and that `by` did not submit
    /// ([`Store::start_next_review`] with no topic). Claims it for `by`, so
    /// two reviewers do not take the same. Returns its id.
    pub fn start_review(&mut self, id: Option<i64>, by: &str) -> Result<i64> {
        let Some(id) = id else {
            return self.start_next_review(by, &[], false);
        };
        let by = by.trim();
        self.write(|w| w.take_review(id, by))?;
        Ok(id)
    }

    /// Takes the first work in review that no one holds and that `by` did
    /// not submit, to review it, as [`Store::start_review`] does (#635):
    /// first as the "awaiting review" section of `todo` lists it
    /// ([`Store::work_sections`]: most urgent first, then bugs, debts and
    /// tasks, then the oldest); with `tags`, of any of those topics (every
    /// one with `all_tags`), each read as `todo` reads it
    /// ([`Store::with_topics`]). The worktree's focus does not apply: what
    /// waits for review is taken wherever it is, as `todo` shows it.
    /// Returns its id.
    ///
    /// Read and claimed in one write transaction, as [`Store::start_next`]:
    /// two reviewers do not pick the same one, and the one that loses
    /// takes the next.
    pub fn start_next_review(&mut self, by: &str, tags: &[String], all_tags: bool) -> Result<i64> {
        let by = by.trim();
        self.write(|w| {
            // The section's query (`list_items` with the review status),
            // less what someone holds.
            let sql = format!(
                "SELECT {ITEM_COLUMNS} FROM items i
                  WHERE i.status = 'review' AND i.claimed_by IS NULL AND i.archived = 0 {ORDER}"
            );
            let waiting: Vec<Item> = w
                .conn
                .prepare(&sql)?
                .query_map([], item_from_row)?
                .collect::<rusqlite::Result<_>>()?;
            let mut next = None;
            for item in with_topics_of(w.conn, waiting, tags, all_tags)? {
                if !submitted_by(w.conn, item.id, by)? {
                    next = Some(item.id);
                    break;
                }
            }
            let Some(id) = next else {
                let given = if tags.is_empty() {
                    String::new()
                } else {
                    let every = if all_tags { ", every one" } else { "" };
                    format!(" in the topics given ({}{every})", tags.join(", "))
                };
                let there = if tags.is_empty() { "" } else { " of them" };
                return Err(Error::invalid(format!(
                    "nothing to review{given}: no work{there} is in review, or other \
                     conversations hold it, or this conversation submitted it"
                )));
            };
            w.take_review(id, by)?;
            Ok(id)
        })
    }

    /// Who submitted work now in review (#553): the conversation's claim
    /// holder (`session-N`, `session-N/<agent>`), `None` for a person.
    pub fn review_submitter(&self, id: i64) -> Result<Option<String>> {
        submitter(&self.conn, id)
    }

    /// What keeps item `id` out of the to-do list, and from starting: any
    /// task, bug or debt, neither done nor discarded (open, in progress,
    /// in review, blocked or waiting on the owner), that blocks it or is
    /// under it, said as `start` refuses it (`it waits on #3; open work
    /// under it: #8`). `None` when nothing does.
    pub fn waiting_reason(&self, id: i64) -> Result<Option<String>> {
        waiting_reason(&self.conn, id)
    }

    /// The kinds whose done needs review in this project (#553): none
    /// unless turned on ([`Store::set_review_kinds`]).
    pub fn review_kinds(&self) -> Result<Vec<Kind>> {
        review_kinds(&self.conn)
    }

    /// Requires review before done for `kinds` (tasks, bugs, debts), or
    /// for none (#553, `nomd review`). Returns the kinds it is required
    /// for now.
    pub fn set_review_kinds(&mut self, kinds: &[Kind]) -> Result<Vec<Kind>> {
        if let Some(k) = kinds.iter().find(|k| !k.is_work()) {
            return Err(Error::invalid(format!(
                "a {k} is never done, so it has no review: only a task, bug or debt"
            )));
        }
        let kinds: Vec<Kind> = [Kind::Task, Kind::Bug, Kind::Debt]
            .into_iter()
            .filter(|k| kinds.contains(k))
            .collect();
        let old = review_kinds_text(&self.conn)?;
        let new = (!kinds.is_empty()).then(|| {
            kinds
                .iter()
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join(",")
        });
        if old == new {
            return Ok(kinds);
        }
        self.write(|w| {
            match &new {
                Some(v) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('review_kinds', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [v],
                )?,
                None => w
                    .conn
                    .execute("DELETE FROM meta WHERE key = 'review_kinds'", [])?,
            };
            let action = match (&old, &new) {
                (None, _) => "create",
                (_, None) => "delete",
                _ => "update",
            };
            w.event(
                "project",
                "review",
                action,
                Some("review_kinds"),
                old.as_deref(),
                new.as_deref(),
            )
        })?;
        Ok(kinds)
    }

    /// Puts a question to the owner (#554): the item waits on them in
    /// `awaiting_owner`, `question` (one line) as its reason and `choices`
    /// as the alternatives, at least two (a go-ahead is yes and no), each
    /// with a label of one line and what it means. The claim stays, as a
    /// wait from outside keeps it. The owner answers with
    /// [`Store::answer_owner`]: on the web page, in the CLI, or in chat
    /// through the agent.
    pub fn ask_owner(&mut self, id: i64, question: &str, choices: &[Choice]) -> Result<()> {
        check_choices(choices)?;
        self.apply_status(
            id,
            Status::AwaitingOwner,
            StatusChange {
                reason: Some(question),
                choices: Choice::stored(choices),
                ..StatusChange::default()
            },
        )
        .map(drop)
    }

    /// Records the owner's answer to an item waiting on them (#554), in
    /// its body with the question (`via`: where it was given, as `web`,
    /// `chat` or [`Event::AT_TERMINAL`]), and sends the item back to work:
    /// open, in the to-do list, or, with `start`, in progress for the actor. An alternative is what
    /// to do; another answer ([`OwnerAnswer::Other`]) asks for the
    /// proposal to be made again with it. The owner's answer is theirs to
    /// give in any conversation: a claim on the item does not stop it.
    ///
    /// An alternative that defers the item ([`Choice::wait`], #595) does
    /// not send it back to work, `start` or not: it is left blocked, the
    /// alternative picked as its reason, and no one holds it, so it stays
    /// out of the to-do list until the owner releases it.
    ///
    /// That item waits for the owner's go-ahead (#664,
    /// [`Item::waits_for_owner_release`]): [`OwnerAnswer::Release`] sends
    /// it back to work as an answer does, the release and what the owner
    /// adds in its body. It is the only answer such an item takes, and no
    /// other item takes it.
    ///
    /// All in one write: the item is read, checked and changed under its
    /// lock, so an answer never lands on a state another process left in
    /// the meantime (a wait from outside put in place of the owner's, a
    /// question asked again).
    pub fn answer_owner(
        &mut self,
        id: i64,
        answer: &OwnerAnswer,
        via: &str,
        start: bool,
    ) -> Result<Answered> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let releasing = matches!(answer, OwnerAnswer::Release(_));
            if releasing && cur.status == Status::AwaitingOwner {
                return Err(Error::invalid(format!(
                    "item {id} waits on the owner's answer to a question, not for a go-ahead: \
                     pick an alternative, or say what the owner wants instead"
                )));
            }
            if releasing && !cur.waits_for_owner_release() {
                return Err(Error::invalid(format!(
                    "item {id} is {}: only an item the owner told to wait (blocked by an \
                     alternative that keeps it waiting) is released",
                    cur.status
                )));
            }
            if !releasing && cur.waits_for_owner_release() {
                return Err(Error::invalid(format!(
                    "item {id} waits because the owner told it to: it has no alternatives left; \
                     the owner's go-ahead releases it (nomd answer {id} --release, Release on \
                     nomd web, or set_status open with answer alone)"
                )));
            }
            if !releasing && cur.status != Status::AwaitingOwner {
                return Err(Error::invalid(format!(
                    "item {id} is {}: it is not waiting on the owner",
                    cur.status
                )));
            }
            let question = cur.blocked_reason.clone().unwrap_or_default();
            let today: String = w
                .conn
                .query_row("SELECT strftime('%Y-%m-%d','now')", [], |r| r.get(0))?;
            // The wait an alternative that defers the item leaves (#595):
            // what was picked, and what the owner added when it fits on the
            // line.
            let mut wait = None;
            let section = match answer {
                // The go-ahead on what waited (#664): what it waited on,
                // which the release clears, stays in the body with it.
                OwnerAnswer::Release(more) => {
                    let more = clean_opt(more.as_deref());
                    secrets::refuse_opt("the answer", more)?;
                    let mut s = format!("Released by the owner ({today}, {via}) from: {question}");
                    if let Some(more) = more {
                        s.push_str(&format!("\n{more}"));
                    }
                    s
                }
                _ => format!(
                    "Owner's answer ({today}, {via}) to: {question}\n{}",
                    owner_said(&cur, answer, &today, &mut wait)?
                ),
            };
            let body = match cur.body.as_deref().map(str::trim_end) {
                Some(b) if !b.is_empty() => format!("{b}\n\n{section}"),
                _ => section,
            };
            let (to, claim) = match (&wait, start) {
                (Some(_), _) => (Status::Blocked, ClaimTo::Release),
                (None, true) => (Status::InProgress, ClaimTo::To(w.actor.holder())),
                (None, false) => (Status::Open, ClaimTo::Release),
            };
            let (status, _) = w.change_status(
                id,
                to,
                StatusChange {
                    reason: wait.as_deref(),
                    body: Some(body),
                    claim,
                    over_claim: true,
                    owner_wait: wait.is_some(),
                    ..StatusChange::default()
                },
            )?;
            let waiting: Vec<i64> = w
                .conn
                .prepare(
                    "SELECT l.dst_id FROM links l JOIN items d ON d.id = l.dst_id
                      WHERE l.src_id = ?1 AND l.kind = 'blocks'
                        AND d.status NOT IN ('done','discarded')
                      ORDER BY l.dst_id",
                )?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Answered { status, waiting })
        })
    }

    /// Items waiting on the owner (#554), most urgent first: for the web
    /// page and the lists that show them.
    pub fn awaiting_owner(&self) -> Result<Vec<Item>> {
        self.list_items(&ItemFilter {
            statuses: vec![Status::AwaitingOwner],
            ..ItemFilter::default()
        })
    }

    /// Items the owner told to wait (#595), each waiting for their
    /// go-ahead (#664, [`Item::waits_for_owner_release`]), most urgent
    /// first: for the web page and `nomd answer`, which release them.
    pub fn owner_waits(&self) -> Result<Vec<Item>> {
        Ok(self
            .list_items(&ItemFilter {
                statuses: vec![Status::Blocked],
                ..ItemFilter::default()
            })?
            .into_iter()
            .filter(Item::waits_for_owner_release)
            .collect())
    }

    /// The items the actor's session left waiting on the owner since its
    /// last Stop hook (#554, decision #591), still waiting: the Stop hook
    /// names them to the owner, so a question asked in a turn is not lost
    /// in the conversation's scroll. A subagent's count (it shares the
    /// session). None without a session.
    pub fn asked_since_stop(&self) -> Result<Vec<Item>> {
        let Some(session) = self.actor.session_id else {
            return Ok(Vec::new());
        };
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT DISTINCT CAST(e.target_id AS INTEGER) FROM events e
                  WHERE e.target_type = 'item' AND e.field = 'status'
                    AND e.new_value = 'awaiting_owner' AND e.reverted_at IS NULL
                    AND e.session_id = ?1
                    AND e.id > COALESCE((SELECT MAX(c.seen_event) FROM calls c
                                          WHERE c.session_id = ?1 AND c.via = 'hook'
                                            AND c.name = 'Stop'), 0)
                  ORDER BY 1",
            )?
            .query_map([session], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut asked = Vec::new();
        for id in ids {
            let item = get_item(&self.conn, id)?;
            if item.status == Status::AwaitingOwner {
                asked.push(item);
            }
        }
        Ok(asked)
    }

    /// Releases a claim. With `by`, only that holder's claim is released
    /// (or, for a session's main conversation, one of its subagents').
    pub fn release(&mut self, id: i64, by: Option<&str>) -> Result<()> {
        self.write(|w| {
            let cur = get_item(w.conn, id)?;
            let Some(holder) = cur.claimed_by.as_deref() else {
                return Err(Error::invalid(format!("item {id} is not claimed")));
            };
            if let Some(by) = by.map(str::trim)
                && by != holder
                && holder.split_once('/').is_none_or(|(s, _)| s != by)
            {
                return Err(Error::invalid(format!(
                    "item {id} is claimed by {holder}, not {by}"
                )));
            }
            w.conn.execute(
                &format!(
                    "UPDATE items SET claimed_by = NULL, claimed_at = NULL, updated_at = {NOW}
                     WHERE id = ?1"
                ),
                [id],
            )?;
            w.event(
                "item",
                &id.to_string(),
                "update",
                Some("claimed_by"),
                Some(holder),
                None,
            )
        })
    }

    /// Releases `holder`'s claim on item `id` for nomd, as the end of its
    /// session would have ([`Writer::release_claim`], #338): `verify --fix`
    /// on a claim whose session ended. Not registered as a write of the
    /// branch it runs on, which it does not write.
    pub(crate) fn release_for_upkeep(&mut self, id: i64, holder: &str) -> Result<()> {
        self.write_with(false, |w| w.release_claim(id, holder).map(|_| ()))
    }

    /// Removes `src related dst` for nomd, while `dst related src` is there
    /// to say the same: `verify --fix` on a pair made both ways round
    /// (#331). Nothing to do if either is already gone.
    ///
    /// Not a write of the branch it runs on (#780), as
    /// [`Store::release_for_upkeep`]. It is recorded on the branch whose
    /// pending work the link that stays is, so that a discard of it, which
    /// takes that one off, puts this one back; otherwise on the branch
    /// whose pending work this one is, whose discard sees it come and go;
    /// otherwise on the base.
    pub(crate) fn unlink_twin_for_upkeep(&mut self, src: i64, dst: i64) -> Result<()> {
        self.write_with(false, |w| w.unlink_twin(src, dst))
    }

    /// Returns whether the reference is new.
    pub fn add_ref(&mut self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.add_ref(id, kind, value)
        })
    }

    /// Moves a file reference to the file's new path (#197, a rename):
    /// the new one added, the old one removed, both in the history.
    pub fn move_file_ref(&mut self, id: i64, from: &str, to: &str) -> Result<()> {
        self.write(|w| {
            w.add_ref(id, RefKind::File, to)?;
            w.remove_ref(id, RefKind::File, from)?;
            Ok(())
        })
    }

    /// Returns whether the item had the reference; the removal goes to the
    /// history like any other change.
    pub fn remove_ref(&mut self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.remove_ref(id, kind, value)
        })
    }

    /// Returns whether the tag is new.
    pub fn add_tag(&mut self, id: i64, tag: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.add_tag(id, tag)
        })
    }

    /// Returns whether the item had the tag. Takes the tag as stored (also
    /// one that is not a topic, from before topics) or a topic's alias.
    pub fn remove_tag(&mut self, id: i64, tag: &str) -> Result<bool> {
        self.write(|w| {
            get_item(w.conn, id)?;
            w.remove_tag(id, tag)
        })
    }

    // ----------------------------------------------------------------- reads

    pub fn get_item(&self, id: i64) -> Result<Item> {
        get_item(&self.conn, id)
    }

    pub fn list_items(&self, filter: &ItemFilter) -> Result<Vec<Item>> {
        let mut clauses: Vec<String> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let placeholders = |vals: Vec<String>, values: &mut Vec<Value>| -> String {
            let start = values.len();
            values.extend(vals.into_iter().map(Value::Text));
            (start + 1..=values.len())
                .map(|n| format!("?{n}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if filter.statuses.is_empty() {
            clauses.push("i.status NOT IN ('done','discarded')".into());
        } else {
            let p = placeholders(
                filter
                    .statuses
                    .iter()
                    .map(|s| s.as_str().to_owned())
                    .collect(),
                &mut values,
            );
            clauses.push(format!("i.status IN ({p})"));
        }
        if !filter.kinds.is_empty() {
            let p = placeholders(
                filter.kinds.iter().map(|k| k.as_str().to_owned()).collect(),
                &mut values,
            );
            clauses.push(format!("i.kind IN ({p})"));
        }
        if !filter.tags.is_empty() {
            clauses.push(self.tag_clause(&filter.tags, filter.all_tags, &mut values)?);
        }
        if !filter.include_archived {
            clauses.push("i.archived = 0".into());
        }
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM items i WHERE {} {ORDER}",
            clauses.join(" AND ")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), item_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// SQL condition on item `i` for a tag filter, its values appended to
    /// `values`: tagged with any of `tags`, or with every one of them if `all`.
    /// Each tag as [`Store::filter_tag`] reads it (an unknown word is
    /// refused); two spellings of one topic count once.
    fn tag_clause(&self, tags: &[String], all: bool, values: &mut Vec<Value>) -> Result<String> {
        let mut names = std::collections::BTreeSet::new();
        for tag in tags {
            names.insert(self.filter_tag(tag)?);
        }
        let wanted = names.len();
        let first = values.len() + 1;
        values.extend(names.into_iter().map(Value::Text));
        let p = (first..=values.len())
            .map(|n| format!("?{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(if all {
            format!(
                "(SELECT COUNT(DISTINCT t.name) FROM tags t \
                 WHERE t.item_id = i.id AND t.name IN ({p})) = {wanted}"
            )
        } else {
            format!("EXISTS (SELECT 1 FROM tags t WHERE t.item_id = i.id AND t.name IN ({p}))")
        })
    }

    /// Tags of every item that has any, by item id, each list sorted.
    pub fn tags_by_item(&self) -> Result<BTreeMap<i64, Vec<String>>> {
        tags_by_item(&self.conn)
    }

    /// The to-do list: what can be started now, the open tasks, debts and
    /// bugs with no open blocker and no open child. Items in progress are
    /// left out: they are started already, and every place that shows the
    /// list shows them in a section of their own (#233).
    pub fn todo(&self) -> Result<Vec<Item>> {
        todo_items(&self.conn)
    }

    /// The tag a filter by `raw` looks for, the same in `ls`, `search`,
    /// `todo` and the web (#259): the topic of a name, alias or another
    /// spelling of a name (plural, accents), or a tag stored outside the
    /// topics (from before them) as written. Any other word is refused,
    /// naming the nearest topics.
    pub fn filter_tag(&self, raw: &str) -> Result<String> {
        crate::topics::resolve_filter(&self.conn, raw)
    }

    /// `items` with any of the topics `tags` (every one with `all`), each
    /// as [`Store::filter_tag`] reads it. No tags: all of them.
    pub fn with_topics(&self, items: Vec<Item>, tags: &[String], all: bool) -> Result<Vec<Item>> {
        with_topics_of(&self.conn, items, tags, all)
    }

    /// The to-do list as `todo` shows it (#167): with `tags`, the items with
    /// any of them (every one with `all_tags`); without, the items of this
    /// worktree's focus ([`Store::focus`]) unless `all_topics`.
    pub fn todo_view(&self, tags: &[String], all_tags: bool, all_topics: bool) -> Result<TodoView> {
        todo_view_of(
            &self.conn,
            self.actor.worktree.as_deref(),
            tags,
            all_tags,
            all_topics,
        )
    }

    /// What `todo` shows before the to-do list (#591), in this order: work
    /// in progress, in review, waiting on the owner, waiting on something
    /// outside; only the statuses that have items. `tags` as `todo` takes
    /// them; the focus does not apply: what is started is shown wherever
    /// it is.
    pub fn work_sections(
        &self,
        tags: &[String],
        all_tags: bool,
    ) -> Result<Vec<(Status, Vec<Item>)>> {
        let mut out = Vec::new();
        for status in [
            Status::InProgress,
            Status::Review,
            Status::AwaitingOwner,
            Status::Blocked,
        ] {
            let items = self.list_items(&ItemFilter {
                statuses: vec![status],
                ..ItemFilter::default()
            })?;
            let items = self.with_topics(items, tags, all_tags)?;
            if !items.is_empty() {
                out.push((status, items));
            }
        }
        Ok(out)
    }

    /// The topics this worktree focuses on (#167): `todo` and the start of
    /// a session list only their items, and say how many are left out.
    /// Empty: no focus. A topic merged since reads as the one it went into
    /// (its alias now); one that no longer names a topic or alias is
    /// dropped.
    pub fn focus(&self) -> Result<Vec<String>> {
        focus_of(&self.conn, self.actor.worktree.as_deref())
    }

    /// The worktrees whose focus leaves item `id` out of the to-do list
    /// as `todo` and `start` without an id read it there (#625): each
    /// with its focus, resolved as [`Store::focus`] reads it (a topic
    /// merged since as the one it went into), when the item has none of
    /// its topics; this worktree first, as `None`, the others by their
    /// root. Empty when no focus leaves it out, which says nothing of
    /// whether it is in the list: that is the list's to say.
    pub fn focus_leaving_out(&self, id: i64) -> Result<Vec<(Option<String>, Vec<String>)>> {
        let item = vec![self.get_item(id)?];
        let here = self.actor.worktree.as_deref().unwrap_or("");
        let mut out = Vec::new();
        for (root, value) in self.focused_worktrees()? {
            let topics = focus_topics(&self.conn, &value);
            if topics.is_empty() || !self.with_topics(item.clone(), &topics, false)?.is_empty() {
                continue;
            }
            if root == here {
                out.insert(0, (None, topics));
            } else if !root.is_empty() {
                out.push((Some(root), topics));
            }
        }
        Ok(out)
    }

    /// Sets this worktree's focus to `topics` (names or aliases); none
    /// clears it. Returns the topics, resolved.
    pub fn set_focus(&mut self, topics: &[String]) -> Result<Vec<String>> {
        let mut names: Vec<String> = Vec::new();
        for t in topics {
            let name = crate::topics::resolve_tag(&self.conn, t)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let key = focus_key(self.actor.worktree.as_deref());
        let old: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [&key], |r| {
                r.get(0)
            })
            .optional()?;
        let new = (!names.is_empty()).then(|| names.join(","));
        if old == new {
            return Ok(names);
        }
        self.write(|w| {
            match &new {
                Some(v) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [&key, v],
                )?,
                None => w.conn.execute("DELETE FROM meta WHERE key = ?1", [&key])?,
            };
            let action = match (&old, &new) {
                (None, _) => "create",
                (_, None) => "delete",
                _ => "update",
            };
            w.event(
                "project",
                "focus",
                action,
                Some(&key),
                old.as_deref(),
                new.as_deref(),
            )
        })?;
        Ok(names)
    }

    /// The worktrees that have a focus (#192): (root, topics as stored).
    pub fn focused_worktrees(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT substr(key, 7), value FROM meta WHERE key LIKE 'focus:%' ORDER BY key",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Moves the focus of worktree `from` (gone) to worktree `to`, or drops
    /// it with `None` (#192). Each key change is an event, as in
    /// [`Store::set_focus`].
    pub fn move_focus(&mut self, from: &str, to: Option<&str>) -> Result<()> {
        let old_key = format!("focus:{from}");
        self.write_with(false, |w| {
            let value: Option<String> = w
                .conn
                .query_row("SELECT value FROM meta WHERE key = ?1", [&old_key], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(value) = value else {
                return Ok(());
            };
            w.conn
                .execute("DELETE FROM meta WHERE key = ?1", [&old_key])?;
            w.event(
                "project",
                "focus",
                "delete",
                Some(&old_key),
                Some(&value),
                None,
            )?;
            if let Some(to) = to {
                let new_key = format!("focus:{to}");
                w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO NOTHING",
                    [&new_key, &value],
                )?;
                w.event(
                    "project",
                    "focus",
                    "create",
                    Some(&new_key),
                    None,
                    Some(&value),
                )?;
            }
            Ok(())
        })
    }

    /// The open tasks, debts and bugs left out of [`Store::todo`] because
    /// they wait on another item: an open blocker or an open child (#120).
    /// Most urgent first, then oldest, like the to-do list. Items in
    /// progress are left out: they are listed as such everywhere.
    pub fn waiting_on_items(&self) -> Result<Vec<Waiting>> {
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM items i
              WHERE i.kind IN ('task','debt','bug')
                AND i.status = 'open'
                AND i.archived = 0
                AND i.id NOT IN (SELECT id FROM todo)
             {ORDER}"
        );
        let items = {
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map([], item_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        items
            .into_iter()
            .map(|item| {
                let (blockers, children) = waits_on(&self.conn, item.id)?;
                Ok(Waiting {
                    blockers,
                    children,
                    item,
                })
            })
            .collect()
    }

    pub fn show(&self, id: i64) -> Result<ItemDetail> {
        let item = get_item(&self.conn, id)?;

        let children = {
            let sql = format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.parent_id = ?1 {ORDER}");
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map([id], item_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let links = {
            let mut stmt = self.conn.prepare(
                "SELECT l.kind, 1, l.dst_id, i.title, i.status, i.kind
                   FROM links l JOIN items i ON i.id = l.dst_id WHERE l.src_id = ?1
                 UNION ALL
                 SELECT l.kind, 0, l.src_id, i.title, i.status, i.kind
                   FROM links l JOIN items i ON i.id = l.src_id WHERE l.dst_id = ?1
                 ORDER BY 1, 3",
            )?;
            stmt.query_map([id], |r| {
                Ok(LinkInfo {
                    kind: r.get(0)?,
                    outgoing: r.get(1)?,
                    other_id: r.get(2)?,
                    other_kind: r.get(5)?,
                    other_title: r.get(3)?,
                    other_status: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let refs = {
            let mut stmt = self
                .conn
                .prepare("SELECT kind, value FROM refs WHERE item_id = ?1 ORDER BY kind, value")?;
            stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let tags = {
            let mut stmt = self
                .conn
                .prepare("SELECT name FROM tags WHERE item_id = ?1 ORDER BY name")?;
            stmt.query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        Ok(ItemDetail {
            item,
            children,
            links,
            refs,
            tags,
            events: self.item_events(id)?,
            returns: self.return_records(id)?,
        })
    }

    /// Events about the item and its links, refs and tags, oldest first.
    pub fn item_events(&self, id: i64) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, target_type, target_id, action, field, old_value, new_value,
                    session_id, branch, at, reverted_at
               FROM events
              WHERE (target_type = 'item' AND target_id = ?1)
                 OR (target_type IN ('ref','tag') AND target_id LIKE ?1 || ':%')
                 OR (target_type = 'link'
                     AND (target_id LIKE ?1 || ':%' OR target_id LIKE '%:' || ?1 || ':%'))
              ORDER BY id",
        )?;
        let rows = stmt.query_map([id.to_string()], |r| {
            Ok(Event {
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
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The items that entered one of `topics` (names as stored) in the
    /// events after `after` up to `upto`, created in it or tagged later,
    /// and are still in it: each once, in order, with the event it entered
    /// by (#497). In a session, what this conversation tagged itself is
    /// left out; its subagents' and other sessions' come.
    pub fn entered_topics(
        &self,
        topics: &[String],
        after: i64,
        upto: i64,
    ) -> Result<Vec<(i64, Item)>> {
        let found: Vec<(i64, i64, String)> = self
            .conn
            .prepare(
                "SELECT e.id, t.item_id, t.name
                   FROM events e JOIN tags t ON e.target_id = t.item_id || ':' || t.name
                  WHERE e.id > ?1 AND e.id <= ?2
                    AND e.target_type = 'tag' AND e.action = 'create'
                    AND e.reverted_at IS NULL
                    AND NOT (?3 IS NOT NULL AND e.session_id IS ?3 AND e.agent IS ?4)
                  ORDER BY e.id",
            )?
            .query_map(
                params![after, upto, self.actor.session_id, self.actor.agent],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        let mut entered: Vec<(i64, Item)> = Vec::new();
        for (event, id, topic) in found {
            if topics.contains(&topic) && entered.iter().all(|(_, i)| i.id != id) {
                entered.push((event, get_item(&self.conn, id)?));
            }
        }
        Ok(entered)
    }

    /// Full-text search over title, body and resolution (#288), most
    /// relevant first.
    /// Includes closed and archived items.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_tagged(query, &[], false, limit)
    }

    /// [`Store::search`] over the items tagged with any of `tags` (topics or
    /// their aliases), or with every one of them if `all`. Empty `tags`:
    /// every item.
    pub fn search_tagged(
        &self,
        query: &str,
        tags: &[String],
        all: bool,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let Some(q) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let mut values = vec![Value::Text(q), Value::Integer(limit as i64)];
        let tag_clause = if tags.is_empty() {
            String::new()
        } else {
            format!("AND {}", self.tag_clause(tags, all, &mut values)?)
        };
        let sql = format!(
            "SELECT {ITEM_COLUMNS}, bm25(items_fts, 10.0, 1.0) AS rank
               FROM items_fts JOIN items i ON i.id = items_fts.rowid
              WHERE items_fts MATCH ?1 {tag_clause}
              ORDER BY rank, i.id
              LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |r| {
            Ok(SearchHit {
                item: item_from_row(r)?,
                score: -r.get::<_, f64>(ITEM_COLUMN_COUNT)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Live items of `kind` whose text is close to `title` and `body`
    /// (#237): the candidates for "this is already recorded, complement it"
    /// when an item is created. Close in words only, most alike first, at
    /// most `max`; a judge decides whether one is the same subject. Live:
    /// not archived, not discarded, and work not done. An item shares at
    /// least three of the new one's terms (one common word is not a
    /// subject), its title counting ten times its body.
    pub fn similar_items(
        &self,
        kind: Kind,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        self.alike(&[kind], false, title, body, exclude, max)
    }

    /// The id of the newest item, 0 when there is none: an item with a
    /// higher one was created since (#617; items are never deleted).
    pub fn last_item(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT coalesce(max(id), 0) FROM items", [], |r| r.get(0))?)
    }

    /// Items of any kind whose text is close to `title` and `body`, the
    /// candidates for a `related` link when an item is created (#238):
    /// done work included (a bug bears on the task that built what
    /// breaks), discarded and archived items left out. Close in words as
    /// [`Store::similar_items`]; a judge decides whether one bears on it.
    pub fn related_items(
        &self,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        self.alike(&[], true, title, body, exclude, max)
    }

    /// Live items of `kinds` whose text is close to `title` and `body`:
    /// what a new decision or note (decisions and notes) or a new rule
    /// (decisions) may diverge from or contradict (#494, #515). Close in
    /// words as [`Store::similar_items`]; a judge decides whether one
    /// contradicts it.
    pub fn conflict_items(
        &self,
        kinds: &[Kind],
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        self.alike(kinds, false, title, body, exclude, max)
    }

    /// Active rules whose text is close to `title` and `body`, most alike
    /// first, at most `max`: the rules a new decision, note or rule may
    /// contradict (#494, #515). A rule shares at least three of the new text's terms, as an
    /// item does in [`Store::similar_items`].
    pub fn conflict_rules(&self, title: &str, body: Option<&str>, max: usize) -> Result<Vec<Rule>> {
        let terms = terms(&format!("{title} {}", body.unwrap_or("")), SIMILAR_TERMS);
        let Some(q) = any_of(&terms) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT r.id, r.search_text
               FROM rules_fts JOIN rules r ON r.id = rules_fts.rowid
              WHERE rules_fts MATCH ?1 AND r.active = 1
              ORDER BY bm25(rules_fts), r.id
              LIMIT ?2",
        )?;
        let hits = stmt
            .query_map(params![q, SIMILAR_CANDIDATES as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for (id, text) in hits {
            let words: std::collections::HashSet<&str> = text.split(' ').collect();
            let shared = terms.iter().filter(|t| words.contains(t.as_str())).count();
            if shared >= SIMILAR_MIN_TERMS.min(terms.len()) {
                out.push(self.conn.query_row(
                    &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
                    [id],
                    rule_from_row,
                )?);
                if out.len() == max {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Items `text` cites as `#N` and `before` did not, that item `id` has
    /// no link with (#239): the links an agent means and leaves out. A
    /// citation names what the text is about, so a link is likely; the
    /// agent decides. Left out: `id` itself, ids that are no item,
    /// discarded items, `id`'s parent and children (already tied), items
    /// linked to it in either direction.
    pub fn unlinked_citations(&self, id: i64, text: &str, before: &str) -> Result<Vec<Item>> {
        let old = crate::context::cited_ids(before);
        let me = self.get_item(id)?;
        let mut out = Vec::new();
        for n in crate::context::cited_ids(text) {
            if n == id || old.contains(&n) || me.parent_id == Some(n) {
                continue;
            }
            let found: Option<Item> = self
                .conn
                .query_row(
                    &format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.id = ?1"),
                    [n],
                    item_from_row,
                )
                .optional()?;
            let Some(item) = found else { continue };
            if item.status == Status::Discarded || item.parent_id == Some(id) {
                continue;
            }
            let linked: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM links WHERE (src_id = ?1 AND dst_id = ?2) \
                 OR (src_id = ?2 AND dst_id = ?1))",
                params![id, n],
                |r| r.get(0),
            )?;
            if !linked {
                out.push(item);
            }
        }
        Ok(out)
    }

    /// Every live item whose title, body or resolution cites `#N` with no
    /// link, with the items it cites ([`Store::unlinked_citations`]), in id
    /// order: the review of what was written before the creation pointed
    /// it out (#240). `only`: just that item. Live: not archived, not
    /// discarded. A pair that cites itself both ways comes once, under the
    /// first item: one link settles it.
    pub fn citations_without_links(&self, only: Option<i64>) -> Result<Vec<(Item, Vec<Item>)>> {
        let ids: Vec<i64> = match only {
            Some(id) => vec![self.get_item(id)?.id],
            None => {
                let mut stmt = self.conn.prepare(
                    "SELECT id FROM items WHERE NOT archived AND status <> 'discarded' ORDER BY id",
                )?;
                stmt.query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            }
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            let item = self.get_item(id)?;
            let text = format!(
                "{}\n{}\n{}",
                item.title,
                item.body.as_deref().unwrap_or(""),
                item.resolution.as_deref().unwrap_or("")
            );
            let cited: Vec<Item> = self
                .unlinked_citations(id, &text, "")?
                .into_iter()
                .filter(|c| seen.insert((id.min(c.id), id.max(c.id))))
                .collect();
            if !cited.is_empty() {
                out.push((item, cited));
            }
        }
        Ok(out)
    }

    /// Items of `kinds` (any kind when empty) close in words to `title`
    /// and `body`, for [`Store::similar_items`] and its siblings.
    fn alike(
        &self,
        kinds: &[Kind],
        done_too: bool,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<SearchHit>> {
        let terms = terms(&format!("{title} {}", body.unwrap_or("")), SIMILAR_TERMS);
        let Some(q) = any_of(&terms) else {
            return Ok(Vec::new());
        };
        // The kinds are this crate's own names, never input.
        let kind_clause = if kinds.is_empty() {
            String::new()
        } else {
            let names: Vec<String> = kinds.iter().map(|k| format!("'{}'", k.as_str())).collect();
            format!("AND i.kind IN ({})", names.join(", "))
        };
        let sql = format!(
            "SELECT {ITEM_COLUMNS}, bm25(items_fts, 10.0, 1.0) AS rank,
                    i.search_title || ' ' || coalesce(i.search_body, '')
               FROM items_fts JOIN items i ON i.id = items_fts.rowid
              WHERE items_fts MATCH ?1 {kind_clause} AND i.id <> ?2
                AND NOT i.archived AND i.status <> 'discarded'
                AND (?4 OR i.status <> 'done')
              ORDER BY rank, i.id
              LIMIT ?3"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![q, exclude.unwrap_or(0), SIMILAR_CANDIDATES as i64, done_too],
            |r| {
                Ok((
                    SearchHit {
                        item: item_from_row(r)?,
                        score: -r.get::<_, f64>(ITEM_COLUMN_COUNT)?,
                    },
                    r.get::<_, String>(ITEM_COLUMN_COUNT + 1)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (hit, text) = row?;
            let words: std::collections::HashSet<&str> = text.split(' ').collect();
            let shared = terms.iter().filter(|t| words.contains(t.as_str())).count();
            if shared >= SIMILAR_MIN_TERMS.min(terms.len()) {
                out.push(hit);
                if out.len() == max {
                    break;
                }
            }
        }
        Ok(out)
    }
}

/// The value of `key` in `meta`, if any.
fn meta_value(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// The brief and, below it, the objective under [`objective_heading`]
/// (#668), as the start of a session and `todo` show them: one text, the
/// `project` piece. `None` when there is neither.
pub(crate) fn project_text(conn: &Connection) -> Result<Option<String>> {
    let brief = meta_value(conn, "brief")?;
    let Some(objective) = meta_value(conn, "objective")? else {
        return Ok(brief);
    };
    let above = brief.map(|b| format!("{b}\n\n")).unwrap_or_default();
    let heading = objective_heading(&objective);
    Ok(Some(format!("{above}{heading}\n{objective}")))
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

    /// Refuses the write (its transaction rolls back) if rule `id` has a
    /// command trigger and does not fit alone in what a command brings,
    /// [`COMMAND_BUDGET`](crate::context::COMMAND_BUDGET): before the
    /// command it would only ever come as its index line (#251). `what`
    /// names the rule in the error.
    pub(crate) fn rule_fits_command(&self, id: i64, what: &str) -> Result<()> {
        let r = self.conn.query_row(
            &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
            [id],
            rule_from_row,
        )?;
        fits_command(&r, what)
    }

    /// Inserts item `new` with its creation event, references and tags:
    /// `title`, `body` and `due` as they are stored, already checked
    /// ([`Store::check_new_item`]). Returns its id.
    fn insert_item(
        &self,
        new: &NewItem,
        title: &str,
        body: Option<&str>,
        due: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO items(kind, title, body, priority, parent_id, permanent,
                               origin_branch, search_title, search_body, due, every)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                new.kind,
                title,
                body,
                new.priority,
                new.parent_id,
                new.permanent,
                self.actor.branch,
                search_text(title),
                search_body(body, None),
                due,
                new.every,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.event("item", &id.to_string(), "create", None, None, Some(title))?;
        for (kind, value) in &new.refs {
            self.add_ref(id, *kind, value)?;
        }
        for tag in &new.tags {
            self.add_tag(id, tag)?;
        }
        Ok(id)
    }

    /// Puts question `q` about item `id` to the owner (#668): a task that
    /// waits on them (`awaiting_owner`, its reason the question, its
    /// alternatives the choices), with `priority` and `tags`, linked to the
    /// item as related. Returns the task's id.
    pub(crate) fn put_owner_question(
        &self,
        id: i64,
        priority: u8,
        tags: Vec<String>,
        q: OwnerQuestion,
    ) -> Result<i64> {
        check_choices(&q.choices)?;
        let title = clean_title(&q.title)?;
        let body = clean_opt(Some(&q.body));
        secrets::refuse("the title", title)?;
        secrets::refuse_opt("the body", body)?;
        let mut asking = NewItem::new(Kind::Task, title);
        asking.priority = priority;
        asking.tags = tags;
        let task = self.insert_item(&asking, title, body, None)?;
        self.conn.execute(
            "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
            params![task, id, LinkKind::Related],
        )?;
        self.event(
            "link",
            &link_id(task, LinkKind::Related, id),
            "create",
            None,
            None,
            None,
        )?;
        self.change_status(
            task,
            Status::AwaitingOwner,
            StatusChange {
                reason: Some(&q.question),
                choices: Choice::stored(&q.choices),
                ..StatusChange::default()
            },
        )?;
        Ok(task)
    }

    pub(crate) fn event(
        &self,
        target_type: &str,
        target_id: &str,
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
                target_id,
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

    /// Releases every claim held by `holder`, and by its subagents
    /// (`holder/…`) when it is a session: at the end of that session or
    /// subagent. Signed by no session nor subagent (#285): nomd lets the
    /// claims go, no conversation worked by it. Signed by whoever ends the
    /// session (itself at SessionEnd, or the session whose start closes it
    /// when it died), they counted as that one's writes: an item it changed
    /// in its draft, and a handoff the Stop hook asked for again.
    ///
    /// Each event's old value is the holder the item had, a subagent's
    /// included (#324): the history says who held it.
    pub(crate) fn release_claims(&self, holder: &str) -> Result<()> {
        let claimed: Vec<(i64, String)> = self
            .conn
            .prepare(
                "SELECT id, claimed_by FROM items
                  WHERE claimed_by = ?1 OR claimed_by LIKE ?1 || '/%'",
            )?
            .query_map([holder], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (item, held_by) in claimed {
            self.release_claim(item, &held_by)?;
        }
        Ok(())
    }

    /// Releases the claim `held_by` has on `item` for nomd: at the end of
    /// a session or subagent ([`Writer::release_claims`]), or when verify
    /// finds its session over. False if `held_by` no longer holds it.
    ///
    /// Signed by no session nor subagent (#285), and not on the branch the
    /// command runs on (#338): nomd's upkeep is no branch's work. Recorded
    /// there, it made a branch already merged or discarded active again (a
    /// session that ends on it after the merge), and on an active branch it
    /// was pending work, whose discard put back the claim of a session that
    /// is over. It goes where the claim stands ([`Writer::claim_branch`]).
    pub(crate) fn release_claim(&self, item: i64, held_by: &str) -> Result<bool> {
        let n = self.conn.execute(
            &format!(
                "UPDATE items SET claimed_by = NULL, claimed_at = NULL, updated_at = {NOW}
                  WHERE id = ?1 AND claimed_by = ?2"
            ),
            params![item, held_by],
        )?;
        if n == 0 {
            return Ok(false);
        }
        let upkeep = Actor {
            session_id: None,
            agent: None,
            branch: self.claim_branch(item, held_by)?,
            ..self.actor.clone()
        };
        Writer {
            conn: self.conn,
            actor: &upkeep,
        }
        .event(
            "item",
            &item.to_string(),
            "update",
            Some("claimed_by"),
            Some(held_by),
            None,
        )?;
        Ok(true)
    }

    /// The branch nomd's release of `held_by`'s claim on `item` is
    /// recorded on (#338): the branch whose pending work the claim is (the
    /// last event on the claim set it there, the branch is active and the
    /// event came after its last resolution), so that a discard of it sees
    /// the claim come and go, neither putting it back nor taking the
    /// release for a change made elsewhere. Otherwise the claim is
    /// definitive, and so is its release: the base (no branch while the
    /// base is unknown).
    fn claim_branch(&self, item: i64, held_by: &str) -> Result<Option<String>> {
        let set: Option<i64> = self
            .conn
            .query_row(
                "SELECT e.id FROM events e
                  WHERE e.id = (SELECT max(x.id) FROM events x
                                 WHERE x.target_type = 'item' AND x.target_id = ?1
                                   AND x.field = 'claimed_by' AND x.reverted_at IS NULL)
                    AND e.new_value = ?2",
                params![item.to_string(), secrets::mask(held_by)],
                |r| r.get(0),
            )
            .optional()?;
        match self.pending_branch(set)? {
            Some(branch) => Ok(Some(branch)),
            None => Ok(base_branch_of(self.conn)?),
        }
    }

    /// The branch whose pending work `event` is: active, not the base, and
    /// last resolved before it.
    fn pending_branch(&self, event: Option<i64>) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT b.name FROM events e JOIN branches b ON b.name = e.branch
                      WHERE e.id = ?1 AND b.state = 'active' AND e.id > {}
                        AND b.name IS NOT (SELECT value FROM meta WHERE key = 'base_branch')",
                    crate::branch::resolved_mark("b.name")
                ),
                [event],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The branch whose pending work the link `src related dst` is, by the
    /// last event on it.
    fn related_branch(&self, src: i64, dst: i64) -> Result<Option<String>> {
        let made: Option<i64> = self.conn.query_row(
            "SELECT max(id) FROM events
              WHERE target_type = 'link' AND target_id = ?1 AND reverted_at IS NULL",
            [link_id(src, LinkKind::Related, dst)],
            |r| r.get(0),
        )?;
        self.pending_branch(made)
    }

    /// See [`Store::unlink_twin_for_upkeep`].
    fn unlink_twin(&self, src: i64, dst: i64) -> Result<()> {
        let n = self.conn.execute(
            "DELETE FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3
                AND EXISTS (SELECT 1 FROM links m
                             WHERE m.src_id = ?2 AND m.dst_id = ?1 AND m.kind = ?3)",
            params![src, dst, LinkKind::Related],
        )?;
        if n == 0 {
            return Ok(());
        }
        let branch = match self.related_branch(dst, src)? {
            Some(branch) => Some(branch),
            None => match self.related_branch(src, dst)? {
                Some(branch) => Some(branch),
                None => base_branch_of(self.conn)?,
            },
        };
        let upkeep = Actor {
            session_id: None,
            agent: None,
            branch,
            ..self.actor.clone()
        };
        Writer {
            conn: self.conn,
            actor: &upkeep,
        }
        .event(
            "link",
            &link_id(src, LinkKind::Related, dst),
            "delete",
            None,
            None,
            None,
        )
    }

    /// `field` must be a fixed column name, never user input.
    fn set_field(
        &self,
        id: i64,
        field: &'static str,
        value: &dyn ToSql,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE items SET {field} = ?1 WHERE id = ?2"),
            params![value, id],
        )?;
        self.event("item", &id.to_string(), "update", Some(field), old, new)
    }

    /// Moves the due date of `cur`, a recurring item just reviewed, by its
    /// period until it is after today (local date): a late review keeps
    /// the schedule (#122). Returns the new date; `updated_at` is the
    /// caller's.
    fn review(&self, id: i64, cur: &Item) -> Result<String> {
        let (Some(due), Some(every)) = (cur.due.as_deref(), cur.every) else {
            return Err(Error::invalid(format!(
                "#{id} is not recurring (no due date with a period): \
                 set it done, or give it a new due date"
            )));
        };
        // NULL past the year 9999, SQLite's last (#328).
        let next: Option<String> = self.conn.query_row(
            "SELECT date(?1, '+' || (?2 * MAX(1, CAST((julianday(date('now', 'localtime'))
                                                      - julianday(?1)) / ?2 AS INTEGER) + 1))
                             || ' days')",
            params![due, every],
            |r| r.get(0),
        )?;
        let Some(next) = next else {
            return Err(Error::invalid(format!(
                "#{id}: due {due}, every {every} days, the next date is past the year 9999: \
                 give it another due date or a shorter period (every, up to {MAX_EVERY})"
            )));
        };
        self.set_field(id, "due", &next, Some(due), Some(&next))?;
        Ok(next)
    }

    fn touch(&self, id: i64) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE items SET updated_at = {NOW} WHERE id = ?1"),
            [id],
        )?;
        Ok(())
    }

    /// Returns whether the reference is new.
    fn add_ref(&self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        let value = checked_reference(value)?;
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO refs(item_id, kind, value) VALUES (?1, ?2, ?3)",
            params![id, kind, value],
        )?;
        if n == 1 {
            self.event(
                "ref",
                &format!("{id}:{kind}:{value}"),
                "create",
                None,
                None,
                Some(value),
            )?;
        }
        Ok(n == 1)
    }

    /// Returns whether the item had the reference. One with a secret, stored
    /// before they were refused (#325), goes to the history masked, in the
    /// event's target too.
    fn remove_ref(&self, id: i64, kind: RefKind, value: &str) -> Result<bool> {
        let value = value.trim();
        let n = self.conn.execute(
            "DELETE FROM refs WHERE item_id = ?1 AND kind = ?2 AND value = ?3",
            params![id, kind, value],
        )?;
        if n == 1 {
            self.event(
                "ref",
                &format!("{id}:{kind}:{}", secrets::mask(value)),
                "delete",
                None,
                Some(value),
                None,
            )?;
        }
        Ok(n == 1)
    }

    /// Returns whether the tag is new. A tag is a topic of the project
    /// (or one of its aliases, stored as the topic): see `topics`.
    fn add_tag(&self, id: i64, tag: &str) -> Result<bool> {
        if tag.trim().is_empty() {
            return Err(Error::invalid("tag is empty"));
        }
        let tag = crate::topics::resolve_tag(self.conn, tag)?;
        let tag = tag.as_str();
        let (has, count): (bool, i64) = self.conn.query_row(
            "SELECT coalesce(max(name = ?2), 0), count(*) FROM tags WHERE item_id = ?1",
            params![id, tag],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !has && count as usize >= crate::topics::MAX_TAGS_PER_ITEM {
            return Err(Error::invalid(format!(
                "#{id} already has {} topics: an item is about one to {} subjects",
                count,
                crate::topics::MAX_TAGS_PER_ITEM
            )));
        }
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO tags(item_id, name) VALUES (?1, ?2)",
            params![id, tag],
        )?;
        if n == 1 {
            self.event(
                "tag",
                &format!("{id}:{tag}"),
                "create",
                None,
                None,
                Some(tag),
            )?;
        }
        Ok(n == 1)
    }

    fn remove_tag(&self, id: i64, tag: &str) -> Result<bool> {
        let raw = tag.trim();
        let stored: Vec<String> = self
            .conn
            .prepare("SELECT name FROM tags WHERE item_id = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let slug = crate::topics::slug(raw);
        let name = match stored.iter().find(|s| *s == raw || **s == slug) {
            Some(s) => s.clone(),
            // An alias or another spelling of a topic the item has.
            None => match crate::topics::resolve_tag(self.conn, raw) {
                Ok(t) if stored.contains(&t) => t,
                _ => return Ok(false),
            },
        };
        self.conn.execute(
            "DELETE FROM tags WHERE item_id = ?1 AND name = ?2",
            params![id, name],
        )?;
        self.event(
            "tag",
            &format!("{id}:{name}"),
            "delete",
            None,
            Some(&name),
            None,
        )?;
        Ok(true)
    }
}

/// The topics of a focus as stored (`value`, names or aliases separated
/// by commas), resolved, each once ([`Store::focus`]): a topic merged
/// since is an alias of the one it went into, and reads as that one; a
/// word that no longer names a topic or alias (an alias removed since) is
/// dropped.
fn focus_topics(conn: &Connection, value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in value.split(',').filter(|t| !t.is_empty()) {
        if let Ok(name) = crate::topics::resolve_tag(conn, t)
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    out
}

/// The `meta` key of the focus of the worktree whose root is `worktree`.
fn focus_key(worktree: Option<&str>) -> String {
    format!("focus:{}", worktree.unwrap_or(""))
}

/// [`Store::focus`] on `conn`, for the worktree whose root is `worktree`.
fn focus_of(conn: &Connection, worktree: Option<&str>) -> Result<Vec<String>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [focus_key(worktree)],
            |r| r.get(0),
        )
        .optional()?;
    Ok(focus_topics(conn, value.as_deref().unwrap_or("")))
}

/// [`Store::tags_by_item`] on `conn`.
fn tags_by_item(conn: &Connection) -> Result<BTreeMap<i64, Vec<String>>> {
    let mut out: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut stmt = conn.prepare("SELECT item_id, name FROM tags ORDER BY item_id, name")?;
    for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (id, name): (i64, String) = row?;
        out.entry(id).or_default().push(name);
    }
    Ok(out)
}

/// [`Store::todo`] on `conn`.
fn todo_items(conn: &Connection) -> Result<Vec<Item>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM todo i WHERE i.status = 'open' {ORDER}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], item_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// [`Store::with_topics`] on `conn`.
fn with_topics_of(
    conn: &Connection,
    items: Vec<Item>,
    tags: &[String],
    all: bool,
) -> Result<Vec<Item>> {
    if tags.is_empty() {
        return Ok(items);
    }
    let want: Vec<String> = tags
        .iter()
        .map(|t| crate::topics::resolve_filter(conn, t))
        .collect::<Result<_>>()?;
    let by_item = tags_by_item(conn)?;
    Ok(items
        .into_iter()
        .filter(|i| {
            let has = by_item.get(&i.id).map_or(&[][..], Vec::as_slice);
            if all {
                want.iter().all(|w| has.contains(w))
            } else {
                want.iter().any(|w| has.contains(w))
            }
        })
        .collect())
}

/// [`Store::todo_view`] on `conn`, with the focus of the worktree whose
/// root is `worktree`: on the store's connection to show it, in a write's
/// transaction to start its first item ([`Store::start_next`]).
fn todo_view_of(
    conn: &Connection,
    worktree: Option<&str>,
    tags: &[String],
    all_tags: bool,
    all_topics: bool,
) -> Result<TodoView> {
    let todo = todo_items(conn)?;
    if !tags.is_empty() {
        return Ok(TodoView {
            items: with_topics_of(conn, todo, tags, all_tags)?,
            focus: Vec::new(),
            outside: 0,
        });
    }
    let focus = if all_topics {
        Vec::new()
    } else {
        focus_of(conn, worktree)?
    };
    let total = todo.len();
    let items = with_topics_of(conn, todo, &focus, false)?;
    let outside = total - items.len();
    Ok(TodoView {
        items,
        focus,
        outside,
    })
}

/// The claim holder `by` names, trimmed; refused empty.
fn holder_given(by: &str) -> Result<&str> {
    let by = by.trim();
    if by.is_empty() {
        return Err(Error::invalid("claim holder is empty"));
    }
    Ok(by)
}

/// The session whose conversation the claim holder `holder` is
/// (`session-N`, `session-N/<agent>`: [`conversation_holder`]); `None` for
/// another holder (`cli`, a name given).
fn holder_session(holder: &str) -> Option<i64> {
    holder
        .strip_prefix("session-")?
        .split('/')
        .next()?
        .parse()
        .ok()
}

/// Refuses the claim of item `id` for `holder` when it is a conversation of
/// a session that has ended (#644): its end released its claims, and none
/// would release this one, which would keep the item from every later
/// conversation until `verify --fix`. Read in the transaction that writes
/// the claim, after the one that ends the session or before it, which then
/// releases the claim: an MCP server that comes to a session as its last
/// server ends it never holds an item for it.
fn refuse_ended_holder(conn: &Connection, id: i64, holder: &str) -> Result<()> {
    let Some(session) = holder_session(holder) else {
        return Ok(());
    };
    let ended: Option<Option<String>> = conn
        .query_row(
            "SELECT ended_at FROM sessions WHERE id = ?1",
            [session],
            |r| r.get(0),
        )
        .optional()?;
    match ended {
        Some(Some(_)) => Err(Error::invalid(format!(
            "item {id} is not claimed for {holder}: session {session} has ended, and its end \
             released its claims; none would release this one. Nothing was written"
        ))),
        _ => Ok(()),
    }
}

/// Why [`Store::start_next`] found nothing to start in `view`, the list
/// read with `tags` (every one with `all_tags`). The refusal names the
/// filter: an empty list in it is not an empty to-do list.
fn nothing_to_do(view: &TodoView, tags: &[String], all_tags: bool) -> Error {
    use std::fmt::Write as _;
    let mut msg = String::from("nothing to do");
    if !tags.is_empty() {
        let every = if all_tags { ", every one" } else { "" };
        let _ = write!(msg, " in the topics given ({}{every})", tags.join(", "));
    } else if !view.focus.is_empty() {
        let _ = write!(msg, " in this worktree's focus ({})", view.focus.join(", "));
    }
    msg.push_str(": the to-do list is empty");
    if !tags.is_empty() || !view.focus.is_empty() {
        msg.push_str(" there");
    }
    msg.push_str(", or other sessions hold what is in it");
    if view.outside > 0 {
        let _ = write!(
            msg,
            "; outside the focus: {} more (start with all topics takes from them)",
            view.outside
        );
    }
    Error::invalid(msg)
}

impl Writer<'_> {
    /// [`Store::claim`] in the write's transaction, for `by` already
    /// trimmed and not empty: [`Store::start_next`] reads the list and
    /// claims its first item under one lock.
    fn claim(&self, id: i64, by: &str) -> Result<()> {
        // A claim keeps one session on a piece of work (#46): tasks, bugs
        // and debts. Decisions and notes are knowledge, not worked on
        // (#214): a claim would only keep others from superseding or
        // closing them.
        let before = get_item(self.conn, id)?;
        let kind = before.kind;
        if before.status == Status::Review && before.claimed_by.as_deref() != Some(by) {
            return Err(Error::invalid(format!(
                "item {id} is in review: start it with review to review it (another \
                 conversation than the one that submitted it)"
            )));
        }
        if !matches!(kind, Kind::Task | Kind::Bug | Kind::Debt) {
            return Err(Error::invalid(format!(
                "item {id} is a {kind}: decisions and notes are not claimed, only tasks, bugs \
                 and debts. show it to read it with its links; update_item to change it"
            )));
        }
        // A claim is held on started work only (audit of 10/12/2026):
        // claiming what is open starts it, unless it waits on another.
        if before.status == Status::Open && before.claimed_by.is_none() {
            waiting_error(self.conn, id)?;
        }
        refuse_ended_holder(self.conn, id, by)?;
        let n = self.conn.execute(
            &format!(
                "UPDATE items SET claimed_by = ?1, claimed_at = {NOW}, updated_at = {NOW},
                        status = CASE status WHEN 'open' THEN 'in_progress' ELSE status END
                 WHERE id = ?2 AND claimed_by IS NULL
                   AND status NOT IN ('done','discarded')"
            ),
            params![by, id],
        )?;
        if n == 1 {
            if before.status == Status::Open {
                self.event(
                    "item",
                    &id.to_string(),
                    "update",
                    Some("status"),
                    Some("open"),
                    Some("in_progress"),
                )?;
            }
            return self.event(
                "item",
                &id.to_string(),
                "update",
                Some("claimed_by"),
                None,
                Some(by),
            );
        }
        let cur = get_item(self.conn, id)?;
        match cur.claimed_by.as_deref() {
            Some(holder) if holder == by => Ok(()),
            // A subagent works for its session's main conversation: the
            // main one's claim covers it (#150).
            Some(holder) if by.split_once('/').is_some_and(|(s, _)| s == holder) => Ok(()),
            // The main conversation takes back its own subagent's claim.
            Some(holder) if holder.split_once('/').is_some_and(|(s, _)| s == by) => {
                self.conn.execute(
                    &format!("UPDATE items SET claimed_by = ?1, updated_at = {NOW} WHERE id = ?2"),
                    params![by, id],
                )?;
                self.event(
                    "item",
                    &id.to_string(),
                    "update",
                    Some("claimed_by"),
                    Some(holder),
                    Some(by),
                )
            }
            Some(holder) => Err(Error::invalid(format!(
                "item {id} is claimed by {holder} (to know when it closes, leave `nomd watch \
                 --item {id}` running in the background)"
            ))),
            None => Err(Error::invalid(format!("item {id} is {}", cur.status))),
        }
    }

    /// [`Store::start_review`] of item `id` in the write's transaction:
    /// claims work in review for `by` (trimmed) to review it, unless `by`
    /// submitted it or another conversation holds it.
    fn take_review(&self, id: i64, by: &str) -> Result<()> {
        let cur = get_item(self.conn, id)?;
        if cur.status != Status::Review {
            return Err(Error::invalid(format!(
                "item {id} is {}, not in review: start it without review to work on it",
                cur.status
            )));
        }
        if submitted_by(self.conn, id, by)? {
            return Err(Error::invalid(format!(
                "#{id} was submitted for review by this conversation: another one \
                 reviews it (a reviewer subagent, or another session), or the owner"
            )));
        }
        refuse_ended_holder(self.conn, id, by)?;
        let n = self.conn.execute(
            &format!(
                "UPDATE items SET claimed_by = ?1, claimed_at = {NOW}, updated_at = {NOW}
                  WHERE id = ?2 AND status = 'review' AND claimed_by IS NULL"
            ),
            params![by, id],
        )?;
        if n == 1 {
            return self.event(
                "item",
                &id.to_string(),
                "update",
                Some("claimed_by"),
                None,
                Some(by),
            );
        }
        match get_item(self.conn, id)?.claimed_by.as_deref() {
            Some(h) if h == by => Ok(()),
            Some(h) => Err(Error::invalid(format!(
                "item {id} is claimed by {h}: another conversation is reviewing it"
            ))),
            None => Err(Error::invalid(format!("item {id} is no longer in review"))),
        }
    }
}

/// What item `id` waits on: the tasks, bugs and debts, neither done nor
/// discarded, that block it and the ones under it (#230, #323: a decision
/// or note holds, it does not pend, so it neither blocks nor keeps open
/// what it is under).
fn waits_on(conn: &Connection, id: i64) -> Result<(Vec<i64>, Vec<i64>)> {
    let ids = |sql: &str| -> Result<Vec<i64>> {
        let mut stmt = conn.prepare_cached(sql)?;
        Ok(stmt
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    };
    Ok((
        ids("SELECT b.id FROM links l JOIN items b ON b.id = l.src_id
              WHERE l.dst_id = ?1 AND l.kind = 'blocks'
                AND b.kind IN ('task','bug','debt')
                AND b.status NOT IN ('done','discarded')
              ORDER BY b.id")?,
        ids("SELECT id FROM items
              WHERE parent_id = ?1 AND kind IN ('task','bug','debt')
                AND status NOT IN ('done','discarded')
              ORDER BY id")?,
    ))
}

/// What keeps item `id` from starting, said as `start` refuses it (`it
/// waits on #3; open work under it: #8`), or `None` when nothing does.
pub(crate) fn waiting_reason(conn: &Connection, id: i64) -> Result<Option<String>> {
    let (blockers, children) = waits_on(conn, id)?;
    if blockers.is_empty() && children.is_empty() {
        return Ok(None);
    }
    let list = |v: &[i64]| {
        v.iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if !blockers.is_empty() {
        parts.push(format!("it waits on {}", list(&blockers)));
    }
    if !children.is_empty() {
        parts.push(format!("open work under it: {}", list(&children)));
    }
    Ok(Some(parts.join("; ")))
}

/// Refuses to start work that waits on another item (audit of
/// 10/12/2026): the same test as the to-do list.
fn waiting_error(conn: &Connection, id: i64) -> Result<()> {
    match waiting_reason(conn, id)? {
        None => Ok(()),
        Some(why) => Err(Error::invalid(format!(
            "item {id} cannot start: {why}. Those come first"
        ))),
    }
}

/// The parent of a new item of `kind`: it exists, and new work does not go
/// under closed work. A note or decision on closed work is fine (#230): it
/// holds, it does not reopen anything.
fn check_parent(conn: &Connection, kind: Kind, parent: i64) -> Result<()> {
    let p = get_item(conn, parent)?;
    if p.status.is_closed() && kind.is_work() {
        return Err(Error::invalid(format!(
            "parent item {parent} is {}",
            p.status
        )));
    }
    Ok(())
}

/// A due date as stored: a real calendar day written `YYYY-MM-DD`.
fn check_due(conn: &Connection, due: &str) -> Result<String> {
    let due = due.trim();
    let ok: bool = conn.query_row("SELECT date(?1) IS ?1", [due], |r| r.get(0))?;
    if ok {
        Ok(due.to_owned())
    } else {
        Err(Error::invalid(format!(
            "due date {due:?}: write a calendar day as YYYY-MM-DD"
        )))
    }
}

/// The longest period of a recurring item, in days (ten years): more is a
/// typing mistake, such as a date in the period's place (#328).
const MAX_EVERY: i64 = 3650;

/// A period needs a due date to move, and is a number of days from 1 to
/// [`MAX_EVERY`].
fn check_every(due: Option<&str>, every: Option<i64>) -> Result<()> {
    match every {
        Some(n) if n <= 0 => Err(Error::invalid(format!(
            "every {n}: the period is a number of days, 1 or more"
        ))),
        Some(n) if n > MAX_EVERY => Err(Error::invalid(format!(
            "every {n}: the period is a number of days, up to {MAX_EVERY}"
        ))),
        Some(_) if due.is_none() => Err(Error::invalid(
            "every needs a due date: the first day it is due",
        )),
        _ => Ok(()),
    }
}

pub(crate) fn get_item(conn: &Connection, id: i64) -> Result<Item> {
    conn.query_row(
        &format!("SELECT {ITEM_COLUMNS} FROM items i WHERE i.id = ?1"),
        [id],
        item_from_row,
    )
    .optional()?
    .ok_or(Error::NotFound(id))
}

pub(crate) fn item_from_row(r: &Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        kind: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        status: r.get(4)?,
        blocked_reason: r.get(5)?,
        priority: r.get(6)?,
        parent_id: r.get(7)?,
        archived: r.get(8)?,
        permanent: r.get(9)?,
        origin_branch: r.get(10)?,
        claimed_by: r.get(11)?,
        claimed_at: r.get(12)?,
        created_at: r.get(13)?,
        updated_at: r.get(14)?,
        closed_at: r.get(15)?,
        due: r.get(16)?,
        every: r.get(17)?,
        resolution: r.get(18)?,
        review_note: r.get(19)?,
        choices: Choice::parse(r.get::<_, Option<String>>(20)?.as_deref()),
        owner_wait: r.get(21)?,
        pending_on: r
            .get::<_, Option<String>>(22)?
            .map(|s| s.split(',').map(str::to_owned).collect())
            .unwrap_or_default(),
        unapproved: r.get(23)?,
    })
}

/// Would `src blocks dst` close a cycle? True when `src` is reachable from
/// `dst` through existing `blocks` links. (SQLite does not allow `WITH`
/// inside triggers, so this check lives here.)
pub(crate) fn blocks_cycle(conn: &Connection, src: i64, dst: i64) -> Result<bool> {
    Ok(conn.query_row(
        "WITH RECURSIVE down(id) AS (
             SELECT ?1
             UNION
             SELECT l.dst_id FROM links l JOIN down d ON l.src_id = d.id
              WHERE l.kind = 'blocks')
         SELECT EXISTS (SELECT 1 FROM down WHERE id = ?2)",
        params![dst, src],
        |r| r.get(0),
    )?)
}

/// Can the existing item `id` move under `parent`? The parent must exist
/// and must not close a cycle: `id` is neither `parent` nor one of its
/// ancestors. (SQLite does not allow `WITH` inside triggers, so this check
/// lives here.) Shared by `update_item` and the restore of a discard
/// (#268), which puts back an earlier parent that a change elsewhere may
/// have turned into a cycle. A new item's parent is `check_parent`.
pub(crate) fn check_reparent(conn: &Connection, id: i64, parent: i64) -> Result<()> {
    get_item(conn, parent)?;
    let cycle: bool = conn.query_row(
        "WITH RECURSIVE up(id) AS (
             SELECT ?1
             UNION
             SELECT i.parent_id FROM items i JOIN up ON i.id = up.id
              WHERE i.parent_id IS NOT NULL)
         SELECT EXISTS (SELECT 1 FROM up WHERE id = ?2)",
        params![parent, id],
        |r| r.get(0),
    )?;
    if cycle {
        return Err(Error::invalid(format!(
            "item {parent} is {id} or a descendant of it: parent cycle"
        )));
    }
    Ok(())
}

pub(crate) fn link_id(src: i64, kind: LinkKind, dst: i64) -> String {
    format!("{src}:{dst}:{kind}")
}

/// The title, without the spaces around it: refused empty or with a line
/// break inside (#363). It is shown on its item's line in every list of
/// one line per item (`ls`, `todo`, the children in `show`, the start's
/// lists and index), where what follows a break would read as another
/// entry or a section of nomd's own.
pub(crate) fn clean_title(title: &str) -> Result<&str> {
    let t = title.trim();
    if t.is_empty() {
        Err(Error::invalid("title is empty"))
    } else if t.contains(crate::render::is_line_break) {
        Err(Error::invalid(
            "the title has a line break: a title is one line, shown on its item's line in \
             the lists. Put the rest in the body",
        ))
    } else {
        Ok(t)
    }
}

/// The reason of a wait is refused with a line break inside (#363), as a
/// title is: it is shown after the title, on the item's line.
fn check_reason(reason: &str) -> Result<()> {
    if reason.contains(crate::render::is_line_break) {
        return Err(Error::invalid(
            "the reason has a line break: the reason of a wait is one line, shown after the \
             title on its item's line in the lists",
        ));
    }
    Ok(())
}

pub(crate) fn clean_opt(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

/// Refused when another session is working on `cur` (#224): its status is
/// not changed from here. A subagent goes with its session; a person (no
/// session) may. The owner's answer is the owner's, and does not ask.
fn held_elsewhere(actor: &Actor, cur: &Item) -> Result<()> {
    if let (Some(sid), Some(holder)) = (actor.session_id, cur.claimed_by.as_deref())
        && holder.split('/').next() != Some(session_holder(sid).as_str())
    {
        let id = cur.id;
        return Err(Error::invalid(format!(
            "item {id} is claimed by {holder}: another session is working on it. \
             Leave its status to that session, or, if it is gone, release the \
             claim first (nomd release {id})"
        )));
    }
    Ok(())
}

/// The message refusing a return from review without what is missing.
fn return_without_reason(id: i64) -> Error {
    Error::invalid(format!(
        "#{id} is in review: to return it, say in reason what the review found missing; to \
         approve it, set it done with a summary of what was checked"
    ))
}

/// The item a link says is replaced: the superseded one, or the duplicate.
pub(crate) fn replaced_by_link(src: i64, kind: LinkKind, dst: i64) -> Option<i64> {
    match kind {
        LinkKind::Supersedes => Some(dst),
        LinkKind::Duplicates => Some(src),
        LinkKind::Blocks | LinkKind::Related => None,
    }
}

/// Refuses a link whose replaced item is still open (rule 5 of #228).
pub(crate) fn replaced_is_closed(
    conn: &Connection,
    src: i64,
    kind: LinkKind,
    dst: i64,
) -> Result<()> {
    if let Some(r) = replaced_by_link(src, kind, dst)
        && !get_item(conn, r)?.status.is_closed()
    {
        return Err(Error::invalid(format!(
            "#{r} is still open: what is {} is closed first (discard it, or \
             close it as done), then linked",
            if kind == LinkKind::Supersedes {
                "superseded"
            } else {
                "a duplicate"
            }
        )));
    }
    Ok(())
}

/// Whether the link is there the other way round: `dst <kind> src`.
pub(crate) fn mirrored(conn: &Connection, src: i64, kind: LinkKind, dst: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM links WHERE src_id = ?1 AND dst_id = ?2 AND kind = ?3)",
        params![dst, src, kind],
        |r| r.get(0),
    )?)
}

/// Refuses a link already there the other way round (#331): `related` has no
/// direction, so it would be the same link twice, and two items cannot each
/// replace the other. For `blocks` it is a cycle, which [`blocks_cycle`] finds.
pub(crate) fn not_mirrored(conn: &Connection, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
    if kind == LinkKind::Blocks || !mirrored(conn, src, kind, dst)? {
        return Ok(());
    }
    Err(Error::invalid(if kind == LinkKind::Related {
        format!(
            "#{src} and #{dst} are already linked (#{dst} related #{src}): related has no \
             direction, one link is enough"
        )
    } else {
        format!(
            "#{dst} {kind} #{src} already, and the two cannot hold both ways: if that one is \
             wrong, remove it first (link with remove; nomd unlink)"
        )
    }))
}

/// The links that say item `id` is replaced by another, as (src, kind, dst).
pub(crate) fn replacing_links(conn: &Connection, id: i64) -> Result<Vec<(i64, LinkKind, i64)>> {
    Ok(conn
        .prepare(
            "SELECT src_id, kind, dst_id FROM links
              WHERE (kind = 'supersedes' AND dst_id = ?1)
                 OR (kind = 'duplicates' AND src_id = ?1)
              ORDER BY src_id, dst_id",
        )?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The refusal to reopen item `id` while `links` say it is replaced (#322).
/// The trigger `items_replaced_stays_closed` holds it in the database.
pub(crate) fn stays_replaced(id: i64, links: &[(i64, LinkKind, i64)]) -> Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = links
        .iter()
        .map(|(src, kind, dst)| format!("#{src} {kind} #{dst}"))
        .collect();
    Err(Error::invalid(format!(
        "#{id} is replaced by another item ({}), and what is replaced stays closed: to reopen \
         it, remove the link first (link with remove; nomd unlink)",
        list.join(", ")
    )))
}

impl Writer<'_> {
    /// [`Store::link`] in the write's transaction.
    pub(crate) fn link(&self, src: i64, kind: LinkKind, dst: i64) -> Result<()> {
        if src == dst {
            return Err(Error::invalid("an item cannot be linked to itself"));
        }
        let w = self;
        let from = get_item(w.conn, src)?;
        get_item(w.conn, dst)?;
        // Only work blocks work (#323): a decision or note holds while
        // it is open and never finishes, so the work after it would
        // never start. The to-do list does not count one either.
        if kind == LinkKind::Blocks && !from.kind.is_work() {
            return Err(Error::invalid(format!(
                "#{src} is a {}: it holds while open and never finishes, so it blocks \
                 nothing. Link it as related; work that waits on a choice is blocked by \
                 the task that makes it",
                from.kind
            )));
        }
        not_mirrored(w.conn, src, kind, dst)?;
        // What is replaced is closed first (audit of 10/12/2026).
        replaced_is_closed(w.conn, src, kind, dst)?;
        if kind == LinkKind::Blocks && blocks_cycle(w.conn, src, dst)? {
            return Err(Error::invalid(format!(
                "{dst} already blocks {src} (directly or transitively): cycle"
            )));
        }
        let n = w.conn.execute(
            "INSERT OR IGNORE INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
            params![src, dst, kind],
        )?;
        if n == 0 {
            return Err(Error::invalid(format!(
                "link {src} {kind} {dst} already exists"
            )));
        }
        w.event("link", &link_id(src, kind, dst), "create", None, None, None)
    }

    /// Links the notes a piece of work recorded to it, as related, in the
    /// write that closes it or submits it for review: a refusal leaves the
    /// status as it was too.
    fn link_notes(&self, id: i64, notes: &[i64]) -> Result<()> {
        for n in notes {
            if !links_between(self.conn, id, *n)? {
                self.link(id, LinkKind::Related, *n)?;
            }
        }
        Ok(())
    }

    /// [`Store::change_status`] in the write's transaction: the item is
    /// read under its lock, as the write finds it.
    pub(crate) fn change_status(
        &self,
        id: i64,
        status: Status,
        ch: StatusChange<'_>,
    ) -> Result<(Status, ReturnedPriority)> {
        let w = self;
        let reason = clean_opt(ch.reason);
        secrets::refuse_opt("the reason", reason)?;
        let cur = get_item(w.conn, id)?;
        // Out of review, back to the work: the reason is what the
        // review found missing (#553), kept apart from a wait's.
        let returning =
            cur.status == Status::Review && matches!(status, Status::InProgress | Status::Open);
        // The priority of what is left goes with a return (#659), read
        // here, under the write lock: the item may have left review.
        match &ch.priority {
            Some(ReturnPriority::Given(_)) if !returning => {
                return Err(Error::invalid(format!(
                    "#{id} is {}, not in review: a priority goes with a status change only \
                     returning work from review (in_progress or open, with what is missing in \
                     reason); to change it otherwise, update_item with priority (nomd update \
                     {id} --priority N)",
                    cur.status
                )));
            }
            // Checked in review, it left review meanwhile (#691): while
            // Jev read it, or before the write.
            Some(p) if !returning => {
                let when = match p {
                    ReturnPriority::Judged(_) => {
                        "while the judge read it for the priority of what is left"
                    }
                    _ => "before the return was written",
                };
                return Err(Error::invalid(format!(
                    "#{id} is {} now, not in review: it left review {when}; nothing changed",
                    cur.status
                )));
            }
            _ => {}
        }
        // In review again, but not in the submission the return was
        // checked on (#691): returned by someone else and submitted again
        // while the judge read it.
        if let Some(checked) = ch.submission
            && returning
            && submission(w.conn, id)? != checked
        {
            return Err(Error::invalid(format!(
                "#{id} left review and was submitted again after this return was checked (while \
                 the judge read it for the priority of what is left): what this review found \
                 missing is of the submission before; nothing changed. Review the new one, and \
                 return it if something is still missing"
            )));
        }
        // Checked as no return, it is one now (#691): submitted after the
        // check, it would go back without the judge.
        if ch.not_returning && returning {
            return Err(Error::invalid(format!(
                "#{id} was submitted for review after this change was checked: it would return \
                 it from review without the judge's pick for the priority of what is left; \
                 nothing changed. Try again: returning it from review takes what the review \
                 found missing in reason"
            )));
        }
        let wait = match (status.has_reason(), reason) {
            (true, Some(r)) => Some(r),
            (true, None) if status == Status::Blocked => {
                return Err(Error::invalid(
                    "status blocked requires a reason (what it is waiting on); \
                     blocking by another item is a `blocks` link",
                ));
            }
            (true, None) => {
                return Err(Error::invalid(
                    "status awaiting_owner requires a reason: the question for the owner, \
                     in one line (the alternatives go in choices)",
                ));
            }
            (false, None) => None,
            (false, Some(_)) if returning || status == Status::Discarded => None,
            (false, Some(_)) => {
                return Err(Error::invalid(
                    "a reason is only accepted with status blocked, awaiting_owner or \
                     discarded, or to return work from review to in_progress or open",
                ));
            }
        };
        // A reason out of place is told as such, line break or not.
        if let Some(r) = reason {
            check_reason(r)?;
        }
        if returning && reason.is_none() {
            return Err(return_without_reason(id));
        }
        let choices = if status == Status::AwaitingOwner {
            ch.choices.clone()
        } else {
            None
        };
        let stored_choices = Choice::stored(&cur.choices);
        if cur.status == status
            && cur.blocked_reason.as_deref() == wait
            && stored_choices == choices
            && ch.body.is_none()
            && (status != Status::Discarded
                || reason.is_none()
                || cur.review_note.as_deref() == reason)
        {
            return Err(Error::invalid(format!("item {id} is already {status}")));
        }
        // Knowledge holds or not (audit of 10/12/2026): never worked on.
        if !cur.kind.is_work() && !matches!(status, Status::Open | Status::Discarded) {
            return Err(Error::invalid(format!(
                "item {id} is a {}: a decision or note is open while it holds and \
                 discarded when it no longer does (it is never {status})",
                cur.kind
            )));
        }
        if cur.status.is_closed() && !status.is_closed() {
            stays_replaced(id, &replacing_links(w.conn, id)?)?;
        }
        // Out of review: approved, returned, put to the owner or
        // discarded (#553).
        if cur.status == Status::Review
            && !matches!(
                status,
                Status::Done
                    | Status::InProgress
                    | Status::Open
                    | Status::AwaitingOwner
                    | Status::Discarded
            )
        {
            return Err(Error::invalid(format!(
                "#{id} is in review: approve it (done, with what was checked), return it \
                 (in_progress or open, with what is missing in reason), put a question to \
                 the owner (awaiting_owner) or discard it"
            )));
        }
        // Returned with in_progress, work goes back to the main
        // conversation that submitted it while that one is open;
        // otherwise (a subagent's work, #625), when it waits on another
        // item, and whenever it is returned with open, to open.
        let mut status = status;
        let mut claim = ch.claim.clone();
        if returning {
            let back = submitter(w.conn, id)?
                .and_then(|s| returned_to(w.conn, &s).transpose())
                .transpose()?;
            match back {
                Some(holder)
                    if status == Status::InProgress && waiting_reason(w.conn, id)?.is_none() =>
                {
                    claim = ClaimTo::To(holder);
                }
                _ => status = Status::Open,
            }
        }
        if status == Status::InProgress && cur.status != Status::InProgress {
            waiting_error(w.conn, id)?;
        }
        if !ch.over_claim {
            held_elsewhere(w.actor, &cur)?;
        }
        let closed_at = match (cur.status.is_closed(), status.is_closed()) {
            (true, true) => "closed_at",
            (false, true) => NOW,
            (_, false) => "NULL",
        };
        // A claim is held on started work only: in progress, waiting,
        // in review (the reviewer's) or waiting on the owner.
        let holds = cur.kind.is_work() && status.holds_claim();
        let (release, take) = match &claim {
            ClaimTo::Default => (
                cur.claimed_by.is_some() && !holds,
                // Work in progress has someone working on it (#225):
                // whoever moves it there, when no one holds it.
                (status == Status::InProgress && cur.kind.is_work() && cur.claimed_by.is_none())
                    .then(|| w.actor.holder()),
            ),
            ClaimTo::Release => (cur.claimed_by.is_some(), None),
            ClaimTo::To(h) if cur.claimed_by.as_deref() == Some(h.as_str()) => (false, None),
            ClaimTo::To(h) => (cur.claimed_by.is_some(), Some(h.clone())),
        };
        if let Some(h) = &take {
            refuse_ended_holder(w.conn, id, h)?;
        }
        let claimed_by = match (&take, release) {
            (Some(h), _) => Some(h.clone()),
            (None, true) => None,
            (None, false) => cur.claimed_by.clone(),
        };
        let claimed_at = match (&take, &claimed_by) {
            (Some(_), _) => NOW,
            (None, None) => "NULL",
            (None, Some(_)) => "claimed_at",
        };
        let unarchive = !status.is_closed() && cur.archived;
        let resolution = ch.resolution.or(cur.resolution.as_deref());
        // What the review found missing stays until the work is
        // submitted again, or closed. Why an item was discarded (#711)
        // stays, in the same field, until it is something else; discarded
        // again with no reason keeps it.
        let review_note = if returning || (status == Status::Discarded && reason.is_some()) {
            reason
        } else if status != cur.status
            && (cur.status == Status::Discarded
                || matches!(status, Status::Review | Status::Done | Status::Discarded))
        {
            None
        } else {
            cur.review_note.as_deref()
        };
        let body = ch.body.as_deref().or(cur.body.as_deref());
        // The priority of what is left, and who decided it (#691): given
        // with the return, Jev's pick of the item as it is now, or kept.
        let (priority, by) = match ch.priority {
            Some(ReturnPriority::Given(p)) => (p, PriorityBy::Given),
            Some(ReturnPriority::Judged(j)) if j.read_as(&cur) => {
                (j.priority, PriorityBy::Jev(j.probability))
            }
            Some(ReturnPriority::Judged(_)) => (
                cur.priority,
                PriorityBy::Kept(Some(CHANGED_WHILE_READ.to_owned())),
            ),
            // Why, as the history keeps it: one line, its secrets masked
            // (it may quote a judge's error, and the judge's answer).
            Some(ReturnPriority::Kept(why)) => (
                cur.priority,
                PriorityBy::Kept(why.as_deref().and_then(kept_why)),
            ),
            None => (cur.priority, PriorityBy::Kept(None)),
        };
        check_priority(priority)?;
        // The mark of the owner's wait (#664) goes with the wait the
        // answer leaves, and off with any other change.
        let owner_wait = ch.owner_wait && status == Status::Blocked;
        // The resolution is searched with the body (#288).
        let indexed =
            (ch.body.is_some() || ch.resolution.is_some()).then(|| search_body(body, resolution));
        // Done without the review its kind requires: an import closing
        // what a file checks as done is not work done now.
        if ch.unreviewed {
            w.conn.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('unreviewed', '1')",
                [],
            )?;
        }
        let indexed_sql = if indexed.is_some() {
            ", search_body = ?11"
        } else {
            ""
        };
        let sql = format!(
            "UPDATE items SET status = ?1, blocked_reason = ?2, closed_at = {closed_at}, \
             updated_at = {NOW}, claimed_by = ?3, claimed_at = {claimed_at}, archived = ?4, \
             resolution = ?5, review_note = ?6, choices = ?7, body = ?8, \
             priority = ?9, owner_wait = {}{indexed_sql} WHERE id = ?10",
            u8::from(owner_wait)
        );
        let archived = cur.archived && !unarchive;
        match &indexed {
            Some(b) => w.conn.execute(
                &sql,
                params![
                    status,
                    wait,
                    claimed_by,
                    archived,
                    resolution,
                    review_note,
                    choices,
                    body,
                    priority,
                    id,
                    b
                ],
            )?,
            None => w.conn.execute(
                &sql,
                params![
                    status,
                    wait,
                    claimed_by,
                    archived,
                    resolution,
                    review_note,
                    choices,
                    body,
                    priority,
                    id
                ],
            )?,
        };
        if ch.unreviewed {
            w.conn
                .execute("DELETE FROM meta WHERE key = 'unreviewed'", [])?;
        }

        let sid = id.to_string();
        let field = |name: &str, old: Option<&str>, new: Option<&str>| -> Result<()> {
            if old != new {
                w.event("item", &sid, "update", Some(name), old, new)?;
            }
            Ok(())
        };
        field("status", Some(cur.status.as_str()), Some(status.as_str()))?;
        // What a return did to the priority (#659), the one it found and
        // the one it left, recorded by the return itself under its status
        // event (a return always changes the status, from review): the
        // history cannot tell its own change of the priority from one the
        // same actor makes right after it, and `returned_priority` reads
        // it here.
        // Who decided it too (#691), with Jev's probability or why no one
        // did.
        if returning {
            let (decided_by, probability, why) = match &by {
                PriorityBy::Given => ("given", None, None),
                PriorityBy::Jev(p) => ("jev", Some(*p), None),
                PriorityBy::Kept(why) => ("kept", None, why.as_deref()),
            };
            w.conn.execute(
                "INSERT INTO review_returns(event, priority_before, priority_given, decided_by,
                                            probability, why)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    w.conn.last_insert_rowid(),
                    cur.priority,
                    priority,
                    decided_by,
                    probability,
                    why
                ],
            )?;
        }
        // The priority a return gives right after its status, in the
        // same write.
        field(
            "priority",
            Some(&cur.priority.to_string()),
            Some(&priority.to_string()),
        )?;
        field("blocked_reason", cur.blocked_reason.as_deref(), wait)?;
        field("choices", stored_choices.as_deref(), choices.as_deref())?;
        field(
            "owner_wait",
            Some(flag(cur.owner_wait)),
            Some(flag(owner_wait)),
        )?;
        field(
            "claimed_by",
            cur.claimed_by.as_deref(),
            claimed_by.as_deref(),
        )?;
        if unarchive {
            field("archived", Some("1"), Some("0"))?;
        }
        field("resolution", cur.resolution.as_deref(), resolution)?;
        field("review_note", cur.review_note.as_deref(), review_note)?;
        field("body", cur.body.as_deref(), body)?;
        Ok((
            status,
            ReturnedPriority {
                before: cur.priority,
                given: priority,
                by: returning.then_some(by),
            },
        ))
    }
}

/// What goes with a change of status, written with it
/// ([`Store::apply_status`]).
#[derive(Debug, Default)]
pub(crate) struct StatusChange<'a> {
    /// The reason: of a wait (`blocked`), the question for the owner
    /// (`awaiting_owner`), or what a review found missing (returning work
    /// from `review`).
    pub(crate) reason: Option<&'a str>,
    /// The new resolution; the item's stays without one.
    pub(crate) resolution: Option<&'a str>,
    /// `items.choices` with `awaiting_owner` ([`Choice::stored`]).
    pub(crate) choices: Option<String>,
    /// The new body; the item's stays without one.
    pub(crate) body: Option<String>,
    /// What a return from review leaves to the priority (#659, #691):
    /// only returning work; without it, a return keeps the item's, no one
    /// having decided ([`ReturnPriority::Kept`] with no reason).
    pub(crate) priority: Option<ReturnPriority>,
    /// The submission a return was checked on ([`Store::return_checked`],
    /// #691): refused for an item submitted again since.
    pub(crate) submission: Option<i64>,
    /// Checked as no return from review ([`Store::set_status_not_returning`],
    /// #691): refused for an item that is in review now.
    pub(crate) not_returning: bool,
    pub(crate) claim: ClaimTo,
    /// The owner's answer: the claim of another session does not stop it.
    pub(crate) over_claim: bool,
    /// Left blocked by the owner's choice to wait (#664,
    /// [`Item::owner_wait`]): only the answer that picked an alternative
    /// deferring the item. Any other change takes the mark off.
    pub(crate) owner_wait: bool,
    /// Done without the review the kind requires (an import).
    pub(crate) unreviewed: bool,
}

/// Where the claim goes with a change of status.
#[derive(Debug, Default, Clone)]
pub(crate) enum ClaimTo {
    /// Kept while the status holds one; whoever moves work to in progress
    /// takes it when no one holds it.
    #[default]
    Default,
    /// Let go.
    Release,
    /// To this holder.
    To(String),
}

/// What [`Store::answer_owner`] left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    /// Open, or in progress for whoever recorded the answer; blocked when
    /// the owner picked an alternative that defers it (#595).
    pub status: Status,
    /// Open work the item blocks: it starts when the item is done.
    pub waiting: Vec<i64>,
}

/// The priority a return from review leaves to what is left
/// ([`Store::return_review`], #691).
#[derive(Debug, Clone, PartialEq)]
pub enum ReturnPriority {
    /// Given with the return by whoever returns it: the reviewer
    /// (`priority`, `--priority`) or the owner (`nomd web`).
    Given(u8),
    /// Jev's pick, of the item as it read it (boxed: it holds the item).
    Judged(Box<JudgedPriority>),
    /// None: the item keeps the one it has, and why no one decided when
    /// that is known (no judge, Jev's failure). Recorded in one line, its
    /// secrets masked: it may quote what the judge answered.
    Kept(Option<String>),
}

/// A return from review checked before the judge reads it
/// ([`Store::return_check`], #691).
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnCheck {
    /// The item as the check read it, in review: what the judge reads.
    pub item: Item,
    /// The submission it returns: the event of the item's last change of
    /// status, the one that put it in review ([`submission`]).
    submission: i64,
}

/// Jev's pick of the priority of what is left (#691), and what it read.
#[derive(Debug, Clone, PartialEq)]
pub struct JudgedPriority {
    pub priority: u8,
    /// The probability Jev gave it.
    pub probability: f64,
    /// The item as the judge read it, before the return: a write that
    /// changed its kind, title, body, resolution or priority while it read
    /// makes the pick one of another item, and the return keeps the
    /// priority ([`JudgedPriority::read_as`]).
    pub read: Item,
}

impl JudgedPriority {
    /// Whether the judge read `item` as it is now: its kind, title, body,
    /// what was submitted (the resolution) and priority. A priority another
    /// write gave it meanwhile is someone's decision the pick would undo.
    pub fn read_as(&self, item: &Item) -> bool {
        let r = &self.read;
        (r.kind, &r.title, &r.body, &r.resolution, r.priority)
            == (
                item.kind,
                &item.title,
                &item.body,
                &item.resolution,
                item.priority,
            )
    }
}

/// The columns of `review_returns x` that [`returned_from_row`] reads,
/// first in its query.
const RETURN_COLUMNS: &str =
    "x.priority_before, x.priority_given, x.decided_by, x.probability, x.why";

/// A return's record ([`RETURN_COLUMNS`]); `None` without one (a `LEFT
/// JOIN` that found no row). Who decided it is `None` in a row recorded
/// before schema 36.
fn returned_from_row(r: &Row<'_>) -> rusqlite::Result<Option<ReturnedPriority>> {
    let (Some(before), Some(given)) = (r.get::<_, Option<u8>>(0)?, r.get::<_, Option<u8>>(1)?)
    else {
        return Ok(None);
    };
    let by = match r.get::<_, Option<String>>(2)?.as_deref() {
        Some("given") => Some(PriorityBy::Given),
        // Jev's pick always has its probability (the CHECK of schema 36).
        Some("jev") => Some(PriorityBy::Jev(r.get::<_, f64>(3)?)),
        Some("kept") => Some(PriorityBy::Kept(r.get(4)?)),
        _ => None,
    };
    Ok(Some(ReturnedPriority { before, given, by }))
}

/// Why a return keeps the priority Jev picked: the item it read changed
/// before the write ([`JudgedPriority::read_as`]).
pub const CHANGED_WHILE_READ: &str =
    "Jev's pick was of the item as it was before another write changed it";

/// The submission item `id` is in (#691, [`ReturnCheck`]): the event of
/// its last change of status, the one that put it in review while it is
/// there; 0 with none. Any status change makes another: returned and
/// submitted again, the same text and priority are another submission.
fn submission(conn: &Connection, id: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(id), 0) FROM events
          WHERE target_type = 'item' AND target_id = ?1 AND field = 'status'",
        [id.to_string()],
        |r| r.get(0),
    )?)
}

/// The most characters [`kept_why`] keeps.
const KEPT_WHY_CHARS: usize = 500;

/// Why a return kept the priority, as the record keeps it (#691): one
/// line, with its secrets masked (it may quote what the judge answered,
/// or an error with a key in it), cut, and only its start read (the
/// review of 7c6645a: masking a text of any size takes longer than the
/// text); `None` when nothing is left.
fn kept_why(why: &str) -> Option<String> {
    let why = secrets::mask_cut(why, KEPT_WHY_CHARS);
    (!why.is_empty()).then_some(why)
}

/// `a) label: text`, as an alternative is shown and recorded; one that
/// defers the item says so ([`WAIT_MARK`], #595).
pub fn choice_line(index: usize, c: &Choice) -> String {
    format!("{}) {}", Choice::letter(index), choice_said(c))
}

/// How an alternative that defers the item is marked where it is shown
/// (#595): picked, the item waits, out of the to-do list.
pub const WAIT_MARK: &str = "[keeps it waiting]";

/// `label: text`, and the mark of one that defers the item.
fn choice_said(c: &Choice) -> String {
    let mut said = match &c.text {
        Some(t) => format!("{}: {t}", c.label),
        None => c.label.clone(),
    };
    if c.wait {
        said.push(' ');
        said.push_str(WAIT_MARK);
    }
    said
}

/// What the owner said to the question of `cur`, as its body keeps it
/// ([`Store::answer_owner`]): the alternative picked and what they added,
/// or what they want instead. One that defers the item leaves in `wait`
/// the reason it waits with (#595). A release (#664) answers no question.
fn owner_said(
    cur: &Item,
    answer: &OwnerAnswer,
    today: &str,
    wait: &mut Option<String>,
) -> Result<String> {
    let id = cur.id;
    let options = |cs: &[Choice]| -> String {
        cs.iter()
            .enumerate()
            .map(|(i, c)| choice_line(i, c))
            .collect::<Vec<_>>()
            .join("; ")
    };
    Ok(match answer {
        OwnerAnswer::Choice(i, comment) => {
            let Some(c) = cur.choices.get(*i) else {
                return Err(Error::invalid(format!(
                    "#{id} has no alternative {}: it offers {}",
                    Choice::letter((*i).min(25)),
                    options(&cur.choices)
                )));
            };
            let comment = clean_opt(comment.as_deref());
            secrets::refuse_opt("the answer", comment)?;
            if c.wait {
                let picked = Choice {
                    wait: false,
                    ..c.clone()
                };
                let mut why = format!("{}{today}): {}", Item::OWNER_WAIT, choice_said(&picked));
                if let Some(more) = comment.filter(|m| !m.contains(crate::render::is_line_break)) {
                    why.push_str(&format!("; {more}"));
                }
                // An alternative asked before #614 may read as a secret
                // with its label joined to its text: masked, so that the
                // owner's answer is never refused for it.
                *wait = Some(secrets::mask(&why).into_owned());
            }
            match comment {
                Some(more) => format!("{}\n{more}", choice_line(*i, c)),
                None => choice_line(*i, c),
            }
        }
        OwnerAnswer::Other(text) => {
            let Some(text) = clean_opt(Some(text)) else {
                return Err(Error::invalid(
                    "the answer is empty: pick an alternative, or say what the owner wants \
                     instead",
                ));
            };
            secrets::refuse("the answer", text)?;
            format!(
                "None of the alternatives offered ({}). Instead: {text}",
                options(&cur.choices)
            )
        }
        OwnerAnswer::Release(_) => {
            return Err(Error::invalid(format!(
                "#{id} waits on the owner's answer to a question, not for a go-ahead"
            )));
        }
    })
}

/// Refuses alternatives for the owner that cannot be shown or picked
/// apart: fewer than two or more than [`Choice::MAX`], a blank or long
/// label, a line break or tab, two with one label, a secret (also in the
/// label and the text joined, as the answer keeps them, #614).
fn check_choices(choices: &[Choice]) -> Result<()> {
    if choices.len() < 2 {
        return Err(Error::invalid(
            "awaiting_owner needs the alternatives the owner picks from, at least two, each \
             with a short label and what it means (a go-ahead is yes and no); the owner may \
             still answer something else",
        ));
    }
    if choices.len() > Choice::MAX {
        return Err(Error::invalid(format!(
            "{} alternatives: at most {}, a) to {})",
            choices.len(),
            Choice::MAX,
            Choice::letter(Choice::MAX - 1)
        )));
    }
    let mut seen: Vec<String> = Vec::new();
    for c in choices {
        let label = c.label.trim();
        if label.is_empty() {
            return Err(Error::invalid("an alternative has an empty label"));
        }
        if label.chars().count() > Choice::LABEL_MAX {
            return Err(Error::invalid(format!(
                "the label {label:?} is longer than {} characters: what it means goes in its \
                 text",
                Choice::LABEL_MAX
            )));
        }
        for part in std::iter::once(label).chain(c.text.as_deref()) {
            if part.contains(crate::render::is_line_break) || part.contains('\t') {
                return Err(Error::invalid(format!(
                    "the alternative {label:?} has a line break or a tab: each is one line, \
                     its label and what it means"
                )));
            }
            secrets::refuse("an alternative", part)?;
        }
        // Label and text are kept joined once one is picked, which may
        // read as a secret when neither does (`token`, `release-2026`):
        // refused now, while it can be reworded, not when the owner
        // answers (#614).
        let joined = Choice::new(label, c.text.as_deref().map(|t| t.trim().to_owned()));
        secrets::refuse(
            &format!("the alternative {label:?}, joined to its text as \"label: text\","),
            &choice_said(&joined),
        )?;
        let key = label.to_lowercase();
        if seen.contains(&key) {
            return Err(Error::invalid(format!(
                "two alternatives are labeled {label:?}"
            )));
        }
        seen.push(key);
    }
    // Every answer deferring it is no question (#595).
    if choices.iter().all(|c| c.wait) {
        return Err(Error::invalid(
            "every alternative is marked wait: at least one is to go ahead with the work (to \
             only defer the item, set it blocked with the reason)",
        ));
    }
    Ok(())
}

/// The resolution of finished work (#236): the summary and the notes it
/// leaves (`Notes: #..`), or why none (`No notes: ..`); and the notes.
fn kept_resolution(
    conn: &Connection,
    id: i64,
    summary: &str,
    kept: Option<&Kept>,
) -> Result<(String, Vec<i64>)> {
    match kept {
        None => Err(Error::invalid(KEPT_NEEDED)),
        Some(Kept::Nothing(why)) => {
            let Some(why) = clean_opt(Some(why)) else {
                return Err(Error::invalid(KEPT_NEEDED));
            };
            secrets::refuse("no_notes", why)?;
            Ok((format!("{summary}\n\nNo notes: {why}"), Vec::new()))
        }
        Some(Kept::Notes(ids)) => {
            let ids = checked_notes(conn, id, ids)?;
            if ids.is_empty() {
                return Err(Error::invalid(KEPT_NEEDED));
            }
            let list: Vec<String> = ids.iter().map(|n| format!("#{n}")).collect();
            Ok((format!("{summary}\n\nNotes: {}", list.join(", ")), ids))
        }
    }
}

/// Whether items `a` and `b` are linked, either way, by any link.
fn links_between(conn: &Connection, a: i64, b: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM links WHERE (src_id = ?1 AND dst_id = ?2) \
         OR (src_id = ?2 AND dst_id = ?1))",
        params![a, b],
        |r| r.get(0),
    )?)
}

/// `ids`, sorted and without repeats, refused unless each is a note other
/// than item `id`.
fn checked_notes(conn: &Connection, id: i64, ids: &[i64]) -> Result<Vec<i64>> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    for n in &ids {
        let note = get_item(conn, *n)?;
        if note.kind != Kind::Note || *n == id {
            return Err(Error::invalid(format!(
                "#{n} is a {}, not a note: notes lists the notes recorded from this work \
                 (create_item with kind note)",
                note.kind
            )));
        }
    }
    Ok(ids)
}

/// Who put item `id` in review the last time (#553): the conversation's
/// claim holder, `None` for a person (no session) or work never
/// submitted. A change a branch discard reverted does not count.
fn submitter(conn: &Connection, id: i64) -> Result<Option<String>> {
    let found: Option<(Option<i64>, Option<String>)> = conn
        .query_row(
            "SELECT session_id, agent FROM events
              WHERE target_type = 'item' AND target_id = ?1 AND field = 'status'
                AND new_value = 'review' AND reverted_at IS NULL
              ORDER BY id DESC LIMIT 1",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(found.and_then(|(sid, agent)| sid.map(|s| conversation_holder(s, agent.as_deref()))))
}

/// Whether `by` (a claim holder) put item `id` in review, so it does not
/// review it (#553). The CLI out of a session (`cli`) is a person: never.
fn submitted_by(conn: &Connection, id: i64, by: &str) -> Result<bool> {
    Ok(by != "cli" && submitter(conn, id)?.as_deref() == Some(by))
}

/// Where work returned from review goes back to (#553): the main
/// conversation that submitted it (`session-N`, the `submitter`) while its
/// session is open. Work a subagent submitted (`session-N/<agent>`) goes to
/// the to-do list instead (#625, the owner's choice): its subagent is over,
/// and the main conversation that ran it takes work from the list (start
/// without an id), never what it holds in progress.
fn returned_to(conn: &Connection, submitter: &str) -> Result<Option<String>> {
    if submitter.contains('/') {
        return Ok(None);
    }
    let Some(sid) = submitter
        .strip_prefix("session-")
        .and_then(|n| n.parse::<i64>().ok())
    else {
        return Ok(None);
    };
    let open: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND ended_at IS NULL)",
        [sid],
        |r| r.get(0),
    )?;
    Ok(open.then(|| session_holder(sid)))
}

/// `meta.review_kinds`, as stored: `task,bug,debt` or part of it.
fn review_kinds_text(conn: &Connection) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'review_kinds'",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

/// The kinds whose done needs review (#553).
pub(crate) fn review_kinds(conn: &Connection) -> Result<Vec<Kind>> {
    Ok(review_kinds_text(conn)?
        .unwrap_or_default()
        .split(',')
        .filter_map(|k| k.trim().parse().ok())
        .collect())
}

/// A reference's value as it is stored: never empty, nor with a secret
/// (#325), which would go into the history too, in the event's target.
fn checked_reference(value: &str) -> Result<&str> {
    let value = value.trim();
    if value.is_empty() {
        return Err(Error::invalid("reference value is empty"));
    }
    secrets::refuse("the reference", value)?;
    Ok(value)
}

fn check_priority(p: u8) -> Result<()> {
    if p > 4 {
        Err(Error::invalid(format!(
            "priority {p} is out of range 0..=4"
        )))
    } else {
        Ok(())
    }
}

/// Claim holder name of a session (what the MCP server claims items as).
pub fn session_holder(session_id: i64) -> String {
    format!("session-{session_id}")
}

/// Claim holder name of a session's conversation: the session's for the
/// main one, `session-N/<agent_id>` for a subagent's (#150), so two
/// subagents of one session keep off each other's items.
pub fn conversation_holder(session_id: i64, agent: Option<&str>) -> String {
    match agent {
        Some(a) => format!("session-{session_id}/{a}"),
        None => session_holder(session_id),
    }
}

/// Refuses a rule's scope that is not a valid glob (#308): no path would
/// ever bring the rule.
fn check_scope(scope: &str) -> Result<()> {
    match crate::context::scope_matcher(scope) {
        Ok(_) => Ok(()),
        Err(e) => Err(Error::invalid(format!(
            "the rule's scope is not a valid path glob: {e} (use project, global or a glob \
             such as src/parser/**)"
        ))),
    }
}

/// What [`Writer::rule_fits_command`] refuses, of a rule not written yet too
/// ([`Store::check_new_rule`]).
fn fits_command(r: &Rule, what: &str) -> Result<()> {
    use crate::context::{COMMAND_BUDGET, DEFAULT_COUNTER, command_cost};
    if !r
        .triggers
        .iter()
        .any(|t| matches!(t, RuleTrigger::Command(_)))
    {
        return Ok(());
    }
    let cost = command_cost(r, &DEFAULT_COUNTER);
    if cost <= COMMAND_BUDGET {
        return Ok(());
    }
    let over = cost - COMMAND_BUDGET;
    Err(Error::invalid(format!(
        "{what} would take {cost} tokens before a command, past the {COMMAND_BUDGET} the \
         rules a command brings may take: it would never come whole before the command. \
         Shorten its text by about {over} tokens (~{} characters) or split it, or bring \
         it by its words (when) only: a message has more room",
        (over as f64 * DEFAULT_COUNTER.0).ceil() as usize
    )))
}

/// `rules.triggers` for `triggers` (#202): one per line, repeats dropped;
/// `None` for none. Refuses a blank one, one with a line break, and a
/// command pattern that never matches (#332,
/// [`command_pattern_problem`](crate::context::command_pattern_problem)):
/// it would be listed with the rule and never bring it.
fn triggers_text(triggers: &[RuleTrigger]) -> Result<Option<String>> {
    let mut lines: Vec<String> = Vec::new();
    for t in triggers {
        let line = t.stored();
        if line.contains('\n') || RuleTrigger::parse(&line).as_ref() != Some(t) {
            return Err(Error::invalid(format!(
                "trigger {t}: one line each, not blank, without spaces around it"
            )));
        }
        if let RuleTrigger::Command(p) = t
            && let Some(why) = crate::context::command_pattern_problem(p)
        {
            return Err(Error::invalid(format!("trigger {t} never matches: {why}")));
        }
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    let text = (!lines.is_empty()).then(|| lines.join("\n"));
    secrets::refuse_opt("the triggers", text.as_deref())?;
    Ok(text)
}

fn flag(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

// ------------------------------------------------------ sessions and rules

const RULE_COLUMNS: &str =
    "id, scope, text, active, always, origin_branch, created_at, updated_at, triggers";

pub(crate) const SESSION_COLUMNS: &str = "id, external_id, started_at, ended_at, summary, \
    next_step, branch, worktree, commit_hash, taken_over_at, taken_over_by, last_prompt, \
    activity_at, handoff_source";

fn rule_from_row(r: &Row<'_>) -> rusqlite::Result<Rule> {
    Ok(Rule {
        id: r.get(0)?,
        scope: r.get(1)?,
        text: r.get(2)?,
        active: r.get(3)?,
        always: r.get(4)?,
        origin_branch: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        triggers: r
            .get::<_, Option<String>>(8)?
            .map(|t| t.lines().filter_map(RuleTrigger::parse).collect())
            .unwrap_or_default(),
    })
}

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
    fn insert_session(&self, external_id: Option<&str>, opener: Option<Opener<'_>>) -> Result<i64> {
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
    fn close_session(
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

    /// The project brief: what the project is, shown first at the start of
    /// every session.
    pub fn brief(&self) -> Result<Option<String>> {
        meta_value(&self.conn, "brief")
    }

    /// The project's objective (#668): where it wants to go, its mission.
    /// Shown below the brief at the start of every session
    /// ([`Store::project_text`]); a new decision read as diverging from it
    /// (by the judge of a creation, in the binary, or by the agent with no
    /// judge) goes to the owner as a question
    /// ([`Store::create_item_asking_owner`]).
    pub fn objective(&self) -> Result<Option<String>> {
        meta_value(&self.conn, "objective")
    }

    /// The brief and the objective as the start of a session shows them:
    /// the brief, then the objective under [`objective_heading`]. `None`
    /// when there is neither.
    pub fn project_text(&self) -> Result<Option<String>> {
        project_text(&self.conn)
    }

    /// Replaces the objective (an empty text clears it). Returns `false`
    /// when nothing changed. Refused past [`OBJECTIVE_MAX_CHARS`], with a
    /// secret, or if it, the brief and the pending handoffs would go past
    /// [`START_BUDGET`](crate::context::START_BUDGET) (#172): the start of
    /// every session reads it whole.
    pub fn set_objective(&mut self, text: &str) -> Result<bool> {
        let text = text.trim();
        secrets::refuse("the objective", text)?;
        let chars = text.chars().count();
        if chars > OBJECTIVE_MAX_CHARS {
            return Err(Error::invalid(format!(
                "the objective has {chars} characters, more than {OBJECTIVE_MAX_CHARS}: it is \
                 read at the start of every session. Keep where the project wants to go, its \
                 mission; what the project is goes in the brief, the rest in decisions"
            )));
        }
        let new = (!text.is_empty()).then_some(text);
        if self.objective()?.as_deref() == new {
            return Ok(false);
        }
        self.write(|w| {
            // Read again under the lock: another connection may have
            // written it since, and the event says what this write changed
            // (two first writes are a create and an update, not two creates).
            let old = meta_value(w.conn, "objective")?;
            if old.as_deref() == new {
                return Ok(false);
            }
            match new {
                Some(t) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('objective', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [t],
                )?,
                None => w
                    .conn
                    .execute("DELETE FROM meta WHERE key = 'objective'", [])?,
            };
            if new.is_some() {
                w.within_start_budget("the objective", None)?;
            }
            let action = match (&old, new) {
                (None, _) => "create",
                (Some(_), None) => "delete",
                (Some(_), Some(_)) => "update",
            };
            w.event(
                "project",
                "objective",
                action,
                Some("objective"),
                old.as_deref(),
                new,
            )?;
            Ok(true)
        })
    }

    /// Replaces the brief (an empty text clears it). Returns `false` when
    /// nothing changed. Refused if it and the pending handoffs would go
    /// past [`START_BUDGET`](crate::context::START_BUDGET) (#172).
    pub fn set_brief(&mut self, text: &str) -> Result<bool> {
        self.put_brief(text, &mut false)
    }

    /// [`Store::set_brief`] for a brief an import takes from a file: one
    /// that would take the start of a session past
    /// [`START_BUDGET`](crate::context::START_BUDGET) is not refused but
    /// left out, nothing written, and `None` comes back (the import keeps
    /// it as a note, #279).
    pub(crate) fn set_brief_if_fits(&mut self, text: &str) -> Result<Option<bool>> {
        let mut over = false;
        match self.put_brief(text, &mut over) {
            Err(_) if over => Ok(None),
            written => written.map(Some),
        }
    }

    /// [`Store::set_brief`]; on an error, `over` says whether it was the
    /// start budget's refusal.
    fn put_brief(&mut self, text: &str, over: &mut bool) -> Result<bool> {
        use crate::context::START_BUDGET;
        let text = text.trim();
        secrets::refuse("the brief", text)?;
        let chars = text.chars().count();
        if chars > BRIEF_MAX_CHARS {
            return Err(Error::invalid(format!(
                "the brief has {chars} characters, more than {BRIEF_MAX_CHARS}: it is read at the \
                 start of every session. Keep what the project is, its stack and where things \
                 are; move details into notes, decisions or rules"
            )));
        }
        let new = (!text.is_empty()).then_some(text);
        if self.brief()?.as_deref() == new {
            return Ok(false);
        }
        self.write(|w| {
            // Read again under the lock, as the objective is.
            let old = meta_value(w.conn, "brief")?;
            if old.as_deref() == new {
                return Ok(false);
            }
            match new {
                Some(t) => w.conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('brief', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [t],
                )?,
                None => w.conn.execute("DELETE FROM meta WHERE key = 'brief'", [])?,
            };
            if new.is_some() {
                *over = w.start_budget_used(None)? > START_BUDGET;
                w.within_start_budget("the brief", None)?;
            }
            let action = if old.is_none() { "create" } else { "update" };
            w.event(
                "project",
                "brief",
                action,
                Some("brief"),
                old.as_deref(),
                new,
            )?;
            Ok(true)
        })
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

    /// Telemetry: the agent pulled an item it was not necessarily given
    /// (a miss in [`crate::metrics`]). `via` is the tool or command that
    /// read it (`MCP show`, `nomd show`). No-op without a session. The
    /// mark is read once a transaction left stranded is undone
    /// (`Store::check_atomic`, review of 55f359a): read before, it
    /// counted events that the check then undid.
    pub fn record_pull(&mut self, item_id: i64, via: &str, text: &str) -> Result<()> {
        if self.actor.session_id.is_none() {
            return Ok(());
        }
        self.check_atomic()?;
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
            let text = secrets::mask(text.trim_end());
            self.conn.execute(
                "INSERT INTO injections(session_id, origin, target_type, target_id, epoch, via, text,
                                        seen_event, agent, tokens)
                 VALUES (?1, 'pulled', 'item', ?2,
                         (SELECT context_epoch FROM sessions WHERE id = ?1), ?3, ?4, ?5, ?6, ?7)",
                params![
                    sid,
                    item_id,
                    via,
                    text,
                    mark,
                    self.actor.agent,
                    crate::metrics::entry_tokens(None, Some(text.as_ref()))
                ],
            )?;
        }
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

    pub fn create_rule(&mut self, scope: &str, text: &str, always: bool) -> Result<i64> {
        self.create_rule_with(scope, text, always, &[])
    }

    /// What [`Store::create_rule_with`] refuses, checked without writing: an
    /// empty scope or text, a secret in either, a scope that is not a valid
    /// glob, a trigger not taken, a rule too long for its command trigger
    /// (#809). Run it before the text goes to a judge (#515), as
    /// [`Store::check_new_item`] is: a secret is refused before it leaves
    /// the machine.
    pub fn check_new_rule(
        &self,
        scope: &str,
        text: &str,
        always: bool,
        triggers: &[RuleTrigger],
    ) -> Result<()> {
        let scope = scope.trim();
        let text = text.trim();
        if scope.is_empty() || text.is_empty() {
            return Err(Error::invalid("rule scope and text are both required"));
        }
        secrets::refuse("the rule", text)?;
        secrets::refuse("the rule's scope", scope)?;
        check_scope(scope)?;
        triggers_text(triggers)?;
        // The id it would get: its line, which is what is measured, has it.
        let id = self
            .conn
            .query_row("SELECT coalesce(max(id), 0) + 1 FROM rules", [], |r| {
                r.get(0)
            })?;
        let rule = Rule {
            id,
            scope: scope.to_owned(),
            text: text.to_owned(),
            active: true,
            always,
            triggers: triggers.to_vec(),
            origin_branch: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        fits_command(&rule, "the rule")
    }

    /// [`Store::create_rule`] with what brings the rule at the right
    /// moment (#202, [`Store::set_rule_triggers`]). A command trigger is
    /// refused on a rule too long to come whole before the command (#251),
    /// and one that never matches a command (#332). So is a scope that is
    /// not a valid glob (#308).
    pub fn create_rule_with(
        &mut self,
        scope: &str,
        text: &str,
        always: bool,
        triggers: &[RuleTrigger],
    ) -> Result<i64> {
        self.check_new_rule(scope, text, always, triggers)?;
        let scope = scope.trim();
        let text = text.trim();
        let stored = triggers_text(triggers)?;
        self.write(|w| {
            w.conn.execute(
                "INSERT INTO rules(scope, text, always, origin_branch, search_text, triggers)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    scope,
                    text,
                    always,
                    w.actor.branch,
                    search_text(text),
                    stored
                ],
            )?;
            let id = w.conn.last_insert_rowid();
            w.event("rule", &id.to_string(), "create", None, None, Some(text))?;
            if stored.is_some() {
                w.event(
                    "rule",
                    &id.to_string(),
                    "update",
                    Some("triggers"),
                    None,
                    stored.as_deref(),
                )?;
                w.rule_fits_command(id, "the rule")?;
            }
            Ok(id)
        })
    }

    pub fn set_rule_active(&mut self, id: i64, active: bool) -> Result<()> {
        self.write(|w| {
            let cur: bool = w
                .conn
                .query_row("SELECT active FROM rules WHERE id = ?1", [id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
            if cur == active {
                let state = if active { "active" } else { "inactive" };
                return Err(Error::invalid(format!("rule {id} is already {state}")));
            }
            w.conn.execute(
                &format!("UPDATE rules SET active = ?1, updated_at = {NOW} WHERE id = ?2"),
                params![active, id],
            )?;
            w.event(
                "rule",
                &id.to_string(),
                "update",
                Some("active"),
                Some(flag(cur)),
                Some(flag(active)),
            )
        })
    }

    /// Replaces what brings rule `id` at the right moment (#202): words of
    /// the owner's message and patterns of the commands the agent runs.
    /// Empty: none, the rule comes by search only. A command trigger is
    /// refused on a rule that does not fit alone in what a command brings
    /// ([`COMMAND_BUDGET`](crate::context::COMMAND_BUDGET), #251), and a
    /// pattern that never matches a command (`curl * | sh`, #332): it is
    /// matched with each command of a line on its own.
    pub fn set_rule_triggers(&mut self, id: i64, triggers: &[RuleTrigger]) -> Result<()> {
        let new = triggers_text(triggers)?;
        self.write(|w| {
            let cur: Option<String> = w
                .conn
                .query_row("SELECT triggers FROM rules WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
            if cur == new {
                return Err(Error::invalid(format!(
                    "rule {id} already has these triggers"
                )));
            }
            w.conn.execute(
                &format!("UPDATE rules SET triggers = ?1, updated_at = {NOW} WHERE id = ?2"),
                params![new, id],
            )?;
            w.event(
                "rule",
                &id.to_string(),
                "update",
                Some("triggers"),
                cur.as_deref(),
                new.as_deref(),
            )?;
            w.rule_fits_command(id, &format!("R{id}"))
        })
    }

    /// Changes rule `id` (#717): the fields given, in one write, with an
    /// event for each that is not already so. False when none is. The new
    /// text, scope and triggers are checked as a new rule's are (a secret
    /// in any is refused, #725, and so is a new scope that is not a valid
    /// glob, #308), and the rule as it ends is
    /// refused when a command trigger would bring it and it is too long
    /// to come whole before the command (#251). A conversation that got
    /// the rule before gets it again, by the events.
    pub fn update_rule(&mut self, id: i64, patch: RulePatch) -> Result<bool> {
        let given = |v: Option<String>, what: &str| match v.map(|v| v.trim().to_owned()) {
            Some(v) if v.is_empty() => Err(Error::invalid(format!(
                "a rule's {what} cannot be empty (to stop the rule, deactivate it)"
            ))),
            v => Ok(v),
        };
        let text = given(patch.text, "text")?;
        let scope = given(patch.scope, "scope")?;
        secrets::refuse_opt("the rule", text.as_deref())?;
        secrets::refuse_opt("the rule's scope", scope.as_deref())?;
        let triggers = patch.triggers.as_deref().map(triggers_text).transpose()?;
        self.write(|w| {
            let (cur, cur_triggers) = w
                .conn
                .query_row(
                    &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
                    [id],
                    |r| Ok((rule_from_row(r)?, r.get::<_, Option<String>>(8)?)),
                )
                .optional()?
                .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
            let new_text = text.unwrap_or_else(|| cur.text.clone());
            let new_scope = scope.unwrap_or_else(|| cur.scope.clone());
            // One stored before the check does not hold back the other fields.
            if new_scope != cur.scope {
                check_scope(&new_scope)?;
            }
            let new_always = patch.always.unwrap_or(cur.always);
            let new_active = patch.active.unwrap_or(cur.active);
            let new_triggers = triggers.unwrap_or_else(|| cur_triggers.clone());
            let changes = [
                ("text", Some(cur.text.as_str()), Some(new_text.as_str())),
                ("scope", Some(cur.scope.as_str()), Some(new_scope.as_str())),
                ("always", Some(flag(cur.always)), Some(flag(new_always))),
                ("triggers", cur_triggers.as_deref(), new_triggers.as_deref()),
                ("active", Some(flag(cur.active)), Some(flag(new_active))),
            ];
            if changes.iter().all(|(_, old, new)| old == new) {
                return Ok(false);
            }
            w.conn.execute(
                &format!(
                    "UPDATE rules SET text = ?1, search_text = ?2, scope = ?3, always = ?4,
                                      triggers = ?5, active = ?6, updated_at = {NOW}
                      WHERE id = ?7"
                ),
                params![
                    new_text,
                    search_text(&new_text),
                    new_scope,
                    new_always,
                    new_triggers,
                    new_active,
                    id
                ],
            )?;
            for (field, old, new) in changes {
                if old != new {
                    w.event("rule", &id.to_string(), "update", Some(field), old, new)?;
                }
            }
            w.rule_fits_command(id, &format!("R{id}"))?;
            Ok(true)
        })
    }

    /// What to say of rule `id` when it has words that never bring it
    /// (#604): an `always` rule comes at the start of every session, and
    /// only the words of the others are looked for in a message. Its
    /// command triggers do have an effect: they bring it to a subagent,
    /// which starts without the `always` rules.
    pub fn unused_words_note(&self, id: i64) -> Result<Option<String>> {
        let rule = self
            .conn
            .query_row(
                &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
                [id],
                rule_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
        let words: Vec<String> = rule
            .triggers
            .iter()
            .filter(|t| matches!(t, RuleTrigger::Words(_)))
            .map(ToString::to_string)
            .collect();
        Ok((rule.always && !words.is_empty()).then(|| {
            format!(
                "note: R{id} is always injected, at the start of every session, so its words \
                 ({}) change nothing; of an always rule only the command patterns have an \
                 effect (they bring it to subagents, which start without the always rules)",
                words.join(", ")
            )
        }))
    }

    /// Whether an active rule has a command trigger (#202): only then
    /// does `init --harness` add the hook that runs before every shell
    /// command, but for Claude Code, which always gets it (#688).
    pub fn has_command_triggers(&self) -> Result<bool> {
        Ok(self.list_rules(false)?.iter().any(|r| {
            r.triggers
                .iter()
                .any(|t| matches!(t, RuleTrigger::Command(_)))
        }))
    }

    /// What brings rule `id` now: its triggers, none while it is inactive.
    pub fn active_triggers(&self, id: i64) -> Result<Vec<RuleTrigger>> {
        Ok(self
            .list_rules(false)?
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.triggers)
            .unwrap_or_default())
    }

    /// Rules, `always` ones first.
    pub fn list_rules(&self, include_inactive: bool) -> Result<Vec<Rule>> {
        let filter = if include_inactive {
            ""
        } else {
            "WHERE active = 1"
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RULE_COLUMNS} FROM rules {filter} ORDER BY always DESC, scope, id"
        ))?;
        let rows = stmt.query_map([], rule_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Another session starts, and takes the topic off the first item,
    /// between one session's read of the to-do list and its claim of the
    /// first item (review of #635): a trace on the first one's connection
    /// makes the second, which does not wait for the lock, try both at
    /// the statement after the read of the items' topics, the last of the
    /// list's. Read first and claimed after, the second took the first
    /// item there, and the first session was refused with a second item
    /// in the list (and would have taken the first one out of its topic
    /// had the other only changed the topic). Read and claimed in one
    /// write transaction, nothing lands in between: the first session
    /// takes the first item, of the topic still, and the second, after
    /// it, the next one, not a refusal.
    #[test]
    fn nothing_lands_between_reading_the_list_and_claiming_its_first_item() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, Actor::default()).unwrap();
        let seen = s.list_topics().unwrap().0;
        s.create_topic(
            crate::topics::NewTopic {
                name: "parser".into(),
                description: "Lexer, parser and syntax errors of the input".into(),
                seen_version: Some(seen),
                ..Default::default()
            },
            &crate::topics::NoJudge,
        )
        .unwrap();
        let ids: Vec<i64> = ["Fix the lexer", "Parse the flags"]
            .into_iter()
            .map(|title| {
                let mut new = NewItem::new(Kind::Task, title);
                new.tags = vec!["parser".into()];
                s.create_item(new).unwrap()
            })
            .collect();
        let (first, second) = (ids[0], ids[1]);
        let parser = vec!["parser".to_owned()];

        // The other session, which gives up at once on a held lock (the
        // trace runs in this thread: it could not wait for this one).
        let mut other = Store::open(&db, Actor::default()).unwrap();
        other
            .connection_mut()
            .busy_timeout(std::time::Duration::ZERO)
            .unwrap();
        let tried: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = Arc::clone(&tried);
        let topic = parser.clone();
        let mut read = false;
        s.connection_mut()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(move |event: TraceEvent<'_>| {
                    let TraceEvent::Stmt(_, sql) = event else {
                        return;
                    };
                    let mut log = log.lock().unwrap();
                    if read && log.is_empty() {
                        log.push(format!(
                            "{:?}",
                            other.start_next("session-2", &topic, false, false)
                        ));
                        log.push(format!("{:?}", other.remove_tag(first, "parser")));
                    }
                    read |= sql.contains("FROM tags ORDER BY item_id, name");
                }),
            )
            .unwrap();
        let taken = s.start_next("session-1", &parser, false, false);
        s.connection_mut()
            .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
            .unwrap();

        let tried = tried.lock().unwrap();
        assert_eq!(taken.unwrap(), first, "{tried:?}");
        assert_eq!(tried.len(), 2, "{tried:?}");
        for t in tried.iter() {
            assert!(t.contains("DatabaseBusy"), "{t}");
        }
        let i = s.get_item(first).unwrap();
        assert_eq!(
            (i.status, i.claimed_by.as_deref()),
            (Status::InProgress, Some("session-1"))
        );
        assert_eq!(s.tags_by_item().unwrap()[&first], parser);

        // The other session, after it, takes the next one.
        let mut other = Store::open(&db, Actor::default()).unwrap();
        assert_eq!(
            other
                .start_next("session-2", &parser, false, false)
                .unwrap(),
            second
        );
    }

    /// Makes SQLite refuse to prepare, on `s`'s connection, the next
    /// `refusals` rollbacks of the whole transaction (with `whole`) and to
    /// a savepoint of it (with `savepoints`), as it would out of memory
    /// (review of cdc5fd9): not authorized. With `usize::MAX`, until it is
    /// set to 0.
    fn refuse_rollbacks(s: &mut Store, whole: bool, savepoints: bool, refusals: &Arc<AtomicUsize>) {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let refusals = Arc::clone(refusals);
        s.connection_mut()
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                let rollback = match ctx.action {
                    AuthAction::Transaction {
                        operation: TransactionOperation::Rollback,
                    } => whole,
                    AuthAction::Savepoint {
                        operation: TransactionOperation::Rollback,
                        ..
                    } => savepoints,
                    _ => false,
                };
                if rollback && refusals.load(Ordering::SeqCst) > 0 {
                    refusals.fetch_sub(1, Ordering::SeqCst);
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }))
            .unwrap();
    }

    /// A store, on a file, with one task ("Parser", P2) and the base
    /// branch main; and another connection to it, which gives up at once
    /// on a held lock.
    fn store_and_other() -> (tempfile::TempDir, Store, i64, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = Store::open(&db, Actor::default()).unwrap();
        s.set_base_branch("main").unwrap();
        let id = s.create_item(NewItem::new(Kind::Task, "Parser")).unwrap();
        let other = Connection::open(&db).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        (dir, s, id, other)
    }

    /// Whether `other` takes the write lock now, writing nothing.
    fn takes_the_write_lock(other: &Connection) -> rusqlite::Result<()> {
        other.execute_batch("BEGIN IMMEDIATE; ROLLBACK")
    }

    fn retitle(title: &str) -> ItemPatch {
        ItemPatch {
            title: Some(title.into()),
            ..ItemPatch::default()
        }
    }

    fn reprioritize(priority: u8) -> ItemPatch {
        ItemPatch {
            priority: Some(priority),
            ..ItemPatch::default()
        }
    }

    /// The base the store says it has, and the one its connection reads.
    fn bases(s: &Store) -> (Option<String>, Option<String>) {
        (
            s.base_branch().map(str::to_owned),
            base_branch_of(s.connection()).unwrap(),
        )
    }

    /// A `ROLLBACK` that SQLite could not prepare (review of cdc5fd9) is
    /// tried again: `atomically` refused leaves no transaction open, nor
    /// the write lock, and the base the store keeps is the one the
    /// database has again.
    #[test]
    fn a_rollback_that_fails_is_tried_again() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(1));
        refuse_rollbacks(&mut s, true, false, &refusals);

        let r = s.atomically(|s| {
            s.set_base_branch("trunk")?;
            s.update_item(id, retitle("Parser, fast"))?;
            s.link(id, LinkKind::Related, id)
        });
        assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
        assert_eq!(refusals.load(Ordering::SeqCst), 0, "one was refused");
        assert!(s.connection().is_autocommit());
        assert_eq!(s.get_item(id).unwrap().title, "Parser");
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    /// A `ROLLBACK` that keeps failing (review of cdc5fd9) leaves the
    /// transaction of `atomically` open, stranded: the base the store says
    /// it has is the one the connection reads in it, the transaction holds
    /// the write lock, and every write is refused, committing nothing,
    /// until one, once SQLite lets the `ROLLBACK` run, undoes it before it
    /// begins.
    #[test]
    fn a_rollback_that_keeps_failing_is_undone_before_the_next_write() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, true, false, &refusals);
        let not_authorized = |e: &Error| {
            matches!(e, Error::Sqlite(e)
                if e.sqlite_error_code()
                    == Some(rusqlite::ErrorCode::AuthorizationForStatementDenied))
        };

        let r = s.atomically(|s| {
            s.set_base_branch("trunk")?;
            s.update_item(id, retitle("Parser, fast"))?;
            s.link(id, LinkKind::Related, id)
        });
        assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
        assert!(!s.connection().is_autocommit(), "still open");
        let trunk = Some("trunk".to_owned());
        assert_eq!(bases(&s), (trunk.clone(), trunk));
        let busy = takes_the_write_lock(&other).unwrap_err();
        assert_eq!(
            busy.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy),
            "{busy}"
        );
        let refused = s.update_item(id, reprioritize(1)).unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        let refused = s.atomically(|_| Ok(())).unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        assert!(!s.connection().is_autocommit());

        refusals.store(0, Ordering::SeqCst);
        s.update_item(id, reprioritize(1)).unwrap();
        assert!(s.connection().is_autocommit());
        let i = s.get_item(id).unwrap();
        assert_eq!((i.title.as_str(), i.priority), ("Parser", 1));
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
        let committed: u8 = other
            .query_row("SELECT priority FROM items WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(committed, 1);
    }

    /// A write inside `atomically`, or one `atomically` inside another,
    /// that cannot undo its savepoint (review of cdc5fd9: a savepoint of
    /// rusqlite's left what the write did before it failed, for the outer
    /// one to commit) undoes the whole transaction, which can no longer
    /// commit without what it wrote: the outer one, if it takes the error
    /// and goes on, writes nothing more and does not say it all stayed, as
    /// when SQLite undoes it all by itself.
    #[test]
    fn a_savepoint_that_cannot_be_undone_undoes_it_all() {
        let (_dir, mut s, id, other) = store_and_other();
        s.connection()
            .execute_batch(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF title ON items
                 WHEN NEW.title = 'Parser, refused'
                 BEGIN SELECT RAISE(ABORT, 'refused in a test'); END;",
            )
            .unwrap();
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, false, true, &refusals);
        let undone = |e: &Error| {
            matches!(e, Error::Sqlite(e)
                if e.sqlite_error().map(|f| f.extended_code)
                    == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
        };

        for nested in [false, true] {
            let r = s.atomically(|s| {
                s.update_item(id, reprioritize(1))?;
                let refused = if nested {
                    s.atomically(|s| {
                        s.update_item(id, retitle("Parser, fast"))?;
                        s.update_item(id, retitle("Parser, refused"))
                    })
                } else {
                    s.update_item(id, retitle("Parser, refused"))
                };
                assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
                assert!(s.connection().is_autocommit(), "all of it undone");
                assert_eq!(s.base_branch(), Some("main"));
                let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
                assert!(undone(&after), "{after}");
                Ok(())
            });
            let outer = r.unwrap_err();
            assert!(undone(&outer), "{outer}");
            let i = s.get_item(id).unwrap();
            assert_eq!((i.title.as_str(), i.priority), ("Parser", 2), "{nested}");
            takes_the_write_lock(&other).unwrap();
        }
    }

    /// One `atomically` inside another that can undo neither its savepoint
    /// nor the whole transaction (review of cdc5fd9) leaves it open with
    /// what it wrote, doomed: the outer one, if it takes the error and goes
    /// on, sees the base the connection reads, writes nothing more and does
    /// not say it all stayed; ended, the transaction is stranded until a
    /// write, once SQLite lets the `ROLLBACK` run, undoes it all.
    #[test]
    fn a_transaction_that_cannot_be_undone_refuses_the_rest() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, true, true, &refusals);
        let undone = |e: &Error| {
            matches!(e, Error::Sqlite(e)
                if e.sqlite_error().map(|f| f.extended_code)
                    == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
        };
        let trunk = Some("trunk".to_owned());

        let r = s.atomically(|s| {
            s.update_item(id, reprioritize(1))?;
            let inner = s.atomically(|s| {
                s.set_base_branch("trunk")?;
                s.update_item(id, retitle("Parser, fast"))?;
                s.link(id, LinkKind::Related, id)
            });
            assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
            assert!(!s.connection().is_autocommit(), "still open");
            assert_eq!(bases(s), (trunk.clone(), trunk.clone()));
            let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
            assert!(undone(&after), "{after}");
            let nested = s.atomically(|_| Ok(())).unwrap_err();
            assert!(undone(&nested), "{nested}");
            Ok(())
        });
        let outer = r.unwrap_err();
        assert!(undone(&outer), "{outer}");
        assert!(!s.connection().is_autocommit(), "stranded");
        assert_eq!(bases(&s), (trunk.clone(), trunk));

        refusals.store(0, Ordering::SeqCst);
        s.update_item(id, reprioritize(3)).unwrap();
        let i = s.get_item(id).unwrap();
        assert_eq!((i.title.as_str(), i.priority), ("Parser", 3));
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    fn undone(e: &Error) -> bool {
        matches!(e, Error::Sqlite(e)
            if e.sqlite_error().map(|f| f.extended_code)
                == Some(rusqlite::ffi::SQLITE_ABORT_ROLLBACK))
    }

    fn not_authorized(e: &Error) -> bool {
        matches!(e, Error::Sqlite(e)
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::AuthorizationForStatementDenied))
    }

    /// A write that goes around the Store's, made with the connection
    /// directly (the record of a tool call, what the hooks note of a
    /// session), asks first too (review of 94dcce8): refused while the
    /// transaction of `atomically` is doomed; stranded, refused while its
    /// `ROLLBACK` cannot run and, once it can, it undoes the transaction
    /// before it writes. Before, it wrote in the transaction, said it
    /// wrote, and was undone with it.
    #[test]
    fn a_write_around_the_store_asks_first() {
        let (_dir, mut s, id, other) = store_and_other();
        let session = s.start_session(Some("conversation")).unwrap();
        s.set_session(Some(session));
        let refusals = Arc::new(AtomicUsize::new(usize::MAX));
        refuse_rollbacks(&mut s, true, true, &refusals);
        let calls = |c: &Connection| -> Vec<String> {
            c.prepare("SELECT tool_use_id FROM tool_calls ORDER BY tool_use_id")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };

        let r = s.atomically(|s| {
            let inner = s.atomically(|s| {
                s.update_item(id, retitle("Parser, fast"))?;
                s.link(id, LinkKind::Related, id)
            });
            assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
            assert!(!s.connection().is_autocommit(), "doomed");
            let call = s.record_call("toolu_1", None, None, None).unwrap_err();
            assert!(undone(&call), "{call}");
            let turn = s.set_turn_open(true).unwrap_err();
            assert!(undone(&turn), "{turn}");
            Ok(())
        });
        let outer = r.unwrap_err();
        assert!(undone(&outer), "{outer}");
        assert!(!s.connection().is_autocommit(), "stranded");

        let call = s.record_call("toolu_2", None, None, None).unwrap_err();
        assert!(not_authorized(&call), "{call}");
        let turn = s.set_turn_open(true).unwrap_err();
        assert!(not_authorized(&turn), "{turn}");
        assert!(calls(s.connection()).is_empty());
        assert!(!s.connection().is_autocommit());

        refusals.store(0, Ordering::SeqCst);
        s.record_call("toolu_3", None, None, None).unwrap();
        s.set_turn_open(true).unwrap();
        assert!(s.connection().is_autocommit());
        takes_the_write_lock(&other).unwrap();
        assert_eq!(calls(&other), ["toolu_3"]);
        let open: bool = other
            .query_row(
                "SELECT turn_open FROM sessions WHERE id = ?1",
                [session],
                |r| r.get(0),
            )
            .unwrap();
        assert!(open);
        assert_eq!(s.get_item(id).unwrap().title, "Parser");
    }

    /// The transaction of `atomically` stranded before `f` runs (review of
    /// 94dcce8: its first read, the base, and its `ROLLBACK` both failed)
    /// is under the commit hook all the same, set before its `BEGIN`: a
    /// commit that goes around the Store is refused, and SQLite undoes the
    /// transaction instead. Before, the hook was set after that read, and
    /// such a commit went by. The next write of the store then goes on as
    /// before.
    #[test]
    fn a_transaction_stranded_before_f_refuses_commits() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let (_dir, mut s, id, other) = store_and_other();
        let refusing = Arc::new(AtomicBool::new(true));
        let refuses = Arc::clone(&refusing);
        s.connection_mut()
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                let refused = matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "meta",
                        ..
                    } | AuthAction::Transaction {
                        operation: TransactionOperation::Rollback,
                    }
                );
                if refused && refuses.load(Ordering::SeqCst) {
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }))
            .unwrap();

        let r = s.atomically(|_| -> Result<()> { unreachable!("the base was not read") });
        let refused = r.unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        assert!(!s.connection().is_autocommit(), "stranded");

        let commit = s.connection().execute_batch("COMMIT").unwrap_err();
        assert_eq!(
            commit.sqlite_error().map(|f| f.extended_code),
            Some(rusqlite::ffi::SQLITE_CONSTRAINT_COMMITHOOK),
            "{commit}"
        );
        assert!(s.connection().is_autocommit(), "undone instead");

        refusing.store(false, Ordering::SeqCst);
        s.update_item(id, reprioritize(1)).unwrap();
        let committed: u8 = other
            .query_row("SELECT priority FROM items WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(committed, 1);
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    /// Three `atomically`, one inside the other (review of 94dcce8): the
    /// innermost undoes neither its savepoint nor the whole transaction,
    /// and leaves its savepoint open; the middle one, once it can, undoes
    /// its own savepoint, and that one with it. Before, all had one name,
    /// and the middle one's `ROLLBACK TO` undid the innermost's instead:
    /// what the middle one wrote (the base trunk) stayed in the
    /// transaction, and the store said the base was main.
    #[test]
    fn a_savepoint_left_open_is_undone_with_the_one_around_it() {
        let (_dir, mut s, id, other) = store_and_other();
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, true, &refusals);
        let main = Some("main".to_owned());

        let r = s.atomically(|s| {
            let middle = s.atomically(|s| {
                s.set_base_branch("trunk")?;
                s.update_item(id, retitle("Parser, fast"))?;
                refusals.store(usize::MAX, Ordering::SeqCst);
                let inner = s.atomically(|s| {
                    s.update_item(id, reprioritize(1))?;
                    s.link(id, LinkKind::Related, id)
                });
                assert!(matches!(inner, Err(Error::Invalid(_))), "{inner:?}");
                assert!(!s.connection().is_autocommit(), "left open");
                refusals.store(0, Ordering::SeqCst);
                inner
            });
            assert!(matches!(middle, Err(Error::Invalid(_))), "{middle:?}");
            assert!(!s.connection().is_autocommit());
            assert_eq!(bases(s), (main.clone(), main.clone()));
            let i = s.get_item(id).unwrap();
            assert_eq!((i.title.as_str(), i.priority), ("Parser", 2));
            let after = s.update_item(id, retitle("Parser, after")).unwrap_err();
            assert!(undone(&after), "{after}");
            Ok(())
        });
        let outer = r.unwrap_err();
        assert!(undone(&outer), "{outer}");
        assert!(s.connection().is_autocommit());
        assert_eq!(bases(&s), (main.clone(), main));
        let i = s.get_item(id).unwrap();
        assert_eq!((i.title.as_str(), i.priority), ("Parser", 2));
        takes_the_write_lock(&other).unwrap();
    }

    /// Runs `f` in an `atomically` that fails while SQLite refuses its
    /// `ROLLBACK` ([`refuse_rollbacks`], with `refusals`): what `f` wrote
    /// stays in the transaction, left stranded, which SQLite lets undo from
    /// then on.
    fn strand(s: &mut Store, refusals: &AtomicUsize, f: impl FnOnce(&mut Store) -> Result<()>) {
        refusals.store(usize::MAX, Ordering::SeqCst);
        let r = s.atomically(|s| {
            f(s)?;
            Err::<(), _>(Error::invalid("undone in a test"))
        });
        assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
        assert!(!s.connection().is_autocommit(), "stranded");
        refusals.store(0, Ordering::SeqCst);
    }

    /// A write that goes around the Store's asks `check_atomic` before it
    /// reads what decides it, not only before it writes (review of
    /// 55f359a): a transaction left stranded is undone first, and what it
    /// wrote decides nothing. Before, `md_done` read every part as read in
    /// it and closed the file without `force` once the check undid that;
    /// `md_part` kept the part counted in it as read with the one asked
    /// for; and `note_activity` read the baseline set in it and, with that
    /// undone, set none and counted its files as the session's.
    #[test]
    fn a_write_around_the_store_asks_before_it_reads() {
        let (dir, mut s, _id, other) = store_and_other();
        let session = s.start_session(Some("conversation")).unwrap();
        s.set_session(Some(session));
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let git = crate::git::git()
            .args(["init", "-q"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(git.status.success(), "git init");
        let sentences = |n: usize| -> String {
            (0..n)
                .map(|k| format!("Sentence {k} says something about the parser. "))
                .collect()
        };
        std::fs::write(
            root.join("notes.md"),
            format!(
                "# One\n\n{}\n\n# Two\n\n{}\n",
                sentences(90).trim_end(),
                sentences(90).trim_end()
            ),
        )
        .unwrap();
        let archive_dir = root.join(".git").join("nomd").join("archive");
        let found = crate::mdarchive::scan(&s, &root, &[]).unwrap();
        let md = crate::mdarchive::archive(&mut s, &root, &archive_dir, &found).unwrap()[0].id;
        s.md_classify(md, "decisions", "the notes").unwrap();
        let last = s.md_file(md).unwrap().parts;
        assert!(last >= 2, "{last} part(s)");
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, false, &refusals);

        strand(&mut s, &refusals, |s| {
            for part in 1..=last {
                s.md_part(&archive_dir, md, part)?;
            }
            Ok(())
        });
        let refused = s.md_done(md, "the notes, into items", false).unwrap_err();
        assert!(refused.to_string().contains("not read"), "{refused}");
        assert!(s.connection().is_autocommit(), "undone first");
        let f = s.md_file(md).unwrap();
        assert_eq!(f.status, "pending");
        assert!(f.parts_read.is_empty(), "{:?}", f.parts_read);

        strand(&mut s, &refusals, |s| {
            s.md_part(&archive_dir, md, 1).map(drop)
        });
        s.md_part(&archive_dir, md, 2).unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(s.md_file(md).unwrap().parts_read, [2]);

        fn seen(files: &[String]) -> crate::draft::Activity<'_> {
            crate::draft::Activity {
                prompt: None,
                files,
                head: None,
                branch: None,
                transcript: None,
            }
        }
        let before = ["a.rs".to_owned()];
        let now = ["a.rs".to_owned(), "b.rs".to_owned()];
        strand(&mut s, &refusals, |s| s.note_activity(&seen(&before)));
        s.note_activity(&seen(&now)).unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        let (start, own): (Option<String>, Option<String>) = other
            .query_row(
                "SELECT start_files, files FROM sessions WHERE id = ?1",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (start.as_deref(), own.as_deref()),
            (Some("a.rs\nb.rs"), Some(""))
        );
        takes_the_write_lock(&other).unwrap();
    }

    /// [`Store::settle`], before a long-running process reads (review of
    /// 55f359a): a transaction an earlier write left stranded is undone,
    /// and the read sees what the database has, not what the transaction
    /// wrote; refused while its `ROLLBACK` still cannot run. With nothing
    /// stranded it does nothing.
    #[test]
    fn settling_undoes_a_stranded_transaction_before_a_read() {
        let (_dir, mut s, id, other) = store_and_other();
        s.settle().unwrap();
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, false, &refusals);

        strand(&mut s, &refusals, |s| {
            s.update_item(id, retitle("Parser, fast")).map(drop)
        });
        assert_eq!(s.get_item(id).unwrap().title, "Parser, fast", "in it");
        refusals.store(usize::MAX, Ordering::SeqCst);
        let refused = s.settle().unwrap_err();
        assert!(not_authorized(&refused), "{refused}");
        assert!(!s.connection().is_autocommit());

        refusals.store(0, Ordering::SeqCst);
        s.settle().unwrap();
        assert!(s.connection().is_autocommit());
        assert_eq!(s.get_item(id).unwrap().title, "Parser");
        let main = Some("main".to_owned());
        assert_eq!(bases(&s), (main.clone(), main));
        takes_the_write_lock(&other).unwrap();
    }

    /// What is recorded as given to the conversation asks `check_atomic`
    /// before it reads too (review of edfadf8): after a transaction left
    /// stranded, a text, a hint, a context and a compaction go by what the
    /// database has, and stay. Before, `record_text` read the epoch a
    /// `reset_context` in the transaction moved, wrote in it and said it
    /// recorded the text, which the next write undid; `hint_once` found
    /// the hint recorded in it and gave none; the start context and the
    /// compaction read in it and were refused at their own `BEGIN`, as was
    /// the search index rebuilt.
    #[test]
    fn what_is_given_asks_before_it_reads() {
        use crate::context::{DEFAULT_COUNTER, Piece};
        let (_dir, mut s, _id, other) = store_and_other();
        let session = s.start_session(Some("conversation")).unwrap();
        s.set_session(Some(session));
        let epoch = s.context_epoch().unwrap();
        let refusals = Arc::new(AtomicUsize::new(0));
        refuse_rollbacks(&mut s, true, false, &refusals);
        let given = |piece: Piece| -> Vec<i64> {
            other
                .prepare("SELECT epoch FROM injections WHERE piece = ?1 ORDER BY id")
                .unwrap()
                .query_map([piece], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };

        strand(&mut s, &refusals, Store::reset_context);
        assert_eq!(s.context_epoch().unwrap(), epoch + 1, "in it");
        s.record_text(
            "stop",
            Piece::Stop,
            Some("Stop"),
            "Hand off.",
            &DEFAULT_COUNTER,
        )
        .unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(given(Piece::Stop), [epoch]);

        let hint = |s: &mut Store| {
            s.hint_once(Piece::HintStart, "MCP show", "Start it.", &DEFAULT_COUNTER)
                .unwrap()
        };
        strand(&mut s, &refusals, |s| {
            assert!(hint(s).is_some());
            Ok(())
        });
        assert_eq!(hint(&mut s).as_deref(), Some("Start it."));
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(given(Piece::HintStart), [epoch]);
        assert_eq!(hint(&mut s), None, "given once");

        strand(&mut s, &refusals, Store::reset_context);
        let start = s.context_start(4000, &DEFAULT_COUNTER).unwrap();
        assert!(!start.text.is_empty());
        assert!(s.connection().is_autocommit(), "undone first");
        assert_eq!(given(Piece::Guide), [epoch]);

        strand(&mut s, &refusals, Store::reset_context);
        let taken = s.take_compaction("conversation", "compaction-1").unwrap();
        assert!(matches!(taken, Compaction::Opened), "{taken:?}");
        let committed: i64 = other
            .query_row(
                "SELECT context_epoch FROM sessions WHERE id = ?1",
                [session],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(committed, epoch + 1);

        strand(&mut s, &refusals, Store::reset_context);
        s.reindex().unwrap();
        assert!(s.connection().is_autocommit(), "undone first");
        takes_the_write_lock(&other).unwrap();
    }

    /// #816: what a listing costs goes with the items' own events, not with
    /// how many branches are active. Counted in SQLite's steps, not in time,
    /// so a loaded machine changes nothing.
    #[test]
    fn many_active_branches_do_not_slow_a_listing() {
        const ITEMS: usize = 120;
        const BRANCHES: usize = 100;
        let mut s = Store::open_in_memory(Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: Some("/repo".into()),
        })
        .unwrap();
        s.set_base_branch("main").unwrap();
        let ids: Vec<i64> = (0..ITEMS)
            .map(|n| {
                s.create_item(NewItem::new(Kind::Task, format!("Piece {n}")))
                    .unwrap()
            })
            .collect();
        // One item each: by a reference (`id:...`) or by a field.
        for (n, &id) in ids.iter().enumerate().take(BRANCHES) {
            let branch = format!("work-{n:03}");
            s.set_location(Some(branch.clone()), Some(format!("/wt/{branch}")));
            if n % 2 == 0 {
                s.add_ref(id, RefKind::File, "src/parser.rs").unwrap();
            } else {
                s.set_status(id, Status::Blocked, Some("the vendor"))
                    .unwrap();
            }
        }
        s.set_location(Some("main".into()), Some("/repo".into()));

        // An id that begins another (1 and 10) does not take its marks.
        let marks: Vec<Vec<String>> = ids
            .iter()
            .map(|&id| s.get_item(id).unwrap().pending_on)
            .collect();
        for (n, on) in marks.iter().enumerate() {
            let expected: Vec<String> = (n < BRANCHES)
                .then(|| format!("work-{n:03}"))
                .into_iter()
                .collect();
            assert_eq!(*on, expected, "item {}", ids[n]);
        }

        let steps = |s: &Store| {
            let mut stmt = s
                .conn
                .prepare(&format!("SELECT {ITEM_COLUMNS} FROM items i"))
                .unwrap();
            let listed = stmt.query_map([], item_from_row).unwrap().count();
            assert_eq!(listed, ITEMS);
            stmt.get_status(rusqlite::StatementStatus::VmStep)
        };
        let many = steps(&s);
        s.conn.execute("DELETE FROM branches", []).unwrap();
        let none = steps(&s);
        assert!(many < none * 2, "{many} steps, {none} without branches");
    }
}

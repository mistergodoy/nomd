//! Context metrics (`nomd stats`), from `injections` and `events`, per
//! session:
//!
//! - **hit**: an item injected (at start or by a prompt) that the session
//!   then changed (a change after the delivery counts even if the session
//!   had also changed it before, #248);
//! - **read**: injected, not changed, but pulled with `show` after it was
//!   given. A `show` before the delivery is the agent looking for the item
//!   (a miss), not a read of what was given (#301);
//! - **noise**: injected and never touched;
//! - **miss**: an item the session pulled or changed without having been
//!   given it first (it had to look for it). Items the session created are
//!   not misses.
//!
//! A change of an item is an event of its own, of one of its tags or of
//! one of its references (#304), as in the context, whoever asked for it:
//! a reference `verify --fix` moved to a renamed file counts. The tags a
//! topic merge swaps ([`Store::merge_topic`]) do not: the session changed
//! the topic, not each item that had it.
//!
//! "After" and "before" go by order, not by time (#441, as the context
//! does, #132): times have one-second resolution, so they cannot tell
//! what came first within a second. Two entries of `injections` (a
//! delivery, a pull, a title line) go by the order they were recorded in,
//! their ids. An entry and an event go by the last event when the entry's
//! text was read (`seen_event`): it came after that event and before the
//! next. Entries recorded before `seen_event` was kept compare with events
//! by time, where an event in the same second as the entry counts as after
//! it.
//!
//! The order the entries were recorded in need not be the one their text
//! was read in: a delivery whose judge took long is recorded after one
//! that read a later event. So every delivery and title line of an item
//! counts, not only the first recorded: a hit is a change after any of
//! them, and no miss needs one before both the first pull and the first
//! change. The entry that is the miss ([`MissEntry`], the badge of the
//! session's page, #428) is the first pull or the first change, whichever
//! came first by the pull's `seen_event`.
//!
//! Only start/prompt injections of items in full count. A title line
//! (`injections.title_only`: the start's item lists, an index line) is
//! neither hit nor noise, and an item the session got as a title before
//! working on it is not a miss: it was pointed to, the agent pulled the rest
//! (#92). Its tokens count.
//!
//! Each given item is also counted under every [`Signal`] of the injection
//! that first brought it (`None`: recorded before signals were), so one
//! item with two signals counts under both.
//!
//! Messages (#305): `prompts_with_context` counts the user's messages that
//! got anything, by the message hook's call in the session's log (#499):
//! an entry of a message goes after the injection the call saw when it
//! started, and before what the next message's call saw. The rules a
//! shell command brings (`origin` `prompt`, `via` `PreToolUse`, #202) are
//! no message: their tokens count with the messages', the delivery does
//! not. Entries recorded before the log was kept (schema v24), or by a
//! message hook that failed before recording its call, have no call: they
//! go by the second they were recorded in, as all did before, so two
//! messages in one second count one, and a message whose entries cross a
//! second (the line of the start that did not arrive, #257, is recorded
//! before the judge runs) counts two.
//!
//! The relevance judge (#291): the entries it kept carry `judged`, those
//! it was to decide on when it failed carry `judge_failed`, so the two
//! count apart from the weak entries no judge was asked about. The
//! messages it failed on are counted too (`prompts_judge_failed`), told
//! apart as above: those with an entry marked so, or with the hook's
//! notice of the failure ([`Piece::JudgeFailed`]). What it did on every
//! message, its answer that left everything out included, is on the message
//! hook's call since schema v43 (#503): [`JudgeStats`] counts from there,
//! and leaves out the messages of before.
//!
//! Subagents (#150): the context goes to the session's main conversation,
//! so the measures are its own. A change any conversation of the session
//! made counts for a hit (the main one may hand the work to a subagent);
//! what a subagent pulled or changed is neither a read nor a miss, since a
//! subagent gets no context to miss. Their share is counted apart
//! (`subagents`, `subagent_tokens`, `subagent_pulls`). A subagent's pulls
//! are the items it got whole, each once: the title lines a `start`,
//! `claim` or `show` brings with the item (its related decisions and
//! notes) are no pull, nor is a second `show` of the same item (#306).
//! Two subagents that pull one item count two: each needed it.
//!
//! Tokens (#212): the total is every entry of the main conversation, what the
//! agent pulled (`show`, `todo`, `claim`) and the Stop and compaction pieces
//! included, so it is the sum of the entries of context in the session's log.
//! An entry recorded without tokens (pulls before #212) counts what its kept
//! text weighs.

use std::collections::{BTreeMap, BTreeSet};

use crate::context::{Piece, Signal};
use crate::model::EventTarget;
use crate::session_log::{JUDGE_COLUMNS, JudgeOutcome, JudgeRun, judge_run};
use rusqlite::{Connection, OptionalExtension};

use crate::{Result, Store, db};

/// How many items one signal brought, and what became of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SignalCounts {
    pub given: i64,
    pub hits: i64,
    pub read: i64,
    pub noise: i64,
}

impl SignalCounts {
    /// Adds another session's.
    pub fn merge(&mut self, other: &SignalCounts) {
        self.given += other.given;
        self.hits += other.hits;
        self.read += other.read;
        self.noise += other.noise;
    }
}

/// The relevance judge over a session's messages (#503), by what the
/// message hook's calls keep of it; messages from before v43 are in none
/// of the counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JudgeStats {
    /// Messages by what the judge did on them.
    pub messages: BTreeMap<JudgeOutcome, i64>,
    /// Entries it was asked about where it answered, and those it kept.
    pub asked: i64,
    pub kept: i64,
    /// How long each message it was asked on waited for it, in
    /// milliseconds, its failures included.
    pub waits: Vec<i64>,
}

impl JudgeStats {
    /// The messages it did `outcome` on.
    pub fn count(&self, outcome: JudgeOutcome) -> i64 {
        self.messages.get(&outcome).copied().unwrap_or(0)
    }

    fn add(&mut self, run: &JudgeRun) {
        *self.messages.entry(run.outcome).or_default() += 1;
        if run.outcome == JudgeOutcome::Answered {
            self.asked += run.asked;
            self.kept += run.kept;
        }
        self.waits.extend(run.ms);
    }

    /// Adds another session's.
    pub fn merge(&mut self, other: &JudgeStats) {
        for (outcome, n) in &other.messages {
            *self.messages.entry(*outcome).or_default() += n;
        }
        self.asked += other.asked;
        self.kept += other.kept;
        self.waits.extend(&other.waits);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub session_id: i64,
    pub started_at: String,
    pub branch: Option<String>,
    /// Tokens injected at start and by prompts (rules, handoff, items);
    /// the prompts' include the rules shell commands brought (#202).
    pub start_tokens: i64,
    pub prompt_tokens: i64,
    /// Tokens of what the agent pulled (`show`, `todo`, `claim`…).
    pub pulled_tokens: i64,
    /// Tokens of the Stop hook's requests and of compactions.
    pub other_tokens: i64,
    /// The user's messages that got any context; the deliveries before
    /// shell commands are not messages (#305, see the module doc).
    pub prompts_with_context: i64,
    /// Of those, the messages the relevance judge failed on: their weak
    /// entries went in unfiltered (#291).
    pub prompts_judge_failed: i64,
    /// What the relevance judge did on the messages, those that got no
    /// context included (#503).
    pub judge: JudgeStats,
    pub rules: i64,
    /// Distinct items injected.
    pub injected: i64,
    pub hits: i64,
    pub read: i64,
    pub noise: i64,
    pub misses: i64,
    /// Given items by signal.
    pub by_signal: BTreeMap<Option<Signal>, SignalCounts>,
    /// What became of each given item.
    pub outcomes: BTreeMap<i64, ItemOutcome>,
    /// The missed items, by id.
    pub missed: Vec<i64>,
    /// The entry that is each missed item's miss (#428).
    pub miss_entries: BTreeMap<i64, MissEntry>,
    /// Subagents of the session that used nomd, the tokens that reached
    /// them (the guide, what they pulled) and how many items they pulled
    /// whole: distinct per subagent, title lines left out (#306).
    pub subagents: i64,
    pub subagent_tokens: i64,
    pub subagent_pulls: i64,
}

impl SessionStats {
    /// Every token that reached the main conversation: the sum of its
    /// entries of context in the session's log.
    pub fn tokens(&self) -> i64 {
        self.start_tokens + self.prompt_tokens + self.pulled_tokens + self.other_tokens
    }
}

impl Store {
    /// Stats of the `limit` most recent sessions that got any injection or
    /// wrote anything, newest first.
    pub fn session_stats(&self, limit: usize) -> Result<Vec<SessionStats>> {
        let conn = self.connection();
        let sessions: Vec<(i64, String, Option<String>)> = db::rows(
            conn,
            "SELECT s.id, s.started_at, s.branch FROM sessions s
                  WHERE EXISTS (SELECT 1 FROM injections j WHERE j.session_id = s.id)
                     OR EXISTS (SELECT 1 FROM events e WHERE e.session_id = s.id)
                  ORDER BY s.id DESC LIMIT ?1",
            [limit as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        sessions
            .into_iter()
            .map(|(sid, started_at, branch)| stats_of(conn, sid, started_at, branch))
            .collect()
    }

    /// Stats of session `id`; `None` if there is no such session.
    pub fn session_stat(&self, id: i64) -> Result<Option<SessionStats>> {
        let conn = self.connection();
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT started_at, branch FROM sessions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(started_at, branch)| stats_of(conn, id, started_at, branch))
            .transpose()
    }

    /// The texts injected into any conversation, each once, the newest
    /// first: what `nomd calibrate` takes its samples from (#227).
    pub fn injected_texts(&self) -> Result<Vec<InjectedText>> {
        let rows = db::rows(
            self.connection(),
            "SELECT target_type, title_only, piece, text
               FROM injections
              WHERE text IS NOT NULL AND trim(text) <> ''
              GROUP BY target_type, title_only, piece, text
              ORDER BY max(id) DESC",
            [],
            |r| {
                Ok(InjectedText {
                    target_type: r.get(0)?,
                    title_only: r.get(1)?,
                    piece: r.get(2)?,
                    text: r.get(3)?,
                })
            },
        )?;
        Ok(rows)
    }

    /// Everything injected into session `id`, in order: the context
    /// history the web page shows.
    pub fn injection_log(&self, id: i64) -> Result<Vec<Injection>> {
        injections_of(self.connection(), id, "message, text")
    }
}

/// What the stats take as the message and the text of an entry, in
/// [`injections_of`]: neither, but the text of one recorded without its
/// tokens, which are counted from it. A session may keep megabytes of texts.
const COUNTED: &str = "NULL, CASE WHEN tokens IS NULL THEN text END";

/// The entries of `injections` of session `sid`, in the order they were
/// recorded; `texts` selects the message and the text of each.
fn injections_of(conn: &Connection, sid: i64, texts: &str) -> Result<Vec<Injection>> {
    let rows = db::rows(
        conn,
        &format!(
            "SELECT id, origin, target_type, target_id, score, tokens, at, epoch, signals,
                    via, {texts}, title_only, piece, agent, seen_event
               FROM injections WHERE session_id = ?1 ORDER BY id"
        ),
        [sid],
        |r| {
            Ok(Injection {
                id: r.get(0)?,
                origin: r.get(1)?,
                target_type: r.get(2)?,
                target_id: r.get(3)?,
                score: r.get(4)?,
                tokens: entry_tokens(r.get(5)?, r.get::<_, Option<String>>(11)?.as_deref()),
                at: r.get(6)?,
                epoch: r.get(7)?,
                signals: Signal::split(&r.get::<_, Option<String>>(8)?.unwrap_or_default()),
                via: r.get(9)?,
                message: r.get(10)?,
                text: r.get(11)?,
                title_only: r.get(12)?,
                piece: r.get(13)?,
                agent: r.get(14)?,
                seen_event: r.get(15)?,
            })
        },
    )?;
    Ok(rows)
}

/// The tokens of an entry: as recorded, or, for one recorded without them
/// (pulls before #212), what its kept text weighs. `None` when neither is
/// known.
pub(crate) fn entry_tokens(tokens: Option<i64>, text: Option<&str>) -> Option<i64> {
    use crate::context::{DEFAULT_COUNTER, TokenCounter};
    tokens.or_else(|| {
        text.filter(|t| !t.trim().is_empty())
            .map(|t| DEFAULT_COUNTER.tokens(t) as i64)
    })
}

/// A text of `injections` and what it is, as [`Injection`] says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectedText {
    pub target_type: String,
    pub title_only: bool,
    pub piece: Option<String>,
    pub text: String,
}

/// One entry of `injections`.
#[derive(Debug, Clone, PartialEq)]
pub struct Injection {
    pub id: i64,
    /// `start`, `prompt`, `pulled` (the agent asked for it), `stop` (the
    /// Stop hook's request) or `compact` (the PreCompact hook's
    /// instructions).
    pub origin: String,
    /// `item`, `rule`, `session` (a handoff) or `text`: a piece of the
    /// context about no entry, named by `piece`.
    pub target_type: String,
    pub target_id: i64,
    pub score: Option<f64>,
    pub tokens: Option<i64>,
    pub at: String,
    /// Context epoch: it changes when the conversation lost what was
    /// injected (compaction), and everything may come again.
    pub epoch: i64,
    pub signals: Vec<Signal>,
    /// What exactly brought it: the hook and its source (`SessionStart
    /// startup`, `UserPromptSubmit`) or the tool or command the agent used
    /// (`MCP show`, `nomd show`, `MCP todo`, `nomd handoff`). `None` in
    /// entries recorded before nomd kept it.
    pub via: Option<String>,
    /// For a message's entries: the start of that message.
    pub message: Option<String>,
    /// Exactly what went into the conversation. `None` in entries recorded
    /// before nomd kept it.
    pub text: Option<String>,
    /// Only the title line went in.
    pub title_only: bool,
    /// For a `text` entry, what it is: the name ([`Piece::as_str`]) of one
    /// of the pieces [`Piece`] lists, the only names this version records. A
    /// name outside it was recorded by another version.
    pub piece: Option<String>,
    /// The subagent whose conversation it reached; `None` for the main
    /// one (#146).
    pub agent: Option<String>,
    /// The last event when its text was read: it goes after that event
    /// and before the next. `None` in entries recorded before nomd kept
    /// it.
    pub seen_event: Option<i64>,
}

/// What became of one given item in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemOutcome {
    Hit,
    Read,
    Noise,
}

impl ItemOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemOutcome::Hit => "hit",
            ItemOutcome::Read => "read",
            ItemOutcome::Noise => "noise",
        }
    }
}

/// The entry that is an item's miss (#428): the main conversation's first
/// pull of it in full or its first change of it, whichever came first
/// (see the module doc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissEntry {
    /// The pull, by its id in `injections`.
    Pull(i64),
    /// The change, by its event's id.
    Change(i64),
}

/// Where an entry of `injections` stands among the session's entries and
/// events (#441, see the module doc).
#[derive(Debug)]
struct Mark {
    /// Its id: the order it was recorded in among the entries.
    row: i64,
    at: String,
    /// The last event when its text was read; `None` in entries recorded
    /// before it was kept.
    seen: Option<i64>,
}

impl Mark {
    /// Whether it came before entry `other`.
    fn before(&self, other: &Mark) -> bool {
        self.row < other.row
    }

    /// Whether it came before event `id`, recorded at `at`: the event came
    /// after the last one it saw. Without that mark, by time, where the
    /// same second counts as before.
    fn before_event(&self, id: i64, at: &str) -> bool {
        match self.seen {
            Some(seen) => seen < id,
            None => self.at.as_str() <= at,
        }
    }
}

/// What tells one message's entries from another's (#305).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Message {
    /// The message hook's call in the session's log.
    Call(i64),
    /// An entry with no call before it: the second it was recorded in.
    Second(String),
}

/// One event of a session that changes an item, or that ends a topic merge.
struct ItemEvent {
    id: i64,
    target_type: String,
    /// The topic's name for a merge.
    target_id: String,
    action: String,
    /// For a merge, its first event (`None` in those recorded before it was
    /// kept, #756).
    old_value: Option<String>,
    /// For a merge, the topic the other went into.
    new_value: Option<String>,
    at: String,
    agent: Option<String>,
}

impl ItemEvent {
    fn target(&self) -> Option<EventTarget<'_>> {
        EventTarget::parse(&self.target_type, &self.target_id)
    }

    /// The item it changes.
    fn item(&self) -> Option<i64> {
        self.target().map(EventTarget::item)
    }

    /// Whether it is the event `action` of the tag `name`.
    fn is_tag(&self, action: &str, name: &str) -> bool {
        self.action == action
            && matches!(self.target(), Some(EventTarget::Tag { name: n, .. }) if n == name)
    }
}

/// Takes out the topic merges and the tags they swapped. A merge writes, in
/// one transaction (so with ids in a row), each item's old tag out and, if
/// the item did not have it, the new one in, then the topic's removal, which
/// says where they begin. One recorded before it said so goes by the shape
/// of the events before it, where the same change made by hand right before
/// the merge cannot be told from the merge's (#756).
fn without_merges(changes: Vec<ItemEvent>) -> Vec<ItemEvent> {
    let mut keep = vec![true; changes.len()];
    for (m, merge) in changes.iter().enumerate() {
        if merge.target_type != "topic" {
            continue;
        }
        keep[m] = false;
        let first: Option<i64> = merge.old_value.as_deref().and_then(|v| v.parse().ok());
        if let Some(first) = first {
            let begin = changes[..m].partition_point(|c| c.id < first);
            keep[begin..m].fill(false);
            continue;
        }
        let from = merge.target_id.as_str();
        let into = merge.new_value.as_deref().unwrap_or_default();
        // Whether `i` is the merge's, its next one being so.
        let follows = |i: usize| changes[i].id + 1 == changes[i + 1].id;
        let mut end = m;
        while end > 0 && follows(end - 1) {
            let last = end - 1;
            if changes[last].is_tag("delete", from) {
                end = last;
            } else if last > 0
                && follows(last - 1)
                && changes[last].is_tag("create", into)
                && changes[last - 1].is_tag("delete", from)
                && changes[last - 1].item() == changes[last].item()
            {
                end = last - 1;
            } else {
                break;
            }
        }
        keep[end..m].fill(false);
    }
    changes
        .into_iter()
        .zip(keep)
        .filter_map(|(c, k)| k.then_some(c))
        .collect()
}

/// Stats of session `sid`: what its conversations were given and pulled,
/// what they changed, and what became of each item.
fn stats_of(
    conn: &Connection,
    sid: i64,
    started_at: String,
    branch: Option<String>,
) -> Result<SessionStats> {
    let mut s = SessionStats {
        session_id: sid,
        started_at,
        branch,
        ..SessionStats::default()
    };
    let mut agents: BTreeSet<String> = BTreeSet::new();
    let entries = s.count_subagents(injections_of(conn, sid, COUNTED)?, &mut agents);
    let calls = MessageCalls::read(conn, sid, &mut s.judge)?;
    s.count_messages(&entries, &calls);
    s.count_tokens(&entries);
    let got = Deliveries::read(entries);
    let changes = Changes::read(conn, sid, &mut agents)?;
    s.subagents = agents.len() as i64;
    s.count_given(&got, &changes);
    s.count_misses(&got, &changes);
    Ok(s)
}

/// The message hook's calls in the session's log (#305), in order: each with
/// the last injection it saw when it started. One message's hook ends before
/// the next one's starts, so what they saw only grows.
struct MessageCalls(Vec<(i64, i64)>);

impl MessageCalls {
    /// Those of session `sid`; what the judge did on each goes to `judge`.
    fn read(conn: &Connection, sid: i64, judge: &mut JudgeStats) -> Result<Self> {
        let logged: Vec<(i64, i64, Option<JudgeRun>)> = db::rows(
            conn,
            &format!(
                "SELECT id, seen_injection, {JUDGE_COLUMNS}
                   FROM calls
                  WHERE session_id = ?1 AND via = 'hook' AND name = 'UserPromptSubmit'
                    AND agent IS NULL
                  ORDER BY id"
            ),
            [sid],
            |r| Ok((r.get(0)?, r.get(1)?, judge_run(r, 2)?)),
        )?;
        for run in logged.iter().filter_map(|(_, _, run)| run.as_ref()) {
            judge.add(run);
        }
        Ok(Self(
            logged.iter().map(|(id, seen, _)| (*id, *seen)).collect(),
        ))
    }

    /// The message entry `e` answered: the last call that started before it
    /// was recorded, else (an entry from before the log) its second.
    fn message(&self, e: &Injection) -> Message {
        match self.0.partition_point(|&(_, seen)| seen < e.id) {
            0 => Message::Second(e.at.clone()),
            n => Message::Call(self.0[n - 1].0),
        }
    }
}

/// How the main conversation got its items, and when. Every delivery counts,
/// not only the first recorded: that one may have read a later event (see the
/// module doc).
#[derive(Default)]
struct Deliveries {
    /// Every time each item was given in full (at start, by a message), in
    /// the order recorded.
    given: BTreeMap<i64, Vec<Mark>>,
    /// The signals that first brought each (`None`: recorded before signals
    /// were).
    why: BTreeMap<i64, Vec<Option<Signal>>>,
    /// The first time each item was pulled.
    pulled: BTreeMap<i64, Mark>,
    /// Items pulled after they were first given: a read (#301). The entries
    /// come in the order they were recorded, so "after" holds even within
    /// one second, where comparing the times would not tell.
    pulled_after_given: BTreeSet<i64>,
    /// Every time each item came as a title line only.
    listed: BTreeMap<i64, Vec<Mark>>,
}

impl Deliveries {
    /// Of `entries`, those of the items.
    fn read(entries: Vec<Injection>) -> Self {
        let mut got = Self::default();
        for e in entries.into_iter().filter(|e| e.target_type == "item") {
            let id = e.target_id;
            let mark = Mark {
                row: e.id,
                at: e.at,
                seen: e.seen_event,
            };
            if e.title_only {
                got.listed.entry(id).or_default().push(mark);
            } else if e.origin == "pulled" {
                if got.given.contains_key(&id) {
                    got.pulled_after_given.insert(id);
                }
                got.pulled.entry(id).or_insert(mark);
            } else {
                got.why.entry(id).or_insert_with(|| {
                    if e.signals.is_empty() {
                        vec![None]
                    } else {
                        e.signals.into_iter().map(Some).collect()
                    }
                });
                got.given.entry(id).or_default().push(mark);
            }
        }
        got
    }
}

/// The items the session changed, each change as its event's id and time
/// (#441), and those it created.
#[derive(Default)]
struct Changes {
    /// The last change of each by any conversation: it decides a hit (any
    /// change since the delivery, #248). It keeps the last id and the latest
    /// time, for the entries without `seen_event`.
    last: BTreeMap<i64, (i64, String)>,
    /// The first change of each by the main conversation: it decides a miss
    /// (did it work on the item before it was given?).
    first_here: BTreeMap<i64, (i64, String)>,
    created: BTreeSet<i64>,
}

impl Changes {
    /// Those of session `sid`; the subagents that made one go to `agents`.
    fn read(conn: &Connection, sid: i64, agents: &mut BTreeSet<String>) -> Result<Self> {
        let events = db::rows(
            conn,
            "SELECT id, target_type, target_id, action, old_value, new_value, at, agent
                   FROM events
                  WHERE session_id = ?1
                    AND (target_type IN ('item', 'tag', 'ref')
                         OR (target_type = 'topic' AND field = 'merged_into'))
                  ORDER BY id",
            [sid],
            |r| {
                Ok(ItemEvent {
                    id: r.get(0)?,
                    target_type: r.get(1)?,
                    target_id: r.get(2)?,
                    action: r.get(3)?,
                    old_value: r.get(4)?,
                    new_value: r.get(5)?,
                    at: r.get(6)?,
                    agent: r.get(7)?,
                })
            },
        )?;
        let mut changes = Self::default();
        for e in without_merges(events) {
            let Some(item) = e.item() else { continue };
            // A new tag or reference is a `create` too, but not the item's.
            if e.target_type == "item" && e.action == "create" {
                changes.created.insert(item);
            }
            if let Some(agent) = e.agent {
                agents.insert(agent);
            } else {
                changes
                    .first_here
                    .entry(item)
                    .or_insert_with(|| (e.id, e.at.clone()));
            }
            let last = changes.last.entry(item).or_default();
            last.0 = e.id;
            if e.at > last.1 {
                last.1 = e.at;
            }
        }
        Ok(changes)
    }
}

impl SessionStats {
    /// Counts the share of the subagents, which go to `agents`, and gives
    /// back the entries of the main conversation (#150).
    fn count_subagents(
        &mut self,
        entries: Vec<Injection>,
        agents: &mut BTreeSet<String>,
    ) -> Vec<Injection> {
        // The items each subagent pulled whole (#306): a title line is no
        // pull, and a second `show` of one item is still one item.
        let mut pulled: BTreeSet<(String, i64)> = BTreeSet::new();
        let mut main = Vec::new();
        for e in entries {
            let Some(agent) = &e.agent else {
                main.push(e);
                continue;
            };
            self.subagent_tokens += e.tokens.unwrap_or(0);
            if e.origin == "pulled" && e.target_type == "item" && !e.title_only {
                pulled.insert((agent.clone(), e.target_id));
            }
            agents.insert(agent.clone());
        }
        self.subagent_pulls = pulled.len() as i64;
        main
    }

    /// Counts the messages that got any context, and those of them the judge
    /// failed on.
    fn count_messages(&mut self, entries: &[Injection], calls: &MessageCalls) {
        let mut all: BTreeSet<Message> = BTreeSet::new();
        let mut failed: BTreeSet<Message> = BTreeSet::new();
        for e in entries {
            // A shell command's rules are no message (#305).
            if e.origin != "prompt" || e.via.as_deref() == Some("PreToolUse") {
                continue;
            }
            let m = calls.message(e);
            if e.piece.as_deref() == Some(Piece::JudgeFailed.as_str())
                || e.signals.contains(&Signal::JudgeFailed)
            {
                failed.insert(m.clone());
            }
            all.insert(m);
        }
        self.prompts_with_context = all.len() as i64;
        self.prompts_judge_failed = failed.len() as i64;
    }

    /// Counts the tokens by what brought them, and the rules given.
    fn count_tokens(&mut self, entries: &[Injection]) {
        for e in entries {
            *match e.origin.as_str() {
                "start" => &mut self.start_tokens,
                "prompt" => &mut self.prompt_tokens,
                "pulled" => &mut self.pulled_tokens,
                _ => &mut self.other_tokens,
            } += e.tokens.unwrap_or(0);
            if e.target_type == "rule" && e.origin != "pulled" && !e.title_only {
                self.rules += 1;
            }
        }
    }

    /// Counts what became of each item given: a hit, a read or noise, for
    /// the session and for each signal that brought it.
    fn count_given(&mut self, got: &Deliveries, changes: &Changes) {
        self.injected = got.given.len() as i64;
        for (id, deliveries) in &got.given {
            // A change after a delivery: its last one came after one of them.
            let changed_since = changes
                .last
                .get(id)
                .is_some_and(|(event, at)| deliveries.iter().any(|d| d.before_event(*event, at)));
            let outcome = if changed_since {
                ItemOutcome::Hit
            } else if got.pulled_after_given.contains(id) {
                ItemOutcome::Read
            } else {
                ItemOutcome::Noise
            };
            *match outcome {
                ItemOutcome::Hit => &mut self.hits,
                ItemOutcome::Read => &mut self.read,
                ItemOutcome::Noise => &mut self.noise,
            } += 1;
            self.outcomes.insert(*id, outcome);
            for signal in &got.why[id] {
                let counts = self.by_signal.entry(*signal).or_default();
                counts.given += 1;
                *match outcome {
                    ItemOutcome::Hit => &mut counts.hits,
                    ItemOutcome::Read => &mut counts.read,
                    ItemOutcome::Noise => &mut counts.noise,
                } += 1;
            }
        }
    }

    /// Counts the misses: the items the main conversation pulled or changed
    /// before it was given them, but those the session created.
    fn count_misses(&mut self, got: &Deliveries, changes: &Changes) {
        let looked_up: BTreeSet<i64> = got
            .pulled
            .keys()
            .chain(changes.first_here.keys())
            .copied()
            .filter(|id| !changes.created.contains(id))
            .collect();
        for id in looked_up {
            // Given, or listed by its title, before the session first went
            // for it: some delivery or title line before its first pull (by
            // the order of the entries) and before its first change (by the
            // event the entry saw), whichever it has.
            let pull = got.pulled.get(&id);
            let change = changes.first_here.get(&id);
            let ahead = |m: &Mark| {
                pull.is_none_or(|p| m.before(p))
                    && change.is_none_or(|(event, at)| m.before_event(*event, at))
            };
            let mut came = got.given.get(&id).into_iter().chain(got.listed.get(&id));
            if came.any(|marks| marks.iter().any(ahead)) {
                continue;
            }
            // The miss is the pull, unless the change came before it.
            let entry = match (pull, change) {
                (Some(p), Some((event, at))) if !p.before_event(*event, at) => {
                    MissEntry::Change(*event)
                }
                (Some(p), _) => MissEntry::Pull(p.row),
                (None, Some((event, _))) => MissEntry::Change(*event),
                (None, None) => continue,
            };
            self.misses += 1;
            self.missed.push(id);
            self.miss_entries.insert(id, entry);
        }
    }
}

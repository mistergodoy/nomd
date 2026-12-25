//! One context being put together: what goes in within its budget, and what is
//! recorded of it.
//!
//! What does not fit in the budget becomes an index line (title and id, up
//! to `INDEX_MAX`, then "… and N more"), so it can come in full with a
//! later prompt. A rule's index line is its id, scope and the start of its
//! text, as in the start's list (#251): its whole line did not fit, so it
//! would not fit as an index line either, and the rule would never be
//! named. The index heading then points at `list_rules`, since `show`
//! takes an item's number. A rule with a command trigger fits alone in
//! `COMMAND_BUDGET` (`command_cost`): `create_rule` and
//! `set_rule_triggers` refuse a command trigger on a rule that does not,
//! which would only ever come as its index line before the command (the
//! budget is checked when written, as the start's is, #172).
//!
//! An item's body is never cut (#174): it comes whole, or, past
//! `BODY_MAX_CHARS`, the item comes as its title line with the body's size,
//! recorded as `title_only`, so `show` brings it whole. A body cut short
//! made the agent call `show` with `full`, and its start came twice.
//!
//! The budget is the whole text's (#154): the preamble (the guide, at the
//! start) counts from the beginning, and an index line goes in only while
//! it fits. Only the lines that say a list was cut ("… and N more", "did
//! not fit the budget") may go past it. The start is different: what was
//! recorded goes in whole there (#171, #172; see above).
//!
//! # What is recorded
//!
//! Everything a context puts into the conversation goes to `injections`,
//! in order, with the exact text that went in (`injections.text`), which
//! the session page shows: the records of one context add up to its text
//! (#103; `Builder::emit` is the one way into it). An entry about an item,
//! rule or handoff names it; any other piece (the guide, a heading, the
//! brief, an open session, a note) is `target_type = 'text'`, named by
//! `injections.piece` (every name in [`Piece`]). Text said outside a
//! context (the start's `nomd verify` notes, the Stop hook's request, the
//! MCP server's instructions) goes in through `Store::record_text`. Such pieces count as tokens in
//! `nomd stats`, never as hit or noise, and never as given. A title line (the start's item lists, an index line) is recorded
//! with `title_only`: it does not count as given, so it neither blocks a
//! later full injection nor counts as hit or noise (`metrics.rs`).

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::budget::{HookLimit, TokenCounter, utf16_len};
use super::guide::GUIDE;
use super::signal::Signal;
use super::{Context, Piece};
use crate::{Result, Store};

/// How much of the message is kept with its injections (`injections.message`).
const MESSAGE_CHARS: usize = 120;

const INDEX_MAX: usize = 12;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Item(i64),
    Rule(i64),
    Session(i64),
}

impl Target {
    pub(super) fn parts(self) -> (&'static str, i64) {
        match self {
            Target::Item(id) => ("item", id),
            Target::Rule(id) => ("rule", id),
            Target::Session(id) => ("session", id),
        }
    }
}

/// Accumulates sections within the budget and remembers what to record.
pub(super) struct Builder<'a> {
    conn: &'a Connection,
    counter: &'a dyn TokenCounter,
    origin: &'static str,
    /// What brings this context ([`Store::set_context_via`]).
    pub(super) via: Option<String>,
    /// The start of the message, for a prompt: its secrets masked
    /// ([`message_start`]).
    pub(super) message: Option<String>,
    session: Option<(i64, i64)>,
    /// The conversation of the session: a subagent's id, `None` for the
    /// main one (#146).
    agent: Option<String>,
    /// When the session's context epoch last advanced, and the last event
    /// before it (`None` for a reset recorded before that column).
    reset_at: Option<String>,
    reset_event: Option<i64>,
    /// The last event when this context started reading
    /// ([`Store::event_mark`]): a later one is not in its text.
    seen_event: i64,
    /// The store's ([`Store::set_interrupt`]): once it says the caller
    /// gave up, nothing is recorded.
    interrupt: Option<crate::Interrupt>,
    /// Built in a [`Store::atomically`] of the caller's: recorded in its
    /// transaction ([`Builder::finish`]).
    in_atomically: bool,
    pub(super) budget: usize,
    pub(super) used: usize,
    /// The text's length cap, in `limit`'s measure (the start's, #244; no
    /// cap elsewhere), and its length so far, the preamble included.
    pub(super) chars_max: usize,
    chars: usize,
    /// The harness's measure of the text ([`Builder::measured_for`]).
    limit: HookLimit,
    /// Opens the text ([`Builder::finish`]); counted from the start (#154).
    preamble: &'static str,
    out: String,
    section: Option<String>,
    records: Vec<Record>,
    /// Title lines of what did not fit, with what each is about.
    index: Vec<(String, Option<Target>)>,
    overflow: usize,
}

/// One row of `injections` to write: exactly the text that went in. The
/// records of one context, in order, add up to its text (#103).
struct Record {
    /// What the entry is about; `None` for a piece of text of its own
    /// (`injections.target_type = 'text'`), named by `piece`.
    target: Option<Target>,
    piece: Option<Piece>,
    score: Option<f64>,
    tokens: usize,
    signals: String,
    text: String,
    /// Only the title line went in (`injections.title_only`).
    title_only: bool,
}

impl<'a> Builder<'a> {
    /// `preamble` opens the text if anything goes in (or always, for
    /// [`Builder::finish`]'s `always`); it counts against `budget` from
    /// the start, like everything else in the text (#154).
    pub(super) fn new(
        store: &'a Store,
        counter: &'a dyn TokenCounter,
        origin: &'static str,
        budget: usize,
        seen_event: i64,
        preamble: &'static str,
    ) -> Result<Self> {
        let session = match store.actor().session_id {
            Some(id) => Some((id, store.context_epoch()?)),
            None => None,
        };
        let (reset_at, reset_event) = match session {
            Some((id, _)) => store
                .connection()
                .query_row(
                    "SELECT context_reset_at, context_reset_event FROM sessions WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .unwrap_or((None, None)),
            None => (None, None),
        };
        Ok(Self {
            conn: store.connection(),
            counter,
            origin,
            via: store.context_via().map(str::to_owned),
            message: None,
            session,
            agent: store.actor().agent.clone(),
            reset_at,
            reset_event,
            seen_event,
            interrupt: store.interrupt().cloned(),
            in_atomically: store.in_atomically(),
            budget,
            used: if preamble.is_empty() {
                0
            } else {
                counter.tokens(&format!("{preamble}\n"))
            },
            chars_max: usize::MAX,
            chars: if preamble.is_empty() {
                0
            } else {
                utf16_len(preamble) + 1
            },
            limit: HookLimit::ClaudeCode,
            preamble,
            out: String::new(),
            section: None,
            records: Vec::new(),
            index: Vec::new(),
            overflow: 0,
        })
    }

    /// The text measured as `limit`'s harness measures it from here on,
    /// the preamble included (#649). Before anything goes in.
    pub(super) fn measured_for(&mut self, limit: HookLimit) {
        self.limit = limit;
        self.chars = if self.preamble.is_empty() {
            0
        } else {
            limit.len(self.preamble) + 1
        } + limit.len(&self.out);
    }

    /// Whether this session already got `target` in the current epoch and
    /// it has not changed since (`changed_at`, its last change), or wrote
    /// it itself ([`Builder::written_here`]). A change made by this session
    /// alone does not count: the agent made it, so the conversation has it
    /// (an update, a claim, a tag). A handoff goes by
    /// [`Store::handoff_given`] instead: its text alone counts (#309).
    pub(super) fn already(&self, target: Target, changed_at: &str) -> Result<bool> {
        let Some((session, epoch)) = self.session else {
            return Ok(false);
        };
        let (kind, id) = target.parts();
        // Events that change the target: its own (not its creation, which
        // came before any injection), and for an item its tags and refs
        // (`id:…`), which do not move its `updated_at` and are looked for
        // here alone (#430): an entry recorded before `seen_event` was kept
        // goes by `changed_at` first, which says nothing of them.
        let given: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM injections i
                             WHERE i.session_id = ?1 AND i.epoch = ?2 AND i.agent IS ?7
                               AND i.target_type = ?3 AND i.target_id = ?4
                               AND i.title_only = 0
                               AND ((i.seen_event IS NULL AND i.at >= ?5)
                                    OR NOT EXISTS (
                                    SELECT 1 FROM events e
                                     WHERE (CASE WHEN i.seen_event IS NULL THEN e.at > i.at
                                                 ELSE e.id > i.seen_event END)
                                       AND NOT (e.session_id IS ?1 AND e.agent IS ?7)
                                       AND ((e.target_type = ?3 AND e.target_id = ?6 AND e.action <> 'create')
                                         OR (?3 = 'item'
                                             AND e.target_type IN ('tag', 'ref')
                                             AND e.target_id LIKE ?6 || ':%')))))",
            params![
                session,
                epoch,
                kind,
                id,
                changed_at,
                id.to_string(),
                self.agent
            ],
            |r| r.get(0),
        )?;
        Ok(given || self.written_here(session, target)?)
    }

    /// An item this session created in its current epoch, or a rule it
    /// created or switched on or off there (a rule changes no other way),
    /// changed since only by this session (an item's tags and references
    /// count, as in [`Builder::already`], #430): the agent wrote it, so it is in
    /// the conversation already (#87). A compaction after the write puts
    /// it back in play: a write after the reset's last event, or, for a
    /// reset recorded before that column, strictly after its time
    /// (timestamps have 1 s resolution).
    fn written_here(&self, session: i64, target: Target) -> Result<bool> {
        let (kind, id) = target.parts();
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM events c
                  WHERE c.target_type = ?3 AND c.target_id = ?2
                    AND (c.action = 'create' OR ?3 = 'rule') AND c.session_id = ?1
                    AND c.agent IS ?6
                    AND (CASE WHEN ?5 IS NOT NULL THEN c.id > ?5
                              ELSE ?4 IS NULL OR c.at > ?4 END)
                    AND NOT EXISTS (
                        SELECT 1 FROM events o
                         WHERE ((o.target_type = ?3 AND o.target_id = ?2)
                             OR (?3 = 'item' AND o.target_type IN ('tag', 'ref')
                                 AND o.target_id LIKE ?2 || ':%'))
                           AND o.id > c.id
                           AND NOT (o.session_id IS ?1 AND o.agent IS ?6)))",
            params![
                session,
                id.to_string(),
                kind,
                self.reset_at,
                self.reset_event,
                self.agent
            ],
            |r| r.get(0),
        )?)
    }

    /// Whether this session got `target`'s title line in the current epoch:
    /// the conversation has it, so a claim does not list it again.
    pub(super) fn listed(&self, target: Target) -> Result<bool> {
        let Some((session, epoch)) = self.session else {
            return Ok(false);
        };
        let (kind, id) = target.parts();
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM injections
                             WHERE session_id = ?1 AND epoch = ?2 AND target_type = ?3
                               AND target_id = ?4 AND title_only = 1 AND agent IS ?5)",
            params![session, epoch, kind, id, self.agent],
            |r| r.get(0),
        )?)
    }

    /// Starts a section; its header is written with its first entry.
    pub(super) fn section(&mut self, title: impl Into<String>) {
        self.section = Some(title.into());
    }

    /// Adds an entry if it fits. Returns whether it was added.
    pub(super) fn push(
        &mut self,
        text: &str,
        target: Target,
        score: f64,
        signals: &BTreeSet<Signal>,
    ) -> bool {
        self.add(text, Some(target), None, Some(score), signals, false)
    }

    /// Adds a piece of text about no entry (the brief, an open session, a
    /// note) if it fits, recorded as `piece`.
    pub(super) fn push_text(&mut self, text: &str, piece: Piece) -> bool {
        self.add(text, None, Some(piece), None, &BTreeSet::new(), false)
    }

    /// Adds an entry's title line if it fits: recorded as `title_only`,
    /// so the history shows it but the entry counts as not given.
    pub(super) fn push_title(&mut self, line: &str, target: Target) -> bool {
        self.add(line, Some(target), None, None, &BTreeSet::new(), true)
    }

    fn add(
        &mut self,
        text: &str,
        target: Option<Target>,
        piece: Option<Piece>,
        score: Option<f64>,
        signals: &BTreeSet<Signal>,
        title_only: bool,
    ) -> bool {
        let header = self
            .section
            .as_ref()
            .map(|s| format!("## {s}\n"))
            .unwrap_or_default();
        // Costed as it goes out, with the line break it may get: what
        // `emit` records, so `used` is the sum of the records' tokens and
        // the whole text, which never costs more than its pieces, fits the
        // budget (#307).
        let mut text = text.to_owned();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let cost = self.counter.tokens(&header) + self.counter.tokens(&text);
        let chars = self.limit.len(&header) + self.limit.len(&text);
        if self.used + cost > self.budget || self.chars + chars > self.chars_max {
            return false;
        }
        if self.section.take().is_some() {
            self.emit(
                header,
                None,
                Some(Piece::Heading),
                None,
                String::new(),
                false,
            );
        }
        self.emit(
            text,
            target,
            piece,
            score,
            Signal::join(signals),
            title_only,
        );
        self.used += cost;
        true
    }

    /// The one way into the context's text: every piece goes out with its
    /// record, so what is recorded is exactly what was said (#103).
    fn emit(
        &mut self,
        text: String,
        target: Option<Target>,
        piece: Option<Piece>,
        score: Option<f64>,
        signals: String,
        title_only: bool,
    ) {
        self.out.push_str(&text);
        self.chars += self.limit.len(&text);
        self.records.push(Record {
            target,
            piece,
            score: score.filter(|_| !title_only),
            tokens: self.counter.tokens(&text),
            signals,
            text,
            title_only,
        });
    }

    /// Title line for what did not fit (`target`: what it is about, recorded
    /// as `title_only` when the line goes out).
    pub(super) fn index(&mut self, line: String, target: Option<Target>) {
        if self.index.len() < INDEX_MAX {
            self.index.push((line, target));
        } else {
            self.overflow += 1;
        }
    }

    /// `always`: the preamble goes out even with nothing under it (the
    /// start of a session: the guide matters most in an empty project).
    pub(super) fn finish(mut self, always: bool) -> Result<Context> {
        let preamble = self.preamble;
        let indexed = self.index.len() + self.overflow;
        // The index lines that still fit the budget, with their heading;
        // the rest is counted in "… and N more", which is said even past
        // the budget: otherwise nothing tells the agent there was more.
        // `show` takes an item's number, not a rule's (#251).
        let heading = if self
            .index
            .iter()
            .any(|(_, t)| matches!(t, Some(Target::Rule(_))))
        {
            "## also relevant (titles only; call show for an item's details, list_rules for a \
             rule's text)\n"
        } else {
            "## also relevant (titles only; call show for details)\n"
        };
        let mut room = self
            .budget
            .saturating_sub(self.used + self.counter.tokens(heading));
        let mut fit = 0;
        for (line, _) in &self.index {
            let cost = self.counter.tokens(&format!("{line}\n"));
            if cost > room {
                break;
            }
            room -= cost;
            fit += 1;
        }
        self.overflow += self.index.len() - fit;
        self.index.truncate(fit);
        let full = self
            .records
            .iter()
            .filter(|r| r.target.is_some() && !r.title_only)
            .count();
        if !self.index.is_empty() || self.overflow > 0 {
            self.emit(
                heading.into(),
                None,
                Some(Piece::Heading),
                None,
                String::new(),
                false,
            );
            for (line, target) in std::mem::take(&mut self.index) {
                let piece = target.is_none().then_some(Piece::Index);
                self.emit(
                    format!("{line}\n"),
                    target,
                    piece,
                    None,
                    String::new(),
                    true,
                );
            }
            if self.overflow > 0 {
                let more = format!("... and {} more\n", self.overflow);
                self.emit(more, None, Some(Piece::Index), None, String::new(), false);
            }
        }
        if self.out.is_empty() && !always {
            return Ok(Context::default());
        }
        if !preamble.is_empty() {
            let piece = if preamble == GUIDE {
                Piece::Guide
            } else {
                Piece::Preamble
            };
            let text = format!("{preamble}\n");
            self.records.insert(
                0,
                Record {
                    target: None,
                    piece: Some(piece),
                    score: None,
                    tokens: self.counter.tokens(&text),
                    signals: String::new(),
                    text: text.clone(),
                    title_only: false,
                },
            );
            self.out.insert_str(0, &text);
        }
        let text = std::mem::take(&mut self.out);
        debug_assert_eq!(
            text,
            self.records
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            "every piece of the context is recorded (#103)"
        );
        let tokens = self.counter.tokens(&text);
        if let Some((session, epoch)) = self.session {
            // Nothing is given once the caller gave up (#314).
            crate::store::check_interrupt(self.interrupt.as_ref())?;
            // A write around the Store's: each context asked
            // `Store::check_atomic` before it read anything (review of
            // edfadf8), so nothing it chose was read in a transaction left
            // stranded, which this one's `BEGIN` would only have refused.
            // In a transaction of the caller's (`Store::atomically`: the
            // start records its context with its notes, #700), part of it,
            // which keeps or undoes it all: this context's error fails it.
            let tx = if self.in_atomically {
                None
            } else {
                Some(self.conn.unchecked_transaction()?)
            };
            // One time for the whole delivery (#799): each entry taking its
            // own, one that crossed a second had two, and the metrics count
            // a message with no call in the log by its second.
            let at = now(self.conn)?;
            for r in &self.records {
                insert(
                    self.conn,
                    (session, epoch, self.agent.as_deref()),
                    self.origin,
                    self.via.as_deref(),
                    self.message.as_deref(),
                    r,
                    (self.seen_event, &at),
                )?;
            }
            if let Some(tx) = tx {
                tx.commit()?;
            }
        }
        Ok(Context {
            text,
            tokens,
            injected: full,
            indexed,
            ..Context::default()
        })
    }
}

/// The start of a message (or of a command) as kept with its injections:
/// masked whole, then cut to [`MESSAGE_CHARS`] (#311). Cut first, a key
/// across the cut loses its shape (and ends in `…`), the detector no longer
/// sees it, and its start was kept as it came.
pub(super) fn message_start(text: &str) -> String {
    crate::draft::cut(&crate::secrets::mask(text), MESSAGE_CHARS)
}

/// The time now, as the database's `at` columns keep it.
fn now(conn: &Connection) -> Result<String> {
    Ok(conn.query_row(&format!("SELECT {}", crate::store::NOW), [], |r| r.get(0))?)
}

/// Writes one record to `injections` for the conversation `conv` (the
/// session's id, its epoch and the subagent, `None` for the main one),
/// read when `seen_event` was the last event and recorded at `at`
/// ([`now`]), the same for every record of a delivery. `message` comes masked
/// ([`message_start`]): masking it here, already cut, missed a key across
/// the cut (#311).
fn insert(
    conn: &Connection,
    conv: (i64, i64, Option<&str>),
    origin: &str,
    via: Option<&str>,
    message: Option<&str>,
    r: &Record,
    (seen_event, at): (i64, &str),
) -> Result<()> {
    let (kind, id) = r.target.map_or(("text", 0), Target::parts);
    conn.execute(
        "INSERT INTO injections(session_id, origin, target_type, target_id, score, tokens,
                                epoch, signals, via, message, text, title_only, piece,
                                seen_event, agent, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            conv.0,
            origin,
            kind,
            id,
            r.score,
            r.tokens as i64,
            conv.1,
            (!r.signals.is_empty()).then_some(&r.signals),
            via,
            message,
            crate::secrets::mask(&r.text),
            r.title_only,
            r.piece,
            seen_event,
            conv.2,
            at
        ],
    )?;
    Ok(())
}

impl Store {
    /// Whether this session has a recorded piece of text named `piece`
    /// (`false` without a session).
    pub fn has_text(&self, piece: Piece) -> Result<bool> {
        let Some(id) = self.actor().session_id else {
            return Ok(false);
        };
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM injections
                             WHERE session_id = ?1 AND target_type = 'text' AND piece = ?2
                               AND agent IS ?3)",
            params![id, piece, self.actor().agent],
            |r| r.get(0),
        )?)
    }

    /// Records text that reaches the conversation outside a context built
    /// here: the start's `nomd verify` notes, the Stop hook's request, the
    /// MCP server's instructions, the PreCompact hook's (#103). `origin` is
    /// `start`, `prompt`, `pulled`, `stop` or `compact`; `piece` says what it is; `via` what brought it
    /// (else the one set by [`Store::set_context_via`]). No-op without a
    /// session.
    ///
    /// A write around the Store's: it asks `Store::check_atomic` before it
    /// reads the epoch and the last event it records the text with (review
    /// of edfadf8). In a transaction left stranded (a `reset_context` in
    /// it, its `ROLLBACK` failed) it read the epoch that transaction moved,
    /// wrote in it and said it recorded the text, which the next write of
    /// the store undid.
    pub fn record_text(
        &mut self,
        origin: &str,
        piece: Piece,
        via: Option<&str>,
        text: &str,
        counter: &dyn TokenCounter,
    ) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_interrupt()?;
        self.check_atomic()?;
        let record = Record {
            target: None,
            piece: Some(piece),
            score: None,
            tokens: counter.tokens(text),
            signals: String::new(),
            text: text.to_owned(),
            title_only: false,
        };
        let via = via.or(self.context_via());
        insert(
            self.connection(),
            (id, self.context_epoch()?, self.actor().agent.as_deref()),
            origin,
            via,
            None,
            &record,
            (self.event_mark()?, &now(self.connection())?),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::budget::{CharRatio, DEFAULT_COUNTER, PROMPT_BUDGET};
    use crate::model::Kind;

    /// The line break `add` puts at the end of an entry counts against the
    /// budget (#307): two entries of 11 characters cost 5 tokens each as
    /// written, but go out as 12 characters, 6 tokens each, so only one
    /// fits a budget of 10.
    #[test]
    fn the_added_line_break_counts() {
        let s = Store::open_in_memory(crate::Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: None,
        })
        .unwrap();
        let counter = CharRatio(2.2);
        let mut b = Builder::new(&s, &counter, "prompt", 10, 0, "").unwrap();
        assert!(b.push_text("abcdefghijk", Piece::Note));
        assert!(!b.push_text("lmnopqrstuv", Piece::Note));
        assert_eq!(b.used, b.records.iter().map(|r| r.tokens).sum::<usize>());
        // Under a section too: 6 + 3 for "## x\n" + 2 for "ab\n" (1 as
        // written) is past 10.
        b.section("x");
        assert!(!b.push_text("ab", Piece::Note));
        let c = b.finish(false).unwrap();
        assert_eq!(c.text, "abcdefghijk\n");
        assert!(c.tokens <= 10, "{c:?}");
    }

    /// #799: a delivery whose entries are written across the turn of a second
    /// is recorded at one time, so a message with no call in the log, told by
    /// its second, still counts one.
    #[test]
    fn a_delivery_that_crosses_a_second_is_one_message() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let new =
            |s: &mut Store, t: &str| s.create_item(crate::NewItem::new(Kind::Task, t)).unwrap();
        let (a, b) = (new(&mut s, "one"), new(&mut s, "other"));
        let sid = s.start_session(Some("claude-1")).unwrap();
        // Each entry is written more than a second after the one before.
        s.connection_mut()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(|event: TraceEvent<'_>| {
                    if let TraceEvent::Stmt(_, sql) = event
                        && sql.starts_with("INSERT INTO injections")
                    {
                        std::thread::sleep(std::time::Duration::from_millis(1100));
                    }
                }),
            )
            .unwrap();
        let begun = std::time::Instant::now();
        let ctx = s
            .context_prompt(&format!("#{a} #{b}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 2);
        assert!(begun.elapsed().as_millis() >= 2200, "the entries waited");

        let log = s.injection_log(sid).unwrap();
        assert!(log.iter().all(|j| j.at == log[0].at), "{log:?}");
        let st = s.session_stat(sid).unwrap().unwrap();
        assert_eq!(st.prompts_with_context, 1, "{st:?}");
    }
}

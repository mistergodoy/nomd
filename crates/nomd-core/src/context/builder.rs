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
//! context (the hooks' notes, notices and requests, the guide a subagent
//! gets, the MCP server's instructions and hints, what `todo` brings) goes
//! in through `Store::record_text`. Such pieces count as tokens in `nomd
//! stats`, never as hit or noise, and never as given. A title line (the
//! start's item lists, an index line) is recorded with `title_only`: it does
//! not count as given, so it neither blocks a later full injection nor
//! counts as hit or noise (`metrics.rs`).

use rusqlite::{Connection, params};

use super::budget::{HookLimit, TokenCounter, utf16_len};
use super::given::Conversation;
use super::guide::GUIDE;
use super::signal::{Score, Signal};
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
    counter: &'a dyn TokenCounter,
    origin: &'static str,
    /// What brings this context ([`Store::set_context_via`]).
    pub(super) via: Option<String>,
    /// The start of the message, or of the command (`$ ..`), that brings
    /// this context: its secrets masked ([`message_start`]).
    pub(super) message: Option<String>,
    /// Whom it is for; without a session nothing is recorded, nor known as
    /// given.
    pub(super) conversation: Option<Conversation<'a>>,
    /// The last event when this context started reading
    /// ([`Store::event_mark`]): a later one is not in its text.
    seen_event: i64,
    /// The store's ([`Store::set_interrupt`]): once it says the caller
    /// gave up, nothing is recorded.
    interrupt: Option<crate::Interrupt>,
    /// Built in a [`Store::atomically`] of the caller's: recorded in its
    /// transaction ([`Builder::record`]).
    in_atomically: bool,
    pub(super) budget: usize,
    pub(super) used: usize,
    /// How long the text may be, in `limit`'s measure (the start's, #244;
    /// no cap elsewhere), and how long it is so far, the preamble included.
    pub(super) len_max: usize,
    len: usize,
    /// The harness's measure of the text ([`Builder::measured_for`]).
    limit: HookLimit,
    /// Opens the text ([`Builder::finish`]); counted from the start (#154).
    preamble: &'static str,
    out: String,
    section: Option<String>,
    records: Vec<Record>,
    /// Title lines of what did not fit, with what each is about.
    index: Vec<(String, Target)>,
    overflow: usize,
}

/// One row of `injections` to write: exactly the text that went in. The
/// records of one context, in order, add up to its text (#103).
struct Record {
    what: What,
    tokens: usize,
    text: String,
}

/// What a record is.
enum What {
    /// An entry, whole: its points and its signals, as stored.
    Entry(Target, f64, String),
    /// Only an entry's title line (`injections.title_only`).
    Title(Target),
    /// A piece of text about no entry (`injections.target_type = 'text'`).
    Text(Piece),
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
        Ok(Self {
            counter,
            origin,
            via: store.context_via().map(str::to_owned),
            message: None,
            conversation: store.conversation()?,
            seen_event,
            interrupt: store.interrupt().cloned(),
            in_atomically: store.in_atomically(),
            budget,
            used: if preamble.is_empty() {
                0
            } else {
                counter.tokens(&format!("{preamble}\n"))
            },
            len_max: usize::MAX,
            len: if preamble.is_empty() {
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

    /// The text measured as `limit`'s harness measures it, the preamble
    /// included (#649). Before anything goes in.
    pub(super) fn measured_for(&mut self, limit: HookLimit) {
        self.limit = limit;
        self.len = if self.preamble.is_empty() {
            0
        } else {
            limit.len(self.preamble) + 1
        };
    }

    /// Whether the conversation has `target` as it is now
    /// ([`Conversation::has`]).
    pub(super) fn already(&self, target: Target, changed_at: &str) -> Result<bool> {
        match &self.conversation {
            Some(c) => c.has(target, changed_at),
            None => Ok(false),
        }
    }

    /// Starts a section; its header is written with its first entry.
    pub(super) fn section(&mut self, title: impl Into<String>) {
        self.section = Some(title.into());
    }

    /// Adds an entry if it fits. Returns whether it was added.
    pub(super) fn push(&mut self, text: &str, target: Target, score: &Score) -> bool {
        let signals = Signal::join(&score.signals);
        self.add(text, What::Entry(target, score.points, signals))
    }

    /// Adds a piece of text about no entry (the brief, an open session, a
    /// note) if it fits, recorded as `piece`.
    pub(super) fn push_text(&mut self, text: &str, piece: Piece) -> bool {
        self.add(text, What::Text(piece))
    }

    /// Adds an entry's title line if it fits: recorded as `title_only`,
    /// so the history shows it but the entry counts as not given.
    pub(super) fn push_title(&mut self, line: &str, target: Target) -> bool {
        self.add(line, What::Title(target))
    }

    fn add(&mut self, text: &str, what: What) -> bool {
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
        let len = self.limit.len(&header) + self.limit.len(&text);
        if self.used + cost > self.budget || self.len + len > self.len_max {
            return false;
        }
        if self.section.take().is_some() {
            self.emit(header, What::Text(Piece::Heading));
        }
        self.emit(text, what);
        self.used += cost;
        true
    }

    /// The one way into the context's text: every piece goes out with its
    /// record, so what is recorded is exactly what was said (#103).
    fn emit(&mut self, text: String, what: What) {
        self.out.push_str(&text);
        self.len += self.limit.len(&text);
        self.records.push(Record {
            what,
            tokens: self.counter.tokens(&text),
            text,
        });
    }

    /// Title line for what did not fit (`target`: what it is about, recorded
    /// as `title_only` when the line goes out).
    pub(super) fn index(&mut self, line: String, target: Target) {
        if self.index.len() < INDEX_MAX {
            self.index.push((line, target));
        } else {
            self.overflow += 1;
        }
    }

    /// The text, recorded. `always`: the preamble goes out even with nothing
    /// under it (the start of a session: the guide matters most in an empty
    /// project).
    pub(super) fn finish(mut self, always: bool) -> Result<Context> {
        let injected = self
            .records
            .iter()
            .filter(|r| matches!(r.what, What::Entry(..)))
            .count();
        let indexed = self.index.len() + self.overflow;
        self.write_index();
        if self.out.is_empty() && !always {
            return Ok(Context::default());
        }
        self.open();
        debug_assert_eq!(
            self.out,
            self.records
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            "every piece of the context is recorded (#103)"
        );
        self.record()?;
        Ok(Context {
            tokens: self.counter.tokens(&self.out),
            text: self.out,
            injected,
            indexed,
            ..Context::default()
        })
    }

    /// Writes the index: the title lines of what did not fit, those that
    /// still fit the budget, under their heading. The rest is counted in
    /// "... and N more", which is said even past the budget: otherwise
    /// nothing tells the agent there was more.
    fn write_index(&mut self) {
        let mut index = std::mem::take(&mut self.index);
        // `show` takes an item's number, not a rule's (#251).
        let heading = if index.iter().any(|(_, t)| matches!(t, Target::Rule(_))) {
            "## also relevant (titles only; call show for an item's details, list_rules for a \
             rule's text)\n"
        } else {
            "## also relevant (titles only; call show for details)\n"
        };
        let mut room = self
            .budget
            .saturating_sub(self.used + self.counter.tokens(heading));
        let mut fit = 0;
        for (line, _) in &index {
            let cost = self.counter.tokens(&format!("{line}\n"));
            if cost > room {
                break;
            }
            room -= cost;
            fit += 1;
        }
        let more = self.overflow + index.len() - fit;
        index.truncate(fit);
        if index.is_empty() && more == 0 {
            return;
        }
        self.emit(heading.into(), What::Text(Piece::Heading));
        for (line, target) in index {
            self.emit(format!("{line}\n"), What::Title(target));
        }
        if more > 0 {
            self.emit(format!("... and {more} more\n"), What::Text(Piece::Index));
        }
    }

    /// Opens the text with the preamble.
    fn open(&mut self) {
        if self.preamble.is_empty() {
            return;
        }
        let piece = if self.preamble == GUIDE {
            Piece::Guide
        } else {
            Piece::Preamble
        };
        let text = format!("{}\n", self.preamble);
        self.out.insert_str(0, &text);
        self.records.insert(
            0,
            Record {
                what: What::Text(piece),
                tokens: self.counter.tokens(&text),
                text,
            },
        );
    }

    /// Records in `injections` what the conversation was given.
    fn record(&self) -> Result<()> {
        let Some(c) = &self.conversation else {
            return Ok(());
        };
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
            Some(c.conn.unchecked_transaction()?)
        };
        let delivery = Delivery {
            session: c.session,
            epoch: c.epoch,
            agent: c.agent,
            origin: self.origin,
            via: self.via.as_deref(),
            message: self.message.as_deref(),
            seen_event: self.seen_event,
            at: now(c.conn)?,
        };
        for r in &self.records {
            delivery.insert(c.conn, r)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }
}

/// The start of a message (or of a command) as kept with its injections:
/// masked whole, then cut to [`MESSAGE_CHARS`] (#311). Cut first, a key
/// across the cut loses its shape (and ends in `…`), the detector no longer
/// sees it, and its start was kept as it came.
pub(super) fn message_start(text: &str) -> String {
    crate::text::cut(&crate::secrets::mask(text), MESSAGE_CHARS)
}

/// The time now, as the database's `at` columns keep it.
fn now(conn: &Connection) -> Result<String> {
    Ok(conn.query_row(&format!("SELECT {}", crate::store::NOW), [], |r| r.get(0))?)
}

/// What the records of one delivery have in common.
struct Delivery<'a> {
    session: i64,
    epoch: i64,
    /// The subagent it went to; `None` for the main conversation.
    agent: Option<&'a str>,
    origin: &'a str,
    via: Option<&'a str>,
    /// Masked already ([`message_start`]): masked here, already cut, a key
    /// across the cut was missed (#311).
    message: Option<&'a str>,
    /// The last event when what it says was read.
    seen_event: i64,
    /// One time for the whole delivery (#799): each entry taking its own,
    /// one that crossed a second had two, and the metrics count a message
    /// with no call in the log by its second.
    at: String,
}

impl Delivery<'_> {
    /// Writes record `r` to `injections`.
    fn insert(&self, conn: &Connection, r: &Record) -> Result<()> {
        let (target, title_only, piece) = match r.what {
            What::Entry(target, ..) => (Some(target), false, None),
            What::Title(target) => (Some(target), true, None),
            What::Text(piece) => (None, false, Some(piece)),
        };
        let (score, signals) = match &r.what {
            What::Entry(_, points, signals) => {
                (Some(*points), (!signals.is_empty()).then_some(signals))
            }
            _ => (None, None),
        };
        let (kind, id) = target.map_or(("text", 0), Target::parts);
        conn.execute(
            "INSERT INTO injections(session_id, origin, target_type, target_id, score, tokens,
                                    epoch, signals, via, message, text, title_only, piece,
                                    seen_event, agent, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                self.session,
                self.origin,
                kind,
                id,
                score,
                r.tokens as i64,
                self.epoch,
                signals,
                self.via,
                self.message,
                crate::secrets::mask(&r.text),
                title_only,
                piece,
                self.seen_event,
                self.agent,
                self.at
            ],
        )?;
        Ok(())
    }
}

impl Store {
    /// Whether this conversation ever got the piece of text `piece`, before
    /// a compaction too ([`Store::text_given`] is of its current epoch);
    /// `false` without a session.
    pub fn text_ever_given(&self, piece: Piece) -> Result<bool> {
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
    /// here (#103), as one [`Piece`]: the hooks' notes, notices and requests,
    /// the guide a subagent gets, the MCP server's instructions and hints,
    /// what `todo` brings. `origin` is `start`, `prompt`, `pulled`, `stop` or
    /// `compact`; `via` is what brought it (else the one set by
    /// [`Store::set_context_via`]). No-op without a session.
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
        let Some(session) = self.actor().session_id else {
            return Ok(());
        };
        self.check_interrupt()?;
        self.check_atomic()?;
        let delivery = Delivery {
            session,
            epoch: self.context_epoch()?,
            agent: self.actor().agent.as_deref(),
            origin,
            via: via.or(self.context_via()),
            message: None,
            seen_event: self.event_mark()?,
            at: now(self.connection())?,
        };
        delivery.insert(
            self.connection(),
            &Record {
                what: What::Text(piece),
                tokens: counter.tokens(text),
                text: text.to_owned(),
            },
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

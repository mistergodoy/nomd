//! What the start of a session brings (`Store::context_start`), within
//! `START_BUDGET`.
//!
//! In this order: the usage guide (`GUIDE`), the current time, local and
//! UTC (`Store::now_line`, #119), one line of what is overdue or due
//! within `DUE_WINDOW_DAYS` (`Store::due_soon`, #122), the markdown files
//! archived and still to convert (`Store::md_pending_line`, #133), the
//! project brief with the objective below it (#668, `Store::project_text`:
//! one piece, which `Store::brief_given` tells as given), the
//! `always` rules, the pending handoffs (newest first, each with its age),
//! one line naming the automatic handoffs that had no room (#489), one line
//! per other open session without a handoff, then one title line per rule
//! that is not `always` (#170), per item in progress, awaiting review,
//! waiting on the owner and waiting on something outside (`blocked`), and
//! per item to do. The items in one of those four statuses say since when
//! and how long (`since 2026-12-06, 2 days`, from the last status change);
//! the to-do list ends with one line for the items waiting on another item,
//! which the list leaves out (#120: `Store::waiting_on_items`). Dates cost a
//! few tokens a line, so the to-do lines and the per-prompt items go
//! without, except decisions and notes, which say when they were recorded.
//! The to-do list brings at least `START_TODO_MIN` items (every P0/P1 one if
//! there are more), most urgent first, then oldest (the order of
//! `Store::todo`), under a heading that says how many of how many (#95);
//! `nomd web` shows the same list on its Start tab (`Store::start_todo`,
//! #98). A worktree with a focus (`Store::focus`, #167) lists only the items
//! of its topics, names the focus in the heading and says how many it left
//! out; rules, the brief and the handoffs have no topic and always come. The
//! focus is chosen by whoever sets up the worktree, never inferred from a
//! message (#75 still holds for the per-prompt injection).
//!
//! What was recorded is read whole (#172): the guide, the time, the brief,
//! the `always` rules, the pending handoffs and the open sessions are
//! never cut. `START_BUDGET` holds the brief, the objective and the pending
//! handoffs together, and it is checked when they are written:
//! `Store::set_brief`, `Store::set_objective` and `Store::record_session`
//! refuse what would go past it, and the
//! automatic handoff is cut to fit when written (`Writer::auto_handoff`),
//! or written closed when the room left cannot hold a useful one (#286).
//! A branch's discard puts back the handoffs from elsewhere it closed even
//! past the budget (#345, [`branch`](crate::branch)): the budget is a guide,
//! held where someone chooses what to write, and what the start cannot fit
//! under the harness's limit is left out whole and named (see below).
//! Only the title lines, a listing and not a record, have a room of their
//! own: what the budget has left, and at least `START_TITLES_MIN_PERCENT`
//! of it. The closing lines say, per section, how many did not fit and
//! where they are listed (#310): `list_rules` for the rules, `list_items`
//! by status for the items in progress, awaiting review, waiting on the
//! owner or on something outside, `todo` for the to-do items; a line about
//! several items (what waits on another, how many are outside the focus) is
//! named, not counted as an item. Those items come as titles only (#92): the
//! agent calls `show` for one it needs, and a message about one still brings
//! its body. The title lines are recorded as `title_only`
//! ([`builder`](super::builder)). A resume in the same epoch
//! (`Store::context_start_within` with `resume`) brings only the `always`
//! rules and the handoffs not given yet, or changed since (a handoff
//! rewritten after it was given, #309, but for a model's rewrite of a draft,
//! #333): the conversation still has the rest.
//! The MCP tool `todo` does not send again what this put in the
//! conversation (`Store::brief_given`, `Store::handoff_given`), and sends
//! what it did not, recorded as given: the brief, the handoffs and, when
//! the MCP server's instructions only point to the guide
//! ([`GUIDE_POINTER`](super::guide::GUIDE_POINTER)), the guide (`Store::guide_given`). A start that
//! never came (the SessionStart hook failed or timed out, and the message
//! hook opened the session) has given none of them (#257): the message
//! hook says so once per epoch and sends the agent to `todo`, and the
//! `always` rules come with the message's context, as always. A start
//! that the message hook waited for no more, before it decided to give its
//! context, gives none of them either (#700, the hook's): it would reach
//! the conversation a turn late; so does one that finds, when it would
//! record its context, that the message hook already said it did not come
//! (#707). A start that began after that notice (`Store::missed_start_since`)
//! is of a later process, and gives them: what a start recorded as given is
//! given, for `todo` too. A notice whose hook ended before writing it
//! (`Store::missed_start_told`) is told again by the next message.
//!
//! Claude Code passes a hook's text on whole up to 10,000 characters;
//! past that the agent gets a file path and the first 2,000 characters,
//! and is not asked to read the file (#127). So the start stays under
//! `START_CHARS` ([`utf16_len`](super::budget::utf16_len)), the start hook's notes included (#244).
//! Codex passes on about 2,500 tokens, which it counts as a quarter of the
//! text's bytes of UTF-8, and past that gives a preview and the path of
//! the whole: there the start stays under `START_CHARS` bytes (#649). The
//! harness that runs the hook says which ([`HookLimit`]).
//! The title lines come last and give way first. A recorded piece that
//! still does not fit (a pending handoff, an `always` rule, even the
//! brief) is left out whole, never cut: it is not recorded, so nothing
//! counts it as given, and the closing lines, which always fit in the room
//! kept for them (`START_TAIL_CHARS`), name it and where it is (by id, the
//! first `LEFT_OUT_IDS` of a kind, then how many more, if any: a discard
//! may put back any number of handoffs, #345): `todo` brings the brief
//! and the handoffs this conversation was not given, and the next message
//! brings the `always` rules it was not given. An automatic handoff
//! recorded closed, with no room beside the pending ones, is only named, in
//! one line below them, while one of these is pending
//! (`Store::handoffs_crowded_out`, #489).

use std::fmt::Write as _;
use std::time::SystemTime;

use rusqlite::params;

use super::budget::{HookLimit, START_CHARS, TokenCounter};
use super::builder::{Builder, Target};
use super::guide::GUIDE;
use super::rules::push_rule;
use super::signal::{ALWAYS_RULE, HANDOFF, Score, Signal};
use super::titles::{START_TITLES_MIN_PERCENT, TitleLine, TitleSection, titles_cut_note};
use super::{Context, Piece};
use crate::draft::epoch_ms;
use crate::model::Item;
use crate::{Result, Store, render};

/// Room kept under the start's characters, while what was recorded is
/// placed, for the closing lines (what was left out and where it is,
/// always said): the most they take (#244). The closing lines on the
/// title lines that did not fit are measured from the titles and kept on
/// top of it (#310).
const START_TAIL_CHARS: usize = 700;
/// Ids the start names per kind of what it left out, at most; past that
/// the closing lines say how many more (#345; with none past it, no
/// count), and [`GUIDE`] says so with this number. They stay in `START_TAIL_CHARS` however many were left
/// out: a branch's discard puts back any number of handoffs, even past
/// `START_BUDGET`. Nothing is lost: `todo` brings every handoff the
/// conversation was not given, and `list_rules` every rule.
pub const LEFT_OUT_IDS: usize = 8;

/// The start warns of what is due within this many days, or overdue (#122).
const DUE_WINDOW_DAYS: i64 = 3;

const RESUME_PREAMBLE: &str = "nomd: new in the project database since this conversation's start:";

/// What the start of a session left out, whole, to stay under the harness's
/// limit (`limit`, #244, #649), for its closing lines.
#[derive(Default)]
struct LeftOut {
    limit: HookLimit,
    /// Lines of the start's own (the time, what is due, the markdown files).
    lines: Vec<&'static str>,
    brief: bool,
    rules: Vec<i64>,
    handoffs: Vec<i64>,
    /// Lines of other open sessions.
    sessions: usize,
}

impl LeftOut {
    /// The closing lines: what was left out and where it is, then the
    /// title lines that did not fit (`titles`, from
    /// [`TitleSection::place`](super::titles::TitleSection::place)). `None` when nothing was.
    fn note(&self, titles: &[String]) -> Option<String> {
        let mut whole = Vec::new();
        if !self.lines.is_empty() {
            whole.push(format!("- the line of {}", self.lines.join(", ")));
        }
        if self.brief {
            whole.push("- the project brief: call todo for it".to_owned());
        }
        if !self.rules.is_empty() {
            whole.push(format!(
                "- always rules {}: list_rules has them, and the user's next message brings them",
                id_list("R", &self.rules)
            ));
        }
        if !self.handoffs.is_empty() {
            whole.push(format!(
                "- pending handoffs of session(s) {}: call todo for them",
                id_list("", &self.handoffs)
            ));
        }
        if self.sessions > 0 {
            whole.push(format!(
                "- {} other open session(s): todo lists them",
                self.sessions
            ));
        }
        let mut out = String::new();
        if !whole.is_empty() {
            let _ = writeln!(
                out,
                "Left out whole, to keep this text under {}:",
                self.limit.named()
            );
            for line in whole {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out.push_str(&titles_cut_note(titles));
        (!out.is_empty()).then_some(out)
    }

    /// The most the closing lines take, heading included, once what was
    /// recorded has been placed: only which titles do not fit is not known
    /// yet, and `titles` is the most their closing lines can be.
    fn room(&self, titles: &[String]) -> usize {
        self.limit.len("## left out\n") + self.note(titles).map_or(0, |n| self.limit.len(&n))
    }
}

/// The start's line on the automatic handoffs of sessions `ids`, recorded
/// closed for lack of room beside the pending ones (#489).
fn crowded_out_line(ids: &[i64]) -> String {
    format!(
        "No room for the automatic handoff of session(s) {}: `nomd web` has them. \
         close_handoff the pending ones already done, to make room for the next.\n",
        id_list("", ids)
    )
}

/// `R3, R5, R8` (with `prefix` `R`): the first `LEFT_OUT_IDS`, then how
/// many more if there are any (no "and 0 more" when it names them all, the
/// review of ce390c6 on #345).
fn id_list(prefix: &str, ids: &[i64]) -> String {
    let mut out = ids
        .iter()
        .take(LEFT_OUT_IDS)
        .map(|id| format!("{prefix}{id}"))
        .collect::<Vec<_>>()
        .join(", ");
    if ids.len() > LEFT_OUT_IDS {
        let _ = write!(out, " and {} more", ids.len() - LEFT_OUT_IDS);
    }
    out
}

impl Store {
    /// Records the message hook's notice, `text`, that the session's start
    /// did not come ([`Piece::MissedStart`]), and when. Not written out yet:
    /// [`Store::missed_start_written`] says it was. Within the caller's
    /// transaction (`Store::atomically`), the one that read that it was
    /// missing. No-op without a session.
    pub fn tell_missed_start(&mut self, text: &str, counter: &dyn TokenCounter) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.record_text("prompt", Piece::MissedStart, None, text, counter)?;
        self.connection().execute(
            "UPDATE sessions SET missed_start_at = ?1, missed_start_written = 0 WHERE id = ?2",
            params![epoch_ms(SystemTime::now()), id],
        )?;
        Ok(())
    }

    /// The hook that recorded the notice ([`Store::tell_missed_start`])
    /// wrote its output: no message tells it again.
    pub fn missed_start_written(&mut self) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        self.connection().execute(
            "UPDATE sessions SET missed_start_written = 1 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// Whether this conversation was told in its current epoch that its
    /// start did not come: the notice recorded, and written out. One whose
    /// hook ended before writing it (#707) did not reach the conversation,
    /// while a start that found it gave nothing: it is to be told again.
    pub fn missed_start_told(&self) -> Result<bool> {
        Ok(self.text_given(Piece::MissedStart)?
            && self.connection().query_row(
                "SELECT missed_start_written FROM sessions WHERE id IS ?1",
                [self.actor().session_id],
                |r| r.get(0),
            )?)
    }

    /// Whether the notice that the start did not come was recorded in this
    /// conversation's current epoch at `began` or later (#707): while a
    /// start that began then ran. One from before is of an earlier process,
    /// and not about that start.
    pub fn missed_start_since(&self, began: SystemTime) -> Result<bool> {
        Ok(self.text_given(Piece::MissedStart)?
            && self.connection().query_row(
                "SELECT coalesce(missed_start_at >= ?2, 0) FROM sessions WHERE id IS ?1",
                params![self.actor().session_id, epoch_ms(began)],
                |r| r.get(0),
            )?)
    }

    /// Items neither closed nor archived due within `days` days of today
    /// (local date) or overdue, soonest first, each with its days from today
    /// (negative: overdue).
    pub fn due_soon(&self, days: i64) -> Result<Vec<(Item, i64)>> {
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {}, CAST(julianday(i.due) - julianday(date('now', 'localtime')) AS INTEGER)
               FROM items i
              WHERE i.due IS NOT NULL AND i.status NOT IN ('done', 'discarded')
                AND i.archived = 0
                AND i.due <= date('now', 'localtime', '+' || ?1 || ' days')
              ORDER BY i.due, i.priority, i.id",
            crate::store::ITEM_COLUMNS
        ))?;
        let rows = stmt.query_map([days], |r| {
            Ok((
                crate::store::item_from_row(r)?,
                r.get::<_, i64>(crate::store::ITEM_COLUMN_COUNT)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The current time, local and UTC, for the start of a session (#119):
    /// the agent's host gives the date at most, and stored times are UTC.
    pub fn now_line(&self) -> Result<String> {
        let (local, utc): (String, String) = self.connection().query_row(
            "SELECT strftime('%Y-%m-%d %H:%M', 'now', 'localtime'),
                    strftime('%Y-%m-%dT%H:%MZ', 'now')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(format!(
            "now: {local} local time ({utc}); the times below are UTC"
        ))
    }

    /// Context for the start of a session (SessionStart hook), within
    /// `START_CHARS` (Claude Code's measure).
    pub fn context_start(&mut self, budget: usize, counter: &dyn TokenCounter) -> Result<Context> {
        self.start_context(true, budget, START_CHARS, HookLimit::ClaudeCode, counter)
    }

    /// Context for a session that starts again in the same epoch (a
    /// resume): its conversation still has the first start, so only what
    /// is recorded and new comes (rules, handoffs, items in progress), not
    /// the guide, the brief, the open sessions or the to-do lines. Empty
    /// when nothing is new.
    pub fn context_resume(&mut self, budget: usize, counter: &dyn TokenCounter) -> Result<Context> {
        self.start_context(false, budget, START_CHARS, HookLimit::ClaudeCode, counter)
    }

    /// [`Store::context_start`], or with `resume` [`Store::context_resume`],
    /// within `chars` of `limit`'s measure instead of `START_CHARS`
    /// characters: the start hook keeps room for its own notes (#244), and
    /// measures as the harness that runs it does (#649).
    pub fn context_start_within(
        &mut self,
        resume: bool,
        budget: usize,
        chars: usize,
        limit: HookLimit,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.start_context(!resume, budget, chars, limit, counter)
    }

    fn start_context(
        &mut self,
        full: bool,
        budget: usize,
        len_max: usize,
        limit: HookLimit,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        // What it reads decides what it records as given (review of
        // edfadf8): nothing stranded is read.
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let preamble = if full { GUIDE } else { RESUME_PREAMBLE };
        let mut b = Builder::new(self, counter, "start", budget, mark, preamble)?;
        b.measured_for(limit);

        let titles = if full {
            self.start_titles()?
        } else {
            Vec::new()
        };
        // The most the closing lines on the titles can take: none placed.
        let all_cut: Vec<String> = titles.iter().flat_map(|s| s.place(|_| false)).collect();
        // What comes before the titles was recorded, and what is recorded
        // is read whole (#172): the brief and the pending handoffs were held
        // to the budget when written (but the handoffs a branch's discard
        // put back, which may pass it, #345), the rest is short. Only the
        // harness's limit holds it (#244, #649): a piece past it is left
        // out whole, never cut, and not recorded, so nothing counts it as
        // given; the closing lines name it (the first `LEFT_OUT_IDS` of a
        // kind, then how many more) and where it is.
        b.budget = usize::MAX;
        b.len_max =
            len_max.saturating_sub(START_TAIL_CHARS + limit.len(&titles_cut_note(&all_cut)));
        let mut left = LeftOut {
            limit,
            ..LeftOut::default()
        };
        if full {
            self.start_opening(&mut b, &mut left)?;
        }
        self.start_rules(&mut b, &mut left)?;
        self.start_handoffs(&mut b, &mut left)?;
        if full {
            self.start_beside(&mut b, &mut left)?;
        }

        // The title lines come after it all: they give way first. Their
        // room is what the budget has left, and at least `START_TITLES_MIN_PERCENT`
        // percent of it (#98), under the harness's limit less the room the
        // closing lines take.
        b.budget = budget.max(b.used + budget * START_TITLES_MIN_PERCENT / 100);
        b.len_max = len_max.saturating_sub(left.room(&all_cut));
        let cut = give_titles(&mut b, &titles);

        // Always said, past the budget, in the room kept for them:
        // otherwise nothing tells the agent what is missing.
        if let Some(note) = left.note(&cut) {
            b.section("left out");
            b.budget = usize::MAX;
            b.len_max = len_max;
            b.push_text(&note, Piece::Note);
        }
        b.finish(full)
    }

    /// What a start opens with: the time, what is due, the markdown files
    /// and the project. A resumed one has them.
    fn start_opening(&self, b: &mut Builder<'_>, left: &mut LeftOut) -> Result<()> {
        // The time, first: the handoffs and items below are dated in UTC.
        if !b.push_text(&self.now_line()?, Piece::Now) {
            left.lines.push("the current time");
        }
        // Then what is overdue or due soon (#122), one line.
        let due = render::due_line(&self.due_soon(DUE_WINDOW_DAYS)?);
        if !due.is_empty() && !b.push_text(&due, Piece::Due) {
            left.lines.push("what is due soon");
        }
        // Markdown files archived for conversion still waiting (#133).
        if let Some(md) = self.md_pending_line()?
            && !b.push_text(&md, Piece::Md)
        {
            left.lines.push("the markdown files to convert");
        }
        // The brief with the objective below it, one piece (#668):
        // `Store::brief_given` tells by it whether `todo` has to bring it.
        if let Some(project) = self.project_text()? {
            b.section("project");
            left.brief = !b.push_text(&project, Piece::Project);
        }
        Ok(())
    }

    /// The `always` rules.
    fn start_rules(&self, b: &mut Builder<'_>, left: &mut LeftOut) -> Result<()> {
        b.section("rules");
        let score = Score::of(ALWAYS_RULE, Signal::AlwaysRule);
        for r in self.list_rules(false)?.iter().filter(|r| r.always) {
            if !push_rule(b, r, &score)? {
                left.rules.push(r.id);
            }
        }
        Ok(())
    }

    /// Every handoff not taken over yet, newest first: with sessions in
    /// parallel, the latest one does not carry the others' next steps. One
    /// this conversation got is left out only as it is now: one rewritten
    /// since comes again on a resume (#309), as in `todo`.
    fn start_handoffs(&self, b: &mut Builder<'_>, left: &mut LeftOut) -> Result<()> {
        b.section("pending handoffs");
        let score = Score::of(HANDOFF, Signal::Handoff);
        for s in self.pending_handoffs()? {
            if self.handoff_given(s.id)? {
                continue;
            }
            let text = render::handoff_aged(&s, Some(&self.age(&s.started_at)?));
            if !b.push(&text, Target::Session(s.id), &score) {
                left.handoffs.push(s.id);
            }
        }
        Ok(())
    }

    /// What is beside the pending handoffs: the automatic ones with no room,
    /// and the other open sessions.
    fn start_beside(&self, b: &mut Builder<'_>, left: &mut LeftOut) -> Result<()> {
        // The automatic ones recorded closed, with no room beside those
        // still pending: one line names them, as nothing else tells the
        // agent of them (#489, the owner's answer).
        let crowded = self.handoffs_crowded_out()?;
        if !crowded.is_empty() && !b.push_text(&crowded_out_line(&crowded), Piece::Note) {
            left.lines.push("the automatic handoffs with no room");
        }
        // Sessions running in parallel (or dead before SessionEnd): one line
        // each, text and not a handoff given: their work is not handed over
        // yet.
        b.section("other open sessions");
        for s in self.open_sessions()? {
            let d = self.draft(s.id)?;
            if !b.push_text(&render::open_session(&s, &d), Piece::OpenSession) {
                left.sessions += 1;
            }
        }
        Ok(())
    }
}

/// The rules that are not `always`, the work that is started or waits and
/// what is to do: one title line each (#92, #170, #591). The agent calls show
/// for an item it needs; a message about one still brings its body. Recorded
/// as `title_only`. Returns the closing lines on what did not fit, counted per
/// section, as entries of its own kind, with where it is listed (#310).
fn give_titles(b: &mut Builder<'_>, titles: &[TitleSection]) -> Vec<String> {
    let mut cut = Vec::new();
    for section in titles {
        b.section(section.heading.clone());
        cut.extend(section.place(|line| match line {
            TitleLine::Entry(t, text) => b.push_title(text, *t),
            TitleLine::Summary(text, _) => b.push_text(text, Piece::Waiting),
        }));
    }
    cut
}

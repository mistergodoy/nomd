//! The handoff nomd makes for a session that left none: from its draft when it
//! ends, and from a model's summary after that.
//!
//! A session resumed after nomd wrote its automatic handoff gets a new one at
//! its end when it did something since, as
//! [`Draft::did_something`](super::Draft::did_something) counts work (#362):
//! it wrote, committed (as the Stop hook counts both), or its own changed
//! files are not those the handoff named (`handoff_files`). Only a write
//! counted before, and one that only edited files and committed kept the
//! handoff of before the resume. The files of the handoff that leave the
//! status while the session is idle leave what it names, as HEAD moved while
//! idle moves the commit it names (`Store::note_idle`). Names, not contents:
//! more changes to a file the handoff already named are not seen.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::{load, own_files};
use crate::context::{DEFAULT_COUNTER, START_BUDGET, TokenCounter};
use crate::model::Session;
use crate::store::{NOW, SESSION_COLUMNS, Writer, session_from_row, start_budget_used};
use crate::text::cut_chars;
use crate::{Result, Store, db};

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
    fn auto_handoff(&self, id: i64, summary: &str, next_step: &str, source: &str) -> Result<bool> {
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
            let room = START_BUDGET.saturating_sub(start_budget_used(self.conn, Some(id))?);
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
        // Told in the history, as when the agent writes it again (#211):
        // since when it is pending is read from there (#855).
        if source == "draft" && !no_room && session.taken_over_at.is_some() {
            let by = session
                .taken_over_by
                .map_or_else(|| "closed".to_owned(), |b| b.to_string());
            self.pending_again(id, Some(&by))?;
        }
        self.handoff_changed(
            id,
            (old_summary.as_deref(), old_next.as_deref()),
            (summary, next_step),
        )?;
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
            self.changed("session", id, "taken_over", None, Some(NO_ROOM))?;
        }
        // A model's text covers what the draft it rewrites covered, up to
        // the same event, commit and files (#333): a session that got the
        // draft has this handoff as it is now (`store::handoff_seen`), and
        // what the session wrote, committed or changed after the draft
        // (resumed meanwhile) is still after its handoff.
        if source == "draft" {
            self.handoff_covers(id, None)?;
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
/// [`Draft::did_something`](super::Draft::did_something) counts work (#362):
/// it wrote or committed ([`wrote_or_committed_since_handoff`]), or its own
/// changed files are not those the handoff named (`handoff_files`). Names
/// only: more changes to a file the handoff named are not seen. Files alone do
/// not make the Stop hook ask for a handoff: only the end counts them, whose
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
    pub transcript: String,
    pub draft: String,
}

impl Store {
    /// The sessions whose handoff nomd recorded closed, with no room for it
    /// at the start (#286), and which no one took over since: the start
    /// never showed it. A handoff closed by hand is not one (#489).
    pub fn handoffs_without_room(&self) -> Result<BTreeSet<i64>> {
        Ok(self.left_without_room_since(0)?.into_iter().collect())
    }

    /// Those of [`Store::handoffs_without_room`] left out after event
    /// `since`, in the order they were.
    fn left_without_room_since(&self, since: i64) -> Result<Vec<i64>> {
        db::rows(
            self.connection(),
            "SELECT s.id FROM sessions s
               JOIN events e ON e.id = (
                    SELECT max(t.id) FROM events t
                     WHERE t.target_type = 'session' AND t.target_id = CAST(s.id AS TEXT)
                       AND t.field = 'taken_over')
              WHERE s.taken_over_at IS NOT NULL AND s.taken_over_by IS NULL
                AND e.new_value = ?1 AND e.id > ?2
              ORDER BY e.id",
            params![NO_ROOM, since],
            |r| r.get(0),
        )
    }

    /// Those of [`Store::handoffs_without_room`] left out since the oldest of
    /// the handoffs still pending became so, in that order: the pending ones
    /// took the room. With these closed or taken over it is of the past, and
    /// there is none (#489).
    ///
    /// The events give the order, not the ids: a session may open before
    /// another and end after it (#855). Nor `handoff_event`, which moves on
    /// when a handoff still pending is recorded again.
    pub fn handoffs_crowded_out(&self) -> Result<Vec<i64>> {
        // Pending since its handoff was first written or, taken over or
        // closed since, since the event that made it pending again. Not
        // since the first text after the close: a model rewrites a closed
        // one, which stays closed. A draft that made it pending before that
        // event was recorded for drafts left only `handoff_event`.
        let since: Option<i64> = self.connection().query_row(
            "WITH closed(id, event) AS (
                 SELECT target_id, max(id) FROM events
                  WHERE target_type = 'session' AND field = 'taken_over'
                    AND new_value <> 'pending'
                  GROUP BY target_id)
             SELECT min(coalesce(
                    (SELECT min(e.id) FROM events e
                      WHERE e.target_type = 'session' AND e.target_id = CAST(s.id AS TEXT)
                        AND CASE WHEN c.event IS NULL THEN e.field IN ('summary', 'next_step')
                                 ELSE e.field = 'taken_over' AND e.id > c.event END),
                    s.handoff_event, 0))
               FROM sessions s LEFT JOIN closed c ON c.id = CAST(s.id AS TEXT)
              WHERE s.summary IS NOT NULL AND s.taken_over_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        since.map_or_else(|| Ok(Vec::new()), |e| self.left_without_room_since(e))
    }

    /// Ended sessions whose handoff came from the draft and was never
    /// given to a model.
    pub fn sessions_to_summarize(&self) -> Result<Vec<i64>> {
        db::rows(
            self.connection(),
            "SELECT id FROM sessions
                  WHERE handoff_source = 'draft' AND summarized_at IS NULL
                    AND transcript IS NOT NULL AND ended_at IS NOT NULL
                  ORDER BY id",
            [],
            |r| r.get(0),
        )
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

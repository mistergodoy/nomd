//! Review rounds by agents (#431, decision #434): what the reviewers of a
//! round find waits in tables of its own (`rounds`, `round_candidates`,
//! `round_batches`, `round_refs`, schema v32), never among the items,
//! until it is checked and promoted.
//!
//! A round goes:
//! - opened for the work it is part of ([`Store::open_round`]);
//! - each finding added as its reviewer writes it, one command per finding
//!   or per list of them ([`Store::add_candidates`]), with what a review
//!   records: severity, category, confidence, evidence, scenario, the unit
//!   of code it is about, files, topics, the items it cites and the
//!   candidates it bears on. A lead (something to look into) is a
//!   candidate too. A secret is refused at the entry, as an item's is, so
//!   whoever wrote it corrects it there, not at the promotion;
//! - the candidates grouped in batches ([`Store::make_batches`]), by unit
//!   by default, and each batch reserved by the reviewer that takes it
//!   ([`Store::next_batch`]) in one write transaction: two reviewers never
//!   take the same one. A reviewer cut off (a usage limit) is taken over by
//!   name: `next` gives a holder its batch back while it has candidates
//!   with no verdict;
//! - a verdict per candidate, one write each ([`Store::give_verdict`]);
//! - the confirmed ones promoted to items ([`Store::promotion_item`],
//!   [`Store::promote_candidate`]): the priority from the severity, the files
//!   as references, the topics its writer gave or, failing that, those of the
//!   items that already cite its files, links to the items it cites and
//!   between promoted candidates. The item is created by the same write as any
//!   other, and the candidate keeps its id in that transaction: a promotion
//!   run again, or cut midway, never makes an item twice. A decision is
//!   checked against the project objective in that write, as a new one is
//!   (#668): whoever promotes says what becomes of it.
//!
//! A refactoring round (#904, [`RoundKind::Refactor`], schema v45) goes the
//! same way, over what to refactor: a candidate is a debt when its writer
//! gives no kind, and the tasks and debts it promotes go under the item the
//! round is for, which so stays open until they are done, whatever
//! conversation does them. A bug found on the way does not: its fix changes
//! behavior, which no refactoring does. The script its agents follow is the
//! CLI's (`nomd round guide`).
//!
//! Isolation by construction (decision #434): the to-do list, the context,
//! the search, the judges and the export read the items only, so a
//! candidate reaches none of them.
//!
//! Every write of a round records its events, as any write (decision #13,
//! schema v34): opening and closing it (target `round`), making a batch and
//! reserving it (`round_batch`), adding a candidate and each reference it is
//! added with (the field named as the kind of reference in `round_refs`:
//! `file`, `tag`, `item`, `candidate`), putting it in a batch, each field its
//! verdict changes (`verdict_at` included) and each `not_same_as` it adds, and
//! the item its promotion made (`round_candidate`), with the session, the
//! conversation and the branch that wrote them. So the last event about a
//! candidate is its revision ([`Candidate::revision`]): any write on it moves
//! it on, a verdict given again the same, by the same reviewer, in the same
//! second included; a promotion compares it to know the candidate was not
//! written since it was read. The names the round keeps (`added_by`,
//! `verdict_by`, a batch's holder) are the reviewers' own, given to the
//! command: the events name a subagent's CLI command its conversation only
//! where the hook on shell commands recorded it (#525,
//! [`crate::shell_calls`]), and otherwise its session's main one. None of it
//! is a branch's pending work: a round is not put back by a branch discard,
//! and its writes neither register a branch nor make a resolved one active
//! again (`write_with(false)`), so `verify` does not read them as a resolved
//! branch's late writes. The items promoted have their events as any other. A
//! closed round is kept, as the record of what was looked at, refuted and
//! promoted.
//!
//! The rounds are here, opened and closed; the rest is in six parts:
//!
//! - `candidates`: what a reviewer writes, checked, kept and read back;
//! - `closeness`: how close in words two candidates are;
//! - `batches`: the candidates shared out among the reviewers;
//! - `verdicts`: what the check of a candidate found;
//! - `promotion`: the item a confirmed candidate becomes;
//! - `summary`: where a round stands, and the text that sums it up.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::model::str_enum;
use crate::store::{NOW, clean_title, get_item};
use crate::{Error, Kind, Result, Store, db, secrets};

mod batches;
mod candidates;
mod closeness;
mod promotion;
mod summary;
mod verdicts;

pub use batches::{Batch, Next};
pub use candidates::{Candidate, NewCandidate};
pub use closeness::CloseCandidate;
pub use promotion::Promoted;
pub use summary::RoundStatus;
pub use verdicts::VerdictGiven;

str_enum!(
    /// How bad a finding is, as its reviewer read it: the priority of the
    /// item it becomes ([`Severity::priority`]).
    Severity {
        Critical => "critical",
        High => "high",
        Medium => "medium",
        Low => "low",
        Info => "info",
    }
);

impl Severity {
    /// The priority of the item: critical P0 to info P4.
    pub fn priority(self) -> u8 {
        match self {
            Severity::Critical => 0,
            Severity::High => 1,
            Severity::Medium => 2,
            Severity::Low => 3,
            Severity::Info => 4,
        }
    }
}

str_enum!(
    /// How sure the reviewer is of a finding.
    Confidence {
        High => "high",
        Medium => "medium",
        Low => "low",
    }
);

str_enum!(
    /// What the check of a candidate found. Only a confirmed one is
    /// promoted; a duplicate names the candidate or the item it repeats.
    Verdict {
        Confirmed => "confirmed",
        Refuted => "refuted",
        Uncertain => "uncertain",
        Duplicate => "duplicate",
    }
);

str_enum!(
    /// What a round looks for (#904).
    RoundKind {
        /// Findings about the code.
        Review => "review",
        /// What to refactor in it.
        Refactor => "refactor",
    }
);

impl RoundKind {
    /// What a round of this kind is called.
    pub fn round_name(self) -> &'static str {
        match self {
            RoundKind::Review => "review round",
            RoundKind::Refactor => "refactoring round",
        }
    }

    /// [`RoundKind::round_name`], at the start of a sentence.
    pub fn round_title(self) -> &'static str {
        match self {
            RoundKind::Review => "Review round",
            RoundKind::Refactor => "Refactoring round",
        }
    }

    /// The kind of a candidate whose writer gave none.
    fn candidate_kind(self) -> Kind {
        match self {
            RoundKind::Review => Kind::Bug,
            RoundKind::Refactor => Kind::Debt,
        }
    }
}

/// A round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub id: i64,
    pub kind: RoundKind,
    /// The work the round is part of (the review task).
    pub item_id: i64,
    pub title: String,
    pub opened_by: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
}

fn round_from_row(r: &Row<'_>) -> rusqlite::Result<Round> {
    Ok(Round {
        id: r.get(0)?,
        item_id: r.get(1)?,
        title: r.get(2)?,
        opened_by: r.get(3)?,
        opened_at: r.get(4)?,
        closed_at: r.get(5)?,
        kind: r.get(6)?,
    })
}

const ROUND_COLUMNS: &str = "id, item_id, title, opened_by, opened_at, closed_at, kind";

fn get_round(conn: &Connection, id: i64) -> Result<Round> {
    conn.query_row(
        &format!("SELECT {ROUND_COLUMNS} FROM rounds WHERE id = ?1"),
        [id],
        round_from_row,
    )
    .optional()?
    .ok_or_else(|| Error::invalid(format!("no review round {id} (nomd round ls)")))
}

/// Round `id`, to be written to: refused once it is closed.
fn open_to_writes(conn: &Connection, id: i64) -> Result<Round> {
    let round = get_round(conn, id)?;
    if round.closed_at.is_some() {
        return Err(Error::invalid(format!(
            "{} {id} is closed: nothing more is written to it",
            round.kind.round_name()
        )));
    }
    Ok(round)
}

/// The name of a reviewer, trimmed; refused empty or with a line break.
fn reviewer_name(by: &str) -> Result<&str> {
    let by = by.trim();
    if by.is_empty() {
        return Err(Error::invalid("the reviewer's name is empty"));
    }
    if by.contains(crate::render::is_line_break) {
        return Err(Error::invalid("the reviewer's name has a line break"));
    }
    Ok(by)
}

fn item_exists(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM items WHERE id = ?1)",
        [id],
        |r| r.get(0),
    )?)
}

/// The candidates of round `id` whose duplicates come back to themselves, in
/// order: each repeats another of them, and none is kept.
fn duplicate_cycles(conn: &Connection, id: i64) -> Result<Vec<i64>> {
    db::rows(
        conn,
        "WITH RECURSIVE repeats(start, id) AS (
           SELECT id, duplicate_of FROM round_candidates
            WHERE round_id = ?1 AND duplicate_of IS NOT NULL
           UNION
           SELECT r.start, c.duplicate_of
             FROM repeats r JOIN round_candidates c ON c.id = r.id
            WHERE c.duplicate_of IS NOT NULL)
         SELECT start FROM repeats WHERE id = start ORDER BY start",
        [id],
        |r| r.get(0),
    )
}

impl Store {
    /// Opens a review round for the work item `item_id` (the review
    /// task), titled `title` or, without one, as that item. `by` opened it.
    pub fn open_round(&mut self, item_id: i64, title: Option<&str>, by: &str) -> Result<i64> {
        self.open_round_of(RoundKind::Review, item_id, title, by)
    }

    /// [`Store::open_round`], for a round of kind `kind`.
    pub fn open_round_of(
        &mut self,
        kind: RoundKind,
        item_id: i64,
        title: Option<&str>,
        by: &str,
    ) -> Result<i64> {
        let by = reviewer_name(by)?.to_owned();
        let title = title.map(clean_title).transpose()?.map(str::to_owned);
        if let Some(t) = &title {
            secrets::refuse("the title", t)?;
        }
        self.write_with(false, |w| {
            let item = get_item(w.conn, item_id)?;
            let title = title.unwrap_or(item.title);
            w.conn.execute(
                "INSERT INTO rounds(item_id, title, opened_by, kind) VALUES (?1, ?2, ?3, ?4)",
                params![item_id, title, by, kind],
            )?;
            let id = w.conn.last_insert_rowid();
            w.event("round", id, "create", None, None, Some(&title))?;
            Ok(id)
        })
    }

    /// The round `id`.
    pub fn round(&self, id: i64) -> Result<Round> {
        get_round(self.connection(), id)
    }

    /// The rounds, oldest first; only the open ones with `open_only`.
    pub fn rounds(&self, open_only: bool) -> Result<Vec<Round>> {
        db::rows(
            self.connection(),
            &format!(
                "SELECT {ROUND_COLUMNS} FROM rounds
              WHERE NOT ?1 OR closed_at IS NULL ORDER BY id"
            ),
            [open_only],
            round_from_row,
        )
    }

    /// Closes round `id`. Refused while confirmed candidates wait to be
    /// promoted, or while candidates are duplicates of each other with none
    /// kept (a round written before #826), unless `force`: closed, they would
    /// stay out of the items.
    pub fn close_round(&mut self, id: i64, force: bool) -> Result<()> {
        self.write_with(false, |w| {
            open_to_writes(w.conn, id)?;
            let left: i64 = w.conn.query_row(
                "SELECT count(*) FROM round_candidates
                  WHERE round_id = ?1 AND verdict = 'confirmed' AND item_id IS NULL",
                [id],
                |r| r.get(0),
            )?;
            if left > 0 && !force {
                return Err(Error::invalid(format!(
                    "{left} confirmed candidate(s) of round {id} are not promoted yet: promote \
                     them (nomd round promote {id}), or close with --force to leave them out \
                     of the items"
                )));
            }
            let lost = duplicate_cycles(w.conn, id)?;
            if !lost.is_empty() && !force {
                let lost: Vec<String> = lost.iter().map(|c| format!("C{c}")).collect();
                return Err(Error::invalid(format!(
                    "{} of round {id} are duplicates of each other, so none is kept and the \
                     finding is lost: give one of them a verdict of its own (nomd round verdict \
                     {} confirmed), or close with --force to leave them out of the items",
                    lost.join(", "),
                    lost[0]
                )));
            }
            let at: String = w.conn.query_row(
                &format!("UPDATE rounds SET closed_at = {NOW} WHERE id = ?1 RETURNING closed_at"),
                [id],
                |r| r.get(0),
            )?;
            w.changed("round", id, "closed_at", None, Some(&at))
        })
    }

    /// The open rounds a subagent's conversation is told about: what it
    /// finds for one of them goes into the round, not into the items.
    pub fn open_rounds(&self) -> Result<Vec<Round>> {
        self.rounds(true)
    }
}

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
//!   [`Store::promote_candidate`]): the priority from the severity, the
//!   files as references, the topics its writer gave or, failing that,
//!   those of the items that already cite its files, links to the items it
//!   cites and between promoted candidates. The item is created by the
//!   same write as any other, and the candidate keeps its id in that
//!   transaction: a promotion run again, or cut midway, never makes an
//!   item twice. A decision is checked against the project objective in
//!   that write, as a new one is (#668, [`Store::promote_candidate_with`]);
//!   [`Store::promote_candidate`], with no check, refuses one while the
//!   project has an objective.
//!
//! Isolation by construction (decision #434): the to-do list, the context,
//! the search, the judges and the export read the items only, so a
//! candidate reaches none of them. How close two candidates of a round are
//! ([`Store::similar_candidates`]) is read here, by the terms the search
//! uses, computed when asked: there is no index to keep current. It warns,
//! it never refuses: the judge of what is already recorded runs only at
//! the promotion, against the items that existed (`nomd round promote`).
//!
//! Every write of a round records its events, as any write (decision #13,
//! schema v34): opening and closing it (target `round`), making a batch
//! and reserving it (`round_batch`), adding a candidate and each reference
//! it is added with (the field named as the kind of reference in
//! `round_refs`: `file`, `tag`, `item`, `candidate`), putting it in a
//! batch, each field its verdict changes (`verdict_at` included) and each
//! `not_same_as` it adds, and the item its promotion made
//! (`round_candidate`), with the session, the conversation and the branch
//! that wrote them. So the last event about a candidate is its revision
//! ([`Candidate::revision`]): any write on it moves it on, a verdict given
//! again the same, by the same reviewer, in the same second included; a
//! promotion compares it to know the candidate was not written since it
//! was read. The names the round keeps (`added_by`, `verdict_by`, a
//! batch's holder) are the reviewers' own, given to the command: the events
//! name a subagent's CLI command its conversation only where the hook on
//! shell commands recorded it (#525, [`crate::shell_calls`]), and otherwise
//! its session's main one. None of
//! it is a branch's pending work: a round is not put back by a branch
//! discard, and its writes neither register a branch nor make a resolved
//! one active again (`write_with(false)`), so `verify` does not read them
//! as a resolved branch's late writes. The items promoted have their
//! events as any other. A closed round is kept, as the record of what was
//! looked at, refuted and promoted.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::model::str_enum;
use crate::store::{NOW, Writer, clean_opt, clean_title, get_item, link_id};
use crate::{AskOwner, Error, Kind, LinkKind, NewItem, RefKind, Result, Store, secrets};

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

/// Terms of a candidate's text read for closeness, at most (as the
/// closeness of a new item, `Store::similar_items`).
const TERMS: usize = 48;
/// Terms two candidates share, at least, to be close at all.
const CLOSE_MIN_TERMS: usize = 3;

/// A review round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub id: i64,
    /// The work the round is part of (the review task).
    pub item_id: i64,
    pub title: String,
    pub opened_by: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
}

/// A finding (or a lead) as its reviewer gives it.
#[derive(Debug, Clone, Default)]
pub struct NewCandidate {
    /// What it becomes once promoted; a bug when not given.
    pub kind: Option<Kind>,
    /// Something to look into rather than a finding.
    pub lead: bool,
    pub title: String,
    pub body: Option<String>,
    /// Medium when not given.
    pub severity: Option<Severity>,
    pub category: Option<String>,
    pub confidence: Option<Confidence>,
    /// What shows it: the code, an output, a measurement.
    pub evidence: Option<String>,
    /// How it happens: the steps, the input, the state.
    pub scenario: Option<String>,
    /// The unit of code it is about, what `batch --by unit` groups by
    /// (a module, a file); when not given, the first of its files in
    /// order of name.
    pub unit: Option<String>,
    pub files: Vec<String>,
    /// Topics for its item (one to three); when none, the promotion
    /// suggests those of the items that cite its files.
    pub tags: Vec<String>,
    /// Items it cites: linked as related to its item.
    pub cites: Vec<i64>,
    /// Candidates of the same round it bears on: their items linked.
    pub related: Vec<i64>,
}

/// A candidate as recorded, with its verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: i64,
    pub round_id: i64,
    pub kind: Kind,
    pub lead: bool,
    pub title: String,
    pub body: Option<String>,
    pub severity: Severity,
    pub category: Option<String>,
    pub confidence: Option<Confidence>,
    pub evidence: Option<String>,
    pub scenario: Option<String>,
    pub unit: Option<String>,
    pub added_by: String,
    pub added_at: String,
    pub batch_id: Option<i64>,
    pub verdict: Option<Verdict>,
    pub verdict_note: Option<String>,
    pub verdict_by: Option<String>,
    pub verdict_at: Option<String>,
    pub duplicate_of: Option<i64>,
    pub duplicate_item: Option<i64>,
    /// The item it became.
    pub item_id: Option<i64>,
    /// The id of the last event written about it: every write on it moves
    /// it on, even one that leaves its fields as they were (the same
    /// verdict again in the same second). A promotion compares it with
    /// the candidate as it was read ([`Store::promote_candidate`]).
    pub revision: i64,
    pub files: Vec<String>,
    pub tags: Vec<String>,
    pub cites: Vec<i64>,
    /// Candidates it bears on, either way: given with it or with them.
    pub related: Vec<i64>,
    pub not_same_as: Vec<i64>,
}

impl Candidate {
    /// What batches group it by: its unit, or the first of its files in
    /// order of name.
    pub fn unit_key(&self) -> &str {
        self.unit
            .as_deref()
            .or(self.files.first().map(String::as_str))
            .unwrap_or("")
    }

    /// Without a verdict yet.
    pub fn is_pending(&self) -> bool {
        self.verdict.is_none()
    }
}

/// A verdict on a candidate, with what it corrects.
#[derive(Debug, Clone)]
pub struct VerdictGiven {
    pub verdict: Verdict,
    /// Why: what the check found.
    pub note: Option<String>,
    /// Who checked it.
    pub by: String,
    /// A duplicate: the candidate it repeats.
    pub duplicate_of: Option<i64>,
    /// A duplicate: the item already recorded it repeats.
    pub duplicate_item: Option<i64>,
    /// The severity, corrected.
    pub severity: Option<Severity>,
    /// What it becomes, corrected (a lead's destination).
    pub kind: Option<Kind>,
    /// Items the judge may read as the same thing that are not.
    pub not_same_as: Vec<i64>,
}

impl VerdictGiven {
    pub fn new(verdict: Verdict, by: impl Into<String>) -> Self {
        Self {
            verdict,
            note: None,
            by: by.into(),
            duplicate_of: None,
            duplicate_item: None,
            severity: None,
            kind: None,
            not_same_as: Vec::new(),
        }
    }
}

/// A batch of candidates to check, with how many it holds and how many
/// have no verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub id: i64,
    pub round_id: i64,
    pub label: String,
    pub holder: Option<String>,
    pub taken_at: Option<String>,
    pub candidates: usize,
    pub pending: usize,
}

/// What [`Store::next_batch`] gave.
#[derive(Debug, Clone)]
pub enum Next {
    /// A batch reserved for the holder, with its candidates without a
    /// verdict.
    Taken {
        batch: Batch,
        /// Its holder before, when it was taken over from another.
        from: Option<String>,
        /// Whether the holder had it already (taken back after a cut).
        again: bool,
        pending: Vec<Candidate>,
    },
    /// No batch with candidates to check is free: the ones others hold
    /// with candidates still to check.
    Nothing { held: Vec<Batch> },
}

/// Where a round stands.
#[derive(Debug, Clone)]
pub struct RoundStatus {
    pub round: Round,
    pub candidates: usize,
    pub leads: usize,
    pub verdicts: BTreeMap<Verdict, usize>,
    pub pending: usize,
    pub promoted: usize,
    /// Confirmed and not yet promoted.
    pub to_promote: usize,
    /// Candidates with no verdict in no batch.
    pub unbatched: usize,
    pub batches: Vec<Batch>,
}

/// A candidate close in words to another, with the terms they share.
#[derive(Debug, Clone)]
pub struct Close {
    pub candidate: Candidate,
    /// Terms shared by the titles.
    pub title_terms: usize,
    /// Terms shared by the whole texts.
    pub terms: usize,
    /// Read as close enough to warn ([`is_alike`]).
    pub alike: bool,
}

/// What [`Store::promote_candidate`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promoted {
    pub item: i64,
    /// Items linked to it as related: the ones it cites and the items of
    /// the candidates it bears on.
    pub linked: Vec<i64>,
}

/// The columns of a candidate, read `FROM round_candidates` (unaliased:
/// its revision is read from the events by its id, with `events_target`).
const CANDIDATE_COLUMNS: &str = "id, round_id, kind, lead, title, body, severity, category, \
     confidence, evidence, scenario, unit, added_by, added_at, batch_id, verdict, verdict_note, \
     verdict_by, verdict_at, duplicate_of, duplicate_item, item_id, \
     (SELECT coalesce(max(e.id), 0) FROM events e \
       WHERE e.target_type = 'round_candidate' \
         AND e.target_id = CAST(round_candidates.id AS TEXT))";

fn candidate_from_row(r: &Row<'_>) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        id: r.get(0)?,
        round_id: r.get(1)?,
        kind: r.get(2)?,
        lead: r.get(3)?,
        title: r.get(4)?,
        body: r.get(5)?,
        severity: r.get(6)?,
        category: r.get(7)?,
        confidence: r.get(8)?,
        evidence: r.get(9)?,
        scenario: r.get(10)?,
        unit: r.get(11)?,
        added_by: r.get(12)?,
        added_at: r.get(13)?,
        batch_id: r.get(14)?,
        verdict: r.get(15)?,
        verdict_note: r.get(16)?,
        verdict_by: r.get(17)?,
        verdict_at: r.get(18)?,
        duplicate_of: r.get(19)?,
        duplicate_item: r.get(20)?,
        item_id: r.get(21)?,
        revision: r.get(22)?,
        files: Vec::new(),
        tags: Vec::new(),
        cites: Vec::new(),
        related: Vec::new(),
        not_same_as: Vec::new(),
    })
}

fn round_from_row(r: &Row<'_>) -> rusqlite::Result<Round> {
    Ok(Round {
        id: r.get(0)?,
        item_id: r.get(1)?,
        title: r.get(2)?,
        opened_by: r.get(3)?,
        opened_at: r.get(4)?,
        closed_at: r.get(5)?,
    })
}

const ROUND_COLUMNS: &str = "id, item_id, title, opened_by, opened_at, closed_at";

fn get_round(conn: &Connection, id: i64) -> Result<Round> {
    conn.query_row(
        &format!("SELECT {ROUND_COLUMNS} FROM rounds WHERE id = ?1"),
        [id],
        round_from_row,
    )
    .optional()?
    .ok_or_else(|| Error::invalid(format!("no review round {id} (nomd round ls)")))
}

/// The round `id`, refused once closed: nothing is written to it then.
fn open_round(conn: &Connection, id: i64) -> Result<Round> {
    let round = get_round(conn, id)?;
    if round.closed_at.is_some() {
        return Err(Error::invalid(format!(
            "review round {id} is closed: nothing more is written to it"
        )));
    }
    Ok(round)
}

/// Candidate `id`, with what it points at.
fn get_candidate(conn: &Connection, id: i64) -> Result<Candidate> {
    let mut c = conn
        .query_row(
            &format!("SELECT {CANDIDATE_COLUMNS} FROM round_candidates WHERE id = ?1"),
            [id],
            candidate_from_row,
        )
        .optional()?
        .ok_or_else(|| Error::invalid(format!("no candidate C{id} in any review round")))?;
    fill_refs(conn, &mut c)?;
    Ok(c)
}

fn fill_refs(conn: &Connection, c: &mut Candidate) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "SELECT kind, value FROM round_refs WHERE candidate = ?1
         UNION
         SELECT 'candidate', CAST(candidate AS TEXT) FROM round_refs
          WHERE kind = 'candidate' AND value = CAST(?1 AS TEXT)
         ORDER BY 1, 2",
    )?;
    let rows = stmt.query_map([c.id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (kind, value) = row?;
        let id = || value.parse::<i64>().unwrap_or_default();
        match kind.as_str() {
            "file" => c.files.push(value),
            "tag" => c.tags.push(value),
            "item" => c.cites.push(id()),
            "candidate" => c.related.push(id()),
            "not_same_as" => c.not_same_as.push(id()),
            _ => {}
        }
    }
    for ids in [&mut c.cites, &mut c.related, &mut c.not_same_as] {
        ids.sort_unstable();
        ids.dedup();
    }
    Ok(())
}

/// Records what `candidate` points at; whether it did not already.
fn add_ref(conn: &Connection, candidate: i64, kind: &str, value: &str) -> Result<bool> {
    Ok(conn.execute(
        "INSERT OR IGNORE INTO round_refs(candidate, kind, value) VALUES (?1, ?2, ?3)",
        params![candidate, kind, value],
    )? > 0)
}

/// One line of text, refused with a line break (a title, a unit, a
/// category: shown on a candidate's line).
fn one_line_field<'a>(field: &str, text: Option<&'a str>) -> Result<Option<&'a str>> {
    let text = clean_opt(text);
    if let Some(t) = text {
        if t.contains(crate::render::is_line_break) {
            return Err(Error::invalid(format!(
                "the {field} has a line break: it is one line"
            )));
        }
        secrets::refuse(&format!("the {field}"), t)?;
    }
    Ok(text)
}

fn checked_holder(by: &str) -> Result<&str> {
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

/// Two candidates close enough to warn that they may be one finding: at
/// least half the terms of the shorter title shared (the titles of a round
/// all speak of the same code, so the words of the whole text alone match
/// too much), and at least three terms of the whole texts.
pub fn is_alike(
    title_terms_a: usize,
    title_terms_b: usize,
    shared_title: usize,
    shared: usize,
) -> bool {
    let shorter = title_terms_a.min(title_terms_b).max(1);
    shared >= CLOSE_MIN_TERMS && shared_title * 2 >= shorter && shared_title > 0
}

/// Terms of a candidate's title, and of its whole text.
fn candidate_terms(title: &str, body: Option<&str>) -> (Vec<String>, HashSet<String>) {
    let title_terms = crate::search::terms(title, TERMS);
    let all = crate::search::terms(&format!("{title} {}", body.unwrap_or("")), TERMS);
    (title_terms, all.into_iter().collect())
}

impl Store {
    /// Opens a review round for the work item `item_id` (the review
    /// task), titled `title` or, without one, as that item. `by` opened it.
    pub fn open_round(&mut self, item_id: i64, title: Option<&str>, by: &str) -> Result<i64> {
        let by = checked_holder(by)?.to_owned();
        let title = title.map(clean_title).transpose()?.map(str::to_owned);
        if let Some(t) = &title {
            secrets::refuse("the title", t)?;
        }
        self.write_with(false, |w| {
            let item = get_item(w.conn, item_id)?;
            let title = title.unwrap_or(item.title);
            w.conn.execute(
                "INSERT INTO rounds(item_id, title, opened_by) VALUES (?1, ?2, ?3)",
                params![item_id, title, by],
            )?;
            let id = w.conn.last_insert_rowid();
            w.event("round", &id.to_string(), "create", None, None, Some(&title))?;
            Ok(id)
        })
    }

    /// The round `id`.
    pub fn round(&self, id: i64) -> Result<Round> {
        get_round(self.connection(), id)
    }

    /// The rounds, oldest first; only the open ones with `open_only`.
    pub fn rounds(&self, open_only: bool) -> Result<Vec<Round>> {
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {ROUND_COLUMNS} FROM rounds
              WHERE NOT ?1 OR closed_at IS NULL ORDER BY id"
        ))?;
        let rows = stmt.query_map([open_only], round_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Closes round `id`. Refused while confirmed candidates wait to be
    /// promoted, unless `force`: closed, they would stay out of the items.
    pub fn close_round(&mut self, id: i64, force: bool) -> Result<()> {
        self.write_with(false, |w| {
            open_round(w.conn, id)?;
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
            let at: String = w.conn.query_row(
                &format!("UPDATE rounds SET closed_at = {NOW} WHERE id = ?1 RETURNING closed_at"),
                [id],
                |r| r.get(0),
            )?;
            w.event(
                "round",
                &id.to_string(),
                "update",
                Some("closed_at"),
                None,
                Some(&at),
            )
        })
    }

    /// Adds `new` to round `round`, written by `by`, all in one write: a
    /// refusal of any adds none, naming it. Returns their ids, in order.
    ///
    /// Refused as an item would be: a title empty or with a line break, a
    /// secret in any text (the writer corrects it now, not at the
    /// promotion), a topic the project does not have, more than three
    /// topics; and an item cited that does not exist, a candidate it bears
    /// on that is not in the round.
    pub fn add_candidates(
        &mut self,
        round: i64,
        new: &[NewCandidate],
        by: &str,
    ) -> Result<Vec<i64>> {
        let by = checked_holder(by)?.to_owned();
        if new.is_empty() {
            return Err(Error::invalid("no candidate given"));
        }
        // What is checked without the database, first.
        for (n, c) in new.iter().enumerate() {
            check_candidate(c).map_err(|e| named(e, n, new))?;
        }
        self.write_with(false, |w| {
            open_round(w.conn, round)?;
            let mut ids = Vec::with_capacity(new.len());
            for (n, c) in new.iter().enumerate() {
                ids.push(insert_candidate(w, round, c, &by, &ids).map_err(|e| named(e, n, new))?);
            }
            Ok(ids)
        })
    }

    /// Candidate `id`, with what it points at.
    pub fn candidate(&self, id: i64) -> Result<Candidate> {
        get_candidate(self.connection(), id)
    }

    /// The candidates of round `round`, in order: all, or only those of
    /// batch `batch`.
    pub fn candidates(&self, round: i64, batch: Option<i64>) -> Result<Vec<Candidate>> {
        get_round(self.connection(), round)?;
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {CANDIDATE_COLUMNS} FROM round_candidates
              WHERE round_id = ?1 AND (?2 IS NULL OR batch_id = ?2) ORDER BY id"
        ))?;
        let mut out: Vec<Candidate> = stmt
            .query_map(params![round, batch], candidate_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        for c in &mut out {
            fill_refs(self.connection(), c)?;
        }
        Ok(out)
    }

    /// Groups the candidates of round `round` with no verdict and no batch
    /// in batches of at most `size`: with `by_unit`, those of a unit
    /// together (a unit larger than a batch split), units in order of
    /// name; without it, in order of id. Returns the batches made.
    pub fn make_batches(&mut self, round: i64, size: usize, by_unit: bool) -> Result<Vec<Batch>> {
        if size == 0 {
            return Err(Error::invalid("a batch holds one candidate at least"));
        }
        let made = self.write_with(false, |w| {
            open_round(w.conn, round)?;
            let mut stmt = w.conn.prepare(&format!(
                "SELECT {CANDIDATE_COLUMNS} FROM round_candidates
                  WHERE round_id = ?1 AND batch_id IS NULL AND verdict IS NULL ORDER BY id"
            ))?;
            let mut loose: Vec<Candidate> = stmt
                .query_map([round], candidate_from_row)?
                .collect::<rusqlite::Result<_>>()?;
            for c in &mut loose {
                fill_refs(w.conn, c)?;
            }
            // Groups: one per unit, or one of all.
            let mut groups: Vec<(String, Vec<i64>)> = Vec::new();
            if by_unit {
                let mut by: BTreeMap<String, Vec<i64>> = BTreeMap::new();
                for c in &loose {
                    by.entry(c.unit_key().to_owned()).or_default().push(c.id);
                }
                groups.extend(by);
            } else {
                groups.push((String::new(), loose.iter().map(|c| c.id).collect()));
            }
            let mut batches: Vec<(Vec<String>, Vec<i64>)> = Vec::new();
            let mut cur: (Vec<String>, Vec<i64>) = (Vec::new(), Vec::new());
            for (unit, ids) in groups {
                for chunk in ids.chunks(size) {
                    if !cur.1.is_empty() && cur.1.len() + chunk.len() > size {
                        batches.push(std::mem::take(&mut cur));
                    }
                    if !unit.is_empty() && cur.0.last() != Some(&unit) {
                        cur.0.push(unit.clone());
                    }
                    cur.1.extend_from_slice(chunk);
                }
            }
            if !cur.1.is_empty() {
                batches.push(cur);
            }
            let mut made = Vec::new();
            for (units, ids) in batches {
                let label = if units.is_empty() {
                    format!("C{} to C{}", ids[0], ids[ids.len() - 1])
                } else {
                    units.join(", ")
                };
                w.conn.execute(
                    "INSERT INTO round_batches(round_id, label) VALUES (?1, ?2)",
                    params![round, label],
                )?;
                let batch = w.conn.last_insert_rowid();
                let batch_id = batch.to_string();
                w.event("round_batch", &batch_id, "create", None, None, Some(&label))?;
                for id in &ids {
                    w.conn.execute(
                        "UPDATE round_candidates SET batch_id = ?1 WHERE id = ?2",
                        params![batch, id],
                    )?;
                    w.event(
                        "round_candidate",
                        &id.to_string(),
                        "update",
                        Some("batch_id"),
                        None,
                        Some(&batch_id),
                    )?;
                }
                made.push(batch);
            }
            Ok(made)
        })?;
        let all = self.batches(round)?;
        Ok(all.into_iter().filter(|b| made.contains(&b.id)).collect())
    }

    /// The batches of round `round`, in order.
    pub fn batches(&self, round: i64) -> Result<Vec<Batch>> {
        batches(self.connection(), round)
    }

    /// Reserves a batch of round `round` for `holder`, in one write: two
    /// reviewers never get the same one. With `batch`, that one, taken
    /// over from whoever held it. Otherwise the one `holder` already
    /// holds with candidates still to check (taken back after a cut), or
    /// the first free one with candidates to check.
    pub fn next_batch(&mut self, round: i64, holder: &str, batch: Option<i64>) -> Result<Next> {
        let holder = checked_holder(holder)?.to_owned();
        let (taken, from, again) = self.write_with(false, |w| {
            open_round(w.conn, round)?;
            let all = batches(w.conn, round)?;
            let pick = match batch {
                Some(b) => Some(all.iter().find(|x| x.id == b).cloned().ok_or_else(|| {
                    Error::invalid(format!(
                        "round {round} has no batch B{b} (nomd round status {round})"
                    ))
                })?),
                None => all
                    .iter()
                    .find(|b| b.pending > 0 && b.holder.as_deref() == Some(holder.as_str()))
                    .or_else(|| all.iter().find(|b| b.pending > 0 && b.holder.is_none()))
                    .cloned(),
            };
            let Some(pick) = pick else {
                return Ok((None, None, false));
            };
            let again = pick.holder.as_deref() == Some(holder.as_str());
            if !again {
                w.conn.execute(
                    &format!(
                        "UPDATE round_batches SET holder = ?1, taken_at = {NOW} WHERE id = ?2"
                    ),
                    params![holder, pick.id],
                )?;
                w.event(
                    "round_batch",
                    &pick.id.to_string(),
                    "update",
                    Some("holder"),
                    pick.holder.as_deref(),
                    Some(&holder),
                )?;
            }
            let from = pick.holder.clone().filter(|h| *h != holder);
            Ok((Some(pick.id), from, again))
        })?;
        let Some(id) = taken else {
            let held = self
                .batches(round)?
                .into_iter()
                .filter(|b| b.pending > 0 && b.holder.is_some())
                .collect();
            return Ok(Next::Nothing { held });
        };
        let batch = self
            .batches(round)?
            .into_iter()
            .find(|b| b.id == id)
            .ok_or_else(|| Error::invalid(format!("batch B{id} is gone")))?;
        let pending = self
            .candidates(round, Some(id))?
            .into_iter()
            .filter(Candidate::is_pending)
            .collect();
        Ok(Next::Taken {
            batch,
            from,
            again,
            pending,
        })
    }

    /// Records the verdict on candidate `id`, with what it corrects, in
    /// one write. The last verdict given counts. Refused on a candidate
    /// already promoted: its item is what changes then.
    pub fn give_verdict(&mut self, id: i64, v: &VerdictGiven) -> Result<()> {
        let by = checked_holder(&v.by)?.to_owned();
        let note = clean_opt(v.note.as_deref()).map(str::to_owned);
        secrets::refuse_opt("the note", note.as_deref())?;
        let duplicate = v.verdict == Verdict::Duplicate;
        match (duplicate, v.duplicate_of, v.duplicate_item) {
            (true, None, None) | (true, Some(_), Some(_)) => {
                return Err(Error::invalid(
                    "a duplicate names what it repeats: one candidate (--of) or one item \
                     already recorded (--item)",
                ));
            }
            (false, Some(_), _) | (false, _, Some(_)) => {
                return Err(Error::invalid(format!(
                    "only a duplicate names what it repeats, not a verdict of {}",
                    v.verdict
                )));
            }
            _ => {}
        }
        if v.duplicate_of == Some(id) {
            return Err(Error::invalid(format!("C{id} cannot repeat itself")));
        }
        self.write_with(false, |w| {
            let c = get_candidate(w.conn, id)?;
            open_round(w.conn, c.round_id)?;
            if let Some(item) = c.item_id {
                return Err(Error::invalid(format!(
                    "C{id} is already promoted, as #{item}: change the item instead"
                )));
            }
            if let Some(of) = v.duplicate_of {
                let other = get_candidate(w.conn, of)?;
                if other.round_id != c.round_id {
                    return Err(Error::invalid(format!(
                        "C{of} is in another round (round {}), not in round {}",
                        other.round_id, c.round_id
                    )));
                }
            }
            for item in v.duplicate_item.iter().chain(&v.not_same_as) {
                if !item_exists(w.conn, *item)? {
                    return Err(Error::NotFound(*item));
                }
            }
            let at: String = w.conn.query_row(
                &format!(
                    "UPDATE round_candidates
                        SET verdict = ?1, verdict_note = ?2, verdict_by = ?3, verdict_at = {NOW},
                            duplicate_of = ?4, duplicate_item = ?5,
                            severity = coalesce(?6, severity), kind = coalesce(?7, kind)
                      WHERE id = ?8
                  RETURNING verdict_at"
                ),
                params![
                    v.verdict,
                    note,
                    by,
                    v.duplicate_of,
                    v.duplicate_item,
                    v.severity,
                    v.kind,
                    id
                ],
                |r| r.get(0),
            )?;
            // The verdict always, even the same again (it is this check's,
            // and moves the candidate's revision on); the rest only where it
            // changed, its time included (the same verdict in another second).
            let target = id.to_string();
            w.event(
                "round_candidate",
                &target,
                "update",
                Some("verdict"),
                c.verdict.map(Verdict::as_str),
                Some(v.verdict.as_str()),
            )?;
            let severity = v.severity.unwrap_or(c.severity);
            let kind = v.kind.unwrap_or(c.kind);
            for (field, old, new) in [
                ("verdict_note", c.verdict_note.clone(), note.clone()),
                ("verdict_by", c.verdict_by.clone(), Some(by.clone())),
                ("verdict_at", c.verdict_at.clone(), Some(at.clone())),
                (
                    "duplicate_of",
                    c.duplicate_of.map(|i| i.to_string()),
                    v.duplicate_of.map(|i| i.to_string()),
                ),
                (
                    "duplicate_item",
                    c.duplicate_item.map(|i| i.to_string()),
                    v.duplicate_item.map(|i| i.to_string()),
                ),
                (
                    "severity",
                    Some(c.severity.to_string()),
                    Some(severity.to_string()),
                ),
                ("kind", Some(c.kind.to_string()), Some(kind.to_string())),
            ] {
                if old != new {
                    w.event(
                        "round_candidate",
                        &target,
                        "update",
                        Some(field),
                        old.as_deref(),
                        new.as_deref(),
                    )?;
                }
            }
            for item in &v.not_same_as {
                let item = item.to_string();
                if add_ref(w.conn, id, "not_same_as", &item)? {
                    w.event(
                        "round_candidate",
                        &target,
                        "update",
                        Some("not_same_as"),
                        None,
                        Some(&item),
                    )?;
                }
            }
            Ok(())
        })
    }

    /// The candidates of the same round closest in words to candidate
    /// `id`, most alike first, at most `max`: those sharing at least three
    /// terms, the title's counting ten times. What the reviewers read
    /// instead of every title of the round.
    pub fn similar_candidates(&self, id: i64, max: usize) -> Result<Vec<Close>> {
        let c = self.candidate(id)?;
        self.close_to(c.round_id, &c.title, c.body.as_deref(), Some(id), max)
    }

    /// The candidates of round `round` closest in words to `title` and
    /// `body`, `exclude` left out, as [`Store::similar_candidates`].
    pub fn close_to(
        &self,
        round: i64,
        title: &str,
        body: Option<&str>,
        exclude: Option<i64>,
        max: usize,
    ) -> Result<Vec<Close>> {
        let (title_terms, all) = candidate_terms(title, body);
        let mut out = Vec::new();
        for other in self.candidates(round, None)? {
            if Some(other.id) == exclude {
                continue;
            }
            let (other_title, other_all) = candidate_terms(&other.title, other.body.as_deref());
            let shared = all.intersection(&other_all).count();
            if shared < CLOSE_MIN_TERMS.min(all.len()).max(1) {
                continue;
            }
            let shared_title = title_terms
                .iter()
                .filter(|t| other_title.contains(t))
                .count();
            out.push(Close {
                alike: is_alike(title_terms.len(), other_title.len(), shared_title, shared),
                candidate: other,
                title_terms: shared_title,
                terms: shared,
            });
        }
        out.sort_by_key(|c| {
            (
                std::cmp::Reverse(c.title_terms * 10 + c.terms),
                c.candidate.id,
            )
        });
        out.truncate(max);
        Ok(out)
    }

    /// Where round `id` stands: its candidates by verdict, what is
    /// promoted and left to promote, its batches.
    pub fn round_status(&self, id: i64) -> Result<RoundStatus> {
        let round = self.round(id)?;
        let candidates = self.candidates(id, None)?;
        let mut verdicts = BTreeMap::new();
        for c in &candidates {
            if let Some(v) = c.verdict {
                *verdicts.entry(v).or_insert(0) += 1;
            }
        }
        Ok(RoundStatus {
            candidates: candidates.len(),
            leads: candidates.iter().filter(|c| c.lead).count(),
            pending: candidates.iter().filter(|c| c.is_pending()).count(),
            promoted: candidates.iter().filter(|c| c.item_id.is_some()).count(),
            to_promote: candidates
                .iter()
                .filter(|c| c.verdict == Some(Verdict::Confirmed) && c.item_id.is_none())
                .count(),
            unbatched: candidates
                .iter()
                .filter(|c| c.is_pending() && c.batch_id.is_none())
                .count(),
            verdicts,
            batches: self.batches(id)?,
            round,
        })
    }

    /// The item candidate `c` becomes: its kind and title; its text, the
    /// evidence, the scenario and where it came from as the body; the
    /// priority of its severity; its files; its topics, or those
    /// [`Store::suggested_topics`] reads from its files.
    pub fn promotion_item(&self, c: &Candidate) -> Result<NewItem> {
        let round = self.round(c.round_id)?;
        let mut item = NewItem::new(c.kind, c.title.trim());
        item.priority = c.severity.priority();
        item.body = Some(promotion_body(c, &round));
        item.refs = c.files.iter().map(|f| (RefKind::File, f.clone())).collect();
        item.tags = if c.tags.is_empty() {
            self.suggested_topics(&c.files)?
        } else {
            c.tags.clone()
        };
        Ok(item)
    }

    /// The topics of the live items that cite `files`, most cited first,
    /// at most two: the subject a finding on those files likely has.
    pub fn suggested_topics(&self, files: &[String]) -> Result<Vec<String>> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; files.len()].join(", ");
        let mut stmt = self.connection().prepare(&format!(
            "SELECT t.name, count(DISTINCT t.item_id) AS n
               FROM refs r JOIN tags t ON t.item_id = r.item_id
                           JOIN items i ON i.id = r.item_id
              WHERE r.kind = 'file' AND i.status <> 'discarded' AND r.value IN ({marks})
              GROUP BY t.name ORDER BY n DESC, t.name LIMIT 2"
        ))?;
        let rows = stmt.query_map(params_from_iter(files.iter()), |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Promotes candidate `read`, as it was read, as `item`
    /// ([`Store::promotion_item`] of it, which the caller may have checked
    /// with a judge): the item created, the candidate given its id and the
    /// links made, in one write. Links: to the items it cites, and to the
    /// items of the promoted candidates it bears on (those promoted later
    /// link back to it). Refused unless confirmed, not yet promoted, in an
    /// open round; and when it was written since it was read (another
    /// verdict, even the same one by the same reviewer in the same second,
    /// a severity or a kind corrected while the judge was asked: its
    /// [`Candidate::revision`] moved on): the item would be made from a
    /// reading the check no longer stands behind. Read again, it is
    /// promoted as it is now.
    ///
    /// A decision, while the project has an objective (read in the write),
    /// is refused, nothing written (#668, review of 39a57ad): nothing here
    /// reads it against the objective, and a decision that diverges from
    /// it is the owner's to settle. [`Store::promote_candidate_with`] takes
    /// its check, as `Store::import_entries` stops at a decision it has
    /// nothing to check with.
    pub fn promote_candidate(&mut self, read: &Candidate, item: NewItem) -> Result<Promoted> {
        let id = read.id;
        self.promote_candidate_with(read, item, |now| match now {
            None => Ok(None),
            Some(_) => Err(Error::invalid(format!(
                "C{id} not promoted: it is a decision, the project has an objective, and nothing \
                 was given to check it against the objective (#668): a decision that diverges \
                 from it is the owner's to settle, and one not read against it is not promoted \
                 unread"
            ))),
        })
        .map(|(p, _)| p)
    }

    /// [`Store::promote_candidate`], with what `decide` makes of the
    /// project objective when the item is a decision (#668: a decision
    /// that diverges from it is the owner's to settle, a promoted one too),
    /// read in the transaction that writes, as
    /// [`Store::create_decision_with`] reads it: an error refuses the
    /// promotion, nothing written; a question is put to the owner in the
    /// same write, a task waiting on them linked to the item, with its
    /// priority and topics. `decide` is not called for another kind.
    /// Returns what was made and the question's task, if any.
    pub fn promote_candidate_with<'a>(
        &mut self,
        read: &Candidate,
        item: NewItem,
        decide: impl FnOnce(Option<&str>) -> Result<Option<AskOwner<'a>>>,
    ) -> Result<(Promoted, Option<i64>)> {
        if item.kind != Kind::Decision {
            return self.promote_with(read, item, None);
        }
        self.atomically(|s| {
            let objective = s.objective()?;
            let ask = decide(objective.as_deref())?;
            s.promote_with(read, item, ask)
        })
    }

    /// What [`Store::promote_candidate_with`] writes: the promotion, and
    /// `ask` put to the owner about the item in the same write.
    fn promote_with(
        &mut self,
        read: &Candidate,
        item: NewItem,
        ask: Option<AskOwner<'_>>,
    ) -> Result<(Promoted, Option<i64>)> {
        let id = read.id;
        check_promotable(self.connection(), read)?;
        let mut linked = Vec::new();
        let mut task = None;
        let (priority, tags) = (item.priority, item.tags.clone());
        let made = self.create_item_with(item, |w, made| {
            // Again under the lock: another promotion, or another verdict,
            // may have come since.
            let c = get_candidate(w.conn, id)?;
            check_promotable(w.conn, &c)?;
            if !same_for_item(&c, read) {
                return Err(Error::invalid(format!(
                    "C{id} changed since it was read for this promotion (a verdict given \
                     again, even the same one, its severity or kind corrected): promote again, \
                     to make its item from what it is now"
                )));
            }
            w.conn.execute(
                "UPDATE round_candidates SET item_id = ?1 WHERE id = ?2",
                params![made, id],
            )?;
            w.event(
                "round_candidate",
                &id.to_string(),
                "update",
                Some("item_id"),
                None,
                Some(&made.to_string()),
            )?;
            let mut to: BTreeSet<i64> = BTreeSet::new();
            for cited in &c.cites {
                if item_exists(w.conn, *cited)? {
                    to.insert(*cited);
                }
            }
            for other in &c.related {
                let item: Option<i64> = w
                    .conn
                    .query_row(
                        "SELECT item_id FROM round_candidates WHERE id = ?1",
                        [other],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                to.extend(item);
            }
            to.remove(&made);
            for dst in to {
                if link_related(w, made, dst)? {
                    linked.push(dst);
                }
            }
            if let Some(ask) = ask {
                task = Some(w.put_owner_question(made, priority, tags, ask(made))?);
            }
            Ok(())
        })?;
        Ok((Promoted { item: made, linked }, task))
    }

    /// The text of a note that sums round `id` up: what it looked at, the
    /// verdicts, the items it made (by severity), and what stayed
    /// uncertain. For the agent to record (`create_item`, kind note).
    pub fn round_summary(&self, id: i64) -> Result<String> {
        let st = self.round_status(id)?;
        let r = &st.round;
        let all = self.candidates(id, None)?;
        let mut out = format!(
            "Review round {} for #{} ({}), opened {} by {}{}.\n\n",
            r.id,
            r.item_id,
            r.title,
            r.opened_at,
            r.opened_by,
            r.closed_at
                .as_deref()
                .map(|c| format!(", closed {c}"))
                .unwrap_or_default()
        );
        let count = |v: Verdict| st.verdicts.get(&v).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "{} candidate(s) ({} lead(s)): {} confirmed, {} refuted, {} uncertain, {} \
             duplicate(s), {} without a verdict.",
            st.candidates,
            st.leads,
            count(Verdict::Confirmed),
            count(Verdict::Refuted),
            count(Verdict::Uncertain),
            count(Verdict::Duplicate),
            st.pending
        );
        let promoted: Vec<&Candidate> = all.iter().filter(|c| c.item_id.is_some()).collect();
        if !promoted.is_empty() {
            let mut by: BTreeMap<Severity, usize> = BTreeMap::new();
            for c in &promoted {
                *by.entry(c.severity).or_insert(0) += 1;
            }
            let sev: Vec<String> = by.iter().map(|(s, n)| format!("{n} {s}")).collect();
            let _ = writeln!(
                out,
                "\nPromoted: {} item(s) ({}).",
                promoted.len(),
                sev.join(", ")
            );
            for c in &promoted {
                let _ = writeln!(
                    out,
                    "- #{} P{} {}: {}",
                    c.item_id.unwrap_or_default(),
                    c.severity.priority(),
                    c.kind,
                    crate::render::one_line(&c.title)
                );
            }
        }
        if st.to_promote > 0 {
            let _ = writeln!(
                out,
                "\nConfirmed and not promoted: {} (nomd round promote {id}).",
                st.to_promote
            );
        }
        let uncertain: Vec<&Candidate> = all
            .iter()
            .filter(|c| c.verdict == Some(Verdict::Uncertain))
            .collect();
        if !uncertain.is_empty() {
            out.push_str("\nUncertain, not promoted:\n");
            for c in uncertain {
                let _ = write!(out, "- C{}: {}", c.id, crate::render::one_line(&c.title));
                if let Some(n) = &c.verdict_note {
                    let _ = write!(out, " ({})", crate::render::one_line(n));
                }
                out.push('\n');
            }
        }
        let _ = writeln!(
            out,
            "\nThe refuted ones and the rest stay in the round: nomd round ls {id}."
        );
        Ok(out)
    }

    /// The open rounds a subagent's conversation is told about: what it
    /// finds for one of them goes into the round, not into the items.
    pub fn open_rounds(&self) -> Result<Vec<Round>> {
        self.rounds(true)
    }
}

/// A refusal of candidate `n` of `all`, named when there are more than
/// one: which of them it was, by its title masked. The refusal may be of a
/// secret in the title itself, and the message goes to the output, which
/// keeps no more secrets than the database does.
fn named(e: Error, n: usize, all: &[NewCandidate]) -> Error {
    match e {
        Error::Invalid(m) if all.len() > 1 => Error::Invalid(format!(
            "candidate {} of {} ({}): {m}",
            n + 1,
            all.len(),
            crate::render::one_line(&secrets::mask(all[n].title.trim()))
        )),
        e => e,
    }
}

/// What is checked of a candidate without the database.
fn check_candidate(c: &NewCandidate) -> Result<()> {
    let title = clean_title(&c.title)?;
    secrets::refuse("the title", title)?;
    secrets::refuse_opt("the body", clean_opt(c.body.as_deref()))?;
    secrets::refuse_opt("the evidence", clean_opt(c.evidence.as_deref()))?;
    secrets::refuse_opt("the scenario", clean_opt(c.scenario.as_deref()))?;
    one_line_field("category", c.category.as_deref())?;
    one_line_field("unit", c.unit.as_deref())?;
    for f in &c.files {
        if one_line_field("file", Some(f))?.is_none() {
            return Err(Error::invalid("a file is empty"));
        }
    }
    let tags: BTreeSet<&str> = c.tags.iter().map(|t| t.trim()).collect();
    if tags.contains("") {
        return Err(Error::invalid("tag is empty"));
    }
    if tags.len() > crate::topics::MAX_TAGS_PER_ITEM {
        return Err(Error::invalid(format!(
            "{} topics given: an item is about one to {} subjects",
            tags.len(),
            crate::topics::MAX_TAGS_PER_ITEM
        )));
    }
    Ok(())
}

/// Writes candidate `c` into round `round`; `before`: the candidates this
/// same write added before it, which it may bear on too.
fn insert_candidate(
    w: &Writer<'_>,
    round: i64,
    c: &NewCandidate,
    by: &str,
    before: &[i64],
) -> Result<i64> {
    // The topics as the project names them: an alias, as its topic.
    let mut tags = Vec::new();
    for t in &c.tags {
        let t = crate::topics::resolve_tag(w.conn, t.trim())?;
        if !tags.contains(&t) {
            tags.push(t);
        }
    }
    for item in &c.cites {
        if !item_exists(w.conn, *item)? {
            return Err(Error::invalid(format!(
                "it cites #{item}, which does not exist"
            )));
        }
    }
    for other in &c.related {
        let same_round: Option<i64> = w
            .conn
            .query_row(
                "SELECT round_id FROM round_candidates WHERE id = ?1",
                [other],
                |r| r.get(0),
            )
            .optional()?;
        if same_round != Some(round) && !before.contains(other) {
            return Err(Error::invalid(format!(
                "it bears on C{other}, which is not a candidate of round {round}"
            )));
        }
    }
    w.conn.execute(
        "INSERT INTO round_candidates(round_id, kind, lead, title, body, severity, category,
                                      confidence, evidence, scenario, unit, added_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            round,
            c.kind.unwrap_or(Kind::Bug),
            c.lead,
            c.title.trim(),
            clean_opt(c.body.as_deref()),
            c.severity.unwrap_or(Severity::Medium),
            clean_opt(c.category.as_deref()),
            c.confidence,
            clean_opt(c.evidence.as_deref()),
            clean_opt(c.scenario.as_deref()),
            clean_opt(c.unit.as_deref()),
            by,
        ],
    )?;
    let id = w.conn.last_insert_rowid();
    let target = id.to_string();
    w.event(
        "round_candidate",
        &target,
        "create",
        None,
        None,
        Some(c.title.trim()),
    )?;
    // Each reference an event of its own, the field its kind in round_refs
    // (as `not_same_as` given with a verdict): the create event keeps the
    // title only. One given twice is recorded, and written, once.
    let refs = c
        .files
        .iter()
        .map(|f| ("file", f.trim().to_owned()))
        .chain(tags.iter().map(|t| ("tag", t.clone())))
        .chain(c.cites.iter().map(|i| ("item", i.to_string())))
        .chain(
            c.related
                .iter()
                .filter(|other| **other != id)
                .map(|other| ("candidate", other.to_string())),
        );
    for (kind, value) in refs {
        if add_ref(w.conn, id, kind, &value)? {
            w.event(
                "round_candidate",
                &target,
                "update",
                Some(kind),
                None,
                Some(&value),
            )?;
        }
    }
    Ok(id)
}

fn batches(conn: &Connection, round: i64) -> Result<Vec<Batch>> {
    let mut stmt = conn.prepare(
        "SELECT b.id, b.round_id, b.label, b.holder, b.taken_at,
                count(c.id), count(c.id) - count(c.verdict)
           FROM round_batches b LEFT JOIN round_candidates c ON c.batch_id = b.id
          WHERE b.round_id = ?1
          GROUP BY b.id ORDER BY b.id",
    )?;
    let rows = stmt.query_map([round], |r| {
        Ok(Batch {
            id: r.get(0)?,
            round_id: r.get(1)?,
            label: r.get(2)?,
            holder: r.get(3)?,
            taken_at: r.get(4)?,
            candidates: r.get::<_, i64>(5)? as usize,
            pending: r.get::<_, i64>(6)? as usize,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Whether `a` and `b` are the same candidate as far as its item goes:
/// what it is made from, what the judge was asked about, and its revision
/// (no write on it in between, even one that left the fields as they
/// were). All but the candidates that bear on it, which one added since
/// adds to (its event is that one's, so the revision stays), and which
/// only link (read under the lock when the item is made).
fn same_for_item(a: &Candidate, b: &Candidate) -> bool {
    let strip = |c: &Candidate| Candidate {
        related: Vec::new(),
        ..c.clone()
    };
    strip(a) == strip(b)
}

fn check_promotable(conn: &Connection, c: &Candidate) -> Result<()> {
    open_round(conn, c.round_id)?;
    if let Some(item) = c.item_id {
        return Err(Error::invalid(format!(
            "C{} is already promoted, as #{item}",
            c.id
        )));
    }
    if c.verdict != Some(Verdict::Confirmed) {
        return Err(Error::invalid(format!(
            "C{} is not confirmed ({}): only a confirmed candidate becomes an item",
            c.id,
            c.verdict.map_or("no verdict", Verdict::as_str)
        )));
    }
    Ok(())
}

/// Links `src` to `dst` as related, unless they are linked so already,
/// either way. Returns whether it linked them.
fn link_related(w: &Writer<'_>, src: i64, dst: i64) -> Result<bool> {
    let has: bool = w.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM links WHERE kind = 'related'
                          AND ((src_id = ?1 AND dst_id = ?2) OR (src_id = ?2 AND dst_id = ?1)))",
        params![src, dst],
        |r| r.get(0),
    )?;
    if has {
        return Ok(false);
    }
    w.conn.execute(
        "INSERT INTO links(src_id, dst_id, kind) VALUES (?1, ?2, ?3)",
        params![src, dst, LinkKind::Related],
    )?;
    w.event(
        "link",
        &link_id(src, LinkKind::Related, dst),
        "create",
        None,
        None,
        None,
    )?;
    Ok(true)
}

/// The body of the item candidate `c` becomes: its text, its evidence and
/// scenario, and a last paragraph with where it came from and its verdict.
pub fn promotion_body(c: &Candidate, round: &Round) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(b) = clean_opt(c.body.as_deref()) {
        parts.push(b.to_owned());
    }
    if let Some(e) = clean_opt(c.evidence.as_deref()) {
        parts.push(format!("Evidence: {e}"));
    }
    if let Some(s) = clean_opt(c.scenario.as_deref()) {
        parts.push(format!("Scenario: {s}"));
    }
    let mut origin = format!(
        "From review round {} (#{}), candidate C{}{}: severity {}",
        round.id,
        round.item_id,
        c.id,
        if c.lead { ", a lead" } else { "" },
        c.severity
    );
    if let Some(cat) = &c.category {
        let _ = write!(origin, ", category {cat}");
    }
    if let Some(conf) = c.confidence {
        let _ = write!(origin, ", confidence {conf}");
    }
    let _ = write!(origin, "; found by {}", c.added_by);
    if let Some(by) = &c.verdict_by {
        let _ = write!(origin, ", confirmed by {by}");
    }
    match clean_opt(c.verdict_note.as_deref()) {
        Some(n) => {
            let _ = write!(origin, ": {n}");
        }
        None => origin.push('.'),
    }
    parts.push(origin);
    parts.join("\n\n")
}

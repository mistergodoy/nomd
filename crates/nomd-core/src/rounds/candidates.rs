//! What the reviewers of a round write: a finding or a lead, checked as an
//! item would be, kept with what it points at, and read back.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Params, Row, params};

use super::{Confidence, Severity, Verdict, get_round, item_exists, open_to_writes, reviewer_name};
use crate::store::{Writer, clean_opt, clean_title};
use crate::{Error, Kind, Result, Store, db, secrets};

/// A finding (or a lead) as its reviewer gives it.
#[derive(Debug, Clone, Default)]
pub struct NewCandidate {
    /// What it becomes once promoted; a bug when not given, or a debt in a
    /// refactoring round (#904).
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

    /// Confirmed, and not an item yet.
    pub fn is_to_promote(&self) -> bool {
        self.verdict == Some(Verdict::Confirmed) && self.item_id.is_none()
    }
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

/// The candidates `filter` keeps, a condition on their row, in order, each
/// with what it points at.
pub(super) fn read_candidates(
    conn: &Connection,
    filter: &str,
    params: impl Params,
) -> Result<Vec<Candidate>> {
    let mut out: Vec<Candidate> = db::rows(
        conn,
        &format!("SELECT {CANDIDATE_COLUMNS} FROM round_candidates WHERE {filter} ORDER BY id"),
        params,
        candidate_from_row,
    )?;
    for c in &mut out {
        fill_refs(conn, c)?;
    }
    Ok(out)
}

/// Candidate `id`, with what it points at.
pub(super) fn get_candidate(conn: &Connection, id: i64) -> Result<Candidate> {
    read_candidates(conn, "id = ?1", [id])?
        .pop()
        .ok_or_else(|| Error::invalid(format!("no candidate C{id} in any review round")))
}

/// Reads into `c` what it points at, and the candidates that point at it:
/// one that bears on another is shown in both.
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
pub(super) fn add_ref(conn: &Connection, candidate: i64, kind: &str, value: &str) -> Result<bool> {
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

impl Store {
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
        let by = reviewer_name(by)?.to_owned();
        if new.is_empty() {
            return Err(Error::invalid("no candidate given"));
        }
        // What is checked without the database, first.
        for (n, c) in new.iter().enumerate() {
            check_candidate(c).map_err(|e| of_candidate(e, n, new))?;
        }
        self.write_with(false, |w| {
            let kind = open_to_writes(w.conn, round)?.kind.candidate_kind();
            new.iter()
                .enumerate()
                .map(|(n, c)| {
                    insert_candidate(w, round, kind, c, &by).map_err(|e| of_candidate(e, n, new))
                })
                .collect()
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
        read_candidates(
            self.connection(),
            "round_id = ?1 AND (?2 IS NULL OR batch_id = ?2)",
            params![round, batch],
        )
    }
}

/// A refusal of candidate `n` of `all`, named when there are more than
/// one: which of them it was, by its title masked. The refusal may be of a
/// secret in the title itself, and the message goes to the output, which
/// keeps no more secrets than the database does.
fn of_candidate(e: Error, n: usize, all: &[NewCandidate]) -> Error {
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
    crate::topics::check_how_many(tags.len())
}

/// The topics of `c` as the project names them (an alias, as its topic),
/// each once, in the order given.
fn topics_of(conn: &Connection, c: &NewCandidate) -> Result<Vec<String>> {
    let mut topics = Vec::new();
    for tag in &c.tags {
        let topic = crate::topics::resolve_tag(conn, tag.trim())?;
        if !topics.contains(&topic) {
            topics.push(topic);
        }
    }
    Ok(topics)
}

/// Refuses a candidate that names what is not there: an item it cites, or a
/// candidate of round `round` it bears on.
fn check_named(conn: &Connection, round: i64, c: &NewCandidate) -> Result<()> {
    for item in &c.cites {
        if !item_exists(conn, *item)? {
            return Err(Error::invalid(format!(
                "it cites #{item}, which does not exist"
            )));
        }
    }
    for other in &c.related {
        let of: Option<i64> = conn
            .query_row(
                "SELECT round_id FROM round_candidates WHERE id = ?1",
                [other],
                |r| r.get(0),
            )
            .optional()?;
        if of != Some(round) {
            return Err(Error::invalid(format!(
                "it bears on C{other}, which is not a candidate of round {round}"
            )));
        }
    }
    Ok(())
}

/// Writes candidate `c` into round `round`, as `kind` when it gives none. It
/// may bear on one this same write added before it.
fn insert_candidate(
    w: &Writer<'_>,
    round: i64,
    kind: Kind,
    c: &NewCandidate,
    by: &str,
) -> Result<i64> {
    let tags = topics_of(w.conn, c)?;
    check_named(w.conn, round, c)?;
    w.conn.execute(
        "INSERT INTO round_candidates(round_id, kind, lead, title, body, severity, category,
                                      confidence, evidence, scenario, unit, added_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            round,
            c.kind.unwrap_or(kind),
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
    w.event(
        "round_candidate",
        id,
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
                .map(|other| ("candidate", other.to_string())),
        );
    for (kind, value) in refs {
        if add_ref(w.conn, id, kind, &value)? {
            w.changed("round_candidate", id, kind, None, Some(&value))?;
        }
    }
    Ok(id)
}

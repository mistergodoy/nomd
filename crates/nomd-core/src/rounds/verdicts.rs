//! The verdict on a candidate: what its check found, and what it corrects.

use rusqlite::params;

use super::candidates::{add_ref, get_candidate};
use super::{Severity, Verdict, checked_holder, item_exists, open_round};
use crate::store::{NOW, clean_opt};
use crate::{Error, Kind, Result, Store, secrets};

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

impl Store {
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
            w.changed(
                "round_candidate",
                id,
                "verdict",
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
                    w.changed("round_candidate", id, field, old.as_deref(), new.as_deref())?;
                }
            }
            for item in &v.not_same_as {
                let item = item.to_string();
                if add_ref(w.conn, id, "not_same_as", &item)? {
                    w.changed("round_candidate", id, "not_same_as", None, Some(&item))?;
                }
            }
            Ok(())
        })
    }
}

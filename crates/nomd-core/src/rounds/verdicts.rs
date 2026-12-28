//! The verdict on a candidate: what its check found, and what it corrects.

use rusqlite::{Connection, params};

use super::candidates::{Candidate, add_ref, get_candidate};
use super::{Severity, Verdict, item_exists, open_to_writes, reviewer_name};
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

    /// Refuses what does not go together in a verdict on candidate `id`: a
    /// duplicate names the one thing it repeats, another candidate or an
    /// item, and no other verdict names any.
    fn check(&self, id: i64) -> Result<()> {
        let duplicate = self.verdict == Verdict::Duplicate;
        match (duplicate, self.duplicate_of, self.duplicate_item) {
            (true, None, None) | (true, Some(_), Some(_)) => Err(Error::invalid(
                "a duplicate names what it repeats: one candidate (--of) or one item already \
                 recorded (--item)",
            )),
            (false, Some(_), _) | (false, _, Some(_)) => Err(Error::invalid(format!(
                "only a duplicate names what it repeats, not a verdict of {}",
                self.verdict
            ))),
            (true, Some(of), None) if of == id => {
                Err(Error::invalid(format!("C{id} cannot repeat itself")))
            }
            _ => Ok(()),
        }
    }

    /// Refuses a verdict on candidate `c` that names what is not there: a
    /// candidate of its round, or an item. Nor may the candidate named repeat
    /// another one: two marked as duplicates of each other would both stay out
    /// of the items, the finding lost with no warning (#826). The one `c`
    /// already repeats may be named again, to correct the rest of the verdict.
    fn check_named(&self, conn: &Connection, c: &Candidate) -> Result<()> {
        if let Some(of) = self.duplicate_of {
            let other = get_candidate(conn, of)?;
            if other.round_id != c.round_id {
                return Err(Error::invalid(format!(
                    "C{of} is in another round (round {}), not in round {}",
                    other.round_id, c.round_id
                )));
            }
            if let Some(next) = other.duplicate_of {
                refuse_repeated(conn, c, of, next)?;
            }
        }
        for item in self.duplicate_item.iter().chain(&self.not_same_as) {
            if !item_exists(conn, *item)? {
                return Err(Error::NotFound(*item));
            }
        }
        Ok(())
    }
}

/// Refuses candidate `c` as a duplicate of `of`, itself a duplicate of `next`:
/// it says which candidate to name instead, the one the chain ends at, or that
/// the chain comes back and one of them must be kept. A chain that ends is no
/// reason to refuse what `c` already says: `of` became a duplicate after it.
fn refuse_repeated(conn: &Connection, c: &Candidate, of: i64, next: i64) -> Result<()> {
    let id = c.id;
    let mut seen = vec![of];
    let mut end = next;
    // A round written before #826 may have a cycle: each is looked at once.
    while end != id && !seen.contains(&end) {
        seen.push(end);
        match get_candidate(conn, end)?.duplicate_of {
            Some(further) => end = further,
            None if c.duplicate_of == Some(of) => return Ok(()),
            None => {
                return Err(Error::invalid(format!(
                    "C{of} is itself a duplicate of C{next}: name the one that is kept \
                     (nomd round verdict C{id} duplicate --of C{end})"
                )));
            }
        }
    }
    Err(Error::invalid(format!(
        "C{of} is already a duplicate of C{next}: marked as repeating each other, none would \
         be kept and the finding would be lost. Give one of them a verdict of its own \
         (confirmed, refuted or uncertain)"
    )))
}

/// What a verdict changes of `c` besides the verdict itself, each field as
/// its event has it.
fn verdict_fields(c: &Candidate) -> [(&'static str, Option<String>); 7] {
    let text = |id: Option<i64>| id.map(|id| id.to_string());
    [
        ("verdict_note", c.verdict_note.clone()),
        ("verdict_by", c.verdict_by.clone()),
        ("verdict_at", c.verdict_at.clone()),
        ("duplicate_of", text(c.duplicate_of)),
        ("duplicate_item", text(c.duplicate_item)),
        ("severity", Some(c.severity.to_string())),
        ("kind", Some(c.kind.to_string())),
    ]
}

impl Store {
    /// Records the verdict on candidate `id`, with what it corrects, in
    /// one write. The last verdict given counts. Refused on a candidate
    /// already promoted: its item is what changes then.
    pub fn give_verdict(&mut self, id: i64, v: &VerdictGiven) -> Result<()> {
        let by = reviewer_name(&v.by)?.to_owned();
        let note = clean_opt(v.note.as_deref()).map(str::to_owned);
        secrets::refuse_opt("the note", note.as_deref())?;
        v.check(id)?;
        self.write_with(false, |w| {
            let before = get_candidate(w.conn, id)?;
            open_to_writes(w.conn, before.round_id)?;
            if let Some(item) = before.item_id {
                return Err(Error::invalid(format!(
                    "C{id} is already promoted, as #{item}: change the item instead"
                )));
            }
            v.check_named(w.conn, &before)?;
            w.conn.execute(
                &format!(
                    "UPDATE round_candidates
                        SET verdict = ?1, verdict_note = ?2, verdict_by = ?3, verdict_at = {NOW},
                            duplicate_of = ?4, duplicate_item = ?5,
                            severity = coalesce(?6, severity), kind = coalesce(?7, kind)
                      WHERE id = ?8"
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
            )?;
            // The verdict always, even the same again (it is this check's,
            // and moves the candidate's revision on); the rest only where it
            // changed, its time included (the same verdict in another second).
            w.changed(
                "round_candidate",
                id,
                "verdict",
                before.verdict.map(Verdict::as_str),
                Some(v.verdict.as_str()),
            )?;
            let after = verdict_fields(&get_candidate(w.conn, id)?);
            for ((field, old), (_, new)) in verdict_fields(&before).into_iter().zip(after) {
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

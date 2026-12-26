//! The candidates of a round shared out: grouped in batches, each reserved by
//! the reviewer that takes it.

use std::collections::BTreeMap;

use rusqlite::{Connection, params};

use super::candidates::{CANDIDATE_COLUMNS, Candidate, candidate_from_row, fill_refs};
use super::{checked_holder, open_round};
use crate::store::NOW;
use crate::{Error, Result, Store, db};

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

impl Store {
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
            let mut loose: Vec<Candidate> = db::rows(
                w.conn,
                &format!(
                    "SELECT {CANDIDATE_COLUMNS} FROM round_candidates
                  WHERE round_id = ?1 AND batch_id IS NULL AND verdict IS NULL ORDER BY id"
                ),
                [round],
                candidate_from_row,
            )?;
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
                    w.changed("round_candidate", id, "batch_id", None, Some(&batch_id))?;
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
                w.changed(
                    "round_batch",
                    pick.id,
                    "holder",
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
}

pub(super) fn batches(conn: &Connection, round: i64) -> Result<Vec<Batch>> {
    db::rows(
        conn,
        "SELECT b.id, b.round_id, b.label, b.holder, b.taken_at,
                count(c.id), count(c.id) - count(c.verdict)
           FROM round_batches b LEFT JOIN round_candidates c ON c.batch_id = b.id
          WHERE b.round_id = ?1
          GROUP BY b.id ORDER BY b.id",
        [round],
        |r| {
            Ok(Batch {
                id: r.get(0)?,
                round_id: r.get(1)?,
                label: r.get(2)?,
                holder: r.get(3)?,
                taken_at: r.get(4)?,
                candidates: r.get::<_, i64>(5)? as usize,
                pending: r.get::<_, i64>(6)? as usize,
            })
        },
    )
}

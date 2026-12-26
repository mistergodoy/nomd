//! A confirmed candidate made an item: what the item says, and the write that
//! makes it, with its links.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use super::candidates::{Candidate, get_candidate};
use super::{Round, Verdict, item_exists, open_round};
use crate::store::{Writer, clean_opt};
use crate::{AskOwner, Error, Kind, LinkKind, NewItem, RefKind, Result, Store};

/// What [`Store::promote_candidate`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promoted {
    pub item: i64,
    /// Items linked to it as related: the ones it cites and the items of
    /// the candidates it bears on.
    pub linked: Vec<i64>,
}

impl Store {
    /// The item candidate `c` becomes: its kind and title; its text, the
    /// evidence, the scenario and where it came from as the body; the
    /// priority of its severity; its files; its topics or, with none, those
    /// the live items that cite its files have most.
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
    fn suggested_topics(&self, files: &[String]) -> Result<Vec<String>> {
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
            w.changed(
                "round_candidate",
                id,
                "item_id",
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
    w.link(src, LinkKind::Related, dst)?;
    Ok(true)
}

/// The body of the item candidate `c` becomes: its text, its evidence and
/// scenario, and a last paragraph with where it came from and its verdict.
fn promotion_body(c: &Candidate, round: &Round) -> String {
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

//! Where a round stands, counted from its candidates, and the text that sums it
//! up.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::batches::Batch;
use super::candidates::Candidate;
use super::{Round, Severity, Verdict};
use crate::{Result, Store};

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

impl Store {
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
}

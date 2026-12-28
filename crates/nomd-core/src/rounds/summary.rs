//! Where a round stands, counted from its candidates, and the text that sums
//! it up.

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

impl RoundStatus {
    /// Where `round` stands with its `candidates`, all of them, and its
    /// `batches`.
    fn of(round: Round, candidates: &[Candidate], batches: Vec<Batch>) -> Self {
        let count = |which: fn(&Candidate) -> bool| candidates.iter().filter(|c| which(c)).count();
        let mut verdicts = BTreeMap::new();
        for verdict in candidates.iter().filter_map(|c| c.verdict) {
            *verdicts.entry(verdict).or_insert(0) += 1;
        }
        Self {
            round,
            candidates: candidates.len(),
            leads: count(|c| c.lead),
            verdicts,
            pending: count(Candidate::is_pending),
            promoted: count(|c| c.item_id.is_some()),
            to_promote: count(Candidate::is_to_promote),
            unbatched: count(|c| c.is_pending() && c.batch_id.is_none()),
            batches,
        }
    }

    /// How many candidates have the verdict `verdict`.
    pub fn with_verdict(&self, verdict: Verdict) -> usize {
        self.verdicts.get(&verdict).copied().unwrap_or(0)
    }
}

impl Store {
    /// Where round `id` stands: its candidates by verdict, what is
    /// promoted and left to promote, its batches.
    pub fn round_status(&self, id: i64) -> Result<RoundStatus> {
        let candidates = self.candidates(id, None)?;
        Ok(RoundStatus::of(
            self.round(id)?,
            &candidates,
            self.batches(id)?,
        ))
    }

    /// The text of a note that sums round `id` up: what it looked at, the
    /// verdicts, the items it made (by severity), and what stayed
    /// uncertain. For the agent to record (`create_item`, kind note), so its
    /// times stay in UTC, as everything stored (decision #51).
    pub fn round_summary(&self, id: i64) -> Result<String> {
        let all = self.candidates(id, None)?;
        let st = RoundStatus::of(self.round(id)?, &all, self.batches(id)?);
        let r = &st.round;
        let mut out = format!(
            "{} {} for #{} ({}), opened {} by {}{}.\n\n",
            r.kind.round_title(),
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
        let _ = writeln!(
            out,
            "{} candidate(s) ({} lead(s)): {} confirmed, {} refuted, {} uncertain, {} \
             duplicate(s), {} without a verdict.",
            st.candidates,
            st.leads,
            st.with_verdict(Verdict::Confirmed),
            st.with_verdict(Verdict::Refuted),
            st.with_verdict(Verdict::Uncertain),
            st.with_verdict(Verdict::Duplicate),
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

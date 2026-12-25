//! The decisions and notes that claiming an item, or showing it, brings
//! (`Store::context_claim`, `CLAIM_BUDGET`).
//!
//! The MCP tool `claim` answers with the decisions and notes the work on
//! the item needs (#97), one title line each, under a heading, after its
//! confirmation. Candidates: linked either way (`CITED`, never judged),
//! sharing a file reference (`CLAIM_SAME_FILE`) or a topic
//! (`CLAIM_SAME_TOPIC` each), and the full-text match of the item's title
//! and start of body, among decisions and notes only, neither discarded nor
//! archived, as for a prompt.
//! Those reaching `THRESHOLD` and not given to the session in this epoch
//! (in full or as a title) go, but the linked ones, to the relevance judge
//! as "Work on #N: title. body"; what it does not keep stays out, and if it
//! fails the mechanical ranking stands. At most `CLAIM_MAX` lines. They
//! are recorded as pulled title lines (`via` `MCP claim`): in the session's
//! history, neither hit nor noise. A claim that brings none says so, and
//! that line is recorded too (piece `claim`), so the history tells an
//! empty claim from one never made.
//!
//! What a claim is for (#46, #214): it keeps one session on a piece of
//! work, atomically, so parallel sessions do not take the same task; the
//! list of related decisions and notes (#99) rides on it because claiming
//! is when work starts. Only tasks, bugs and debts are claimed: decisions
//! and notes are knowledge, not worked on, and a claim on one is refused
//! (`set_status in_progress` on one claims nothing). Another session's
//! claim also keeps the item's status to it (#224).
//!
//! Work need not go through `claim` (#175): an agent may read the item
//! with `show` and start. So the first `show` of an open task, bug or
//! debt in a context epoch (`Store::show_brings_related`) brings the same
//! list after the item (`via` `MCP show`), unless this conversation holds
//! the claim; and `set_status in_progress` on an item no one holds claims
//! it and brings the list (`via` `MCP set_status`). The same candidates
//! and deduplication apply (`Store::context_related`): whatever the claim
//! or an earlier show already listed is not listed again.

use std::collections::{BTreeSet, HashMap};

use rusqlite::params;

use super::Context;
use super::budget::{DEFAULT_COUNTER, TokenCounter};
use super::builder::{Builder, Target};
use super::judge::{Candidate, JUDGE_BODY_CHARS, JUDGE_MAX, RelevanceAsk, RelevanceJudge, excerpt};
use super::matching::{MAX_TERMS, TEXT_CANDIDATES, UNCITED_SQL, enters_uncited, text_scores};
use super::signal::{CITED, THRESHOLD};
use crate::model::{Item, Kind, Status};
use crate::search::{any_of, name_terms, terms};
use crate::{Result, Store, render};

/// Claiming an item (#97): a decision or note sharing a file reference, or
/// one topic, with it (a link counts `CITED`, text as for a prompt).
const CLAIM_SAME_FILE: f64 = 4.0;
const CLAIM_SAME_TOPIC: f64 = 0.75;
/// Title lines a claim brings, at most, and their budget.
const CLAIM_MAX: usize = 8;
const CLAIM_BUDGET: usize = 600;

/// The decisions and notes that may be related to an item, and what the
/// judge is asked about them: [`Store::context_related`] in steps, for a
/// caller whose store others wait for while the judge reads (the MCP
/// server's, #535).
#[derive(Debug)]
pub struct RelatedAsk {
    id: i64,
    /// Decisions and notes by id, strongest first.
    ranked: Vec<i64>,
    /// Those linked to the item: never judged.
    linked: BTreeSet<i64>,
    /// The others, up to [`JUDGE_MAX`].
    candidates: Vec<Candidate>,
    message: String,
    handoff: Option<String>,
}

impl RelatedAsk {
    /// Asks the judge, if there is one and anything to ask (seconds): the
    /// one step that needs no store.
    pub fn judge(self, judge: Option<&dyn RelevanceJudge>) -> RelatedRead {
        let judge = judge.filter(|_| !self.candidates.is_empty());
        // As in a message's context: with too little time left, as without
        // a judge (#700).
        let declined = judge.and_then(RelevanceJudge::declines);
        let answer = judge.filter(|_| declined.is_none()).map(|judge| {
            judge.relevant(&RelevanceAsk {
                message: &self.message,
                handoff: self.handoff.as_deref(),
                candidates: &self.candidates,
            })
        });
        RelatedRead {
            ask: self,
            answer,
            declined,
        }
    }
}

/// What the judge made of a [`RelatedAsk`]: [`Store::give_related`] gives
/// what is left.
#[derive(Debug)]
pub struct RelatedRead {
    ask: RelatedAsk,
    /// `None` when no judge was asked.
    answer: Option<std::result::Result<Vec<String>, String>>,
    declined: Option<String>,
}

impl Store {
    /// Decisions and notes related to item `id`, which the agent just
    /// claimed (MCP `claim`, #97): title lines under one heading, or an
    /// empty context when there is none (see the module doc).
    pub fn context_claim(
        &mut self,
        id: i64,
        counter: &dyn TokenCounter,
        judge: Option<&dyn RelevanceJudge>,
    ) -> Result<Context> {
        self.context_related(id, "MCP claim", counter, judge)
    }

    /// Whether `show` of item `id` should bring its related decisions and
    /// notes (#175): an open task, bug or debt that this conversation has
    /// not got since its last compaction and that `holder` (this
    /// conversation's claim name) does not hold, since a claim already
    /// brought them.
    pub fn show_brings_related(&self, id: i64, holder: &str) -> Result<bool> {
        let item = self.get_item(id)?;
        Ok(matches!(item.kind, Kind::Task | Kind::Bug | Kind::Debt)
            && !matches!(item.status, Status::Done | Status::Discarded)
            && item.claimed_by.as_deref() != Some(holder)
            && self.item_given_at(id)?.is_none())
    }

    /// [`Store::context_claim`] for whatever brought it (`via`: `MCP
    /// claim`, `MCP show`, `MCP set_status`), recorded under that name.
    pub fn context_related(
        &mut self,
        id: i64,
        via: &str,
        counter: &dyn TokenCounter,
        judge: Option<&dyn RelevanceJudge>,
    ) -> Result<Context> {
        let read = self.related_ask(id)?.judge(judge);
        self.give_related(read, via, counter)
    }

    /// Whether `i` may come as related in what `b` builds: a decision or
    /// note, live, that this conversation has not seen in this context
    /// epoch.
    fn may_relate(b: &Builder<'_>, i: &Item) -> Result<bool> {
        Ok(matches!(i.kind, Kind::Decision | Kind::Note)
            && enters_uncited(i)
            && !b.already(Target::Item(i.id), &i.updated_at)?
            && !b.listed(Target::Item(i.id))?)
    }

    /// The first step of [`Store::context_related`]: the decisions and
    /// notes that may be related to item `id`, for the judge.
    pub fn related_ask(&mut self, id: i64) -> Result<RelatedAsk> {
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let conn = self.connection();
        let item = self.get_item(id)?;
        let mut scores: HashMap<i64, f64> = HashMap::new();
        // Linked either way: never judged.
        let mut linked: BTreeSet<i64> = BTreeSet::new();
        {
            let mut stmt = conn.prepare(
                "SELECT dst_id FROM links WHERE src_id = ?1
                 UNION SELECT src_id FROM links WHERE dst_id = ?1",
            )?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                let other = other?;
                *scores.entry(other).or_default() += CITED;
                linked.insert(other);
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT o.item_id FROM refs r
                   JOIN refs o ON o.kind = 'file' AND o.value = r.value AND o.item_id <> r.item_id
                  WHERE r.item_id = ?1 AND r.kind = 'file'",
            )?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                *scores.entry(other?).or_default() += CLAIM_SAME_FILE;
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT o.item_id FROM tags t JOIN tags o ON o.name = t.name AND o.item_id <> t.item_id
                  WHERE t.item_id = ?1",
            )?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                *scores.entry(other?).or_default() += CLAIM_SAME_TOPIC;
            }
        }
        let about = format!(
            "{} {}",
            item.title,
            excerpt(item.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS)
        );
        let terms = terms(&about, MAX_TERMS);
        if let Some(q) = any_of(&terms) {
            // Among decisions and notes that may enter only, the item
            // itself left out: either would be the best hit and squeeze
            // every ratio (#249).
            let mut stmt = conn.prepare(&format!(
                "SELECT i.id, bm25(items_fts, 10.0, 1.0), i.search_title, coalesce(i.search_body, ''),
                        i.title
                   FROM items_fts JOIN items i ON i.id = items_fts.rowid
                  WHERE items_fts MATCH ?1 AND i.id <> ?3 AND i.kind IN ('decision', 'note')
                    AND {UNCITED_SQL}
                  ORDER BY 2, i.id LIMIT ?2"
            ))?;
            let hits = stmt
                .query_map(params![q, TEXT_CANDIDATES as i64, id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        -r.get::<_, f64>(1)?,
                        format!("{} {}", r.get::<_, String>(2)?, r.get::<_, String>(3)?),
                        name_terms(&r.get::<_, String>(4)?),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (other, s) in text_scores(&terms, &hits) {
                *scores.entry(other).or_default() += s;
            }
        }

        // Only to tell what the conversation has: nothing is given here.
        let b = Builder::new(self, &DEFAULT_COUNTER, "pulled", CLAIM_BUDGET, mark, "")?;
        // Those that reach the threshold, strongest first.
        let mut ranked: Vec<(Item, f64)> = Vec::new();
        for (other, s) in scores {
            if s < THRESHOLD || other == id {
                continue;
            }
            let i = self.get_item(other)?;
            if Self::may_relate(&b, &i)? {
                ranked.push((i, s));
            }
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
        let candidates: Vec<Candidate> = ranked
            .iter()
            .filter(|(i, _)| !linked.contains(&i.id))
            .take(JUDGE_MAX)
            .map(|(i, _)| Candidate {
                key: format!("#{}", i.id),
                kind: i.kind.as_str().to_owned(),
                title: i.title.clone(),
                text: excerpt(i.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS),
            })
            .collect();
        // Asked as the user would: what does this work need?
        let message = format!(
            "Work on #{id} ({}): {}. {}",
            item.kind.as_str(),
            item.title,
            excerpt(item.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS)
        );
        Ok(RelatedAsk {
            id,
            ranked: ranked.iter().map(|(i, _)| i.id).collect(),
            linked,
            candidates,
            message,
            handoff: self.latest_handoff()?,
        })
    }

    /// The last step of [`Store::context_related`]: gives what the judge
    /// kept, recorded as brought by `via`. Each entry is read again: one
    /// that another call gave this conversation while the judge read, or
    /// that was discarded meanwhile, stays out.
    pub fn give_related(
        &mut self,
        read: RelatedRead,
        via: &str,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let RelatedRead {
            ask,
            answer,
            declined,
        } = read;
        let id = ask.id;
        let mut ranked = ask.ranked;
        let mut judged = Vec::new();
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        let mut judge_error = None;
        if let Some(answer) = answer {
            judged = ask.candidates.into_iter().map(|c| c.key).collect();
            match answer {
                // Every weak entry it did not keep stays out, those past
                // the cap included.
                Ok(keep) => {
                    kept = judged
                        .iter()
                        .filter(|k| keep.contains(k))
                        .cloned()
                        .collect();
                    ranked.retain(|i| {
                        let key = format!("#{i}");
                        let stays = ask.linked.contains(i) || keep.contains(&key);
                        if !stays {
                            dropped.push(key);
                        }
                        stays
                    });
                }
                Err(e) => judge_error = Some(e),
            }
        }

        let mut b = Builder::new(self, counter, "pulled", CLAIM_BUDGET, mark, "")?;
        b.via = Some(via.to_owned());
        b.section(format!(
            "decisions and notes related to #{id} (titles only: call show for details)"
        ));
        let mut listed = 0;
        for other in ranked {
            if listed == CLAIM_MAX {
                break;
            }
            let i = self.get_item(other)?;
            if !Self::may_relate(&b, &i)? {
                continue;
            }
            if !b.push_title(&render::item_line(&i), Target::Item(other)) {
                break;
            }
            listed += 1;
        }
        let mut ctx = b.finish(false)?;
        ctx.judged = judged;
        ctx.kept = kept;
        ctx.dropped = dropped;
        ctx.judge_error = judge_error;
        ctx.judge_declined = declined;
        Ok(ctx)
    }
}

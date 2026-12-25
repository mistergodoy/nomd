//! The decisions and notes that claiming an item, or showing it, brings
//! (`Store::context_related`), within `RELATED_BUDGET`.
//!
//! The MCP tool `claim` answers with the decisions and notes the work on
//! the item needs (#97), one title line each, under a heading, after its
//! confirmation. Candidates: linked either way (`CITED`, never judged),
//! sharing a file reference (`SAME_FILE`) or a topic (`SAME_TOPIC` each),
//! and the full-text match of the item's title and start of body, among
//! decisions and notes only, neither discarded nor archived, as for a
//! prompt. Those reaching `THRESHOLD` and not given to the session in this
//! epoch (in full or as a title) go, but the linked ones, to the relevance
//! judge as "Work on #N (kind): title. start of the body"; what it does not
//! keep stays out, and if it fails the mechanical ranking stands. At most
//! `RELATED_MAX` lines. They are recorded as pulled title lines (`via`
//! `MCP claim`): in the session's history, neither hit nor noise. A claim
//! that brings none says so, and that line is recorded too (piece `claim`),
//! so the history tells an empty claim from one never made.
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
//! it and brings the list (`via` `MCP set_status`). `start`, of work or of a
//! review, brings it as well (`via` `MCP start`). The same candidates and
//! deduplication apply (`Store::context_related`): whatever the claim or an
//! earlier show already listed is not listed again.

use std::collections::{BTreeSet, HashMap};

use super::Context;
use super::budget::TokenCounter;
use super::builder::{Builder, Target};
use super::given::Conversation;
use super::judge::{Candidate, JUDGE_MAX, JudgeAnswer, JudgeAsk, RelevanceJudge, item_key};
use super::matching::{enters_uncited, text_items};
use super::signal::{CITED, THRESHOLD};
use crate::model::{Item, Kind};
use crate::{Result, Store, render};

/// A decision or note sharing a file reference, or one topic, with the item
/// (#97; a link counts `CITED`, text as for a prompt).
const SAME_FILE: f64 = 4.0;
const SAME_TOPIC: f64 = 0.75;
/// Title lines that come related to an item, at most, and their budget.
const RELATED_MAX: usize = 8;
const RELATED_BUDGET: usize = 600;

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
    /// About the others, up to [`JUDGE_MAX`].
    ask: JudgeAsk,
}

impl RelatedAsk {
    /// Asks the judge, if there is one and anything to ask (seconds): the
    /// one step that needs no store.
    pub fn judge(self, judge: Option<&dyn RelevanceJudge>) -> RelatedRead {
        RelatedRead {
            id: self.id,
            ranked: self.ranked,
            linked: self.linked,
            answer: self.ask.judge(judge),
        }
    }
}

/// What the judge made of a [`RelatedAsk`]: [`Store::give_related`] gives
/// what is left.
#[derive(Debug)]
pub struct RelatedRead {
    id: i64,
    ranked: Vec<i64>,
    linked: BTreeSet<i64>,
    answer: JudgeAnswer,
}

/// Whether `i` may come as related to `conversation`: a decision or note,
/// live, that it has not seen in its current epoch.
fn may_relate(conversation: Option<&Conversation<'_>>, i: &Item) -> Result<bool> {
    if !(matches!(i.kind, Kind::Decision | Kind::Note) && enters_uncited(i)) {
        return Ok(false);
    }
    let Some(c) = conversation else {
        return Ok(true);
    };
    let t = Target::Item(i.id);
    Ok(!c.has(t, &i.updated_at)? && !c.listed(t)?)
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
        Ok(item.kind.is_work()
            && !item.status.is_closed()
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

    /// The first step of [`Store::context_related`]: the decisions and
    /// notes that may be related to item `id`, for the judge.
    pub fn related_ask(&mut self, id: i64) -> Result<RelatedAsk> {
        self.check_atomic()?;
        let conn = self.connection();
        let item = self.get_item(id)?;
        let about = Candidate::item(&item);
        let mut scores: HashMap<i64, f64> = HashMap::new();
        let mut add = |sql: &str, points: f64| -> Result<BTreeSet<i64>> {
            let mut found = BTreeSet::new();
            let mut stmt = conn.prepare(sql)?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                let other = other?;
                *scores.entry(other).or_default() += points;
                found.insert(other);
            }
            Ok(found)
        };
        // Linked either way: never judged.
        let linked = add(
            "SELECT dst_id FROM links WHERE src_id = ?1
             UNION SELECT src_id FROM links WHERE dst_id = ?1",
            CITED,
        )?;
        add(
            "SELECT o.item_id FROM refs r
               JOIN refs o ON o.kind = 'file' AND o.value = r.value AND o.item_id <> r.item_id
              WHERE r.item_id = ?1 AND r.kind = 'file'",
            SAME_FILE,
        )?;
        add(
            "SELECT o.item_id FROM tags t JOIN tags o ON o.name = t.name AND o.item_id <> t.item_id
              WHERE t.item_id = ?1",
            SAME_TOPIC,
        )?;
        let text = format!("{} {}", about.title, about.text);
        for (other, points) in text_items(conn, &text, Some(id))? {
            *scores.entry(other).or_default() += points;
        }

        // Those that reach the threshold, strongest first.
        let mut ranked: Vec<(i64, f64)> = scores
            .into_iter()
            .filter(|&(other, points)| points >= THRESHOLD && other != id)
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let conversation = self.conversation()?;
        let mut related: Vec<Item> = Vec::new();
        for (other, _) in ranked {
            let i = self.get_item(other)?;
            if may_relate(conversation.as_ref(), &i)? {
                related.push(i);
            }
        }
        let candidates = related
            .iter()
            .filter(|i| !linked.contains(&i.id))
            .take(JUDGE_MAX)
            .map(Candidate::item)
            .collect();
        // Asked as the user would: what does this work need?
        let message = format!(
            "Work on {} ({}): {}. {}",
            about.key, about.kind, about.title, about.text
        );
        Ok(RelatedAsk {
            id,
            ranked: related.iter().map(|i| i.id).collect(),
            linked,
            ask: self.judge_ask(message, candidates)?,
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
            id,
            mut ranked,
            linked,
            answer,
        } = read;
        let mut dropped = Vec::new();
        ranked.retain(|&i| {
            let key = item_key(i);
            let stays = linked.contains(&i) || answer.keeps(&key);
            if !stays {
                dropped.push(key);
            }
            stays
        });

        let mut b = Builder::new(self, counter, "pulled", RELATED_BUDGET, mark, "")?;
        b.via = Some(via.to_owned());
        b.section(format!(
            "decisions and notes related to #{id} (titles only: call show for details)"
        ));
        let mut listed = 0;
        for other in ranked {
            if listed == RELATED_MAX {
                break;
            }
            let i = self.get_item(other)?;
            if !may_relate(b.conversation.as_ref(), &i)? {
                continue;
            }
            if !b.push_title(&render::item_line(&i), Target::Item(other)) {
                break;
            }
            listed += 1;
        }
        let mut ctx = b.finish(false)?;
        answer.note(&mut ctx, dropped);
        Ok(ctx)
    }
}

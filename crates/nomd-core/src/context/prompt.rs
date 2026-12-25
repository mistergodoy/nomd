//! What a message brings (`Store::context_prompt`), within `PROMPT_BUDGET`.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use rusqlite::params;

use super::Context;
use super::budget::TokenCounter;
use super::builder::{Builder, Target, message_start};
use super::judge::{Candidate, JUDGE_BODY_CHARS, JUDGE_MAX, RelevanceAsk, RelevanceJudge, excerpt};
use super::matching::{
    MAX_TERMS, TEXT_CANDIDATES, UNCITED_SQL, cited_ids, enters_uncited, normalize_path, path_score,
    paths_in, text_scores,
};
use super::rules::{message_stems, rule_index_line, scope_matcher, words_trigger};
use super::signal::{
    ALWAYS_RULE, BLOCKER, CITED, PARENT, PATH_CHANGED, PATH_IN_PROMPT, Signal, THRESHOLD, TRIGGER,
    item_bonus, weak,
};
use crate::model::{Item, Kind, RuleTrigger};
use crate::search::{any_of, name_terms, terms};
use crate::{Error, Result, Store, render};

/// An item's body comes whole up to this many characters; past it, only
/// its title line, and `show` brings it (#174). A body cut short made the
/// agent call `show` with `full`, and its start came twice.
const BODY_MAX_CHARS: usize = 3000;

const PROMPT_PREAMBLE: &str = "nomd: from the project database, relevant to this message:";

/// Item line plus its whole body, or `Err` with the title line alone when
/// the body is longer than `BODY_MAX_CHARS` (#174). A decision or a note
/// says when it was recorded (#119): the agent can tell an old one from a
/// new one.
fn item_block(i: &Item) -> std::result::Result<String, String> {
    let mut out = render::item_line(i);
    if matches!(i.kind, Kind::Decision | Kind::Note) {
        let _ = write!(
            out,
            "  (recorded {})",
            &i.created_at[..i.created_at.len().min(10)]
        );
    }
    if let Some(body) = i.body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        let chars = body.chars().count();
        if chars > BODY_MAX_CHARS {
            let _ = write!(out, "  (body of {chars} characters: show #{} for it)", i.id);
            return Err(out);
        }
        for line in body.lines() {
            let _ = write!(out, "\n    {line}");
        }
    }
    if let Some(r) = &i.resolution {
        let r = format!("{}{r}", render::resolution_label(i));
        for line in r.lines() {
            let _ = write!(out, "\n    {line}");
        }
    }
    Ok(out)
}

impl Store {
    pub fn context_prompt(
        &mut self,
        prompt: &str,
        changed: &[String],
        budget: usize,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.context_prompt_with(prompt, changed, budget, counter, None)
    }

    /// [`Store::context_prompt`], with a relevance judge that decides on the
    /// entries only weak signals brought (see the module doc). If the judge
    /// fails, the mechanical selection stands and `judge_error` says why.
    pub fn context_prompt_with(
        &mut self,
        prompt: &str,
        changed: &[String],
        budget: usize,
        counter: &dyn TokenCounter,
        judge: Option<&dyn RelevanceJudge>,
    ) -> Result<Context> {
        self.check_atomic()?;
        // Masked before anything reads it (#389), whoever calls: the judge
        // gets `[secret: <kind>]`, never the key, and the selection is made
        // from the message the hook sees (it masks before it records), so
        // `nomd context --prompt` shows what the hook would bring.
        let prompt = crate::secrets::mask(prompt);
        let prompt = prompt.as_ref();
        // Before anything is read: a change after it is not in this text.
        let mark = self.event_mark()?;
        let conn = self.connection();
        let cited = cited_ids(prompt);
        let prompt_paths = paths_in(prompt);
        let terms = terms(prompt, MAX_TERMS);

        // ---- items
        let mut scores: HashMap<i64, f64> = HashMap::new();
        let mut why: HashMap<i64, BTreeSet<Signal>> = HashMap::new();
        let add = |scores: &mut HashMap<i64, f64>,
                   why: &mut HashMap<i64, BTreeSet<Signal>>,
                   id: i64,
                   s: f64,
                   signal: Signal| {
            *scores.entry(id).or_default() += s;
            why.entry(id).or_default().insert(signal);
        };
        for &id in &cited {
            add(&mut scores, &mut why, id, CITED, Signal::Cited);
        }
        {
            let mut stmt = conn.prepare("SELECT item_id, value FROM refs WHERE kind = 'file'")?;
            let refs = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            for r in refs {
                let (id, value) = r?;
                let value = normalize_path(&value);
                if let Some((s, signal)) = path_score(&value, &prompt_paths, changed) {
                    add(&mut scores, &mut why, id, s, signal);
                }
            }
        }
        if let Some(q) = any_of(&terms) {
            // Only what may enter uncited (#249): a cited item enters by its
            // citation, and the rest would take the candidates' places and
            // set the best score the ratios are measured against.
            let mut stmt = conn.prepare(&format!(
                "SELECT i.id, bm25(items_fts, 10.0, 1.0), i.search_title, coalesce(i.search_body, ''),
                        i.title
                   FROM items_fts JOIN items i ON i.id = items_fts.rowid
                  WHERE items_fts MATCH ?1 AND {UNCITED_SQL}
                  ORDER BY 2, i.id LIMIT ?2"
            ))?;
            let hits = stmt
                .query_map(params![q, TEXT_CANDIDATES as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        -r.get::<_, f64>(1)?,
                        format!("{} {}", r.get::<_, String>(2)?, r.get::<_, String>(3)?),
                        name_terms(&r.get::<_, String>(4)?),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, s) in text_scores(&terms, &hits) {
                add(&mut scores, &mut why, id, s, Signal::Text);
            }
        }

        // Closed work, discarded and archived only when cited (a path also
        // finds them).
        let mut items: HashMap<i64, Item> = HashMap::new();
        for &id in scores.keys() {
            match self.get_item(id) {
                Ok(item) => {
                    if cited.contains(&id) || enters_uncited(&item) {
                        items.insert(id, item);
                    }
                }
                // A `#N` in the message that is no item of this project.
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        scores.retain(|id, _| items.contains_key(id));

        // ---- rules
        let mut rule_scores: HashMap<i64, f64> = HashMap::new();
        let mut rule_why: HashMap<i64, BTreeSet<Signal>> = HashMap::new();
        let rules = self.list_rules(false)?;
        // A path-scoped rule is about the work, which does not end at the
        // commit: the files of the commits not pushed yet count as changed
        // for rules (#170), not for items (there would be too many).
        let mut rule_changed: Vec<String> = changed.to_vec();
        if rules.iter().any(|r| !r.always)
            && let Some(w) = self.actor().worktree.as_deref()
        {
            rule_changed.extend(crate::git::unpushed_files(Path::new(w)));
        }
        for r in &rules {
            if r.always {
                rule_scores.insert(r.id, ALWAYS_RULE);
                rule_why.entry(r.id).or_default().insert(Signal::AlwaysRule);
            } else if let Ok(Some(m)) = scope_matcher(&r.scope) {
                // An invalid scope, stored before they were refused (#308),
                // does not take the context down: `nomd verify` names it.
                let s = if prompt_paths.iter().any(|p| m.is_match(p)) {
                    Some((PATH_IN_PROMPT, Signal::PathInPrompt))
                } else if rule_changed.iter().any(|p| m.is_match(normalize_path(p))) {
                    Some((PATH_CHANGED, Signal::PathChanged))
                } else {
                    None
                };
                if let Some((s, signal)) = s {
                    rule_scores.insert(r.id, s);
                    rule_why.entry(r.id).or_default().insert(signal);
                }
            }
        }
        if let Some(q) = any_of(&terms) {
            let mut stmt = conn.prepare(
                "SELECT r.id, bm25(rules_fts), r.search_text, r.text
                   FROM rules_fts JOIN rules r ON r.id = rules_fts.rowid
                  WHERE rules_fts MATCH ?1 AND r.active = 1 AND r.always = 0
                  ORDER BY 2, r.id LIMIT ?2",
            )?;
            let hits = stmt
                .query_map(params![q, TEXT_CANDIDATES as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        -r.get::<_, f64>(1)?,
                        r.get::<_, String>(2)?,
                        name_terms(&r.get::<_, String>(3)?),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, s) in text_scores(&terms, &hits) {
                *rule_scores.entry(id).or_default() += s;
                rule_why.entry(id).or_default().insert(Signal::Text);
            }
        }
        // A rule's words in the message bring it whatever the ranking of
        // the search did with them (#202, the release of #170).
        let stems = message_stems(prompt);
        for r in rules.iter().filter(|r| !r.always) {
            if r.triggers.iter().any(|t| match t {
                RuleTrigger::Words(w) => words_trigger(w, &stems),
                RuleTrigger::Command(_) => false,
            }) {
                *rule_scores.entry(r.id).or_default() += TRIGGER;
                rule_why.entry(r.id).or_default().insert(Signal::Trigger);
            }
        }

        let mut b = Builder::new(self, counter, "prompt", budget, mark, PROMPT_PREAMBLE)?;
        b.message = Some(message_start(prompt));

        // ---- relevance judge: entries only weak signals brought, that
        // would enter and the session has not been given yet.
        let mut judged = Vec::new();
        let mut kept = Vec::new();
        let mut dropped_items = Vec::new();
        let mut dropped_rules = Vec::new();
        let mut judge_error = None;
        let mut judge_declined = None;
        let mut judge_took = None;
        if let Some(judge) = judge {
            // Weak entries the session was not given yet, strongest first.
            // The judge reads the first JUDGE_MAX of each; when it answers,
            // every weak entry it did not keep stays out, those past the
            // cap included (they would rank below the ones it read). The
            // signals decide which reach the threshold, the bonuses only
            // order them, as in the text (#250).
            let mut weak_items: Vec<(i64, f64)> = Vec::new();
            // Those the conversation has: not judged, since they are not
            // given again.
            let mut weak_given: Vec<i64> = Vec::new();
            for (&id, &s) in &scores {
                let i = &items[&id];
                if weak(&why[&id]) && s >= THRESHOLD {
                    if b.already(Target::Item(id), &i.updated_at)? {
                        weak_given.push(id);
                    } else {
                        weak_items.push((id, s + item_bonus(i)));
                    }
                }
            }
            weak_items.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut weak_rules: Vec<(i64, f64)> = Vec::new();
            for (&id, &s) in &rule_scores {
                let Some(r) = rules.iter().find(|r| r.id == id) else {
                    continue;
                };
                if weak(&rule_why[&id])
                    && s >= THRESHOLD
                    && !b.already(Target::Rule(id), &r.updated_at)?
                {
                    weak_rules.push((id, s));
                }
            }
            weak_rules.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

            let mut candidates = Vec::new();
            for &(id, _) in weak_items.iter().take(JUDGE_MAX) {
                let i = &items[&id];
                candidates.push(Candidate {
                    key: format!("#{id}"),
                    kind: i.kind.as_str().to_owned(),
                    title: i.title.clone(),
                    text: excerpt(i.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS),
                });
            }
            for &(id, _) in weak_rules.iter().take(JUDGE_MAX) {
                if let Some(r) = rules.iter().find(|r| r.id == id) {
                    candidates.push(Candidate {
                        key: format!("R{id}"),
                        kind: "rule".to_owned(),
                        title: excerpt(&r.text, JUDGE_BODY_CHARS),
                        text: String::new(),
                    });
                }
            }
            // Asked right before the judge would be, after the reading
            // above: with too little time left, as without a judge (#700).
            let declined = (!candidates.is_empty()).then(|| judge.declines()).flatten();
            if let Some(why) = declined {
                judge_declined = Some(why);
            } else if !candidates.is_empty() {
                let handoff = self.latest_handoff()?;
                let ask = RelevanceAsk {
                    message: prompt,
                    handoff: handoff.as_deref(),
                    candidates: &candidates,
                };
                let asked = std::time::Instant::now();
                let answer = judge.relevant(&ask);
                judge_took = Some(asked.elapsed());
                match answer {
                    Ok(keep) => {
                        for (id, _) in weak_items {
                            let key = format!("#{id}");
                            if keep.contains(&key) {
                                why.entry(id).or_default().insert(Signal::Judged);
                                kept.push(key);
                            } else {
                                // Its signals go with it: brought back as
                                // the blocker or parent of an entry that
                                // stays, it comes by that signal alone, not
                                // by the match the judge refused (#303).
                                scores.remove(&id);
                                why.remove(&id);
                                dropped_items.push(id);
                            }
                        }
                        for (id, _) in weak_rules {
                            let key = format!("R{id}");
                            if keep.contains(&key) {
                                rule_why.entry(id).or_default().insert(Signal::Judged);
                                kept.push(key);
                            } else {
                                rule_scores.remove(&id);
                                dropped_rules.push(id);
                            }
                        }
                    }
                    // The mechanical selection stands; what the judge was
                    // to decide on says so (#291), those past the cap
                    // included: a judge that answered would have left them
                    // out.
                    Err(e) => {
                        for (id, _) in weak_items {
                            why.entry(id).or_default().insert(Signal::JudgeFailed);
                        }
                        for (id, _) in weak_rules {
                            rule_why.entry(id).or_default().insert(Signal::JudgeFailed);
                        }
                        judge_error = Some(e);
                    }
                }
                judged = candidates.into_iter().map(|c| c.key).collect();
            }
            // A weak entry the conversation has brings no blocker or parent
            // either: they come only for what the judge kept, and it was
            // not asked, nor called when there was nothing else to ask
            // (#312). If it failed, the mechanical selection stands, and so
            // it does, as without a judge, if it declined. With nothing
            // else to ask it does not decline either, however little time
            // is left: it would not be called, so its time changes nothing
            // (#700).
            if judge_error.is_none() && judge_declined.is_none() {
                for id in weak_given {
                    scores.remove(&id);
                    why.remove(&id);
                }
            }
        }

        // Graph: what blocks a relevant item, and its parent.
        let relevant: Vec<i64> = scores
            .iter()
            .filter(|(_, s)| **s >= THRESHOLD)
            .map(|(id, _)| *id)
            .collect();
        for id in relevant {
            let mut stmt = conn.prepare(
                "SELECT l.src_id FROM links l JOIN items s ON s.id = l.src_id
                  WHERE l.kind = 'blocks' AND l.dst_id = ?1
                    AND s.status NOT IN ('done','discarded')",
            )?;
            let blockers = stmt
                .query_map([id], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let parent = items[&id].parent_id;
            for (other, s, signal) in blockers
                .into_iter()
                .map(|b| (b, BLOCKER, Signal::Blocker))
                .chain(parent.map(|p| (p, PARENT, Signal::Parent)))
            {
                if let std::collections::hash_map::Entry::Vacant(slot) = items.entry(other) {
                    let item = self.get_item(other)?;
                    if item.archived || item.status.is_closed() {
                        continue;
                    }
                    slot.insert(item);
                }
                add(&mut scores, &mut why, other, s, signal);
            }
        }
        // What the graph brought back is not left out (#303).
        let dropped: Vec<String> = dropped_items
            .into_iter()
            .filter(|id| !scores.contains_key(id))
            .map(|id| format!("#{id}"))
            .chain(dropped_rules.into_iter().map(|id| format!("R{id}")))
            .collect();

        // The same score as the judge's list and the graph: the signals'
        // points reach the threshold, the bonuses only order (#250).
        let mut ranked: Vec<(i64, f64, f64)> = scores
            .into_iter()
            .filter(|(_, s)| *s >= THRESHOLD)
            .map(|(id, s)| (id, s, s + item_bonus(&items[&id])))
            .collect();
        ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));

        // ---- output
        b.section("rules");
        let mut ranked_rules: Vec<(i64, f64)> = rule_scores
            .into_iter()
            .filter(|(_, s)| *s >= THRESHOLD)
            .collect();
        ranked_rules.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for (id, score) in ranked_rules {
            let Some(r) = rules.iter().find(|r| r.id == id) else {
                continue;
            };
            let t = Target::Rule(id);
            if !b.already(t, &r.updated_at)?
                && !b.push(&render::rule_line(r), t, score, &rule_why[&id])
            {
                b.index(rule_index_line(r), Some(t));
            }
        }

        b.section("items");
        for (id, score, _) in ranked {
            let i = &items[&id];
            let t = Target::Item(id);
            if b.already(t, &i.updated_at)? {
                continue;
            }
            // Given whole in this epoch and changed since by someone else:
            // the conversation still has it, so only the changes (#128).
            let block = match self.item_given_at(id)? {
                Some((since, seen)) => {
                    let events = self.item_events_since(id, &since, seen)?;
                    // The new body whole, as the first one came (#174).
                    match render::changes(i, &since, &events) {
                        Some(changes) => changes,
                        None => continue,
                    }
                }
                None => match item_block(i) {
                    Ok(block) => block,
                    // Too long to come whole: the title line, recorded as
                    // not given, so `show` brings all of it.
                    Err(title) => {
                        if !b.push_title(&title, t) {
                            b.index(render::item_line(i), Some(t));
                        }
                        continue;
                    }
                },
            };
            if !b.push(&block, t, score, &why[&id]) {
                b.index(render::item_line(i), Some(t));
            }
        }

        let mut ctx = b.finish(false)?;
        ctx.judged = judged;
        ctx.kept = kept;
        ctx.dropped = dropped;
        ctx.judge_error = judge_error;
        ctx.judge_declined = judge_declined;
        ctx.judge_took = judge_took;
        Ok(ctx)
    }
}

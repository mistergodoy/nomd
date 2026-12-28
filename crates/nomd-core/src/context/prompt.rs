//! What a message brings (`Store::context_prompt`), within `PROMPT_BUDGET`.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use super::Context;
use super::budget::TokenCounter;
use super::builder::{Builder, Target, message_start};
use super::judge::{Candidate, JUDGE_MAX, JudgeAnswer, RelevanceJudge, item_key, rule_key};
use super::matching::{
    Message, UNCITED_SQL, enters_uncited, file_signal, normalize_path, text_items,
};
use super::rules::give_rule;
use super::signal::{BLOCKER, CITED, PARENT, Score, Scores, Signal, item_bonus};
use crate::model::{Item, Kind, Rule};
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

/// What a message brings, before it is put together.
struct Brought {
    items: HashMap<i64, Item>,
    item_scores: Scores,
    rules: Vec<Rule>,
    rule_scores: Scores,
}

impl Brought {
    /// The items that go in, strongest first.
    fn ranked_items(&self) -> Vec<(&Item, &Score)> {
        self.item_scores
            .ranked(|id| item_bonus(&self.items[&id]))
            .into_iter()
            .map(|(id, score)| (&self.items[&id], score))
            .collect()
    }

    /// The rules that go in, strongest first.
    fn ranked_rules(&self) -> Vec<(&Rule, &Score)> {
        self.rule_scores
            .ranked(|_| 0.0)
            .into_iter()
            .filter_map(|(id, score)| Some((self.rules.iter().find(|r| r.id == id)?, score)))
            .collect()
    }
}

/// The entries the relevance judge left out.
#[derive(Default)]
struct Dropped {
    items: Vec<i64>,
    rules: Vec<i64>,
}

impl Store {
    /// Context for one user message (UserPromptSubmit hook). `changed` are
    /// the worktree's changed files (from git), relative to its root.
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
    /// entries only weak signals brought (the docs of `judge` say how). If the
    /// judge fails, the mechanical selection stands and `judge_error` says
    /// why.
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
        // Before anything is read: a change after it is not in this text.
        let mark = self.event_mark()?;
        let message = Message::read(&prompt, changed);
        let (items, item_scores) = self.message_items(&message)?;
        let (rules, rule_scores) = self.message_rules(&message)?;
        let mut brought = Brought {
            items,
            item_scores,
            rules,
            rule_scores,
        };
        let mut b = Builder::new(self, counter, "prompt", budget, mark, PROMPT_PREAMBLE)?;
        b.message = Some(message_start(&prompt));

        let (answer, dropped) = match judge {
            Some(judge) => self.judge_weak(judge, &message, &b, &mut brought)?,
            None => (JudgeAnswer::NotAsked, Dropped::default()),
        };
        if judge.is_none() || answer.missed() {
            brought.item_scores.share_paths();
        }
        self.add_graph(&mut brought)?;
        // What the graph brought back is not left out (#303).
        let dropped = dropped
            .items
            .into_iter()
            .filter(|&id| !brought.item_scores.has(id))
            .map(item_key)
            .chain(dropped.rules.into_iter().map(rule_key))
            .collect();

        b.section("rules");
        for (r, score) in brought.ranked_rules() {
            give_rule(&mut b, r, score)?;
        }
        b.section("items");
        for (i, score) in brought.ranked_items() {
            self.give_item(&mut b, i, score)?;
        }
        let mut ctx = b.finish(false)?;
        answer.note(&mut ctx, dropped);
        Ok(ctx)
    }

    /// The items the message itself brings (what it cites, the paths, the
    /// words), and why.
    fn message_items(&self, message: &Message<'_>) -> Result<(HashMap<i64, Item>, Scores)> {
        let mut scores = Scores::default();
        for &id in &message.cited {
            scores.add(id, CITED, Signal::Cited);
        }
        let mut stmt = self.connection().prepare(&format!(
            "SELECT r.item_id, r.value, {UNCITED_SQL}
               FROM refs r JOIN items i ON i.id = r.item_id WHERE r.kind = 'file'"
        ))?;
        let refs = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                normalize_path(&r.get::<_, String>(1)?),
                r.get::<_, bool>(2)?,
            ))
        })?;
        let mut refs = refs.collect::<rusqlite::Result<Vec<_>>>()?;
        // An item's longest references first, as `file_signal` asks.
        refs.sort_by_key(|(id, file, _)| (*id, std::cmp::Reverse(file.len())));
        let mut found = Vec::new();
        // A path counts once per item, however many of its references it
        // matches: `src/a.rs` and `./src/a.rs` are one file (#823).
        let mut counted: HashMap<i64, Vec<&str>> = HashMap::new();
        // The items each path brings, of those that may enter uncited: its
        // points are shared among them (#823).
        let mut citing: HashMap<&str, HashSet<i64>> = HashMap::new();
        for (id, file, enters) in refs {
            let before = counted.get(&id).map_or(&[][..], Vec::as_slice);
            if let Some((points, signal, path)) =
                file_signal(&file, &message.paths, message.changed, before)
            {
                counted.entry(id).or_default().push(path);
                found.push((id, points, signal, path));
                if enters {
                    citing.entry(path).or_default().insert(id);
                }
            }
        }
        for (id, points, signal, path) in found {
            let citing = citing.get(path).map_or(0, HashSet::len);
            scores.add_path(id, points, signal, citing);
        }
        for (id, points) in text_items(self.connection(), message.text, None)? {
            scores.add(id, points, Signal::Text);
        }

        // Closed work, discarded and archived only when cited (a path also
        // finds them).
        let mut items = HashMap::new();
        for id in scores.ids() {
            match self.get_item(id) {
                Ok(item) => {
                    if message.cited.contains(&id) || enters_uncited(&item) {
                        items.insert(id, item);
                    }
                }
                // A `#N` in the message that is no item of this project.
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        scores.retain(|id| items.contains_key(&id));
        Ok((items, scores))
    }

    /// Asks the relevance judge about the entries only weak signals brought,
    /// that would go in and the conversation was not given yet, and takes out
    /// of `brought` those it does not keep.
    fn judge_weak(
        &self,
        judge: &dyn RelevanceJudge,
        message: &Message<'_>,
        b: &Builder<'_>,
        brought: &mut Brought,
    ) -> Result<(JudgeAnswer, Dropped)> {
        // Strongest first: the judge reads the first JUDGE_MAX of each kind.
        let mut items: Vec<&Item> = Vec::new();
        // Those the conversation has: not judged, since they are not given
        // again.
        let mut given = Vec::new();
        for (i, score) in brought.ranked_items() {
            if !score.weak() {
                continue;
            }
            if b.already(Target::Item(i.id), &i.updated_at)? {
                given.push(i.id);
            } else {
                items.push(i);
            }
        }
        let mut rules: Vec<&Rule> = Vec::new();
        for (r, score) in brought.ranked_rules() {
            if score.weak() && !b.already(Target::Rule(r.id), &r.updated_at)? {
                rules.push(r);
            }
        }

        let candidates = items
            .iter()
            .take(JUDGE_MAX)
            .map(|i| Candidate::item(i))
            .chain(rules.iter().take(JUDGE_MAX).map(|r| Candidate::rule(r)))
            .collect();
        let items: Vec<i64> = items.iter().map(|i| i.id).collect();
        let rules: Vec<i64> = rules.iter().map(|r| r.id).collect();
        let answer = self
            .judge_ask(message.text.to_owned(), candidates)?
            .judge(Some(judge));
        let dropped = Dropped {
            items: answer.apply(&mut brought.item_scores, &items, item_key),
            rules: answer.apply(&mut brought.rule_scores, &rules, rule_key),
        };
        // A weak entry the conversation has brings no blocker or parent
        // either: they come only for what the judge kept, and it was not
        // asked, nor called when there was nothing else to ask (#312). If it
        // failed or declined, the mechanical selection stands, and so does
        // this one, as without a judge (#700).
        if !answer.missed() {
            for id in given {
                brought.item_scores.remove(id);
            }
        }
        Ok((answer, dropped))
    }

    /// Adds what blocks each item that goes in, and its parent: one level
    /// only.
    fn add_graph(&self, brought: &mut Brought) -> Result<()> {
        let relevant: Vec<(i64, Option<i64>)> = brought
            .ranked_items()
            .into_iter()
            .map(|(i, _)| (i.id, i.parent_id))
            .collect();
        let mut stmt = self.connection().prepare(
            "SELECT l.src_id FROM links l JOIN items s ON s.id = l.src_id
              WHERE l.kind = 'blocks' AND l.dst_id = ?1
                AND s.status NOT IN ('done','discarded')",
        )?;
        for (id, parent) in relevant {
            let blockers = stmt
                .query_map([id], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (other, points, signal) in blockers
                .into_iter()
                .map(|b| (b, BLOCKER, Signal::Blocker))
                .chain(parent.map(|p| (p, PARENT, Signal::Parent)))
            {
                if let Entry::Vacant(slot) = brought.items.entry(other) {
                    let item = self.get_item(other)?;
                    if item.archived || item.status.is_closed() {
                        continue;
                    }
                    slot.insert(item);
                }
                brought.item_scores.add(other, points, signal);
            }
        }
        Ok(())
    }

    /// Gives item `i`, unless the conversation has it: whole, or what changed
    /// since it was given in this epoch. In the index when it does not fit.
    fn give_item(&self, b: &mut Builder<'_>, i: &Item, score: &Score) -> Result<()> {
        let t = Target::Item(i.id);
        if b.already(t, &i.updated_at)? {
            return Ok(());
        }
        // Given whole in this epoch and changed since by someone else: the
        // conversation still has it, so only the changes (#128).
        let fits = if let Some((since, seen)) = self.item_given_at(i.id)? {
            let events = self.item_events_since(i.id, &since, seen)?;
            // The new body whole, as the first one came (#174).
            let Some(changes) = render::changes(i, &since, &events) else {
                return Ok(());
            };
            b.push(&changes, t, score)
        } else {
            match item_block(i) {
                Ok(block) => b.push(&block, t, score),
                // Too long to come whole: the title line, recorded as not
                // given, so `show` brings all of it.
                Err(title) => b.push_title(&title, t),
            }
        };
        if !fits {
            b.index(render::item_line(i), t);
        }
        Ok(())
    }
}

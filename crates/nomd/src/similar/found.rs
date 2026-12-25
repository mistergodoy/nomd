//! What the check found, and how the answer says it: the refusal, the items it
//! may bear on, what it diverges from or contradicts.

use nomd_core::render::{is_line_break, one_line};
use nomd_core::{AskOwner, Item, NewItem, Rule, Store};

use super::Subject;
use super::candidates::{BODY_CHARS, CANDIDATES};
use super::objective::{Asker, OBJECTIVE_MIN, ask_owner};
use super::via::Via;

/// Probability from which the new item is read as the same as one already
/// recorded, and refused. Measured on 11/12/2026 with this project's 233
/// items:
/// - 60 new items written by Haiku from 30 live items, half saying the same
///   thing again in other words, half adding something new about it (as
///   later sessions would): from 0.8, the source was named for 58, and no
///   other item for any; with the title and only the first sentence, the
///   same. Every source was among the candidates.
/// - The 233 real items, each against the others: from 0.8, 16 (7%) named
///   one, about two in three of them rightly (#9 superseded by #65, #216
///   and #227 on count_tokens, the test items of #109 and #110 against the
///   reports #151 and #152, #136 and #134 on the conversion of .md); the
///   rest neighbours on a subject (#52 backup and #50 consistency, #13 one
///   write path and #50). From 0.9, 9 items, two of them wrong.
///
/// A refusal costs a look and `not_same_as`; a second item on a subject
/// splits what is known about it.
pub const SAME_MIN: f64 = 0.8;

/// Probability from which an item is suggested as bearing on the new one: a
/// suggestion the agent checks and decides on, never a link made (owner's
/// decision, #238: the judge suggests, the agent decides). Measured
/// on 11/12/2026 with this project's 214 live items, each against the six
/// closest in words: of the 57 pairs among them already linked, 50 come
/// from 0.9 (46 from 0.95). Of the 1023 not linked, 110 come from 0.9, all
/// read by hand (title and start of the body):
///
/// | band       | pairs | right | arguable | wrong | one cites the other |
/// |------------|-------|-------|----------|-------|---------------------|
/// | 0.95-1     | 56    | 52    | 4        | 0     | 49                  |
/// | 0.9-0.95   | 54    | 43    | 9        | 2     | 28                  |
///
/// Right: one bears on the other (a fix and its bug, a decision and the
/// work it came from, two cases of one mechanism); arguable: same area,
/// weak tie (#12 and #17, #59 and #110); wrong: #42 and #147, #20 and #61.
/// From 0.9, 103 items (48%) get a note, 75 of them for one item, 28 for
/// two to four. 0.9 and not 0.95: the same bug recorded again after #222
/// was fixed came at 0.90 to 0.92, and a wrong suggestion costs a look, a
/// missing link a lost connection.
pub const RELATED_MIN: f64 = 0.9;

/// Probability from which a decision, note or rule is pointed out as
/// diverging from or contradicting a new decision (#494): a reading the
/// agent checks and decides on, never a change made. Measured on
/// 13/12/2026 with this project's items and rules, two runs each (Jev's
/// own noise between them: 0.008 on average):
/// - 15 decisions written to contradict one recorded (a storage engine,
///   the backup, the read-only web page, the licence, a threshold of #238,
///   the refusal of #237, the note #105, the rules R2 and R6...): the one
///   contradicted came from 0.81 (R6, 0.81 and 0.84; the note, 0.89; the
///   rest from 0.91). Other items read from 0.7 there: right, the note
///   #164 (a load test that found no lock trouble) against "the SQLite
///   lock held sessions", #11 against moving the search off FTS5, #50 (it
///   lists the backup by `VACUUM INTO`), the note #504 against glibc
///   builds; arguable, #64 against editing in `nomd web` and the note #432
///   (the judges' notes on 188 creations) against dropping the refusal of
///   #237.
/// - 15 written to agree with one, or add detail to it: at most 0.61 (a
///   TODO tab that lists what `nomd todo` does, against #90), then 0.52.
/// - The 82 live decisions, each against its candidates (735 pairs): from
///   0.7, #96 against #124 (0.70 and 0.72: #124's table of summaries
///   written by hand goes against #96's "nothing is written by hand", a
///   real divergence) and, in one run, #134 against #136 (0.70, arguable).
///   Nothing from 0.75.
///
/// 0.7 and not 0.8: R6 came at 0.81, too close, and a missed contradiction
/// leaves two records that disagree, where a wrong note costs a look.
///
/// The same bar for a new note, a new rule and an edited decision (#515),
/// measured on 24/12/2026 with this project's items and rules, two runs
/// each:
/// - A note: of 12 written to contradict a decision or a rule, 11 named it,
///   from 0.76; the other (the git output read without `-z`) came at 0.56
///   and 0.57. 12 written to agree with one or measure it: at most 0.24. Of
///   the 206 live notes, each against its candidates, 3 got one from 0.7 in
///   the first run and 4 in the second.
/// - A rule: of 12 written to contradict a decision or a rule, 11 named it,
///   from 0.89; the other's decision was not close to it in words. (With 3
///   rules asked about, one more was missed: [`RULE_CANDIDATES_OF_RULE`](super::candidates::RULE_CANDIDATES_OF_RULE).)
///   12 written to agree: at most 0.27. The 8 active rules: one, #591 for
///   R13, at 0.72 and 0.67.
/// - A decision edited, 10 to contradict another item and 10 to agree with
///   one. With the change put before the old body, which still says the
///   opposite, 6 were named from 0.90, one at 0.69 and 0.70, one at 0.56
///   and 0.68, one at most 0.23, and one's was not close in words; the
///   agreeing ones, at most 0.51. With the change as the whole body (one
///   run), 9 of 10 from 0.86, and one of the agreeing ones wrongly, at 0.90
///   (#124, for #96). The 109 live decisions: 4 notes in the first run, 2 in
///   the second, #592 against #63 (an exception it states) the highest.
pub const CONFLICT_MIN: f64 = 0.7;

/// What the check found: the candidates, each with the judge's
/// probability, most likely first.
#[derive(Default)]
pub struct Found {
    /// Items of the new one's kind, with how sure the judge is that the new
    /// one is the same thing.
    pub judged: Vec<(Item, f64)>,
    /// Items of any kind, with how sure it is that they bear on it.
    pub related: Vec<(Item, f64)>,
    /// What was asked what it contradicts.
    pub subject: Subject,
    /// Decisions and notes ([`Subject::against`]), with how sure it is that
    /// the new one diverges from or contradicts them.
    pub conflict: Vec<(Item, f64)>,
    /// The same for rules.
    pub rule_conflict: Vec<(Rule, f64)>,
    /// The project's objective (a new decision only, when there is one),
    /// with how sure it is that the decision diverges from it (#668).
    pub objective: Option<(String, f64)>,
    /// What the judge was asked about as contradicted and did not answer
    /// ([`Reading::unanswered`](super::Reading::unanswered)).
    pub unanswered: Vec<String>,
    /// The same for what it was asked about as related
    /// ([`Reading::related_unanswered`](super::Reading::related_unanswered)).
    pub related_unanswered: Vec<String>,
    /// The newest item when the candidates were read
    /// ([`Candidates::last`](super::candidates::Candidates::last)); `None` when nothing was checked.
    pub last: Option<i64>,
}

impl Found {
    /// The items `new` was not checked against (#617): those the check
    /// would ask about as the same thing, created since it read its
    /// candidates. Empty when nothing was checked. Read in the transaction
    /// that writes `new`, none can come after.
    pub(super) fn missed(&self, store: &Store, new: &NewItem) -> nomd_core::Result<Vec<Item>> {
        let Some(last) = self.last else {
            return Ok(Vec::new());
        };
        if store.last_item()? <= last {
            return Ok(Vec::new());
        }
        let (title, body) = (&new.title, new.body.as_deref());
        Ok(store
            .similar_items(new.kind, title, body, None, CANDIDATES)?
            .into_iter()
            .map(|h| h.item)
            .filter(|i| i.id > last)
            .collect())
    }

    /// How sure the judge is that the new decision diverges from the
    /// project's objective, when it is from [`OBJECTIVE_MIN`] (#668).
    pub fn diverges(&self) -> Option<f64> {
        self.objective
            .as_ref()
            .map(|(_, p)| *p)
            .filter(|p| *p >= OBJECTIVE_MIN)
    }

    /// The question the decision titled `title` puts to the owner when it
    /// diverges from the objective (#668, [`Found::diverges`]), given its
    /// id once created (`Store::create_checked_decision`): a task waiting
    /// on them, with what to do after each answer. `None` when it does not
    /// diverge.
    pub fn objective_question(&self, title: &str) -> Option<AskOwner<'static>> {
        let p = self.diverges()?;
        let (objective, _) = self.objective.clone()?;
        Some(ask_owner(title, &objective, Asker::Jev(p)))
    }

    /// The ones read as the same thing, from [`SAME_MIN`], those the agent
    /// already said are not left out.
    pub fn same<'a>(&'a self, not_same_as: &'a [i64]) -> impl Iterator<Item = &'a (Item, f64)> {
        self.judged
            .iter()
            .filter(move |(i, p)| *p >= SAME_MIN && !not_same_as.contains(&i.id))
    }

    /// Why the item is not created, when one already recorded is the
    /// same thing, with how to complement that one and how to create it
    /// anyway, as `via` makes the calls.
    pub fn refusal(&self, not_same_as: &[i64], via: Via) -> Option<String> {
        let same: Vec<&(Item, f64)> = self.same(not_same_as).collect();
        let (first, _) = same.first()?;
        let lines: String = same.iter().map(|(i, p)| recorded(i, *p, via)).collect();
        let ids: Vec<String> = same.iter().map(|(i, _)| i.id.to_string()).collect();
        let (complement, notes, again) = match via {
            Via::Mcp => (
                "complement it (update_item with what is new in its body, which replaces the \
                 whole one: show it first)"
                    .to_owned(),
                "notes",
                format!("not_same_as: [{}]", ids.join(", ")),
            ),
            // The CLI has no update_item: `nomd update` (#378).
            Via::Cli => (
                format!(
                    "complement it with what is new (nomd update {id} --append --body \"...\", or \
                     --body-file with the text in a file)",
                    id = first.id
                ),
                "--note",
                ids.iter()
                    .map(|i| format!("--not-same-as {i}"))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
        };
        Some(format!(
            "not created: Jev reads it as the same thing as what is already recorded in\n{lines}\
             Compare the two. If they are the same, what is new belongs there: \
             {complement}, so the subject stays in one item; a note taken from work that closes \
             then goes in {notes} by that id. If it is something else, create it again with \
             {again}."
        ))
    }

    /// The ids [`Found::links`] and [`Found::conflicts`] name.
    pub fn suggested(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .related
            .iter()
            .filter(|(_, p)| *p >= RELATED_MIN)
            .map(|(i, _)| i.id)
            .chain(self.conflicting())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// The decisions and notes [`Found::conflicts`] names.
    fn conflicting(&self) -> impl Iterator<Item = i64> + '_ {
        self.conflict
            .iter()
            .filter(|(_, p)| *p >= CONFLICT_MIN)
            .map(|(i, _)| i.id)
    }

    /// The suggestions of items `id`, just created, may bear on, from
    /// [`RELATED_MIN`], for the agent to check. One [`Found::conflicts`]
    /// names is left out: its note says what to link.
    pub fn links(&self, id: i64, via: Via) -> String {
        let conflicting: Vec<i64> = self.conflicting().collect();
        let mut out: String = self
            .related
            .iter()
            .filter(|(i, p)| *p >= RELATED_MIN && i.id != id && !conflicting.contains(&i.id))
            .map(|(i, p)| {
                format!(
                    "note: Jev suggests #{id} may bear on #{} ({p:.2}) {}: {}. A suggestion: \
                     you decide. Link them only if work on one needs the other: {} (blocks, \
                     if one waits on the other).\n",
                    i.id,
                    i.kind,
                    one_line(&i.title),
                    via.link(id, "related", i.id)
                )
            })
            .collect();
        if !self.related_unanswered.is_empty() {
            out.push_str(&format!(
                "note: Jev did not say whether #{id} bears on {}: look at them yourself. Link \
                 one only if work on one needs the other: {}.\n",
                self.related_unanswered.join(", "),
                via.link(id, "related", "<it>")
            ));
        }
        out
    }

    /// What `id` (a decision just created or edited, a new note, a new
    /// rule: [`Found::subject`]) diverges from or contradicts, from
    /// [`CONFLICT_MIN`], most likely first, for the agent to check (#494,
    /// #515): one note per decision, note or rule. Empty when there is none.
    pub fn conflicts(&self, id: i64, via: Via) -> String {
        let subject = self.subject;
        let me = subject.named(id);
        // What to do when the new one is the wrong one.
        let correct = match subject {
            Subject::Rule => via.edit_rule(id),
            _ => via.update().to_owned(),
        };
        let item = |i: &Item| {
            let n = i.id;
            let (discard, update) = (via.discard(n), via.update());
            match subject {
                Subject::Decision => format!(
                    "if #{id} replaces it, discard #{n} ({discard}) and then {}; if one of them \
                     is wrong, correct it ({update}); if both hold, leave them",
                    via.link(id, "supersedes", n)
                ),
                Subject::Note => format!(
                    "if #{n} no longer holds, correct it ({update}) or discard it ({discard}); \
                     if the note is wrong, correct it ({update}); if both hold, leave them, \
                     linked if work on one needs the other ({})",
                    via.link(id, "related", n)
                ),
                Subject::Rule => format!(
                    "if the rule replaces it, correct #{n} ({update}) or discard it ({discard}); \
                     if the rule is wrong, change it ({correct}); if both hold, leave them"
                ),
            }
        };
        let rule = |r: &Rule| {
            let deactivate = via.deactivate(r.id);
            match subject {
                Subject::Decision => format!(
                    "if the decision replaces the rule, change it or deactivate it \
                     ({deactivate}); if the decision is wrong, correct it ({correct}); if both \
                     hold, leave them"
                ),
                Subject::Note => format!(
                    "if the rule no longer holds, change it or deactivate it ({deactivate}); if \
                     the note is wrong, correct it ({correct}); if both hold, leave them"
                ),
                Subject::Rule => format!(
                    "if R{id} replaces R{n}, deactivate R{n} ({deactivate}); if one of them is \
                     wrong, change it ({edit}); if both hold, leave them",
                    n = r.id,
                    edit = match via {
                        Via::Mcp => "update_rule",
                        Via::Cli => "nomd rule edit",
                    }
                ),
            }
        };
        let own = |i: &Item| subject != Subject::Rule && i.id == id;
        let mut lines: Vec<(f64, String)> = self
            .conflict
            .iter()
            .filter(|(i, p)| *p >= CONFLICT_MIN && !own(i))
            .map(|(i, p)| {
                let name = format!("#{} ({p:.2}) {}: {}", i.id, i.kind, one_line(&i.title));
                (*p, name, item(i))
            })
            .chain(
                self.rule_conflict
                    .iter()
                    .filter(|(_, p)| *p >= CONFLICT_MIN)
                    .map(|(r, p)| {
                        let name = format!("rule R{} ({p:.2}): {}", r.id, rule_start(&r.text));
                        (*p, name, rule(r))
                    }),
            )
            .map(|(p, name, what)| {
                (
                    p,
                    format!(
                        "note: Jev reads {me} as diverging from or contradicting {name}. Look at \
                         both and decide: {what}.\n"
                    ),
                )
            })
            .collect();
        lines.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: String = lines.into_iter().map(|(_, l)| l).collect();
        if !self.unanswered.is_empty() {
            let replaced = match subject {
                Subject::Decision => format!(
                    " One it replaces is discarded and linked ({});",
                    via.link(id, "supersedes", "<it>")
                ),
                Subject::Note | Subject::Rule => String::new(),
            };
            let wrong = if replaced.is_empty() { " If" } else { " if" };
            out.push_str(&format!(
                "note: Jev did not say whether {me} diverges from or contradicts {}: look at \
                 them yourself.{replaced}{wrong} one of them is wrong, correct it; if both hold, \
                 leave them.\n",
                self.unanswered.join(", ")
            ));
        }
        out
    }
}

/// The start of a rule's text on one line, for a note.
pub fn rule_start(text: &str) -> String {
    const MAX: usize = 120;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = line.chars().take(MAX).collect();
    if out.len() < line.len() {
        out.push('…');
    }
    out
}

/// The note on the items a text of `id` cites as `#N` with no link
/// ([`Store::unlinked_citations`], #239), those in `skip` (already
/// suggested) left out; empty when there is none. No judge: a citation
/// names what the text is about.
pub fn citation_note(id: i64, cited: &[Item], skip: &[i64], via: Via) -> String {
    let cited: Vec<&Item> = cited.iter().filter(|i| !skip.contains(&i.id)).collect();
    let Some(first) = cited.first() else {
        return String::new();
    };
    let names: Vec<String> = cited
        .iter()
        .map(|i| format!("#{} ({}: {})", i.id, i.kind, one_line(&i.title)))
        .collect();
    format!(
        "note: #{id} cites {} with no link between them. A suggestion: you decide. Link the \
         ones it bears on: {}.\n",
        names.join(", "),
        via.link(id, "related", first.id)
    )
}

/// Pairs each item with its probability in `ps` (0 when missing), most
/// likely first.
pub(super) fn ranked(items: Vec<Item>, ps: &[(i64, f64)]) -> Vec<(Item, f64)> {
    let mut out: Vec<(Item, f64)> = items
        .into_iter()
        .map(|i| {
            let p = ps
                .iter()
                .find(|(id, _)| *id == i.id)
                .map_or(0.0, |(_, p)| *p);
            (i, p)
        })
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
    out
}

/// An item a new one is read as the same thing as, with probability `p`,
/// as a refusal shows it (#778): its line, and under it the start of its
/// body, as much as the judge read ([`BODY_CHARS`]), for the agent to
/// compare the two without another call. Each line of the body is marked,
/// so that none reads as the refusal's own. Ends in a line break.
pub fn recorded(i: &Item, p: f64, via: Via) -> String {
    let mut out = format!("#{} ({p:.2}) {}: {}\n", i.id, i.kind, one_line(&i.title));
    let body = i.body.as_deref().unwrap_or("").trim();
    if body.is_empty() {
        out.push_str("  (no body)\n");
        return out;
    }
    let shown = start(body);
    for line in shown.split(is_line_break).filter(|l| !l.trim().is_empty()) {
        out.push_str(&format!("  | {}\n", line.trim_end()));
    }
    if shown != body {
        out.push_str(&format!(
            "  (the first {BODY_CHARS} of {} characters; the rest: {})\n",
            body.chars().count(),
            via.show_full(i.id)
        ));
    }
    out
}

pub(super) fn start(text: &str) -> String {
    let mut out: String = text.chars().take(BODY_CHARS).collect();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests;

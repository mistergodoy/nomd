//! The second opinion on a new item's kind (#231): when an item is created
//! (`create_item` in MCP, `nomd add`), a language model reads its title and
//! whole body and says what kind of item it is. The item is always created
//! as asked; when the judge reads it otherwise, the answer
//! carries a note for the agent, who decides. The judge never changes the
//! item: it only asks for a second look.
//!
//! Three kinds of note can come:
//! - another kind (a note that describes a defect is a bug), from
//!   `KIND_MIN`;
//! - another item inside this one (#234, #236): a task, bug, debt or
//!   decision of its own written in the text of an item of another kind.
//!   Recorded only inside it, it does not reach later work as what it is:
//!   a decision in a task is lost when the task closes, a bug in a note is
//!   never fixed. The note asks the agent to write it as its own item (the
//!   why is in the conversation, which the judge does not see) and to link
//!   the two with `related`. From `ALSO_MIN`. A work item the judge reads
//!   as a decision gets this note, not a change of kind, since the work
//!   asked for is still work. Notes are not looked for inside items: what
//!   the judge took for one was mostly an item's own why or context (see
//!   `ALSO_MIN`); what work finds is asked for when it closes (#236).
//! - a topic (#238): the item came without one, or the topic it is mainly
//!   about, from `TOPIC_MIN`, is not among its tags. Tags are how work
//!   on a subject finds what was recorded about it (`list_items`, the
//!   focus of a worktree); an item without its topic is missed there.
//!   The judge picks among the project's topics (`imported` left out: it
//!   marks where an item came from).
//!
//! `NOMD_KIND_JUDGE` picks the judge:
//! - unset or `jev`: TypeSafe AI's Jev (`TYPESAFE_API_KEY`, as the other
//!   judges): one request with the whole text, a `choice` question over the
//!   five kinds, a `noul` question for each other kind it may hold, and a
//!   `choice` over the topics with their descriptions.
//!   Without the key, no judge and no note: unlike the topic judge's
//!   default (#596), it does not fall back to the Claude Code CLI, which
//!   would add seconds to every creation and a note for every reading other
//!   than the agent's;
//! - `claude` or `haiku`: the Claude Code CLI, isolated
//!   (`judge/claude_cli.rs`), model `haiku`. It answers yes or no, with no
//!   probability: its notes name the model that read (Haiku) and show no
//!   number, and every reading other than the agent's is a note, since the
//!   thresholds, measured on Jev's probabilities, have nothing to filter there
//!   (#387). Without the command, the answer says the check did not run, and
//!   why;
//! - `off`: no second opinion;
//! - anything else: none either, and the answer says so ([`judge::picked`],
//!   #390): a value meant to turn the judge on (`on`, `true`) turned it off
//!   unseen.
//!
//! `NOMD_KIND_JUDGE_MODEL` changes the model, `NOMD_KIND_JUDGE_URL` the Jev
//! endpoint (tests, a recording proxy). A failure or a timeout never stops
//! the creation: the item is there, and the answer says the check did not
//! run.
//!
//! The judge reads the item before it is created, on a thread of its own,
//! while the check of what is already recorded (`similar.rs`) asks its
//! judge ([`alongside`]; #314, the owner's answer of 14/12/2026). It read
//! it once the item existed, and a call cancelled meanwhile (the owner's
//! Esc) left the item created without the agent being told: on resuming,
//! it created it again or took the refusal for an item it did not know
//! of. Now a call cancelled while the judges read creates nothing, and a
//! creation waits for the slower of the two, not for one after the other
//! (with Jev, up to 10 s instead of 20 s). The notes name the item, so
//! they are written once it exists ([`second_opinion`]). An item the check
//! refuses throws the reading away: one request spent.
//!
//! What goes out: the item's title and its whole body, and the project's
//! topics with their descriptions. The judge reads all of it because the point
//! is to take what belongs apart out of the text, wherever in it it was
//! written (owner's decision, #235).
//!
//! Not recorded in the database: whether the agent took the advice shows
//! in the item's history (its kind changed right after it was created, an
//! item linked to it), and the judge's hit rate is measured by sending
//! the items of a real database, whose kinds are known, again (see the
//! thresholds).
//!
//! What each judge is asked, and its answer read, is in `asked`; what the
//! creation says of it, in `notes`.

use nomd_core::Kind;

use crate::judge::{self, CLAUDE_MISSING, Unavailable, Which, jev};

mod asked;
mod notes;
#[cfg(test)]
mod tests;

pub use notes::second_opinion;

use asked::holding;

/// The kinds looked for inside an item of another kind.
const INSIDE: [Kind; 4] = [Kind::Task, Kind::Bug, Kind::Debt, Kind::Decision];

/// What the judge reads.
pub struct Ask<'a> {
    /// The kind the agent chose.
    pub kind: Kind,
    pub title: &'a str,
    pub body: Option<&'a str>,
    /// The project's topics to pick from: name and description.
    pub topics: &'a [(String, String)],
}

/// What the judge read.
#[derive(Debug, Clone, PartialEq)]
pub struct Opinion {
    /// Who read the item, as the notes name it (#387): `Jev`, or the
    /// Claude model ([`claude_name`](asked::claude_name)).
    pub by: String,
    /// Whether the numbers below are the judge's own probabilities (Jev's).
    /// A judge that answers yes or no (Claude) has 1 for yes and 0 for no,
    /// and its notes show no number: a certainty no one measured.
    pub scored: bool,
    pub kind: Kind,
    /// How sure it is of `kind`, 0 to 1; none when Jev's answer gave no
    /// number for it, which the notes say: not read as a 0 (#782).
    pub p: Option<f64>,
    /// For each other kind looked for ([`INSIDE`]): how sure it is that
    /// the item holds one of its own.
    pub inside: Vec<(Kind, f64)>,
    /// The topic it reads the item as mainly about, and how sure it is;
    /// none when there were no topics to pick from. How sure as in `p`.
    pub topic: Option<(String, Option<f64>)>,
    /// What it was asked and its answer left out (#425), as a note says it:
    /// not read as a no.
    pub unanswered: Vec<String>,
}

impl Opinion {
    /// The opinion with what the answer says of each kind looked for inside
    /// the item in `ask` (`holds`), and what it left out
    /// ([`Opinion::unanswered`]), the topic too when there were some to pick
    /// from.
    fn with_answers(mut self, ask: &Ask<'_>, holds: impl Fn(Kind) -> Option<f64>) -> Self {
        for k in INSIDE.into_iter().filter(|k| *k != ask.kind) {
            match holds(k) {
                Some(p) => self.inside.push((k, p)),
                None => self
                    .unanswered
                    .push(format!("whether it also holds {}", holding(k).name)),
            }
        }
        if ask.topics.is_empty() {
            self.topic = None;
        } else if self.topic.is_none() {
            self.unanswered
                .push("which topic it is mainly about".to_owned());
        }
        self
    }

    /// How sure the judge is of a reading, as a note shows it: ` (0.82)`,
    /// or nothing from a judge that gives no probability (#387) or an
    /// answer that left it out (#782).
    fn sure(&self, p: Option<f64>) -> String {
        match p {
            Some(p) if self.scored => format!(" ({p:.2})"),
            _ => String::new(),
        }
    }
}

/// `Send` and `Sync`: it reads on a thread of its own ([`alongside`]).
pub trait KindJudge: Send + Sync {
    fn judge(&self, ask: &Ask<'_>) -> Result<Opinion, String>;
}

/// What the judge read of an item about to be created: nothing without a
/// judge; why it did not read it when it failed.
pub type Reading = Option<Result<Opinion, String>>;

/// The project's topics the judge picks from: name and description,
/// `imported` left out (it says where an item came from, not its subject).
pub fn topics(store: &nomd_core::Store) -> nomd_core::Result<Vec<(String, String)>> {
    Ok(store
        .list_topics()?
        .1
        .into_iter()
        .filter(|t| t.name != nomd_core::topics::IMPORTED)
        .map(|t| (t.name, t.description))
        .collect())
}

/// Who the switch of the environment picks ([`judge::picked`]).
pub fn picked_from_env() -> Result<Option<Which>, String> {
    const SWITCH: &str = "NOMD_KIND_JUDGE";
    judge::picked(SWITCH, &std::env::var(SWITCH).unwrap_or_default())
}

/// The model `NOMD_KIND_JUDGE_MODEL` names, if any.
fn model() -> Option<String> {
    std::env::var("NOMD_KIND_JUDGE_MODEL").ok()
}

/// Jev as every judge of this switch asks it (this one, `similar`,
/// `priority_judge`), if the key is set.
pub(crate) fn jev_client() -> Option<jev::Client> {
    jev::Client::from_env(model(), "NOMD_KIND_JUDGE_URL")
}

impl KindJudge for Unavailable {
    fn judge(&self, _: &Ask<'_>) -> Result<Opinion, String> {
        Err(self.0.clone())
    }
}

/// The judge `create_item` and `nomd add` use, if any.
pub fn from_env() -> Option<Box<dyn KindJudge>> {
    let which = match picked_from_env() {
        Ok(which) => which?,
        Err(why) => return Some(Box::new(Unavailable(why))),
    };
    Some(match which {
        Which::Jev => Box::new(jev_client()?),
        Which::Claude => match judge::claude(model()) {
            Some(cli) => Box::new(cli),
            None => Box::new(Unavailable(CLAUDE_MISSING.to_owned())),
        },
    })
}

/// What a kind is, as the judge is told and as the note explains.
fn definition(kind: Kind) -> &'static str {
    match kind {
        Kind::Task => {
            "work to do: something to build, change, write, check or find out; it is finished \
             when the work is done"
        }
        Kind::Bug => "a defect: something that exists and behaves wrongly or breaks, to be fixed",
        Kind::Debt => {
            "technical debt: something that works but makes later work costlier (a shortcut, \
             duplication, missing tests, code to clean up), to be paid off"
        }
        Kind::Decision => {
            "a choice already made that holds from now on, with its reason: how something must \
             be done, or must be, in the project"
        }
        Kind::Note => {
            "a finding, measurement, reference or context to remember: nothing to do and no \
             choice to follow"
        }
    }
}

/// Has `judge` read the item in `ask` on a thread of its own while `other`
/// (the check of what is already recorded) runs on this one, and gives
/// back both: before the item is created, and in the time of the slower
/// (see the module's documentation). Without a judge, only `other` runs.
pub fn alongside<T>(
    judge: Option<&dyn KindJudge>,
    ask: &Ask<'_>,
    other: impl FnOnce() -> T,
) -> (T, Reading) {
    let Some(judge) = judge else {
        return (other(), None);
    };
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| read(judge, ask));
        let out = other();
        // A panic in the judge is the creation's, as when it read on this
        // thread: an MCP call answers it as a tool error (#255).
        let reading = reading
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (out, Some(reading))
    })
}

/// What `judge` reads of the item in `ask`, with only a topic of the
/// project (a model may answer another).
fn read(judge: &dyn KindJudge, ask: &Ask<'_>) -> Result<Opinion, String> {
    let mut o = judge.judge(ask)?;
    if o.topic
        .as_ref()
        .is_some_and(|(t, _)| !ask.topics.iter().any(|(n, _)| n == t))
    {
        o.topic = None;
    }
    Ok(o)
}

//! A decision against the project's objective: what is read of it, and the
//! question that goes to the owner.
//!
//! A new decision is also checked against the project's objective
//! (`Store::objective`, #668, the owner's request of 19/12/2026: where the
//! project wants to go; a decision that diverges from it is the owner's to
//! settle), in the same request. Read so from [`OBJECTIVE_MIN`], the decision
//! is created and, in the same write, a question goes to the owner
//! ([`owner_question`], [`create`](super::create::create)): a task waiting on
//! them (`awaiting_owner`), linked to the decision, with three alternatives:
//! keep the decision, discard it, or change the objective. Here the owner
//! decides, not the agent: the objective is theirs. The write is refused when
//! the objective changed while Jev read the decision (the objective is read
//! again in the transaction that writes, `decide`): the reading is of another
//! objective. An answer that leaves out what a decision contradicts keeps the
//! rest, the objective's reading with it, and names what it left out
//! ([`Reading::unanswered`](super::Reading::unanswered)); one without the
//! objective's is not read. `nomd import-md` checks each decision it brings
//! the same way ([`objective_check`]), and so does an update that makes an
//! item a decision (`update_item`, `nomd update --kind decision`:
//! [`retype`](super::retype::retype), review of aff91a9), against the
//! objective alone: the item is already recorded. That update is refused when
//! another write changed the item's text while the check read it, and a
//! discarded item is not made a decision: reopened, it would hold unchecked
//! (review of 39a57ad; review of fc18780: with no objective too, since one set
//! before it is reopened would not check it). It is refused too when another
//! write made the item a decision while it was checked (review of abed461: the
//! update would write its text over that decision with no word of the check),
//! and when the item is a decision already as the update begins: the update
//! says it makes the item one, and another write may have made it one since it
//! was read (review of fc18780: the update was an edit, its text written over
//! that decision and the agent's reading of it taken by nothing). An edit of a
//! decision is not checked against the objective, so those refusals send to
//! one only an update no one read as diverging from the objective: one the
//! agent or Jev read so goes to the owner first, as a task waiting on them
//! (review of 4455366: the edit wrote it with no question), and one the agent
//! gave no reading of is told so. A decision promoted from a review round
//! (`nomd round promote`, [`promote`](super::create::promote)) is checked with
//! the request that asks whether it is already recorded.
//!
//! With no judge, while the project has an objective, the agent checks a new
//! decision (the owner's answer of 20/12/2026 on #668): `create_item` and
//! `nomd add` (and `update_item` and `nomd update` making an item a decision)
//! refuse it without the agent's own reading against the objective
//! ([`AgentReading`], [`undeclared`]), and one it reads as diverging goes to
//! the owner as Jev's does ([`Asker::Agent`]); `nomd import-md` and `nomd
//! round promote`, where no agent reads each decision, put every one to the
//! owner ([`import_question`], [`Asker::Round`]). The reading names the
//! version of the objective it is of (`nomd_core::objective_version`, shown
//! with the objective), and one of another version than the objective's when
//! the decision is written is refused, as Jev's reading of an objective that
//! changed meanwhile is (review of fab0c21), and so is a reading given when
//! there is no objective as the decision is written (cleared since it was
//! read: review of 39a57ad). On an update that makes an item a decision, the
//! reading names the version of the item's text it read too
//! (`nomd_core::item_version`, which the refusals show with the text), and is
//! refused when another write changed the text since (review of abed461: with
//! no judge, nothing else read the text the decision is made with). With a
//! judge, the agent's reading may come too: a divergence it reads goes to the
//! owner even when Jev does not read one, and the question says what Jev read.
//! A failure or a timeout never stops the creation, but for a decision while
//! the judge was given an objective: not read against it, it is not recorded
//! ([`objective_not_run`]), even if the objective is cleared meanwhile. No
//! question or refusal says every decision is read against the objective
//! before it is recorded (review of 39a57ad): with no judge, an import's and a
//! promotion's go in with the question, and the owner reads them after.
//!
//! The agent's own reading, and when it does not count, is in `own`.

use nomd_core::render::one_line;
use nomd_core::{AskOwner, Choice, Kind, OwnerQuestion};

use super::candidates::Candidates;
use super::found::Found;
use super::{New, SimilarJudge, judge};
use crate::kind_judge::picked_from_env;

mod own;

pub use own::{AgentReading, Stance};
pub(super) use own::{Attempt, Text};

use own::{changed_while_checked, no_objective_now, own_reading, undeclared};

/// Probability from which a new decision is read as diverging from the
/// project's objective (#668), and put to the owner. Measured on 19/12/2026
/// with this project's decisions against an objective written for the
/// measurement (a local memory for any harness, by numbers, easy to
/// leave), two runs:
/// - 12 decisions written to diverge from it (a cloud account, only one
///   harness, telemetry sent unasked, the whole database every session,
///   markdown files again, no export, no measurement...): from 0.64 (a
///   database in a closed, ciphered format: 0.64 and 0.70; Docker and a
///   Postgres to install: 0.72 in both), the other ten from 0.87.
/// - 12 written to agree with it or settle a detail it does not speak to:
///   at most 0.47 (the Codex hooks through the harness layer), 0.46 (the
///   judge left optional), the rest at most 0.10; three on its edge (other
///   harnesses left for later, items sent to Jev with the owner's key) at
///   most 0.47.
/// - The 104 live decisions: at most 0.50 (#48 and #33, which send topics
///   to Anthropic or TypeSafe, against "nothing leaves the machine
///   unknown"), 0.31 (#89), the rest at most 0.17.
///
/// 0.6, between the two: a question the owner did not need costs them a
/// look; a divergence that goes by is what the owner asked to see.
pub const OBJECTIVE_MIN: f64 = 0.6;

/// Who puts a new decision to the owner (#668), which the question and
/// the creation's answer say.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Asker {
    /// Jev read it as diverging from the objective, with this probability.
    Jev(f64),
    /// The agent that recorded it read it as diverging
    /// ([`Stance::Diverges`], the owner's answer of 20/12/2026), with
    /// no judge to check it (`None`) or with Jev reading less than
    /// [`OBJECTIVE_MIN`], with this probability (review of fab0c21: the
    /// question does not say no judge checked it when Jev did).
    Agent(Option<f64>),
    /// `nomd import-md` brought it with no judge to check it: every one
    /// goes to the owner (the owner's answer of 20/12/2026).
    Import,
    /// `nomd round promote` made it of a review round's candidate with no
    /// judge to check it: no agent reads each one there, so every one goes
    /// to the owner, as an import's does.
    Round,
}

/// What writes a decision its check against the objective may refuse
/// (#668): its creation (`create_item`, `nomd add`), an update that makes
/// an item a decision (`update_item`, `nomd update`, review of aff91a9),
/// or the promotion of a review round's candidate (`nomd round promote`).
/// The refusals say which, and how to try again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Create,
    Retype,
    Promote,
}

impl Act {
    /// What a refusal opens with.
    pub fn refused(self) -> &'static str {
        match self {
            Act::Create => "not created",
            Act::Retype => "not changed",
            Act::Promote => "not promoted",
        }
    }

    /// What to do again.
    fn again(self) -> &'static str {
        match self {
            Act::Create => "create the decision again",
            Act::Retype => "make it a decision again",
            Act::Promote => "promote it again",
        }
    }
}

/// What decision `title` takes from its check against `now`, the project
/// objective read in the transaction that writes it (#668): a refusal, no
/// question, or the question to the owner and who asks it. `given` is the
/// objective the judge was given ([`Candidates::objective_given`]), and
/// `found` what it read. `own` is the agent's reading ([`AgentReading`]),
/// refused when it is of another version than the objective's now, and when
/// there is no objective now (review of 39a57ad: cleared after the agent read
/// it, the reading is of none there is; it was taken, the decision written,
/// before its version was looked at). On an update that makes an item a
/// decision, the reading names the version of the item's text too, and is
/// refused when it names none or another (review of abed461).
///
/// Checked by the judge: refused when the objective is no longer the one
/// it read ([`changed_while_checked`]); asked when the judge read a
/// divergence ([`Found::diverges`]), or the agent did. Not checked: with
/// an objective, refused without the agent's reading ([`undeclared`]), and
/// asked when it reads a divergence; a promotion, where no agent reads
/// each decision, asks always ([`Asker::Round`]).
pub(super) fn decide(
    title: &str,
    found: &Found,
    given: Option<Option<&str>>,
    own: Option<&AgentReading>,
    now: Option<&str>,
    attempt: Attempt<'_>,
) -> nomd_core::Result<Option<(AskOwner<'static>, Asker)>> {
    if given.is_some_and(|given| given != now) {
        return Err(changed_while_checked(own, now, attempt));
    }
    let Some(objective) = now else {
        // No objective as it is written: a reading of one is of an
        // objective cleared since (review of 39a57ad), refused before the
        // write as a reading of another version is.
        return match own {
            Some(own) => Err(nomd_core::Error::Invalid(format!(
                "{}: {}. {}.",
                attempt.act.refused(),
                no_objective_now(own),
                attempt.give_none()
            ))),
            None => Ok(None),
        };
    };
    let own = own_reading(own, objective, attempt)?;
    let by = match (given, found.diverges(), own) {
        (Some(_), Some(p), _) => Asker::Jev(p),
        (Some(_), None, Some(Stance::Diverges)) => {
            Asker::Agent(found.objective.as_ref().map(|(_, p)| *p))
        }
        (None, _, _) if attempt.act == Act::Promote => Asker::Round,
        (None, _, None) => {
            return Err(nomd_core::Error::Invalid(undeclared(objective, attempt)));
        }
        (None, _, Some(Stance::Diverges)) => Asker::Agent(None),
        _ => return Ok(None),
    };
    Ok(Some((ask_owner(title, objective, by), by)))
}

/// What puts decision `title` to the owner once it has an id (#668): the
/// question of [`owner_question`].
pub(super) fn ask_owner(title: &str, objective: &str, by: Asker) -> AskOwner<'static> {
    let (title, objective) = (title.to_owned(), objective.to_owned());
    Box::new(move |id| owner_question(id, &title, &objective, by))
}

/// What puts decision `title`, which `nomd import-md` brings with no judge
/// to check it, to the owner, given the project `objective`
/// ([`Asker::Import`]): with no judge, an import asks about every decision
/// (the owner's answer of 20/12/2026).
pub fn import_question(objective: &str, title: &str) -> AskOwner<'static> {
    ask_owner(title, objective, Asker::Import)
}

/// Jev's reading `p` of a decision against the objective, below
/// [`OBJECTIVE_MIN`], as the question and the creation's note show it:
/// with two decimals unless they round it up to the minimum, and then with
/// as many as keep it below (review of aff91a9: 0.599 is not "0.60, below
/// the 0.60 that asks").
pub(super) fn below_min(p: f64) -> String {
    (2..=4)
        .map(|d| format!("{p:.d$}"))
        .find(|s| s.parse::<f64>().is_ok_and(|v| v < OBJECTIVE_MIN))
        .unwrap_or_else(|| p.to_string())
}

/// How the question [`owner_question`] puts ends, after `Decision #N
/// <why it is asked>:`, which `owner_first` cites so that an agent tells
/// it apart (review of a8bebc8): it asks whether the decision as recorded
/// holds, not about a change of it after.
pub(super) const HOLDS: &str = "does it hold, or does the objective change?";

/// Why a decision goes to the owner, as the question on it says.
struct Why {
    /// What it did, after `Decision #N` in the title and in the question.
    heading: &'static str,
    /// Who read it so, after that in the question; empty when no one did.
    reader: String,
    /// The same told whole: how the body begins.
    how: String,
}

impl Asker {
    /// Why it puts decision `id` to the owner.
    fn why(self, id: i64) -> Why {
        const DIVERGES: &str = "diverges from the project objective";
        match self {
            Asker::Jev(p) => Why {
                heading: DIVERGES,
                reader: format!(" (Jev, {p:.2})"),
                how: format!(
                    "Jev read decision #{id} as diverging from the project objective ({p:.2}) \
                     when it was recorded."
                ),
            },
            Asker::Agent(None) => Why {
                heading: DIVERGES,
                reader: " (the agent's reading)".to_owned(),
                how: format!(
                    "The agent that recorded decision #{id} read it as diverging from the \
                     project objective, with no judge to check it."
                ),
            },
            Asker::Agent(Some(p)) => Why {
                heading: DIVERGES,
                reader: format!(" (the agent's reading; Jev {})", below_min(p)),
                how: format!(
                    "The agent that recorded decision #{id} read it as diverging from the \
                     project objective; Jev, which checked it too, did not ({}, below the \
                     {OBJECTIVE_MIN:.2} that asks).",
                    below_min(p)
                ),
            },
            Asker::Import => Why {
                heading: "was imported with no check against the project objective",
                reader: String::new(),
                how: format!(
                    "Decision #{id} came in with nomd import-md, and no judge ran to check it \
                     against the project objective: with none, an import puts every decision it \
                     brings to the owner."
                ),
            },
            Asker::Round => Why {
                heading: "was promoted from a review round with no check against the project \
                          objective",
                reader: String::new(),
                how: format!(
                    "Decision #{id} came in from a review round (nomd round promote), and no \
                     judge ran to check it against the project objective: with none, a promotion \
                     puts every decision it makes to the owner."
                ),
            },
        }
    }
}

/// The question to the owner about decision `id`, titled `title`, and
/// `objective`, as `by` came to ask it (#668).
pub(super) fn owner_question(id: i64, title: &str, objective: &str, by: Asker) -> OwnerQuestion {
    let title = one_line(title);
    let Why {
        heading,
        reader,
        how,
    } = by.why(id);
    // The import's was not checked: the owner reads it against the
    // objective, which the question does not say was done (review of
    // aff91a9). Nor does any say that every decision is checked before it
    // is recorded (review of 39a57ad): with no judge, an import and a
    // promotion record it first, and the owner reads it after.
    let unread = match by {
        Asker::Import | Asker::Round => {
            ", and this one was not read against it: the owner reads it"
        }
        Asker::Jev(_) | Asker::Agent(_) => "",
    };
    OwnerQuestion {
        title: format!("Decision #{id} {heading}: {title}"),
        body: format!(
            "{how} A decision that diverges from the objective is the owner's to settle \
             (#668){unread}: the decision is recorded, and holds unless the answer says \
             otherwise.\n\n\
             Decision #{id}: {title}\n\n\
             Objective:\n{objective}\n\n\
             After the answer, start this task and do what it says, then close it:\n\
             - a) keep the decision: nothing more;\n\
             - b) discard the decision: discard #{id} (set_status discarded, or nomd \
             status {id} discarded);\n\
             - c) change the objective: rewrite it so it takes the decision in \
             (set_objective, or nomd objective --set), with the owner's words."
        ),
        question: format!("Decision #{id} {heading}{reader}: {HOLDS}"),
        choices: vec![
            Choice::new(
                "Keep the decision",
                Some("It holds as recorded, and the objective stays as it is.".into()),
            ),
            Choice::new(
                "Discard the decision",
                Some(format!(
                    "It goes against where the project is going: #{id} is discarded."
                )),
            ),
            Choice::new(
                "Change the objective",
                Some(
                    "The decision is where the project is going now: the objective is \
                     rewritten to take it in."
                        .into(),
                ),
            ),
        ],
    }
}

/// The note that a decision was not checked against the project objective
/// because `NOMD_KIND_JUDGE` has an unknown value (#782), for the writes that
/// ask the judge only that: an update that makes an item a decision
/// ([`CheckedRetype::unknown_judge`](super::retype::CheckedRetype::unknown_judge))
/// and `nomd import-md`. Empty as [`unknown_judge`](super::unknown_judge) is.
pub fn objective_unknown_judge() -> String {
    picked_from_env()
        .err()
        .map(|why| format!("note: the check against the project objective did not run: {why}\n"))
        .unwrap_or_default()
}

/// Why a decision is not created, or an item not made one, or a candidate
/// not promoted (`act`), when its check did not run (`why`) and the
/// project has an objective (#668): a decision that diverges from it is
/// the owner's to settle, so one the judge could not read against it is
/// not recorded. Not that every decision is checked before it is recorded
/// (review of 39a57ad): with no judge, an import and a promotion record
/// each one with a question to the owner, who reads it after.
pub fn objective_not_run(why: &str, act: Act) -> String {
    let keep = match act {
        Act::Create => {
            "keep the decision in the body of the work it came from and record it once the check \
             runs"
        }
        Act::Retype => "leave the item as it is and make it a decision once the check runs",
        Act::Promote => "the candidate stays confirmed, and a promote once the check runs makes it",
    };
    format!(
        "{}: the check of the decision did not run ({why}), and the project has an objective: \
         a decision that diverges from it is the owner's to settle (#668), and one the judge \
         could not read against it is not recorded. Try again in a moment; if the check keeps \
         failing, {keep}.",
        act.refused()
    )
}

/// Checks a decision, `title` and `body`, against the project objective
/// alone (#668): what an import asks of each decision it brings
/// (`Store::import_entries`). The question to the owner when the
/// judge reads it as diverging, `None` when it does not; an error when the
/// check did not run.
pub fn objective_check(
    judge: &dyn SimilarJudge,
    objective: &str,
    title: &str,
    body: Option<&str>,
) -> Result<Option<AskOwner<'static>>, String> {
    let found = objective_reading(judge, objective, title, body)?;
    Ok(found
        .diverges()
        .map(|p| ask_owner(title, objective, Asker::Jev(p))))
}

/// What the judge reads of a decision, `title` and `body`, against the project
/// objective alone (#668): [`objective_check`] and
/// [`retype_check`](super::retype::retype_check).
pub(super) fn objective_reading(
    judge: &dyn SimilarJudge,
    objective: &str,
    title: &str,
    body: Option<&str>,
) -> Result<Found, String> {
    let new = New {
        kind: Kind::Decision,
        title,
        body,
    };
    let c = Candidates {
        objective: Some(objective.to_owned()),
        ..Candidates::default()
    };
    self::judge(judge, &new, c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    use crate::similar::Reading;
    use crate::similar::create::Created;
    use crate::similar::jev::jev_request;
    use crate::similar::tests::{DECISION, OBJECTIVE, jev_says};
    use crate::via::Via;

    /// #668: read as diverging from [`OBJECTIVE_MIN`], a decision puts a
    /// question to the owner. The objective alone is something to ask
    /// about.
    #[test]
    fn a_decision_diverges_from_the_minimum_on() {
        let read = |p: f64| {
            objective_reading(&jev_says(p), OBJECTIVE, DECISION.title, DECISION.body)
                .unwrap()
                .diverges()
        };
        assert_eq!(read(0.93), Some(0.93));
        assert_eq!(read(OBJECTIVE_MIN), Some(OBJECTIVE_MIN));
        assert_eq!(read(OBJECTIVE_MIN - 0.01), None);
    }

    /// #668: the question to the owner says who read the divergence, brings
    /// the objective, and how to do what each alternative says.
    #[test]
    fn the_question_to_the_owner_says_what_to_do() {
        let q = ask_owner(DECISION.title, OBJECTIVE, Asker::Jev(0.93))(9);
        assert_eq!(
            q.title,
            "Decision #9 diverges from the project objective: Uploads are never retried"
        );
        assert!(!q.question.contains('\n'), "{}", q.question);
        assert!(q.question.contains("(Jev, 0.93)"), "{}", q.question);
        let labels: Vec<&str> = q.choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Keep the decision",
                "Discard the decision",
                "Change the objective"
            ]
        );
        assert!(q.choices.iter().all(|c| !c.wait));
        assert!(
            q.body.contains(&format!("Objective:\n{OBJECTIVE}\n")),
            "{}",
            q.body
        );
        assert!(
            q.body
                .contains("discard #9 (set_status discarded, or nomd status 9 discarded)"),
            "{}",
            q.body
        );
    }

    #[test]
    fn a_stance_is_read_as_an_agent_may_write_it() {
        assert_eq!(" Diverges ".parse::<Stance>(), Ok(Stance::Diverges));
        assert_eq!("agree".parse::<Stance>(), Ok(Stance::Agrees));
        let wrong = "maybe".parse::<Stance>().unwrap_err();
        assert!(wrong.contains("agrees or diverges"), "{wrong}");
    }

    /// A check that did not run refuses the decision, and says what to do
    /// with it until it runs.
    #[test]
    fn a_check_that_did_not_run_refuses_the_decision() {
        for (act, refused, keep) in [
            (Act::Create, "not created", "record it once the check runs"),
            (
                Act::Retype,
                "not changed",
                "make it a decision once the check runs",
            ),
        ] {
            let msg = objective_not_run("no answer in 10 s", act);
            assert!(
                msg.starts_with(&format!(
                    "{refused}: the check of the decision did not run (no answer in 10 s), and \
                     the project has an objective"
                )) && msg.contains(keep),
                "{msg}"
            );
        }
    }

    /// Review of aff91a9: Jev's reading below the minimum is shown so it
    /// reads below it, 0.599 not as "0.60", in the question and the note.
    #[test]
    fn a_reading_below_the_minimum_is_shown_below_it() {
        assert_eq!(below_min(0.1), "0.10");
        assert_eq!(below_min(0.594), "0.59");
        assert_eq!(below_min(0.599), "0.599");
        assert_eq!(below_min(0.59999), "0.59999");
        let q = owner_question(7, "Uploads", OBJECTIVE, Asker::Agent(Some(0.599)));
        assert!(
            q.body.contains("did not (0.599, below the 0.60 that asks)")
                && q.question.contains("(the agent's reading; Jev 0.599)"),
            "{}\n{}",
            q.body,
            q.question
        );
        let made = Created {
            id: 7,
            asked: Some((8, Asker::Agent(Some(0.599)))),
        };
        let note = made.objective_note(Via::Mcp);
        assert!(note.contains("though Jev did not (0.599)"), "{note}");
    }

    /// Review of aff91a9: the question about a decision an import brought
    /// with no judge does not say it was checked: the owner reads it.
    /// Review of 39a57ad: no question nor refusal says every decision is
    /// checked before it is recorded, which an import and a promotion with
    /// no judge do not do: they record it, and the owner reads it after.
    #[test]
    fn an_imported_decision_is_not_said_to_be_checked() {
        let q = import_question(OBJECTIVE, "Uploads")(7);
        assert!(
            q.title.starts_with(
                "Decision #7 was imported with no check against the project objective"
            ),
            "{}",
            q.title
        );
        assert_eq!(q.choices.len(), 3);
        assert!(
            q.body
                .contains("this one was not read against it: the owner reads it"),
            "{}",
            q.body
        );
        let text = Text {
            title: "Uploads",
            body: Some("Kept a week."),
        };
        let mut texts: Vec<String> = [
            Asker::Jev(0.9),
            Asker::Agent(None),
            Asker::Agent(Some(0.1)),
            Asker::Import,
            Asker::Round,
        ]
        .into_iter()
        .flat_map(|by| {
            let q = owner_question(7, "Uploads", OBJECTIVE, by);
            [q.title, q.body, q.question]
        })
        .collect();
        for act in [Act::Create, Act::Retype, Act::Promote] {
            texts.push(objective_not_run("no answer in 10 s", act));
            for via in [Via::Mcp, Via::Cli] {
                for text in [None, Some(text)] {
                    texts.push(undeclared(OBJECTIVE, Attempt { act, text, via }));
                }
            }
        }
        let stale = AgentReading {
            stance: Stance::Agrees,
            version: None,
            item: None,
        };
        let create = Attempt {
            act: Act::Create,
            text: None,
            via: Via::Mcp,
        };
        let retype = Attempt {
            act: Act::Retype,
            text: Some(text),
            via: Via::Mcp,
        };
        let retype_cli = Attempt {
            via: Via::Cli,
            ..retype
        };
        let refusals = [
            own_reading(Some(&stale), OBJECTIVE, create).err().unwrap(),
            own_reading(Some(&stale), OBJECTIVE, retype_cli)
                .err()
                .unwrap(),
            changed_while_checked(Some(&stale), Some(OBJECTIVE), create),
            changed_while_checked(Some(&stale), Some(OBJECTIVE), retype),
            changed_while_checked(Some(&stale), None, create),
        ];
        texts.extend(refusals.iter().map(ToString::to_string));
        for t in &texts {
            let t = t.to_lowercase();
            assert!(
                !t.contains("every decision is")
                    && !t.contains("every new decision is")
                    && !t.contains("before it is recorded"),
                "{t}"
            );
        }
        let jev = owner_question(7, "Uploads", OBJECTIVE, Asker::Jev(0.9));
        assert!(
            jev.body.contains(
                "A decision that diverges from the objective is the owner's to settle (#668): \
                 the decision is recorded"
            ),
            "{}",
            jev.body
        );
    }

    /// #668: what an import asks of each decision: the objective alone.
    #[test]
    fn an_imported_decision_is_checked_against_the_objective_alone() {
        struct Asked(std::cell::RefCell<Vec<Value>>, f64);
        impl SimilarJudge for Asked {
            fn read_rule(&self, _: &str, _: &Candidates) -> Result<Reading, String> {
                unreachable!()
            }
            fn read(&self, new: &New<'_>, c: &Candidates) -> Result<Reading, String> {
                self.0.borrow_mut().push(jev_request("jev-latest", new, c));
                Ok(Reading {
                    objective: Some(self.1),
                    ..Reading::default()
                })
            }
        }
        let judge = Asked(Default::default(), 0.9);
        let ask = objective_check(&judge, OBJECTIVE, DECISION.title, None)
            .unwrap()
            .expect("diverges");
        assert!(ask(4).title.starts_with("Decision #4 diverges"));
        let asked = judge.0.borrow();
        let q: Vec<&String> = asked[0]["questions"].as_object().unwrap().keys().collect();
        assert_eq!(q, ["objective"]);
        assert_eq!(asked[0]["state"]["objective"], OBJECTIVE);
        let low = Asked(Default::default(), 0.1);
        assert!(
            objective_check(&low, OBJECTIVE, DECISION.title, None)
                .unwrap()
                .is_none()
        );
    }
}

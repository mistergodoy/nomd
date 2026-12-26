use super::*;
use nomd_core::{Status, objective_version};

use crate::similar::objective::{Stance, objective_reading};
use crate::similar::tests::{DECISION, OBJECTIVE, jev_says, project};

fn decision() -> NewItem {
    NewItem::new(Kind::Decision, DECISION.title)
}

/// What the check of [`DECISION`] against `objective` finds when Jev reads it
/// as diverging with probability `p`.
fn read(p: f64, objective: &str) -> Found {
    objective_reading(&jev_says(p), objective, DECISION.title, DECISION.body).unwrap()
}

/// The agent's reading of the decision against `objective`, naming its
/// version.
fn reading(stance: Stance, objective: &str) -> AgentReading {
    AgentReading {
        stance,
        version: Some(objective_version(objective)),
        item: None,
    }
}

/// The agent's reading that names no version of the objective.
fn unnamed(stance: Stance) -> AgentReading {
    AgentReading {
        stance,
        version: None,
        item: None,
    }
}

/// Why the decision is refused. Nothing is written.
fn refused(
    s: &mut Store,
    found: &Found,
    given: Option<Option<&str>>,
    own: Option<&AgentReading>,
    via: Via,
) -> String {
    let before = s.list_items(&Default::default()).unwrap();
    let why = create(s, decision(), found, given, own, via)
        .err()
        .unwrap()
        .to_string();
    assert_eq!(s.list_items(&Default::default()).unwrap(), before);
    why
}

/// #668: a decision checked against the objective is written with its question
/// to the owner when it diverges.
#[test]
fn what_jev_reads_as_diverging_goes_to_the_owner() {
    let mut s = project();
    let found = read(0.93, OBJECTIVE);
    let given = Some(Some(OBJECTIVE));
    let made = create(&mut s, decision(), &found, given, None, Via::Mcp).unwrap();
    let (task, by) = made.asked.expect("asked");
    assert_eq!(by, Asker::Jev(0.93));
    assert_eq!(s.show(task).unwrap().item.status, Status::AwaitingOwner);
}

/// The note says who read the divergence, and how the answer is recorded.
/// Nothing asked, no note.
#[test]
fn the_note_names_the_task_that_waits_on_the_owner() {
    let made = Created {
        id: 9,
        asked: Some((12, Asker::Jev(0.93))),
    };
    let note = made.objective_note(Via::Mcp);
    assert!(
        note.starts_with(
            "note: Jev reads decision #9 as diverging from the project objective (0.93): \
             the owner settles it. Task #12 waits on them (awaiting_owner)"
        ),
        "{note}"
    );
    assert!(note.contains("(set_status with choice)"), "{note}");
    let cli = made.objective_note(Via::Cli);
    assert!(cli.contains("(nomd answer 12 <letter>)"), "{cli}");
    let alone = Created { id: 9, asked: None };
    assert_eq!(alone.objective_note(Via::Mcp), "");
}

/// Jev reads no divergence: the agent's reading of one asks all the same, and
/// the question says what Jev read (review of fab0c21: not that no judge
/// checked it); its agreement changes nothing.
#[test]
fn what_only_the_agent_reads_as_diverging_goes_to_the_owner_too() {
    let mut s = project();
    let low = read(0.1, OBJECTIVE);
    let given = Some(Some(OBJECTIVE));
    let diverges = reading(Stance::Diverges, OBJECTIVE);
    let made = create(&mut s, decision(), &low, given, Some(&diverges), Via::Mcp).unwrap();
    let (task, by) = made.asked.expect("asked");
    assert_eq!(by, Asker::Agent(Some(0.1)));
    let asked = s.show(task).unwrap().item;
    assert!(
        asked
            .title
            .starts_with(&format!("Decision #{} diverges", made.id))
    );
    let body = asked.body.unwrap_or_default();
    assert!(
        body.starts_with(&format!(
            "The agent that recorded decision #{} read it as diverging from the project \
             objective; Jev, which checked it too, did not (0.10, below the 0.60 that asks).",
            made.id
        )) && !body.contains("no judge"),
        "{body}"
    );
    assert!(
        asked
            .blocked_reason
            .as_deref()
            .is_some_and(|q| q.contains("(the agent's reading; Jev 0.10)")),
        "{:?}",
        asked.blocked_reason
    );
    let note = made.objective_note(Via::Mcp);
    assert!(note.contains("though Jev did not (0.10)"), "{note}");

    let agrees = reading(Stance::Agrees, OBJECTIVE);
    let made = create(&mut s, decision(), &low, given, Some(&agrees), Via::Mcp).unwrap();
    assert!(made.asked.is_none() && made.objective_note(Via::Mcp).is_empty());
}

/// A reading of another version of the objective than the one Jev read, or of
/// none named: refused, nothing written.
#[test]
fn a_reading_of_another_objective_than_jevs_is_refused() {
    let mut s = project();
    let low = read(0.1, OBJECTIVE);
    for stale in [
        unnamed(Stance::Diverges),
        reading(Stance::Diverges, "Ship fast."),
    ] {
        let err = refused(&mut s, &low, Some(Some(OBJECTIVE)), Some(&stale), Via::Mcp);
        assert!(err.contains("not created: your reading"), "{err}");
    }
}

/// A decision checked is written only if the objective is still the one the
/// judge read, none included.
#[test]
fn a_decision_read_against_another_objective_is_refused() {
    let mut s = project();
    for (found, given) in [
        (read(0.1, "Ship fast."), Some("Ship fast.")),
        (Found::default(), None),
    ] {
        let err = refused(&mut s, &found, Some(given), None, Via::Mcp);
        assert!(err.contains("objective changed"), "{err}");
    }
}

/// Review of aff91a9: the objective rewritten from A to B while Jev read A,
/// and the agent's reading names no version, or A's: the refusal brings B,
/// read in the write, and B's version, not A as if it were the objective
/// still. A reading of B adds nothing: Jev reads B on the next try.
#[test]
fn a_refusal_brings_the_objective_as_it_is_now() {
    let mut s = project();
    let (a, b) = ("Ship fast.", OBJECTIVE);
    let (va, vb) = (objective_version(a), objective_version(b));
    let of_a = read(0.1, a);
    for own in [unnamed(Stance::Agrees), reading(Stance::Agrees, a)] {
        let err = refused(&mut s, &of_a, Some(Some(a)), Some(&own), Via::Cli);
        assert!(
            err.starts_with("not created: the project objective changed while the decision")
                && err.contains(&format!("--objective-version {vb}"))
                && err.ends_with(&format!("The objective, version {vb}:\n{b}"))
                && !err.contains(&format!("--objective-version {va}"))
                && !err.contains(&format!("version {va}:")),
            "{err}"
        );
    }
    let of_b = reading(Stance::Agrees, b);
    let err = refused(&mut s, &of_a, Some(Some(a)), Some(&of_b), Via::Mcp);
    assert!(
        err.contains("objective changed") && !err.contains("your reading"),
        "{err}"
    );
}

/// Review of 39a57ad: the objective cleared while Jev read it, with the
/// agent's reading of it: refused, and the refusal says the reading is of no
/// objective there is, to give none.
#[test]
fn an_objective_cleared_while_jev_read_it_is_refused() {
    let mut s = project();
    let found = read(0.1, OBJECTIVE);
    let agrees = reading(Stance::Agrees, OBJECTIVE);
    s.set_objective("").unwrap();
    let given = Some(Some(OBJECTIVE));
    let err = refused(&mut s, &found, given, Some(&agrees), Via::Mcp);
    assert!(
        err.starts_with("not created: the project objective changed while the decision")
            && err.contains(&format!(
                "And you gave your reading of the decision against the project objective \
                 (version {}), and the project has no objective now",
                objective_version(OBJECTIVE)
            ))
            && err.ends_with("without objective and objective_version."),
        "{err}"
    );
}

/// #668 (the owner's answer of 20/12/2026): with no judge, a decision while
/// the project has an objective takes the agent's own reading: refused
/// without it, the objective in the refusal. The reading names the version of
/// the objective it is of (review of fab0c21): one that names none, or
/// another one (the objective changed since the agent read it), is refused
/// with the objective as it is and how to give the reading again.
#[test]
fn with_no_judge_the_agents_reading_is_asked_for() {
    let mut s = project();
    let none = Found::default();
    let (version, old) = (
        objective_version(OBJECTIVE),
        objective_version("Ship fast."),
    );
    let shown = format!("The objective, version {version}:\n{OBJECTIVE}");
    for (via, again) in [
        (
            Via::Mcp,
            format!(
                "with objective: \"agrees\" or \"diverges\", and objective_version: \
                 \"{version}\""
            ),
        ),
        (
            Via::Cli,
            format!(
                "with --objective agrees or --objective diverges, and --objective-version \
                 {version}"
            ),
        ),
    ] {
        for (own, why) in [
            (None, "not created: no judge runs here".to_owned()),
            (
                Some(unnamed(Stance::Diverges)),
                "not created: your reading of the decision against the project objective \
                 does not name the version of the objective you read"
                    .to_owned(),
            ),
            (
                Some(reading(Stance::Agrees, "Ship fast.")),
                format!(
                    "not created: your reading of the decision against the project objective is \
                     of its version {old}, and the objective is version {version} now: it \
                     changed since you read it"
                ),
            ),
        ] {
            let err = refused(&mut s, &none, None, own.as_ref(), via);
            assert!(
                err.starts_with(&why) && err.contains(&again) && err.ends_with(&shown),
                "{err}"
            );
        }
    }
}

/// With no judge, what the agent reads settles it: diverges puts the decision
/// to the owner, agrees writes it alone.
#[test]
fn with_no_judge_the_agents_reading_settles_it() {
    let mut s = project();
    let none = Found::default();
    let agrees = reading(Stance::Agrees, OBJECTIVE);
    // The version as the agent may write it: spaces and capitals pass.
    let loose = AgentReading {
        version: Some(format!(" {} ", objective_version(OBJECTIVE).to_uppercase())),
        ..agrees.clone()
    };
    for agrees in [&agrees, &loose] {
        let made = create(&mut s, decision(), &none, None, Some(agrees), Via::Mcp).unwrap();
        assert!(made.asked.is_none());
    }
    let diverges = reading(Stance::Diverges, OBJECTIVE);
    let made = create(&mut s, decision(), &none, None, Some(&diverges), Via::Cli).unwrap();
    let (task, by) = made.asked.expect("asked");
    assert_eq!(by, Asker::Agent(None));
    let asked = s.show(task).unwrap().item;
    assert_eq!(asked.status, Status::AwaitingOwner);
    let body = asked.body.unwrap_or_default();
    assert!(
        body.starts_with(&format!(
            "The agent that recorded decision #{} read it as diverging from the project \
             objective, with no judge to check it.",
            made.id
        )) && body.contains("Objective:\nNever lose an upload."),
        "{body}"
    );
    let note = made.objective_note(Via::Cli);
    assert!(
        note.starts_with(&format!(
            "note: you read decision #{} as diverging from the project objective",
            made.id
        )) && note.contains(&format!("(nomd answer {task} <letter>)")),
        "{note}"
    );
}

/// The objective rewritten after the agent read it: its reading, of the
/// version before, is refused; a reading of the new one is taken. Rewritten
/// back, the first version reads again.
#[test]
fn with_no_judge_a_reading_is_of_the_objective_as_it_is_now() {
    let mut s = project();
    let none = Found::default();
    let before = reading(Stance::Agrees, OBJECTIVE);
    let other = "Ship fast, whatever is lost.";
    s.set_objective(other).unwrap();
    let err = refused(&mut s, &none, None, Some(&before), Via::Mcp);
    assert!(err.contains("it changed since you read it"), "{err}");
    let now = reading(Stance::Agrees, other);
    assert!(create(&mut s, decision(), &none, None, Some(&now), Via::Mcp).is_ok());
    s.set_objective(OBJECTIVE).unwrap();
    assert!(create(&mut s, decision(), &none, None, Some(&before), Via::Mcp).is_ok());
}

/// With no objective a decision is written alone, with no reading; one is of
/// an objective there is not (review of 39a57ad: cleared after the agent read
/// it), and is refused before the write, diverging or not, with how to give
/// none.
#[test]
fn with_no_objective_a_decision_takes_no_reading() {
    let none = Found::default();
    let never = Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    let mut cleared = project();
    cleared.set_objective("").unwrap();
    for mut s in [never, cleared] {
        for (via, without) in [
            (
                Via::Mcp,
                "create the decision again without objective and objective_version.",
            ),
            (
                Via::Cli,
                "create the decision again without --objective and --objective-version.",
            ),
        ] {
            for stance in [Stance::Agrees, Stance::Diverges] {
                let own = reading(stance, OBJECTIVE);
                let err = refused(&mut s, &none, None, Some(&own), via);
                assert!(
                    err.starts_with(&format!(
                        "not created: you gave your reading of the decision against the project \
                         objective (version {}), and the project has no objective now",
                        objective_version(OBJECTIVE)
                    )) && err.ends_with(without),
                    "{err}"
                );
                let err = refused(&mut s, &none, None, Some(&unnamed(stance)), via);
                assert!(err.contains("the project has no objective now"), "{err}");
            }
        }
        let alone = create(&mut s, decision(), &none, None, None, Via::Mcp).unwrap();
        assert!(alone.asked.is_none());
    }
}

/// Only a decision takes a reading.
#[test]
fn a_task_takes_no_reading() {
    let mut s = project();
    let retry = NewItem::new(Kind::Task, "Retry the upload");
    let made = create(&mut s, retry, &Found::default(), None, None, Via::Mcp).unwrap();
    assert!(made.asked.is_none());
}

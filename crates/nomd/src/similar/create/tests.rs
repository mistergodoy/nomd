use super::*;
use serde_json::json;

use crate::similar::candidates::Candidates;
use crate::similar::jev::{jev_parse, jev_request};
use crate::similar::objective::{OBJECTIVE_MIN, OwnReading, import_question, objective_not_run};
use crate::similar::tests::{DECISION, Fake, item};
use crate::similar::{Reading, judge};

/// #668: a decision checked against the objective is written only if
/// the objective is still the one the judge read, with its question to
/// the owner when it diverges.
#[test]
fn a_checked_decision_is_written_against_the_objective_it_was_read_with() {
    let mut s = Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    s.set_objective("Never lose an upload.").unwrap();
    let read = |p: f64, objective: &str| {
        let c = Candidates {
            objective: Some(objective.into()),
            ..Candidates::default()
        };
        let judge = Fake(Reading {
            objective: Some(p),
            ..Reading::default()
        });
        self::judge(&judge, &DECISION, c).unwrap()
    };
    let decision = || NewItem::new(Kind::Decision, DECISION.title);
    let objective = Some(Some("Never lose an upload."));
    // Read against the objective as it is: written, with the question.
    let found = read(0.93, "Never lose an upload.");
    let made = create(&mut s, decision(), &found, objective, None, Via::Mcp).unwrap();
    let (task, by) = made.asked.expect("asked");
    assert_eq!(by, Asker::Jev(0.93));
    assert_eq!(
        s.show(task).unwrap().item.status,
        nomd_core::Status::AwaitingOwner
    );
    let note = made.objective_note(Via::Mcp);
    assert!(
        note.starts_with(&format!(
            "note: Jev reads decision #{} as diverging from the project objective (0.93)",
            made.id
        )),
        "{note}"
    );
    // Jev reads no divergence: the agent's reading of one asks all the
    // same, and the question says what Jev read (review of fab0c21:
    // not that no judge checked it); its agreement changes nothing.
    let low = read(0.1, "Never lose an upload.");
    let version = Some(nomd_core::objective_version("Never lose an upload."));
    let own = |reading| AgentReading {
        reading,
        version: version.clone(),
        item: None,
    };
    let diverges = own(OwnReading::Diverges);
    let made = create(
        &mut s,
        decision(),
        &low,
        objective,
        Some(&diverges),
        Via::Mcp,
    )
    .unwrap();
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
    let agrees = own(OwnReading::Agrees);
    let made = create(&mut s, decision(), &low, objective, Some(&agrees), Via::Mcp).unwrap();
    assert!(made.asked.is_none() && made.objective_note(Via::Mcp).is_empty());
    // A reading of another version of the objective than the one Jev
    // read, or of none named: refused, nothing written.
    let before = s.list_items(&Default::default()).unwrap().len();
    for version in [None, Some(nomd_core::objective_version("Ship fast."))] {
        let stale = AgentReading {
            reading: OwnReading::Diverges,
            version,
            item: None,
        };
        let err = create(&mut s, decision(), &low, objective, Some(&stale), Via::Mcp)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("not created: your reading"), "{err}");
    }
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
    // Read against another objective: nothing is written.
    let stale = read(0.1, "Ship fast.");
    let err = create(
        &mut s,
        decision(),
        &stale,
        Some(Some("Ship fast.")),
        None,
        Via::Mcp,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("objective changed"), "{err}");
    let none = create(
        &mut s,
        decision(),
        &Found::default(),
        Some(None),
        None,
        Via::Mcp,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(none.contains("objective changed"), "{none}");
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
    // Review of aff91a9: the objective rewritten from A to B while Jev
    // read A, and the agent's reading names no version, or A's: the
    // refusal brings B, read in the write, and B's version, not A as if
    // it were the objective still. A reading of B adds nothing: Jev
    // reads B on the next try.
    let (a, b) = ("Ship fast.", "Never lose an upload.");
    let (va, vb) = (
        nomd_core::objective_version(a),
        nomd_core::objective_version(b),
    );
    let of_a = read(0.1, a);
    for version in [None, Some(va.clone())] {
        let unnamed = AgentReading {
            reading: OwnReading::Agrees,
            version,
            item: None,
        };
        let err = create(
            &mut s,
            decision(),
            &of_a,
            Some(Some(a)),
            Some(&unnamed),
            Via::Cli,
        )
        .err()
        .unwrap()
        .to_string();
        assert!(
            err.starts_with("not created: the project objective changed while the decision")
                && err.contains(&format!("--objective-version {vb}"))
                && err.ends_with(&format!("The objective, version {vb}:\n{b}"))
                && !err.contains(&format!("--objective-version {va}"))
                && !err.contains(&format!("version {va}:")),
            "{err}"
        );
    }
    let of_b = own(OwnReading::Agrees);
    let err = create(
        &mut s,
        decision(),
        &of_a,
        Some(Some(a)),
        Some(&of_b),
        Via::Mcp,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(
        err.contains("objective changed") && !err.contains("your reading"),
        "{err}"
    );
    // Review of 39a57ad: the objective cleared while Jev read B, with
    // the agent's reading of B: refused, and the refusal says the
    // reading is of no objective there is, to give none.
    s.set_objective("").unwrap();
    let err = create(
        &mut s,
        decision(),
        &read(0.1, b),
        Some(Some(b)),
        Some(&of_b),
        Via::Mcp,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(
        err.starts_with("not created: the project objective changed while the decision")
            && err.contains(&format!(
                "And you gave your reading of the decision against the project objective \
                 (version {vb}), and the project has no objective now"
            ))
            && err.ends_with("without objective and objective_version."),
        "{err}"
    );
    s.set_objective(b).unwrap();
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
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

/// #668 (the owner's answer of 20/12/2026): with no judge, a decision
/// while the project has an objective takes the agent's own reading:
/// refused without it, the objective in the refusal; diverges puts it
/// to the owner, agrees writes it alone. With no objective, and for
/// another kind, none is needed. The reading names the version of the
/// objective it is of, and one of another version is refused (review
/// of fab0c21).
#[test]
fn a_decision_no_judge_checked_takes_the_agents_reading() {
    let mut s = Store::open_in_memory(nomd_core::Actor::default()).unwrap();
    let decision = || NewItem::new(Kind::Decision, DECISION.title);
    let none = Found::default();
    let objective = "Never lose an upload.";
    let version = nomd_core::objective_version(objective);
    let of = |reading, version: Option<&str>| AgentReading {
        reading,
        version: version.map(str::to_owned),
        item: None,
    };
    let agrees = of(OwnReading::Agrees, Some(&version));
    let diverges = of(OwnReading::Diverges, Some(&version));
    // No objective: written alone with no reading; a reading is of an
    // objective there is not (review of 39a57ad), refused.
    let unnamed = of(OwnReading::Diverges, None);
    let made = create(&mut s, decision(), &none, None, None, Via::Mcp).unwrap();
    assert!(made.asked.is_none());
    for own in [&diverges, &unnamed] {
        assert!(
            create(&mut s, decision(), &none, None, Some(own), Via::Mcp)
                .err()
                .unwrap()
                .to_string()
                .contains("the project has no objective now")
        );
    }
    s.set_objective(objective).unwrap();
    let before = s.list_items(&Default::default()).unwrap().len();
    let shown = format!("The objective, version {version}:\n{objective}");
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
        let err = create(&mut s, decision(), &none, None, None, via)
            .err()
            .unwrap()
            .to_string();
        assert!(err.starts_with("not created: no judge runs here"), "{err}");
        assert!(err.contains(&again), "{err}");
        assert!(err.ends_with(&shown), "{err}");
        // A reading that names no version, or another one (the
        // objective changed since the agent read it): refused, with
        // the objective as it is and how to give the reading again.
        let err = create(&mut s, decision(), &none, None, Some(&unnamed), via)
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.starts_with(
                "not created: your reading of the decision against the project objective \
                 does not name the version of the objective you read"
            ) && err.contains(&again)
                && err.ends_with(&shown),
            "{err}"
        );
        let old = nomd_core::objective_version("Ship fast.");
        let stale = of(OwnReading::Agrees, Some(&old));
        let err = create(&mut s, decision(), &none, None, Some(&stale), via)
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.starts_with(&format!(
                "not created: your reading of the decision against the project objective is \
                 of its version {old}, and the objective is version {version} now: it \
                 changed since you read it"
            )) && err.contains(&again)
                && err.ends_with(&shown),
            "{err}"
        );
    }
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
    // The version as the agent may write it: spaces and capitals pass.
    let loose = of(
        OwnReading::Agrees,
        Some(&format!(" {} ", version.to_uppercase())),
    );
    let made = create(&mut s, decision(), &none, None, Some(&loose), Via::Mcp).unwrap();
    assert!(made.asked.is_none());
    let made = create(&mut s, decision(), &none, None, Some(&agrees), Via::Mcp).unwrap();
    assert!(made.asked.is_none());
    let made = create(&mut s, decision(), &none, None, Some(&diverges), Via::Cli).unwrap();
    let (task, by) = made.asked.expect("asked");
    assert_eq!(by, Asker::Agent(None));
    let asked = s.show(task).unwrap().item;
    assert_eq!(asked.status, nomd_core::Status::AwaitingOwner);
    let body = asked.body.unwrap_or_default();
    assert!(
        body.starts_with(&format!(
            "The agent that recorded decision #{} read it as diverging from the project \
             objective, with no judge to check it.",
            made.id
        )) && body.contains("Objective:\nNever lose an upload."),
        "{body}"
    );
    // The objective rewritten after the agent read it: its reading,
    // of the version before, is refused; a reading of the new one is
    // taken. Rewritten back, the first version reads again.
    s.set_objective("Ship fast, whatever is lost.").unwrap();
    let err = create(&mut s, decision(), &none, None, Some(&agrees), Via::Mcp)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("it changed since you read it"), "{err}");
    let now = of(
        OwnReading::Agrees,
        Some(&nomd_core::objective_version(
            "Ship fast, whatever is lost.",
        )),
    );
    assert!(create(&mut s, decision(), &none, None, Some(&now), Via::Mcp).is_ok());
    s.set_objective(objective).unwrap();
    assert!(create(&mut s, decision(), &none, None, Some(&agrees), Via::Mcp).is_ok());
    // Review of 39a57ad: the objective cleared after the agent read it.
    // Its reading, of the version before, is refused before the write,
    // diverging or not, with how to give none; nothing written. With
    // none, written alone.
    s.set_objective("").unwrap();
    let before = s.list_items(&Default::default()).unwrap().len();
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
        for own in [&agrees, &diverges] {
            let err = create(&mut s, decision(), &none, None, Some(own), via)
                .err()
                .unwrap()
                .to_string();
            assert!(
                err.starts_with(&format!(
                    "not created: you gave your reading of the decision against the project \
                     objective (version {version}), and the project has no objective now"
                )) && err.ends_with(without),
                "{err}"
            );
        }
    }
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
    let alone = create(&mut s, decision(), &none, None, None, Via::Mcp).unwrap();
    assert!(alone.asked.is_none());
    s.set_objective(objective).unwrap();
    let note = made.objective_note(Via::Cli);
    assert!(
        note.starts_with(&format!(
            "note: you read decision #{} as diverging from the project objective",
            made.id
        )) && note.contains(&format!("(nomd answer {task} <letter>)")),
        "{note}"
    );
    // A task takes no reading.
    let retry = NewItem::new(Kind::Task, "Retry the upload");
    assert!(
        create(&mut s, retry, &none, None, None, Via::Mcp)
            .unwrap()
            .asked
            .is_none()
    );
    assert_eq!(" Diverges ".parse::<OwnReading>(), Ok(OwnReading::Diverges));
    assert_eq!("agree".parse::<OwnReading>(), Ok(OwnReading::Agrees));
    let wrong = "maybe".parse::<OwnReading>().unwrap_err();
    assert!(wrong.contains("agrees or diverges"), "{wrong}");
    // What an import with no judge asks of each decision.
    let q = import_question("Never lose an upload.", DECISION.title)(7);
    assert!(
        q.title
            .starts_with("Decision #7 was imported with no check against the project objective"),
        "{}",
        q.title
    );
    assert_eq!(q.choices.len(), 3);
}

/// #668: a new decision is asked, in the same request, whether it
/// diverges from the project's objective; read so from OBJECTIVE_MIN,
/// it puts a question to the owner.
#[test]
fn a_decision_is_checked_against_the_objective() {
    let objective = "A local memory for any harness.";
    let c = || Candidates {
        objective: Some(objective.into()),
        ..Candidates::default()
    };
    let req = jev_request("jev-latest", &DECISION, &c());
    assert_eq!(req["state"]["objective"], objective);
    assert_eq!(req["questions"]["objective"]["type"], "noul");
    assert!(
        req["questions"]["objective"]["instructions"]
            .as_str()
            .unwrap()
            .ends_with("Does the new decision diverge from the project's objective?")
    );
    let answer = json!({"answers": {"objective": {"noul": 0.93}}});
    assert_eq!(
        jev_parse(&answer, &c()).unwrap(),
        Reading {
            objective: Some(0.93),
            ..Reading::default()
        }
    );
    // An answer without it is not read as "it does not diverge".
    let Err(e) = jev_parse(&json!({"answers": {}}), &c()) else {
        panic!("read")
    };
    assert!(e.contains("'objective'"), "{e}");
    // No objective: not asked.
    let none = Candidates {
        same: vec![item(4, Kind::Decision, "Uploads go through the queue")],
        ..Candidates::default()
    };
    let req = jev_request("jev-latest", &DECISION, &none);
    assert!(req["questions"].get("objective").is_none());
    assert!(req["state"].get("objective").is_none());
    assert_eq!(
        jev_parse(
            &json!({"answers": {"same": {"probabilities": {"none": 1.0}}}}),
            &none
        )
        .unwrap()
        .objective,
        None
    );

    // The objective alone is something to ask about.
    let read = |p: f64| {
        let judge = Fake(Reading {
            objective: Some(p),
            ..Reading::default()
        });
        self::judge(&judge, &DECISION, c()).unwrap()
    };
    let found = read(0.93);
    assert_eq!(found.diverges(), Some(0.93));
    let q = found.objective_question(DECISION.title).unwrap()(9);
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
        q.body.contains(&format!("Objective:\n{objective}\n")),
        "{}",
        q.body
    );
    assert!(
        q.body
            .contains("discard #9 (set_status discarded, or nomd status 9 discarded)"),
        "{}",
        q.body
    );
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
    // Under OBJECTIVE_MIN: no question, no note.
    let low = read(OBJECTIVE_MIN - 0.01);
    assert_eq!(low.diverges(), None);
    assert!(low.objective_question(DECISION.title).is_none());
    let alone = Created { id: 9, asked: None };
    assert_eq!(alone.objective_note(Via::Mcp), "");
    assert!(read(OBJECTIVE_MIN).diverges().is_some());
}

use super::*;
use std::time::Duration;

use serde_json::{Value, json};

use super::asked::{claude_name, claude_parse, claude_prompt, jev_parse, jev_request};
use super::notes::notes;
use crate::fake_api::{serve, serve_once};
use crate::via::Via;

struct Fake(Result<Opinion, String>);

impl KindJudge for Fake {
    fn judge(&self, _: &Ask<'_>) -> Result<Opinion, String> {
        self.0.clone()
    }
}

fn ask(kind: Kind) -> Ask<'static> {
    Ask {
        kind,
        title: "Retry the upload on 503",
        body: Some("It fails"),
        topics: &[],
    }
}

/// What the creation of item 7, a `kind` tagged `tags`, is told of
/// what `judge` read before it.
fn told(judge: Option<&dyn KindJudge>, ask: &Ask<'_>, tags: &[String]) -> String {
    let ((), reading) = alongside(judge, ask, || ());
    second_opinion(&reading, 7, ask.kind, tags, Via::Mcp)
}

fn said(judge: &Fake, kind: Kind) -> String {
    told(Some(judge), &ask(kind), &["net".to_owned()])
}

fn opinion(kind: Kind, p: f64, inside: &[(Kind, f64)]) -> Fake {
    Fake(Ok(Opinion {
        by: "Jev".into(),
        scored: true,
        kind,
        p: Some(p),
        inside: inside.to_vec(),
        topic: None,
        unanswered: Vec::new(),
    }))
}

fn topics() -> Vec<(String, String)> {
    ["net", "storage", "docs", "build"]
        .map(|n| (n.to_owned(), format!("all about {n}")))
        .to_vec()
}

/// What is said of a task read as mainly about `topic`, tagged `tags`.
fn on_topic(topic: &str, p: f64, tags: &[&str]) -> String {
    let topics = topics();
    let judge = Fake(Ok(Opinion {
        by: "Jev".into(),
        scored: true,
        kind: Kind::Task,
        p: Some(0.9),
        inside: Vec::new(),
        topic: Some((topic.to_owned(), Some(p))),
        unanswered: Vec::new(),
    }));
    let tags: Vec<String> = tags.iter().map(|t| (*t).to_owned()).collect();
    told(
        Some(&judge),
        &Ask {
            topics: &topics,
            ..ask(Kind::Task)
        },
        &tags,
    )
}

/// #782: a choice Jev gave with no number is not read as a 0, which no
/// note would tell.
#[test]
fn a_choice_with_no_probability_is_said() {
    let topics = topics();
    let asked = Ask {
        topics: &topics,
        ..ask(Kind::Task)
    };
    let answer = |kind: Value, topic: Value| {
        json!({"answers": {
            "kind": kind, "topic": topic, "also_bug": {"noul": 0.1},
            "also_debt": {"noul": 0.1}, "also_decision": {"noul": 0.1},
        }})
    };
    let bare = answer(json!({"choice": "bug"}), json!({"choice": "storage"}));
    let o = jev_parse(&bare, &asked, "test-key").unwrap();
    assert_eq!((o.p, &o.topic), (None, &Some(("storage".into(), None))));
    assert_eq!(
        notes(7, Kind::Task, &o, &["net".to_owned()], Via::Mcp),
        "note: Jev did not say of #7: how sure it is that it is a bug; how sure it is that \
         it is mainly about storage. Look at it yourself.\n"
    );
    // Read as the item has it, there is nothing to say.
    assert_eq!(
        notes(7, Kind::Bug, &o, &["storage".to_owned()], Via::Mcp),
        ""
    );
    // With no topic at all, its pick is told, with no number.
    let n = notes(7, Kind::Bug, &o, &[], Via::Mcp);
    assert!(n.contains("Jev reads it as about storage. Tag it"), "{n}");
    assert!(!n.contains("did not say"), "{n}");
    // The confidence does for the probability.
    let sure = answer(
        json!({"choice": "bug", "confidence": 0.8}),
        json!({"choice": "storage", "confidence": 0.9}),
    );
    let o = jev_parse(&sure, &asked, "test-key").unwrap();
    assert_eq!(o.p, Some(0.8));
    assert_eq!(o.topic, Some(("storage".into(), Some(0.9))));
}

#[test]
fn a_missing_topic_is_a_note() {
    // No topic at all: always told, with the judge's pick.
    let n = on_topic("storage", 0.4, &[]);
    assert!(
        n.starts_with("note: #7 has no topic, and work on its subject finds items by topic"),
        "{n}"
    );
    assert!(n.contains("about storage (0.40)"), "{n}");
    assert!(
        n.contains(r#"update_item {"id": 7, "add_tags": ["storage"]}"#),
        "{n}"
    );
    // The main topic missing, from TOPIC_MIN.
    let n = on_topic("storage", 0.85, &["net"]);
    assert!(
        n.starts_with(
            "note: Jev reads #7 as mainly about storage (0.85), not among its topics (net)"
        ),
        "{n}"
    );
    assert!(!n.contains("swap"), "{n}");
    assert_eq!(on_topic("storage", 0.79, &["net"]), "");
    assert_eq!(on_topic("net", 0.99, &["net", "docs"]), "");
    // Three already: one has to go.
    let n = on_topic("storage", 0.9, &["net", "docs", "build"]);
    assert!(n.contains("swap the one that fits least"), "{n}");
    // Not a topic of the project: nothing.
    assert_eq!(on_topic("ui", 0.99, &[]), "");
}

#[test]
fn another_kind_is_a_note_from_kind_min() {
    // A note that describes a defect (#31, #86).
    let n = said(&opinion(Kind::Bug, 0.82, &[]), Kind::Note);
    assert!(
        n.starts_with("note: Jev reads #7 as a bug (0.82), not a note: a defect"),
        "{n}"
    );
    assert!(n.contains(r#"update_item {"id": 7, "kind": "bug"}"#), "{n}");
    assert_eq!(n.lines().count(), 1);
    assert_eq!(said(&opinion(Kind::Bug, 0.74, &[]), Kind::Note), "");
    // The same kind: nothing to say.
    assert_eq!(said(&opinion(Kind::Note, 0.99, &[]), Kind::Note), "");
}

#[test]
fn another_item_inside_asks_for_it_apart() {
    let n = said(
        &opinion(Kind::Task, 0.9, &[(Kind::Decision, 0.86)]),
        Kind::Task,
    );
    assert!(
        n.starts_with("note: Jev reads #7 as also holding a decision (0.86)"),
        "{n}"
    );
    assert!(n.contains("once this closes"), "{n}");
    assert!(
        n.contains("create_item with kind decision (the choice"),
        "{n}"
    );
    assert!(
        n.contains(r#"{"src": 7, "kind": "related", "dst": <that decision>}"#),
        "{n}"
    );
    assert_eq!(
        said(
            &opinion(Kind::Task, 0.9, &[(Kind::Decision, 0.84)]),
            Kind::Task
        ),
        ""
    );
    // A report of a test that found a defect (#151, #152).
    let n = said(&opinion(Kind::Note, 0.9, &[(Kind::Bug, 0.91)]), Kind::Note);
    assert!(
        n.starts_with("note: Jev reads #7 as also holding a bug (0.91)"),
        "{n}"
    );
    assert!(n.contains("<that bug>"), "{n}");
    // Two inside, in a fixed order.
    let n = said(
        &opinion(Kind::Task, 0.9, &[(Kind::Debt, 0.97), (Kind::Bug, 0.94)]),
        Kind::Task,
    );
    let lines: Vec<&str> = n.lines().collect();
    assert_eq!(lines.len(), 2, "{n}");
    assert!(lines[0].contains("a bug (0.94)") && lines[1].contains("technical debt (0.97)"));
    // Work read as a decision stays work, with the decision beside it.
    let n = said(
        &opinion(Kind::Decision, 0.9, &[(Kind::Decision, 0.5)]),
        Kind::Task,
    );
    assert!(!n.contains("not a task"), "{n}");
    assert!(n.contains("also holding a decision (0.90)"), "{n}");
    // Another kind and a decision inside: both notes.
    let n = said(
        &opinion(Kind::Bug, 0.8, &[(Kind::Decision, 0.85)]),
        Kind::Debt,
    );
    assert_eq!(n.lines().count(), 2, "{n}");
    // An item is not said to hold its own kind.
    assert_eq!(
        said(
            &opinion(Kind::Decision, 0.9, &[(Kind::Decision, 0.95)]),
            Kind::Decision
        ),
        ""
    );
}

/// #378: `nomd add` names commands of the CLI, which has no
/// update_item or create_item.
#[test]
fn the_cli_is_told_its_own_commands() {
    let o = Opinion {
        by: "Jev".into(),
        scored: true,
        kind: Kind::Bug,
        p: Some(0.9),
        inside: vec![(Kind::Decision, 0.9)],
        topic: Some(("storage".to_owned(), Some(0.9))),
        unanswered: Vec::new(),
    };
    let n = notes(7, Kind::Note, &o, &[], Via::Cli);
    assert!(
        n.contains("If you agree, change it: nomd update 7 --kind bug."),
        "{n}"
    );
    assert!(
        n.contains("complement it (nomd update); if not, nomd add --kind decision (the choice"),
        "{n}"
    );
    assert!(
        n.contains("Then nomd link 7 related <that decision>."),
        "{n}"
    );
    assert!(
        n.contains(
            "Tag it: nomd tag 7 --add storage, or with the topic that fits (nomd topic ls)."
        ),
        "{n}"
    );
    assert!(
        !n.contains('{') && !n.contains("update_item") && !n.contains("create_item"),
        "{n}"
    );
    let full = ["net", "docs", "build"].map(str::to_owned);
    let o = Opinion {
        kind: Kind::Task,
        inside: Vec::new(),
        ..o
    };
    let n = notes(7, Kind::Task, &o, &full, Via::Cli);
    assert!(
        n.ends_with(
            "tag it: nomd tag 7 --add storage (it has 3 already: swap the one that fits \
             least with --remove).\n"
        ),
        "{n}"
    );
}

#[test]
fn no_judge_says_nothing_and_a_failure_does_not_stop_anything() {
    assert_eq!(told(None, &ask(Kind::Task), &[]), "");
    let n = said(&Fake(Err("no answer in 10 s".into())), Kind::Task);
    assert_eq!(
        n,
        "note: the second opinion on the kind did not run: no answer in 10 s\n"
    );
}

/// #314: the judge reads while the check of what is already recorded
/// runs, not after it. Each waits here for the other: read one after
/// the other, the check would wait 5 s for a judge not started.
#[test]
fn the_judge_reads_alongside_the_other_check() {
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, Sender, channel};
    struct Waits {
        started: Mutex<Sender<()>>,
        go: Mutex<Receiver<()>>,
    }
    impl KindJudge for Waits {
        fn judge(&self, _: &Ask<'_>) -> Result<Opinion, String> {
            let _ = self.started.lock().unwrap().send(());
            self.go
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "never let go".to_owned())?;
            Ok(Opinion {
                by: "Jev".into(),
                scored: true,
                kind: Kind::Bug,
                p: Some(0.9),
                inside: Vec::new(),
                topic: None,
                unanswered: Vec::new(),
            })
        }
    }
    let (started, judging) = channel();
    let (go, wait) = channel();
    let judge = Waits {
        started: Mutex::new(started),
        go: Mutex::new(wait),
    };
    let (checked, reading) = alongside(Some(&judge), &ask(Kind::Note), || {
        let under_way = judging.recv_timeout(Duration::from_secs(5)).is_ok();
        go.send(()).unwrap();
        under_way
    });
    assert!(checked, "the judge read only after the check");
    let n = second_opinion(&reading, 7, Kind::Note, &[], Via::Mcp);
    assert!(
        n.starts_with("note: Jev reads #7 as a bug (0.90), not a note"),
        "{n}"
    );
}

#[test]
fn jev_gets_the_five_kinds_and_the_other_kinds_inside() {
    let long = "x".repeat(5000);
    let req = jev_request(
        "jev-latest",
        &Ask {
            kind: Kind::Task,
            title: "t",
            body: Some(&long),
            topics: &[],
        },
    );
    let q = &req["questions"];
    assert_eq!(q["kind"]["type"], "choice");
    let options: Vec<&str> = q["kind"]["criteria"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(options, ["task", "debt", "decision", "note", "bug"]);
    // A task is asked about the other kinds, never about notes.
    let mut asked: Vec<&str> = q.as_object().unwrap().keys().map(String::as_str).collect();
    asked.sort_unstable();
    assert_eq!(asked, ["also_bug", "also_debt", "also_decision", "kind"]);
    assert_eq!(q["also_decision"]["type"], "noul");
    assert!(
        q["also_decision"]["criteria"]["true"]
            .as_str()
            .unwrap()
            .contains("rule")
    );
    assert!(
        q["also_bug"]["instructions"]
            .as_str()
            .unwrap()
            .contains("as a task")
    );
    // The whole text: what belongs apart can be anywhere in it.
    assert_eq!(req["state"]["body"].as_str().unwrap().len(), 5000);
    let note = jev_request("jev-latest", &ask(Kind::Note));
    assert_eq!(note["questions"].as_object().unwrap().len(), 5);
    assert!(note["questions"].get("also_note").is_none());
    // The topics, when the project has some.
    let topics = topics();
    let req = jev_request(
        "jev-latest",
        &Ask {
            topics: &topics,
            ..ask(Kind::Task)
        },
    );
    assert_eq!(req["questions"]["topic"]["type"], "choice");
    assert_eq!(
        req["questions"]["topic"]["criteria"]["docs"],
        "all about docs"
    );
}

#[test]
fn jev_and_claude_answers_are_read() {
    let a = json!({"answers": {
        "kind": {"type": "choice", "choice": "bug", "confidence": 0.8,
                 "probabilities": {"bug": 0.82, "note": 0.1}},
        "also_decision": {"type": "noul", "noul": 0.3},
        "also_task": {"type": "noul", "noul": 0.1},
        "topic": {"type": "choice", "choice": "net", "probabilities": {"net": 0.7}},
    }});
    let topics = topics();
    let asked = Ask {
        topics: &topics,
        ..ask(Kind::Bug)
    };
    assert_eq!(
        jev_parse(&a, &asked, "test-key").unwrap(),
        Opinion {
            by: "Jev".into(),
            scored: true,
            kind: Kind::Bug,
            p: Some(0.82),
            inside: vec![(Kind::Task, 0.1), (Kind::Decision, 0.3)],
            topic: Some(("net".into(), Some(0.7))),
            unanswered: vec!["whether it also holds technical debt".into()],
        }
    );
    assert!(
        jev_parse(
            &json!({"answers": {"kind": {"choice": "epic"}}}),
            &asked,
            "test-key"
        )
        .is_err()
    );
    assert!(jev_parse(&json!({}), &asked, "test-key").is_err());

    let out = r#"{"is_error":false,"result":"{\"kind\": \"decision\", \"also_decision\": true}"}"#;
    assert_eq!(
        claude_parse(out, &asked, "haiku").unwrap(),
        Opinion {
            by: "Haiku".into(),
            scored: false,
            kind: Kind::Decision,
            p: Some(1.0),
            inside: vec![(Kind::Decision, 1.0)],
            topic: None,
            unanswered: vec![
                "whether it also holds a task".into(),
                "whether it also holds technical debt".into(),
                "which topic it is mainly about".into(),
            ],
        }
    );
    // Another type in a field is no answer either (#425), and what was
    // left out is said: not read as a no.
    let out = json!({"result": r#"{"kind": "task", "also_bug": "true", "also_debt": false,
            "also_decision": false, "topic": 3}"#})
    .to_string();
    let o = claude_parse(
        &out,
        &Ask {
            topics: &topics,
            ..ask(Kind::Task)
        },
        "haiku",
    )
    .unwrap();
    assert_eq!(
        notes(7, Kind::Task, &o, &["net".to_owned()], Via::Mcp),
        "note: Haiku did not say of #7: whether it also holds a bug; which topic it is \
         mainly about. Look at it yourself.\n"
    );
    let prompt = claude_prompt(&ask(Kind::Task));
    assert!(prompt.contains("- bug: a defect"), "{prompt}");
    assert!(
        prompt.contains("\"also_debt\": true or false, \"also_decision\": true or false}"),
        "{prompt}"
    );
    assert!(
        prompt.contains("also_decision: besides being a task"),
        "{prompt}"
    );
    assert!(!prompt.contains("also_task"), "{prompt}");
    assert!(!claude_prompt(&ask(Kind::Note)).contains("also_note"));
    let prompt = claude_prompt(&Ask {
        topics: &topics,
        ..ask(Kind::Task)
    });
    assert!(
        prompt.contains("\"topic\": \"<one of net, storage, docs, build>\"}"),
        "{prompt}"
    );
    assert!(prompt.contains("- docs: all about docs"), "{prompt}");
}

/// #387: the notes of a Claude answer name the model that read, and
/// show no probability, which it does not give (its 1.0 was a
/// certainty no one measured, credited to Jev).
#[test]
fn notes_name_the_judge_that_read_and_only_its_own_numbers() {
    let out = json!({"is_error": false, "result": serde_json::to_string(&json!({
        "kind": "bug", "also_task": false, "also_debt": false,
        "also_decision": true, "topic": "storage",
    })).unwrap()})
    .to_string();
    let topics = topics();
    let asked = Ask {
        topics: &topics,
        ..ask(Kind::Bug)
    };
    let o = claude_parse(&out, &asked, "haiku").unwrap();
    let n = notes(7, Kind::Note, &o, &[], Via::Mcp);
    let lines: Vec<&str> = n.lines().collect();
    assert_eq!(lines.len(), 3, "{n}");
    assert!(
        lines[0].starts_with("note: Haiku reads #7 as a bug, not a note: a defect"),
        "{n}"
    );
    assert!(
        lines[1].starts_with("note: Haiku reads #7 as also holding a decision: a choice"),
        "{n}"
    );
    assert!(
        lines[2].contains("finds items by topic; Haiku reads it as about storage. Tag it:"),
        "{n}"
    );
    assert!(!n.contains("Jev") && !n.contains("1.00"), "{n}");
    let n = notes(7, Kind::Bug, &o, &["net".to_owned()], Via::Cli);
    assert!(
        n.contains("note: Haiku reads #7 as mainly about storage, not among its topics (net)."),
        "{n}"
    );
    // Another model is named as NOMD_KIND_JUDGE_MODEL gives it.
    let o = claude_parse(&out, &asked, "claude-sonnet-4-5").unwrap();
    assert!(
        notes(7, Kind::Note, &o, &[], Via::Mcp)
            .starts_with("note: claude-sonnet-4-5 reads #7 as a bug, not a note"),
    );
    assert_eq!(claude_name("sonnet"), "Sonnet");
    assert_eq!(claude_name(" opus "), "Opus");
    assert_eq!(claude_name("sonnet[1m]"), "sonnet[1m]");
    assert_eq!(claude_name(""), "Claude");
    // Jev's notes keep its name and its probabilities.
    let n = notes(
        7,
        Kind::Note,
        &Opinion {
            by: "Jev".into(),
            scored: true,
            ..o
        },
        &[],
        Via::Mcp,
    );
    assert!(
        n.starts_with("note: Jev reads #7 as a bug (1.00), not a note"),
        "{n}"
    );
    assert!(n.contains("also holding a decision (1.00): "), "{n}");
    assert!(
        n.contains("Jev reads it as about storage (1.00). Tag it"),
        "{n}"
    );
}

/// A Jev that answers every request: the kind with `kind`, and "yes" to
/// the decision question only on a text holding `DECISION`.
fn fake_jev(kind: &'static str) -> String {
    serve(move |request| {
        let request: Value = serde_json::from_str(&request.body).unwrap();
        let yes = if request["state"].to_string().contains("DECISION") {
            0.95
        } else {
            0.05
        };
        let mut answers = json!({"also_decision": {"noul": yes}, "also_bug": {"noul": 0.02}});
        if request["questions"].get("kind").is_some() {
            answers["kind"] = json!({"choice": kind, "probabilities": {kind: 0.9}});
        }
        ("200 OK", json!({ "answers": answers }).to_string())
    })
}

#[test]
fn a_decision_at_the_end_of_a_long_body_is_found() {
    let judge = jev::Client {
        key: "test-key".into(),
        model: jev::DEFAULT_MODEL.into(),
        url: fake_jev("task"),
    };
    let filler = (0..6)
        .map(|i| format!("Step {i}: {}", "do the work ".repeat(30)))
        .collect::<Vec<_>>()
        .join("\n\n");
    let ask = |body: &str| {
        judge
            .judge(&Ask {
                kind: Kind::Task,
                title: "Change the list",
                body: Some(body),
                topics: &[],
            })
            .unwrap()
    };
    let plain = ask(&filler);
    assert_eq!(plain.kind, Kind::Task);
    assert_eq!(plain.inside, [(Kind::Bug, 0.02), (Kind::Decision, 0.05)]);
    let at_the_end = ask(&format!(
        "{filler}\n\nDECISION: from now on, only open items."
    ));
    assert_eq!(at_the_end.inside[1], (Kind::Decision, 0.95));
}

/// #691, the review of e8c3a09: with no minimum for the key, an answer
/// of 200 that echoed a short one as an unknown kind put it in the error
/// as it was. The kind is masked first, the key included, then quoted,
/// and only its start.
#[test]
fn an_unknown_kind_does_not_hold_the_judges_key() {
    let k = "[secret: the TypeSafe API key]";
    for key in ["k9", "abc1", "tsk-riverstone-meadowlark-quartz-91"] {
        let (url, server) = serve_once(
            "200 OK",
            json!({"answers": {"kind": {"choice": key}}}).to_string(),
        );
        let judge = jev::Client {
            key: key.into(),
            model: jev::DEFAULT_MODEL.into(),
            url,
        };
        let e = judge
            .judge(&Ask {
                kind: Kind::Task,
                title: "Change the list",
                body: None,
                topics: &[],
            })
            .unwrap_err();
        assert!(
            server
                .join()
                .unwrap()
                .head
                .contains(&format!("Bearer {key}\r\n"))
        );
        assert_eq!(e, format!("Jev chose an unknown kind \"{k}\""), "{key}");
    }
    // The detector's secrets too, masked before the quotes.
    let e = jev_parse(
        &json!({"answers": {"kind": {"choice": r#"{"password":"riverstone"}"#}}}),
        &ask(Kind::Task),
        "test-key",
    )
    .unwrap_err();
    assert!(!e.contains("riverstone"), "{e}");
    // Of any size, only the start.
    let e = jev_parse(
        &json!({"answers": {"kind": {"choice": "epic ".repeat(100_000)}}}),
        &ask(Kind::Task),
        "test-key",
    )
    .unwrap_err();
    assert!(e.chars().count() < 150 && e.ends_with("…\""), "{e}");
}

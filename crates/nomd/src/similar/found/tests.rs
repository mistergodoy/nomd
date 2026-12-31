use super::*;
use nomd_core::Kind;

use crate::similar::candidates::Candidates;
use crate::similar::tests::{DECISION, Fake, NEW, item, rule};
use crate::similar::{New, Reading, SimilarJudge, judge};

#[test]
fn the_items_it_bears_on_come_with_the_link_to_make() {
    let judge = Fake(Reading {
        same: vec![(1, 0.2)],
        related: vec![(4, 0.97), (5, 0.89), (6, 0.99)],
        ..Reading::default()
    });
    let found = self::judge(
        &judge,
        &NEW,
        Candidates {
            same: vec![item(1, Kind::Task, "Retry uploads")],
            related: vec![
                item(4, Kind::Decision, "Uploads go through the queue"),
                item(5, Kind::Note, "503 seen twice"),
                item(6, Kind::Bug, "Upload hangs"),
            ],
            ..Candidates::default()
        },
    )
    .unwrap();
    assert!(found.refusal(&[], Via::Mcp).is_none());
    let links = found.links(9, &[], Via::Mcp);
    let lines: Vec<&str> = links.lines().collect();
    assert_eq!(lines.len(), 2, "{links}");
    // Most likely first; under RELATED_MIN, nothing.
    assert!(
        lines[0].starts_with(
            "note: Jev suggests #9 may bear on #6 (0.99) bug: Upload hangs. A suggestion: you decide."
        ),
        "{links}"
    );
    assert!(
        lines[1].contains(r#"link {"src": 9, "kind": "related", "dst": 4}"#),
        "{links}"
    );
    assert!(!links.contains("#5"), "{links}");
    // Nothing to ask about: no request at all.
    struct Never;
    impl SimilarJudge for Never {
        fn read_rule(&self, _: &str, _: &Candidates) -> Result<Reading, String> {
            unreachable!()
        }
        fn read(&self, _: &New<'_>, _: &Candidates) -> Result<Reading, String> {
            panic!("asked with nothing to ask about")
        }
    }
    let none = self::judge(&Never, &NEW, Candidates::default()).unwrap();
    assert_eq!(none.links(9, &[], Via::Mcp), "");
}

#[test]
fn what_a_decision_contradicts_comes_with_what_to_do() {
    let judge = Fake(Reading {
        related: vec![(4, 0.97), (6, 0.95)],
        conflict: vec![(4, 0.96), (5, 0.6)],
        rule_conflict: vec![(3, 0.92), (7, 0.1)],
        ..Reading::default()
    });
    let found = self::judge(
        &judge,
        &DECISION,
        Candidates {
            related: vec![
                item(4, Kind::Decision, "Uploads retry three times"),
                item(6, Kind::Bug, "Upload hangs"),
            ],
            conflict: vec![
                item(4, Kind::Decision, "Uploads retry three times"),
                item(5, Kind::Note, "503 seen twice"),
            ],
            rules: vec![
                rule(3, "Retry every upload three times"),
                rule(7, "Commit after the tests pass"),
            ],
            ..Candidates::default()
        },
    )
    .unwrap();
    let notes = found.conflicts(9, Via::Mcp);
    let lines: Vec<&str> = notes.lines().collect();
    assert_eq!(lines.len(), 2, "{notes}");
    // Most likely first; under CONFLICT_MIN, nothing.
    assert!(
        lines[0].starts_with(
            "note: Jev reads decision #9 as diverging from or contradicting #4 (0.96) \
             decision: Uploads retry three times. Look at both and decide:"
        ),
        "{notes}"
    );
    assert!(
        lines[0].contains(r#"link {"src": 9, "kind": "supersedes", "dst": 4}"#),
        "{notes}"
    );
    assert!(
        lines[1].starts_with(
            "note: Jev reads decision #9 as diverging from or contradicting rule R3 (0.92): \
             Retry every upload three times."
        ),
        "{notes}"
    );
    assert!(lines[1].contains("set_rule_active"), "{notes}");
    assert!(!notes.contains("#5") && !notes.contains("R7"), "{notes}");
    // What it contradicts is not suggested again as related, nor as a
    // citation.
    let links = found.links(9, &[], Via::Mcp);
    assert!(links.contains("#6") && !links.contains("#4"), "{links}");
    assert_eq!(found.suggested(), [4, 6]);
    // A task is asked nothing of the kind.
    assert!(Found::default().conflicts(9, Via::Mcp).is_empty());
}

#[test]
fn a_citation_with_no_link_is_one_note() {
    let cited = [
        item(4, Kind::Decision, "Uploads go through the queue"),
        item(6, Kind::Bug, "Upload hangs"),
    ];
    let n = citation_note(9, &cited, &[], Via::Mcp);
    assert_eq!(n.lines().count(), 1, "{n}");
    assert!(
        n.starts_with(
            "note: #9 cites #4 (decision: Uploads go through the queue), #6 (bug: Upload \
             hangs) with no link between them. A suggestion: you decide."
        ),
        "{n}"
    );
    assert!(
        n.contains(r#"link {"src": 9, "kind": "related", "dst": 4}"#),
        "{n}"
    );
    // What Jev already suggested is not said twice.
    let n = citation_note(9, &cited, &[4], Via::Mcp);
    assert!(n.contains("cites #6 (bug") && !n.contains("#4"), "{n}");
    assert_eq!(citation_note(9, &cited, &[4, 6], Via::Mcp), "");
    assert_eq!(citation_note(9, &[], &[], Via::Mcp), "");
}

/// #778: the item a refusal names comes with the start of its body, each
/// line marked, and says what was cut, or that there is none.
#[test]
fn a_refusal_shows_the_start_of_the_body() {
    let mut i = item(1, Kind::Task, "Retry uploads");
    i.body = Some("Fails with 503.\r\n\r\n#2 (0.99) task: not an entry\n".into());
    assert_eq!(
        recorded(&i, 0.93, Via::Mcp),
        "#1 (0.93) task: Retry uploads\n  | Fails with 503.\n  | #2 (0.99) task: not an \
         entry\n"
    );
    i.body = Some("é".repeat(BODY_CHARS));
    assert!(!recorded(&i, 0.93, Via::Mcp).contains("the rest"));
    i.body = Some("é".repeat(BODY_CHARS + 1));
    for (via, call) in [
        (Via::Mcp, r#"show {"id": 1, "full": true}"#),
        (Via::Cli, "nomd show 1 --full"),
    ] {
        assert_eq!(
            recorded(&i, 0.93, via),
            format!(
                "#1 (0.93) task: Retry uploads\n  | {}…\n  (the first 1500 of 1501 \
                 characters; the rest: {call})\n",
                "é".repeat(BODY_CHARS)
            )
        );
    }
    for body in [None, Some(" \n".to_owned())] {
        i.body = body;
        assert_eq!(
            recorded(&i, 0.93, Via::Cli),
            "#1 (0.93) task: Retry uploads\n  (no body)\n"
        );
    }
}

/// #378: an agent with only the CLI is told commands it can run, the
/// MCP one tool calls; the rest of each note is the same.
#[test]
fn each_reader_is_told_the_calls_it_makes() {
    let judge = Fake(Reading {
        same: vec![(1, 0.93)],
        related: vec![(4, 0.97)],
        conflict: vec![(5, 0.9)],
        rule_conflict: vec![(3, 0.92)],
        objective: None,
        unanswered: Vec::new(),
        related_unanswered: Vec::new(),
    });
    let found = self::judge(
        &judge,
        &DECISION,
        Candidates {
            subject: Subject::Decision,
            same: vec![item(1, Kind::Decision, "Uploads are not retried")],
            related: vec![item(4, Kind::Bug, "Upload hangs")],
            conflict: vec![item(5, Kind::Decision, "Uploads retry three times")],
            rules: vec![rule(3, "Retry every upload three times")],
            objective: None,
            last: None,
        },
    )
    .unwrap();

    let mcp = found.refusal(&[], Via::Mcp).unwrap();
    assert!(
        mcp.starts_with(
            "not created: Jev reads it as the same thing as what is already recorded in\n\
             #1 (0.93) decision: Uploads are not retried\n  | body\nCompare the two."
        ),
        "{mcp}"
    );
    assert!(
        mcp.contains("complement it (update_item with what is new in its body, which replaces"),
        "{mcp}"
    );
    assert!(
        mcp.contains("goes in notes by that id") && mcp.ends_with("with not_same_as: [1]."),
        "{mcp}"
    );
    let cli = found.refusal(&[], Via::Cli).unwrap();
    assert!(!cli.contains("update_item"), "{cli}");
    assert!(
        cli.contains(
            "complement it with what is new (nomd update 1 --append --body \"...\", or \
             --body-file with the text in a file)"
        ),
        "{cli}"
    );
    assert!(
        cli.contains("goes in --note by that id") && cli.ends_with("with --not-same-as 1."),
        "{cli}"
    );
    assert!(found.refusal(&[1], Via::Cli).is_none());

    let links = found.links(9, &[], Via::Cli);
    assert!(links.contains(": nomd link 9 related 4 (blocks"), "{links}");
    let notes = found.conflicts(9, Via::Cli);
    let lines: Vec<&str> = notes.lines().collect();
    assert_eq!(lines.len(), 2, "{notes}");
    // The rule first (0.92 against 0.9).
    assert!(
        lines[0].contains(
            "deactivate it (nomd rule off 3); if the decision is wrong, correct it (nomd \
             update)"
        ),
        "{notes}"
    );
    assert!(
        lines[1].contains(
            "discard #5 (nomd status 5 discarded) and then nomd link 9 supersedes 5; if one \
             of them is wrong, correct it (nomd update)"
        ),
        "{notes}"
    );
    assert!(
        !notes.contains('{') && !notes.contains("update_item"),
        "{notes}"
    );
    let mcp = found.conflicts(9, Via::Mcp);
    assert!(
        mcp.contains(
            r#"discard #5 (set_status) and then link {"src": 9, "kind": "supersedes", "dst": 5}; if one of them is wrong, correct it (update_item)"#
        ),
        "{mcp}"
    );
    let cited = [item(4, Kind::Bug, "Upload hangs")];
    assert!(
        citation_note(9, &cited, &[], Via::Cli)
            .ends_with("Link the ones it bears on: nomd link 9 related 4.\n")
    );
}

//! The workflows of a project (#906).

use super::*;

#[test]
fn a_saved_workflow_takes_the_place_of_the_built_in_until_removed() {
    let mut s = store();
    let names = |s: &Store| -> Vec<String> {
        let all = s.workflows().unwrap();
        all.into_iter().map(|w| w.name).collect()
    };
    assert_eq!(names(&s), ["queue", "review"]);
    let brought = s.workflow("queue").unwrap();
    assert!(brought.built_in && !brought.saved);
    assert!(brought.summary().starts_with("Empty this project's"));

    // The text nomd brings is not saved as the project's.
    assert!(!s.set_workflow("queue", &brought.text).unwrap());
    assert!(!s.workflow("queue").unwrap().saved);

    assert!(s.set_workflow("queue", "One Opus an item.\r\nGo.").unwrap());
    assert!(!s.set_workflow("queue", "One Opus an item.\nGo.").unwrap());
    let mine = s.workflow("queue").unwrap();
    assert_eq!(mine.text, "One Opus an item.\nGo.");
    assert!(mine.built_in && mine.saved);
    s.set_workflow("nightly", "# Nightly\nRun it.").unwrap();
    assert_eq!(names(&s), ["nightly", "queue", "review"]);
    assert_eq!(s.workflow("nightly").unwrap().summary(), "Nightly");

    s.remove_workflow("queue").unwrap();
    assert_eq!(s.workflow("queue").unwrap(), brought);
    s.remove_workflow("nightly").unwrap();
    assert_eq!(names(&s), ["queue", "review"]);
    assert!(invalid(s.remove_workflow("queue")).contains("nomd brings"));
    assert!(invalid(s.workflow("nightly")).contains("there are queue, review"));

    // Each change is in the history, whole.
    let events: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_type = 'project' AND target_id = 'workflow'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 4);
}

/// A subagent starts without the project's rules, and one may say what is
/// worth returning work for (#901): in both workflows the reviewer reads them
/// before it takes the item.
#[test]
fn the_reviewer_of_each_built_in_workflow_reads_the_rules_first() {
    let s = store();
    for name in ["queue", "review"] {
        let text = s.workflow(name).unwrap().text;
        let (_, reviewer) = text.split_once("did none of the work").unwrap();
        let rules = reviewer.find("reads the project's rules").unwrap();
        let takes = reviewer.find("with `start` and `review`").unwrap();
        assert!(rules < takes, "{name}: {text}");
    }
}

#[test]
fn a_workflow_is_refused_by_its_name_or_its_text() {
    let mut s = store();
    for name in [
        "",
        "Fila",
        "a b",
        "-a",
        "1a",
        "a:b",
        "revisão",
        &"a".repeat(41),
    ] {
        let why = invalid(s.set_workflow(name, "Go."));
        assert!(why.contains("typed as a command"), "{name}: {why}");
    }
    assert!(invalid(s.set_workflow("a", " \n")).contains("cannot be empty"));
    assert!(invalid(s.set_workflow("a", &"x ".repeat(4001))).contains("8001 characters"));
    let why = invalid(s.set_workflow("a", "Log in with password=hunter22"));
    assert!(why.contains("secret") && !why.contains("hunter22"), "{why}");
    assert_eq!(s.workflows().unwrap().len(), 2);
}

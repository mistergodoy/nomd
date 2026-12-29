//! The brief, the objective and the rules, the texts every session starts
//! with, and what is written against the objective (#668).

use super::*;

#[test]
fn rules_are_listed_deactivated_and_never_deleted() {
    let mut s = store();
    let a = s
        .create_rule("project", "Respond in Portuguese", true)
        .unwrap();
    let b = s
        .create_rule("src/parser/**", "Parser must not allocate", false)
        .unwrap();
    assert!(matches!(
        s.create_rule(" ", "x", false),
        Err(Error::Invalid(_))
    ));

    let ids: Vec<_> = s.list_rules(false).unwrap().iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![a, b], "always first");

    s.set_rule_active(b, false).unwrap();
    assert!(matches!(
        s.set_rule_active(b, false),
        Err(Error::Invalid(_))
    ));
    assert_eq!(s.list_rules(false).unwrap().len(), 1);
    assert_eq!(s.list_rules(true).unwrap().len(), 2);

    let e = s
        .connection()
        .execute("DELETE FROM rules WHERE id = ?1", [a])
        .unwrap_err();
    assert!(e.to_string().contains("never deleted"), "{e}");

    // Rules are indexed for search (Phase 4 selects them by relevance).
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM rules_fts WHERE rules_fts MATCH ?1",
            [nomd_core::search::search_text("alocar")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "different stem: allocate vs alocar");
    let n: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM rules_fts WHERE rules_fts MATCH ?1",
            [nomd_core::search::search_text("parsers")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn the_brief_is_one_text_with_its_history() {
    let mut s = store();
    assert_eq!(s.brief().unwrap(), None);
    assert!(s.set_brief("A tracker. Rust.").unwrap());
    assert!(!s.set_brief("  A tracker. Rust.  ").unwrap(), "same text");
    assert!(s.set_brief("A tracker for agents. Rust.").unwrap());
    assert_eq!(
        s.brief().unwrap().as_deref(),
        Some("A tracker for agents. Rust.")
    );

    let too_long = "x".repeat(nomd_core::BRIEF_MAX_CHARS + 1);
    assert!(
        s.set_brief(&too_long)
            .unwrap_err()
            .to_string()
            .contains("start of every session")
    );

    assert!(s.set_brief("").unwrap());
    assert_eq!(s.brief().unwrap(), None);
    let events: Vec<(String, Option<String>)> = s
        .connection()
        .prepare("SELECT action, new_value FROM events WHERE target_type = 'project' ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        vec![
            ("create".into(), Some("A tracker. Rust.".into())),
            ("update".into(), Some("A tracker for agents. Rust.".into())),
            ("update".into(), None),
        ]
    );
}

/// Review of abed461 (#668): the version of an item's title and body,
/// which an agent's reading of an item an update makes a decision names:
/// the start of a SHA-256 (stable across builds), each part trimmed, no
/// body and an empty one alike, and another for any other text, a word
/// moved from the title to the body included.
#[test]
fn an_items_text_has_a_version() {
    use nomd_core::item_version;
    assert_eq!(item_version("abc", None), "783701f7");
    let v = item_version("Uploads", None);
    assert_eq!(item_version(" Uploads ", Some("  ")), v);
    assert_ne!(item_version("Uploads", Some("Kept a week.")), v);
    assert_ne!(item_version("Uploads kept", None), v);
    assert_ne!(
        item_version("Uploads", Some("kept a week")),
        item_version("Uploads kept", Some("a week"))
    );
}

/// #841: CRLF is LF in the brief and the objective: recorded so, and one an
/// older nomd kept with CRLF neither changes nor has another version when the
/// same text comes with LF. A text of spaces alone is refused, not a clear.
#[test]
fn crlf_is_no_change_and_spaces_do_not_clear() {
    use nomd_core::objective_version;
    let (crlf, lf) = (
        "Never lose an upload.\r\nShip.",
        "Never lose an upload.\nShip.",
    );
    assert_eq!(objective_version(crlf), objective_version(lf));
    let mut s = store();
    s.connection()
        .execute(
            "INSERT INTO meta(key, value) VALUES ('brief', ?1), ('objective', ?1)",
            [crlf],
        )
        .unwrap();
    for text in [lf, crlf] {
        assert!(!s.set_brief(text).unwrap(), "{text:?}");
        assert!(!s.set_objective(text).unwrap(), "{text:?}");
    }
    let spaces = "given has only spaces: an empty text clears it";
    for text in [" ", "\r\n\t"] {
        let err = s.set_brief(text).unwrap_err().to_string();
        assert!(err.contains(&format!("the brief {spaces}")), "{err}");
        let err = s.set_objective(text).unwrap_err().to_string();
        assert!(err.contains(&format!("the objective {spaces}")), "{err}");
    }
    assert!(s.brief().unwrap().is_some() && s.objective().unwrap().is_some());

    assert!(s.set_brief("").unwrap());
    assert!(s.set_objective("").unwrap());
    assert!(s.set_brief(crlf).unwrap());
    assert!(s.set_objective(crlf).unwrap());
    assert_eq!(s.brief().unwrap().as_deref(), Some(lf));
    assert_eq!(s.objective().unwrap().as_deref(), Some(lf));
}

/// #902: the name is one short line, above the brief at the start of a
/// session, and in the export.
#[test]
fn the_name_opens_the_brief() {
    use nomd_core::NAME_MAX_CHARS;
    let mut s = store();
    assert_eq!(s.shown_name().unwrap(), None, "in memory, no folder");
    assert!(s.set_name(" Online store ").unwrap());
    assert!(!s.set_name("Online store").unwrap());
    assert_eq!(s.shown_name().unwrap().as_deref(), Some("Online store"));
    assert_eq!(
        s.project_text().unwrap().as_deref(),
        Some("Project: Online store")
    );
    s.set_brief("Sells books.").unwrap();
    assert_eq!(
        s.project_text().unwrap().as_deref(),
        Some("Project: Online store\n\nSells books.")
    );
    let export = nomd_core::export::export(&s).unwrap();
    assert!(export.contains("\nname: Online store\n"), "{export}");
    for bad in [
        "two\nlines",
        " ",
        "ghp_1234567890abcdefghijABCDEFGHIJ123456",
        &"x".repeat(NAME_MAX_CHARS + 1),
    ] {
        assert!(s.set_name(bad).is_err(), "{bad:?}");
    }
    assert!(s.set_name("").unwrap());
    assert_eq!(s.name().unwrap(), None);
    assert_eq!(s.project_text().unwrap().as_deref(), Some("Sells books."));
}

/// #902: without a name, the project is called as its folder, told from
/// where the database is.
#[test]
fn the_folder_names_the_project() {
    use nomd_core::location::folder_name;
    let dir = tempfile::tempdir().unwrap();
    let common = dir.path().join("modules").join("parser");
    std::fs::create_dir_all(&common).unwrap();
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let bare = dir.path().join("shop.git");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    for (db, name) in [
        // Beside `shop`, and not called the same.
        ("shop.git/nomd/state.db", "shop.git"),
        ("shop.git/.nomd/state.db", "shop.git"),
        ("shop/.git/nomd/state.db", "shop"),
        ("shop/.nomd/state.db", "shop"),
        ("modules/parser/nomd/state.db", "parser"),
        ("copies/state.db", "copies"),
        ("copies/nomd/state.db", "nomd"),
    ] {
        let db = dir.path().join(db);
        assert_eq!(folder_name(&db).as_deref(), Some(name), "{db:?}");
    }
}

/// #668: the objective is a text of its own, with its history, shown
/// below the brief at the start of a session, in the start's budget.
#[test]
fn the_objective_comes_below_the_brief() {
    use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
    use nomd_core::{OBJECTIVE_MAX_CHARS, objective_heading, objective_version};
    let mut s = store();
    assert_eq!(s.objective().unwrap(), None);
    assert_eq!(s.project_text().unwrap(), None);
    assert!(s.set_objective("Local memory for any agent.").unwrap());
    assert!(
        !s.set_objective("  Local memory for any agent. ").unwrap(),
        "same text"
    );
    // Alone, it is the whole project text, under its heading, which names
    // its version (the start of its SHA-256: stable across builds).
    let heading = objective_heading("Local memory for any agent.");
    assert_eq!(objective_version(" abc "), "ba7816bf");
    let version = objective_version("Local memory for any agent.");
    assert!(
        heading.starts_with(&format!("Objective, version {version} (")),
        "{heading}"
    );
    assert_eq!(
        s.project_text().unwrap().as_deref(),
        Some(format!("{heading}\nLocal memory for any agent.").as_str())
    );
    s.set_brief("A tracker for agents.").unwrap();
    assert_eq!(
        s.project_text().unwrap().unwrap(),
        format!("A tracker for agents.\n\n{heading}\nLocal memory for any agent.")
    );
    let text = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    let brief = text.find("## project\nA tracker for agents.").unwrap();
    let objective = text.find("Local memory for any agent.").unwrap();
    assert!(brief < objective, "{text}");
    assert!(text.contains(&heading), "{text}");
    // The brief alone reads as before.
    let mut b = store();
    b.set_brief("A tracker for agents.").unwrap();
    assert_eq!(
        b.project_text().unwrap().as_deref(),
        Some("A tracker for agents.")
    );

    let too_long = "x".repeat(OBJECTIVE_MAX_CHARS + 1);
    let err = s.set_objective(&too_long).unwrap_err().to_string();
    assert!(err.contains("start of every session"), "{err}");
    let err = s
        .set_objective("Ship with ghp_1234567890abcdefghijABCDEFGHIJ123456")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("the objective") && !err.contains("ghp_"),
        "{err}"
    );
    // The start's budget holds it with the brief: a brief that fills it
    // leaves no room for an objective, and nothing is written.
    let mut full = store();
    let room = START_BUDGET as f64 * DEFAULT_COUNTER.0;
    let mut brief = String::new();
    while (brief.len() as f64) < room - 600.0 {
        brief.push_str("Brief text. ");
    }
    // Past the brief's own limit: written straight, as an older nomd could.
    full.connection()
        .execute(
            "INSERT INTO meta(key, value) VALUES ('brief', ?1)",
            [brief.as_str()],
        )
        .unwrap();
    let err = full
        .set_objective(&"Where it goes. ".repeat(60))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("the brief, the objective and the pending handoffs")
            && err.contains("shorten the objective"),
        "{err}"
    );
    assert_eq!(full.objective().unwrap(), None);

    assert!(s.set_objective("Local memory for any harness.").unwrap());
    assert!(s.set_objective("").unwrap());
    assert_eq!(s.objective().unwrap(), None);
    let events: Vec<(String, Option<String>)> = s
        .connection()
        .prepare(
            "SELECT action, new_value FROM events
              WHERE target_type = 'project' AND target_id = 'objective' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        vec![
            ("create".into(), Some("Local memory for any agent.".into())),
            (
                "update".into(),
                Some("Local memory for any harness.".into())
            ),
            ("delete".into(), None),
        ]
    );
}

/// #668: the value before is read under the write lock. A store that read
/// no objective, then waited for the lock while another connection wrote
/// one, records an update of that one, not a second create from nothing.
#[test]
fn the_objective_written_meanwhile_is_what_the_next_write_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut late = open(&path);
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch(
        "BEGIN IMMEDIATE;
         INSERT INTO meta(key, value) VALUES ('objective', 'Written by the other one.');",
    )
    .unwrap();
    let writer = std::thread::spawn(move || {
        late.set_objective("Written late.").unwrap();
        late
    });
    // Long enough for `late` to read and wait on the lock; its busy
    // timeout is longer.
    std::thread::sleep(std::time::Duration::from_millis(300));
    lock.execute_batch("COMMIT").unwrap();
    let late = writer.join().unwrap();
    assert_eq!(late.objective().unwrap().as_deref(), Some("Written late."));
    let events: Vec<(String, Option<String>)> = late
        .connection()
        .prepare(
            "SELECT action, old_value FROM events
              WHERE target_type = 'project' AND target_id = 'objective' ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        [("update".into(), Some("Written by the other one.".into()))]
    );
}

/// #668 (review of 64f7f76): what decides a decision no judge checked is
/// the objective read in the transaction that writes it: one another
/// connection sets while the write waits on the lock stops an import with
/// nothing to check the decision against it, nothing of it written, and
/// one cleared meanwhile is not what `create_decision_with` is given.
#[test]
fn a_decision_written_unchecked_reads_the_objective_it_was_written_under() {
    use nomd_core::import::{FileClass, parse};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let other = |sql: &str, s: Store, write: fn(Store) -> (Store, bool)| {
        let lock = rusqlite::Connection::open(&path).unwrap();
        lock.execute_batch(&format!("BEGIN IMMEDIATE; {sql}"))
            .unwrap();
        let writer = std::thread::spawn(move || write(s));
        // Long enough for the write to wait on the lock; its busy timeout
        // is longer.
        std::thread::sleep(std::time::Duration::from_millis(300));
        lock.execute_batch("COMMIT").unwrap();
        writer.join().unwrap()
    };
    let s = open(&path);
    let (s, stopped) = other(
        "INSERT INTO meta(key, value) VALUES ('objective', 'Never lose an upload.');",
        s,
        |mut s| {
            let entries = parse(
                FileClass::Sections(Kind::Decision),
                "decisions",
                "## Uploads are never retried\n\nThe client gives up.\n",
            );
            let stopped = s.import_entries("decisions.md", &entries, None).is_err();
            (s, stopped)
        },
    );
    assert!(stopped, "the objective set meanwhile is missed");
    let items: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(items, 0, "the unchecked decision was written");
    let (s, had) = other("DELETE FROM meta WHERE key = 'objective';", s, |mut s| {
        let new = NewItem::new(Kind::Decision, "Uploads go through the queue");
        let mut had = None;
        s.create_decision_with(new, |objective| {
            had = Some(objective.is_some());
            Ok(None)
        })
        .unwrap();
        (s, had == Some(true))
    });
    assert!(!had, "the objective cleared meanwhile is read");
    assert_eq!(s.objective().unwrap(), None);
}

/// #668: a decision that diverges from the objective is created with
/// its question to the owner, in one write.
#[test]
fn an_item_is_created_with_a_question_to_the_owner() {
    use nomd_core::{Choice, LinkKind, OwnerQuestion, Status};
    let mut s = store();
    topic(&mut s, "storage", "Where the data lives");
    let mut new = NewItem::new(Kind::Decision, "The database moves to a hosted service");
    new.priority = 1;
    new.tags = vec!["storage".into()];
    let question = |id: i64| OwnerQuestion {
        title: format!("Decision #{id} diverges from the project objective"),
        body: format!("What #{id} says against the objective."),
        question: format!("Does #{id} hold?"),
        choices: vec![
            Choice::new("Keep it", None),
            Choice::new("Discard it", Some("It goes.".into())),
        ],
    };
    let (id, task) = s.create_item_asking_owner(new, question).unwrap();
    let d = s.show(id).unwrap();
    assert_eq!(d.item.kind, Kind::Decision);
    assert_eq!(d.item.status, Status::Open);
    let t = s.show(task).unwrap();
    assert_eq!(t.item.kind, Kind::Task);
    assert_eq!(t.item.status, Status::AwaitingOwner);
    assert_eq!(t.item.priority, 1);
    assert_eq!(t.tags, ["storage"]);
    assert_eq!(
        t.item.blocked_reason.as_deref(),
        Some(format!("Does #{id} hold?").as_str())
    );
    assert_eq!(t.item.choices.len(), 2);
    assert_eq!(
        t.item.body.as_deref(),
        Some(format!("What #{id} says against the objective.").as_str())
    );
    assert!(
        t.links
            .iter()
            .any(|l| l.kind == LinkKind::Related && l.outgoing && l.other_id == id),
        "{:?}",
        t.links
    );
    assert_eq!(
        s.awaiting_owner()
            .unwrap()
            .iter()
            .map(|i| i.id)
            .collect::<Vec<_>>(),
        [task]
    );

    // A question refused creates neither.
    let before = s.list_items(&Default::default()).unwrap().len();
    let one = |id: i64| OwnerQuestion {
        title: format!("About #{id}"),
        body: String::new(),
        question: "Does it hold?".into(),
        choices: vec![Choice::new("Keep it", None)],
    };
    let err = s
        .create_item_asking_owner(NewItem::new(Kind::Decision, "Another"), one)
        .unwrap_err()
        .to_string();
    assert!(err.contains("at least two"), "{err}");
    assert_eq!(s.list_items(&Default::default()).unwrap().len(), before);
}

#[test]
fn the_start_of_a_session_opens_with_the_guide_and_the_brief() {
    use nomd_core::context::{DEFAULT_COUNTER, GUIDE, START_BUDGET};
    let mut s = store();
    // An empty project still gets the guide: that is when it matters most.
    let empty = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    // Then the time (#119), and nothing else.
    let now = empty.strip_prefix(&format!("{GUIDE}\n")).unwrap();
    assert!(
        now.starts_with("now: ") && now.ends_with("; the times below are UTC\n"),
        "{now}"
    );
    assert_eq!(now.lines().count(), 1, "{now}");
    s.create_rule("project", "Answer in Portuguese", true)
        .unwrap();
    s.set_brief("A tracker for agents.").unwrap();
    let text = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(text.starts_with(GUIDE), "{text}");
    let brief = text.find("## project\nA tracker for agents.").unwrap();
    assert!(brief < text.find("Answer in Portuguese").unwrap(), "{text}");
}

//! An item the conversation already has comes as what changed in it since,
//! until a compaction (#129).

use super::*;

#[test]
fn an_item_the_conversation_has_comes_as_its_changes_until_a_compaction() {
    use nomd_core::render::History;
    let mut s = store();
    let id = item(
        &mut s,
        Kind::Task,
        "Retry the upload",
        Some("line one\nline two\nline three"),
        &[],
    );
    let other = item(&mut s, Kind::Task, "Ship it", None, &[]);
    s.start_session(Some("a")).unwrap();
    let show = |s: &mut Store, full: bool| {
        let text = s.show_text(id, History::Hidden, full).unwrap();
        pull(s, id, "MCP show", &text);
        text
    };

    // First show: whole. Again, unchanged: one line (#128).
    assert!(show(&mut s, false).contains("line two"));
    let again = show(&mut s, false);
    assert!(again.starts_with(&format!(
        "#{id} Retry the upload: unchanged since you got it"
    )));
    assert!(!again.contains("line one"), "{again}");

    // Another session changes it: only the changes come.
    age_injections(&s);
    s.start_session(Some("b")).unwrap();
    let b = s.actor().session_id.unwrap();
    s.set_status(id, Status::InProgress, None).unwrap();
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some("line one\nline 2\nline three".into())),
            ..Default::default()
        },
    )
    .unwrap();
    s.link(id, LinkKind::Blocks, other).unwrap();
    s.start_session(Some("a")).unwrap();
    let changes = show(&mut s, false);
    assert!(changes.contains("changed since you got it"), "{changes}");
    assert!(
        changes.contains(&format!("status: open -> in_progress (s{b})")),
        "{changes}"
    );
    assert!(
        changes.contains("    - line two\n    + line 2"),
        "{changes}"
    );
    assert!(
        !changes.contains("line one"),
        "unchanged lines stay out: {changes}"
    );
    assert!(
        changes.contains(&format!("links: +this blocks #{other}")),
        "{changes}"
    );
    // Asked for, the whole item.
    assert!(show(&mut s, true).contains("line one"));

    // A message citing it after another change: the change only.
    age_injections(&s);
    s.start_session(Some("b")).unwrap();
    done(&mut s, id).unwrap();
    s.start_session(Some("a")).unwrap();
    let p = prompt(&mut s, &format!("is #{id} done?"));
    assert!(p.contains("changed since you got it"), "{p}");
    // From what the full show gave, not from an older version.
    assert!(p.contains("status: in_progress -> done"), "{p}");
    assert!(!p.contains("line one"), "{p}");

    // After a compaction the conversation lost it: whole again.
    compact(&mut s);
    let whole = show(&mut s, false);
    assert!(
        whole.contains("line one") && !whole.contains("changed since"),
        "{whole}"
    );
}

/// #364: a body with little left of the old one comes whole, not as a
/// diff; the tags and files, as what was added and taken off, but one
/// added and taken off again.
#[test]
fn a_rewritten_body_and_the_tags_and_files_come_as_changes() {
    use nomd_core::render::History;
    let mut s = store();
    for (name, description) in [
        ("parser", "Lexer, parser and syntax errors of the input"),
        ("cli", "Command line flags, exit codes and terminal output"),
        ("backup", "Copies of the database and how to restore them"),
    ] {
        topic(&mut s, name, description);
    }
    let id = item(
        &mut s,
        Kind::Task,
        "Retry the upload",
        Some("first old line\nsecond old line\nthird old line"),
        &["src/old.rs"],
    );
    add_tag(&mut s, id, "parser").unwrap();
    s.start_session(Some("a")).unwrap();
    let text = s.show_text(id, History::Hidden, false).unwrap();
    pull(&mut s, id, "MCP show", &text);
    age_injections(&s);

    s.start_session(Some("b")).unwrap();
    let b = s.actor().session_id.unwrap();
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some("All new.\nIn two lines.".into())),
            ..Default::default()
        },
    )
    .unwrap();
    add_tag(&mut s, id, "cli").unwrap();
    remove_tag(&mut s, id, "parser").unwrap();
    add_tag(&mut s, id, "backup").unwrap();
    remove_tag(&mut s, id, "backup").unwrap();
    s.add_ref(id, RefKind::File, "src/new.rs").unwrap();
    remove_file(&mut s, id, "src/old.rs").unwrap();

    s.start_session(Some("a")).unwrap();
    let changes = s.show_text(id, History::Hidden, false).unwrap();
    let (_, after) = changes.split_once("as you have it:\n").unwrap();
    let want = [
        &format!("  body (s{b}):"),
        "    (rewritten; the new body:)",
        "    All new.",
        "    In two lines.",
        "  tags: +cli, -parser",
        "  files: +file:src/new.rs, -file:src/old.rs",
        "",
    ];
    assert_eq!(after, want.join("\n"));
}

/// What came before a delivery goes by event id, not by time: a change
/// made in the same second as the delivery is still seen as after it, and
/// what was written before a compaction in the same second as before it.
#[test]
fn a_change_in_the_same_second_as_the_delivery_is_not_lost() {
    use nomd_core::render::History;
    let mut s = store();
    let id = item(&mut s, Kind::Task, "Retry the upload", Some("body"), &[]);
    s.start_session(Some("a")).unwrap();
    let show = |s: &mut Store| {
        let mark = s.event_mark().unwrap();
        let text = s.show_text(id, History::Hidden, false).unwrap();
        s.record_pull(id, "MCP show", &text, mark).unwrap();
        text
    };
    assert!(show(&mut s).contains("body"));
    // Same second (no aging): another session changes it.
    s.start_session(Some("b")).unwrap();
    s.set_status(id, Status::InProgress, None).unwrap();
    s.start_session(Some("a")).unwrap();
    let changes = show(&mut s);
    assert!(changes.contains("status: open -> in_progress"), "{changes}");
    // A message citing it after another same-second change.
    s.start_session(Some("b")).unwrap();
    done(&mut s, id).unwrap();
    s.start_session(Some("a")).unwrap();
    let p = prompt(&mut s, &format!("is #{id} done?"));
    assert!(p.contains("in_progress -> done"), "{p}");
    // Nothing since: not again.
    let p = prompt(&mut s, &format!("and #{id}?"));
    assert!(!p.contains(&format!("#{id} Retry")), "{p}");

    // Written before a compaction in the same second: it comes back;
    // written after it: the conversation has it.
    let before = item(&mut s, Kind::Note, "Written before", None, &[]);
    compact(&mut s);
    let after = item(&mut s, Kind::Note, "Written after", None, &[]);
    let p = prompt(&mut s, &format!("about #{before} and #{after}"));
    assert!(p.contains("Written before"), "{p}");
    assert!(!p.contains("Written after"), "{p}");
}

/// #430: a tag or a reference another session puts on an item this one
/// created is a change, as on an item it was given: the item comes again.
/// Its own do not count.
#[test]
fn a_reference_another_session_adds_to_an_item_written_here_brings_it_again() {
    let mut s = store();
    s.start_session(Some("b")).unwrap();
    s.start_session(Some("a")).unwrap();
    let id = item(&mut s, Kind::Note, "Retry the upload", None, &[]);
    s.add_ref(id, RefKind::File, "src/mine.rs").unwrap();
    let p = prompt(&mut s, &format!("about #{id}"));
    assert!(!p.contains("Retry the upload"), "written here: {p}");
    s.start_session(Some("b")).unwrap();
    s.add_ref(id, RefKind::File, "src/x.rs").unwrap();
    s.start_session(Some("a")).unwrap();
    let p = prompt(&mut s, &format!("about #{id} again"));
    assert!(p.contains("Retry the upload"), "{p}");
}

/// The PreCompact instructions (#129) carry each item's current state, so
/// the summary does not rebuild it from a delivery and the changes after
/// it (#128); after the compaction the conversation has none of them.
#[test]
fn the_compaction_gets_the_current_state_of_what_the_conversation_has() {
    use nomd_core::render::History;
    let mut s = store();
    let id = item(
        &mut s,
        Kind::Task,
        "Retry the upload",
        Some("the body"),
        &[],
    );
    let untouched = item(&mut s, Kind::Task, "Never mentioned", None, &[]);
    s.start_session(Some("a")).unwrap();
    assert!(
        s.compact_instructions().unwrap().is_none(),
        "nothing given yet"
    );
    let text = s.show_text(id, History::Hidden, false).unwrap();
    pull(&mut s, id, "MCP show", &text);
    s.start_session(Some("b")).unwrap();
    done(&mut s, id).unwrap();
    s.start_session(Some("a")).unwrap();
    let mine = item(&mut s, Kind::Note, "Found on the way", None, &[]);

    let c = s.compact_instructions().unwrap().unwrap();
    assert!(c.contains("do not rebuild an item"), "{c}");
    let line = c.lines().find(|l| l.contains("Retry the upload")).unwrap();
    assert!(line.contains("done"), "current state: {line}");
    assert!(c.contains(&format!("#{mine}")), "written here: {c}");
    assert!(
        !c.contains("Never mentioned") && !c.contains(&format!("#{untouched} ")),
        "{c}"
    );
    assert!(!c.contains("the body"), "no bodies: {c}");
    // Most recent first.
    assert!(
        c.find("Found on the way").unwrap() < c.find("Retry the upload").unwrap(),
        "{c}"
    );

    compact(&mut s);
    assert!(s.compact_instructions().unwrap().is_none());
}

//! The search, and the items and rules close in words to a new one: already
//! recorded, related, contradicted, cited with no link.

use super::*;

#[test]
fn search_is_accent_insensitive_and_follows_updates() {
    let mut s = store();
    let mut n = NewItem::new(Kind::Decision, "Configuração do banco");
    n.body = Some("Usar WAL e busy_timeout".into());
    let a = s.create_item(n).unwrap();
    task(&mut s, "outra coisa");

    let hits = s.search("configuracao", 10).unwrap();
    assert_eq!(hits.iter().map(|i| i.id).collect::<Vec<_>>(), vec![a]);

    assert_eq!(s.search("wal", 10).unwrap().len(), 1);
    assert!(s.search("::", 10).unwrap().is_empty());

    s.update_item(
        a,
        ItemPatch {
            title: Some("Esquema do SQLite".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s.search("configuração", 10).unwrap().is_empty());
    assert_eq!(s.search("esquema", 10).unwrap().len(), 1);

    // The index holds normalized stems, so raw queries go through the same
    // normalization.
    let ok: String = s
        .connection()
        .query_row(
            "SELECT 'ok' FROM items_fts WHERE items_fts MATCH ?1",
            [nomd_core::search::search_text("esquema")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ok, "ok");
    s.connection()
        .execute(
            "INSERT INTO items_fts(items_fts) VALUES ('integrity-check')",
            [],
        )
        .unwrap();
}

/// The candidates for "already recorded" (#237): live items of the same
/// kind that share enough words.
#[test]
fn similar_items_are_live_items_of_the_kind_close_in_words() {
    let mut s = store();
    let a = s
        .create_item(NewItem::new(Kind::Task, "Retry the upload on 503 errors"))
        .unwrap();
    let done = s
        .create_item(NewItem::new(
            Kind::Task,
            "Retry the upload on 503 errors, the first time",
        ))
        .unwrap();
    let bug = s
        .create_item(NewItem::new(Kind::Bug, "Upload retry on 503 errors loops"))
        .unwrap();
    let far = s
        .create_item(NewItem::new(Kind::Task, "Write the upload docs"))
        .unwrap();
    s.set_status(done, Status::Discarded, None).unwrap();
    let found = |kind, title: &str, exclude| -> Vec<i64> {
        s.similar_items(kind, title, Some("retry the upload"), exclude, 5)
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect()
    };
    assert_eq!(
        found(Kind::Task, "Uploads that get 503 errors are retried", None),
        [a]
    );
    assert_eq!(
        found(
            Kind::Task,
            "Uploads that get 503 errors are retried",
            Some(a)
        ),
        Vec::<i64>::new()
    );
    assert_eq!(
        found(Kind::Bug, "Uploads that get 503 errors are retried", None),
        [bug]
    );
    let _ = far;
}

/// Candidates for a related link (#238): any kind, done work too, never
/// what was discarded.
#[test]
fn related_items_are_of_any_kind_done_ones_too() {
    let mut s = store();
    let task = s
        .create_item(NewItem::new(Kind::Task, "Retry the upload on 503 errors"))
        .unwrap();
    let decision = s
        .create_item(NewItem::new(
            Kind::Decision,
            "Uploads retry 503 errors three times",
        ))
        .unwrap();
    let dropped = s
        .create_item(NewItem::new(Kind::Note, "Upload 503 errors retry log"))
        .unwrap();
    s.set_status(dropped, Status::Discarded, None).unwrap();
    s.start_item(task, "test").unwrap();
    s.finish_item(task, Some("retried"), Some(&nothing()))
        .unwrap();
    let mut found: Vec<i64> = s
        .related_items("Upload retry loops on 503 errors", None, None, 6)
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    found.sort_unstable();
    assert_eq!(found, [task, decision]);
    // The done task is no candidate for the same item.
    assert!(
        s.similar_items(
            Kind::Task,
            "Upload retry loops on 503 errors",
            None,
            None,
            6
        )
        .unwrap()
        .is_empty()
    );
}

/// What a new decision may contradict (#494): live decisions and notes,
/// and active rules, that share enough words.
#[test]
fn conflict_candidates_are_live_decisions_notes_and_rules() {
    let mut s = store();
    let decision = s
        .create_item(NewItem::new(
            Kind::Decision,
            "Uploads retry 503 errors three times",
        ))
        .unwrap();
    let note = s
        .create_item(NewItem::new(
            Kind::Note,
            "Upload 503 errors seen twice a day",
        ))
        .unwrap();
    let task = s
        .create_item(NewItem::new(Kind::Task, "Retry the upload on 503 errors"))
        .unwrap();
    let dropped = s
        .create_item(NewItem::new(
            Kind::Decision,
            "Uploads never retry 503 errors",
        ))
        .unwrap();
    s.set_status(dropped, Status::Discarded, None).unwrap();
    let mut found: Vec<i64> = s
        .conflict_items(
            &[Kind::Decision, Kind::Note],
            "Uploads retry 503 errors once",
            None,
            None,
            6,
        )
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    found.sort_unstable();
    assert_eq!(found, [decision, note]);
    let _ = task;
    assert_eq!(
        s.conflict_items(
            &[Kind::Decision, Kind::Note],
            "Uploads retry 503 errors once",
            None,
            Some(note),
            6
        )
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect::<Vec<_>>(),
        [decision]
    );

    let close = s
        .create_rule(
            "project",
            "Uploads that get 503 errors are never retried",
            true,
        )
        .unwrap();
    let off = s
        .create_rule("project", "Upload 503 errors go to the retry queue", false)
        .unwrap();
    s.set_rule_active(off, false).unwrap();
    s.create_rule("project", "Commit after the tests pass", true)
        .unwrap();
    let rules: Vec<i64> = s
        .conflict_rules("Uploads retry 503 errors once", None, 3)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(rules, [close]);
    assert!(s.conflict_rules("", None, 3).unwrap().is_empty());
}

/// What a text cites as `#N` with no link (#239).
#[test]
fn unlinked_citations_are_the_new_ones_with_no_tie() {
    let mut s = store();
    let parent = s.create_item(NewItem::new(Kind::Task, "Parent")).unwrap();
    let decision = s
        .create_item(NewItem::new(Kind::Decision, "Retry three times"))
        .unwrap();
    let linked = s
        .create_item(NewItem::new(Kind::Note, "Seen twice"))
        .unwrap();
    let dropped = s.create_item(NewItem::new(Kind::Note, "Old")).unwrap();
    s.set_status(dropped, Status::Discarded, None).unwrap();
    let mut new = NewItem::new(Kind::Bug, "Upload loops");
    new.parent_id = Some(parent);
    let id = s.create_item(new).unwrap();
    s.link(id, LinkKind::Related, linked).unwrap();
    let text = format!(
        "Breaks #{decision} (see #{linked}, #{dropped}, #{parent}, #{id}, #999); #{decision} again"
    );
    let ids = |before: &str| -> Vec<i64> {
        s.unlinked_citations(id, &text, before)
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect()
    };
    assert_eq!(ids(""), [decision]);
    // Already cited before the write: no news.
    assert!(ids(&format!("as #{decision} says")).is_empty());
    // A child cited by its parent is tied already.
    let back: Vec<i64> = s
        .unlinked_citations(parent, &format!("#{id}"), "")
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert!(back.is_empty());
}

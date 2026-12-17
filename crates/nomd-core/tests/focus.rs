//! #167: the to-do list filtered by topic, and a worktree's focus.

use nomd_core::context::{DEFAULT_COUNTER, START_BUDGET};
use nomd_core::topics::{NewTopic, NoJudge};
use nomd_core::{Actor, Kind, NewItem, Store, render};

fn actor(worktree: &str) -> Actor {
    Actor {
        worktree: Some(worktree.to_owned()),
        ..Actor::default()
    }
}

fn topic(s: &mut Store, name: &str, description: &str) {
    let seen = s.list_topics().unwrap().0;
    s.create_topic(
        NewTopic {
            name: name.into(),
            description: description.into(),
            seen_version: Some(seen),
            ..Default::default()
        },
        &NoJudge,
    )
    .unwrap();
}

fn item(s: &mut Store, title: &str, tags: &[&str]) -> i64 {
    let mut new = NewItem::new(Kind::Task, title);
    new.tags = tags.iter().map(|t| (*t).to_owned()).collect();
    s.create_item(new).unwrap()
}

fn ids(v: &nomd_core::TodoView) -> Vec<i64> {
    v.items.iter().map(|i| i.id).collect()
}

#[test]
fn todo_by_topic_and_focus_per_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    topic(
        &mut s,
        "parser",
        "Lexer, parser and syntax errors of the input",
    );
    topic(
        &mut s,
        "cli",
        "Command line flags, exit codes and terminal output",
    );
    let p = item(&mut s, "Fix the lexer", &["parser"]);
    let c = item(&mut s, "Add --json", &["cli"]);
    let both = item(&mut s, "Parse the flags", &["parser", "cli"]);
    let none = item(&mut s, "Write the README", &[]);

    // By topic: any of them, or every one.
    assert_eq!(
        ids(&s.todo_view(&["parser".into()], false, false).unwrap()),
        vec![p, both]
    );
    assert_eq!(
        ids(&s
            .todo_view(&["parser".into(), "cli".into()], true, false)
            .unwrap()),
        vec![both]
    );
    assert!(s.todo_view(&["nope".into()], false, false).is_err());

    // No focus: everything.
    assert_eq!(
        ids(&s.todo_view(&[], false, false).unwrap()),
        vec![p, c, both, none]
    );

    // The focus of this worktree.
    assert_eq!(s.set_focus(&["cli".into()]).unwrap(), vec!["cli"]);
    let v = s.todo_view(&[], false, false).unwrap();
    assert_eq!((ids(&v), v.outside), (vec![c, both], 2));
    let text = render::todo_view(&v, Some(1));
    assert!(text.starts_with("focus: cli\n"), "{text}");
    assert!(text.contains("... and 1 more\n"), "{text}");
    assert!(
        text.ends_with("outside the focus: 2 more (todo with all topics lists them)\n"),
        "{text}"
    );
    // Past it, or with explicit topics.
    assert_eq!(ids(&s.todo_view(&[], false, true).unwrap()).len(), 4);
    assert_eq!(
        ids(&s.todo_view(&["parser".into()], false, false).unwrap()),
        vec![p, both]
    );

    // The start of a session says it, counting what the focus left out from
    // the same read of the list as what it kept (#417; with another session
    // changing the list between reads: the unit test in context.rs).
    let (view, total) = s.start_todo().unwrap();
    assert_eq!(
        (ids(&view), total, view.focus.clone(), view.outside),
        (vec![c, both], 2, vec!["cli".to_owned()], 2)
    );
    let start = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(
        start.contains("todo in this worktree's focus: cli"),
        "{start}"
    );
    assert!(start.contains("outside the focus: 2 more"), "{start}");
    assert!(!start.contains("Fix the lexer"), "{start}");

    // The focus that leaves an item out of the list (#625): this
    // worktree's, with none of its topics; none for one with them.
    let here = |s: &Store, id| s.focus_leaving_out(id).unwrap();
    assert_eq!(here(&s, p), vec![(None, vec!["cli".to_owned()])]);
    assert_eq!(here(&s, none), vec![(None, vec!["cli".to_owned()])]);
    assert!(here(&s, both).is_empty() && here(&s, c).is_empty());

    // Another worktree has its own (none); from it, this one's is named
    // by its root.
    drop(s);
    let mut other = Store::open(&db, actor("/repo/feature")).unwrap();
    assert!(other.focus().unwrap().is_empty());
    assert_eq!(ids(&other.todo_view(&[], false, false).unwrap()).len(), 4);
    assert_eq!(
        here(&other, p),
        vec![(Some("/repo/main".to_owned()), vec!["cli".to_owned()])]
    );
    // With a focus of its own, it comes first.
    other.set_focus(&["parser".into()]).unwrap();
    assert_eq!(
        here(&other, none),
        vec![
            (None, vec!["parser".to_owned()]),
            (Some("/repo/main".to_owned()), vec!["cli".to_owned()])
        ]
    );
    assert!(here(&other, both).is_empty());
    other.set_focus(&[]).unwrap();
    drop(other);

    // Cleared.
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    assert!(s.set_focus(&[]).unwrap().is_empty());
    assert!(s.focus().unwrap().is_empty());
    assert!(s.set_focus(&["nope".into()]).is_err());
}

/// A topic merged into another stays in a focus as the one it went into
/// (#625): the focus keeps the names it was set with, the merge leaves the
/// old name as an alias, and `focus`, `todo_view` and `focus_leaving_out`
/// resolve it, each topic once. Only once that alias is removed too is
/// the old name dropped from the focus.
#[test]
fn a_merged_topic_in_a_focus_reads_as_the_one_it_went_into() {
    use nomd_core::topics::TopicPatch;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    topic(&mut s, "parser", "Parser and syntax errors of the input");
    topic(
        &mut s,
        "cli",
        "Command line flags, exit codes and terminal output",
    );
    topic(&mut s, "lexer", "Tokens and the scanner of the source text");
    let p = item(&mut s, "Fix the parser", &["parser"]);
    let l = item(&mut s, "Fix the lexer", &["lexer"]);
    let c = item(&mut s, "Add --json", &["cli"]);
    s.set_focus(&["cli".into(), "lexer".into()]).unwrap();
    drop(s);
    let mut other = Store::open(&db, actor("/repo/feature")).unwrap();
    other.set_focus(&["lexer".into(), "parser".into()]).unwrap();
    drop(other);

    // Before the merge: this worktree leaves out the parser's item, the
    // other one the cli's.
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    let here = |s: &Store, id| s.focus_leaving_out(id).unwrap();
    let feature = |topics: &[&str]| {
        vec![(
            Some("/repo/feature".to_owned()),
            topics.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>(),
        )]
    };
    assert_eq!(
        here(&s, p),
        vec![(None, vec!["cli".to_owned(), "lexer".to_owned()])]
    );
    assert_eq!(here(&s, c), feature(&["lexer", "parser"]));
    assert!(here(&s, l).is_empty());

    // lexer goes into parser: in each focus it reads as parser, once, and
    // the parser's items are no longer left out here.
    s.merge_topic("lexer", "parser").unwrap();
    assert_eq!(s.focus().unwrap(), vec!["cli", "parser"]);
    let v = s.todo_view(&[], false, false).unwrap();
    assert_eq!((ids(&v), v.outside), (vec![p, l, c], 0));
    assert!(here(&s, p).is_empty() && here(&s, l).is_empty());
    assert_eq!(here(&s, c), feature(&["parser"]));
    drop(s);
    let other = Store::open(&db, actor("/repo/feature")).unwrap();
    assert_eq!(other.focus().unwrap(), vec!["parser"]);
    drop(other);

    // lexer, removed as an alias of parser, no longer names a topic: this
    // worktree's focus drops it, and leaves the parser's items out again.
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    s.update_topic(
        "parser",
        TopicPatch {
            remove_aliases: vec!["lexer".into()],
            ..Default::default()
        },
        &NoJudge,
    )
    .unwrap();
    assert_eq!(s.focus().unwrap(), vec!["cli"]);
    let v = s.todo_view(&[], false, false).unwrap();
    assert_eq!((ids(&v), v.outside), (vec![c], 2));
    assert_eq!(here(&s, p), vec![(None, vec!["cli".to_owned()])]);
    assert_eq!(here(&s, c), feature(&["parser"]));
}

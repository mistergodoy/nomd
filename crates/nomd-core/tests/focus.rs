//! #167: the to-do list filtered by topic, and a worktree's focus.

mod common;

use common::{add_tag, remove_tag};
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

/// What `start` without an id takes (#635, its review): the first item
/// of the list `todo` shows with the same options, at each start, and
/// never one the list leaves out (waiting on a blocker, or with open work
/// under it): by any of the topics, by every one, by a topic over the
/// focus, by the focus, past it and with none. Once what they wait on is
/// done, those come first.
#[test]
fn start_takes_the_first_of_the_list_todo_shows() {
    use nomd_core::{Kept, LinkKind};

    struct Case {
        tags: &'static [&'static str],
        all_tags: bool,
        all_topics: bool,
        focus: &'static [&'static str],
    }
    let case = |tags, all_tags, all_topics, focus| Case {
        tags,
        all_tags,
        all_topics,
        focus,
    };
    let nothing = || Some(Kept::Nothing("nothing to keep in a test".into()));
    let new = |kind, title: &str, tags: &[&str], priority| NewItem {
        priority,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        ..NewItem::new(kind, title)
    };
    for c in [
        case(&["parser"], false, false, &[]),
        case(&["parser", "cli"], false, false, &[]),
        case(&["parser", "cli"], true, false, &[]),
        case(&["cli"], false, false, &["parser"]),
        case(&[], false, false, &["cli"]),
        case(&[], false, true, &["cli"]),
        case(&[], false, false, &[]),
    ] {
        let what = format!(
            "tags {:?}, all_tags {}, all_topics {}, focus {:?}",
            c.tags, c.all_tags, c.all_topics, c.focus
        );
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
        // The most urgent two, of both topics, wait: one on a blocker,
        // the other on open work under it.
        let blocker = s
            .create_item(new(Kind::Task, "Pick the grammar", &["cli"], 3))
            .unwrap();
        let blocked = s
            .create_item(new(Kind::Bug, "Parse the flags", &["parser", "cli"], 0))
            .unwrap();
        s.link(blocker, LinkKind::Blocks, blocked).unwrap();
        let parent = s
            .create_item(new(Kind::Task, "Report errors", &["parser", "cli"], 0))
            .unwrap();
        let child = s
            .create_item(NewItem {
                parent_id: Some(parent),
                ..new(Kind::Task, "Report the column", &[], 1)
            })
            .unwrap();
        let p = s
            .create_item(new(Kind::Task, "Fix the lexer", &["parser"], 1))
            .unwrap();
        let cl = s
            .create_item(new(Kind::Debt, "Add --json", &["cli"], 2))
            .unwrap();
        let both = s
            .create_item(new(Kind::Task, "Print the tree", &["parser", "cli"], 2))
            .unwrap();
        let focus: Vec<String> = c.focus.iter().map(|t| (*t).to_owned()).collect();
        s.set_focus(&focus).unwrap();
        let tags: Vec<String> = c.tags.iter().map(|t| (*t).to_owned()).collect();

        // Each start takes the first of the list as todo shows it then,
        // until it is empty.
        let mut starts = 0;
        let mut drain = |s: &mut Store| {
            let mut taken = Vec::new();
            loop {
                let first = ids(&s.todo_view(&tags, c.all_tags, c.all_topics).unwrap())
                    .first()
                    .copied();
                starts += 1;
                let holder = format!("session-{starts}");
                let got = s.start_next(&holder, &tags, c.all_tags, c.all_topics);
                match first {
                    Some(first) => {
                        assert_eq!(got.unwrap(), first, "{what}");
                        taken.push(first);
                    }
                    None => {
                        let e = got.unwrap_err().to_string();
                        assert!(e.starts_with("nothing to do"), "{what}: {e}");
                        return taken;
                    }
                }
            }
        };
        let want = match (c.tags, c.all_tags, c.all_topics, c.focus) {
            (["parser"], ..) => vec![p, both],
            ([_, _], false, ..) => vec![p, cl, both, blocker],
            ([_, _], true, ..) => vec![both],
            (["cli"], ..) | ([], _, false, ["cli"]) => vec![cl, both, blocker],
            _ => vec![child, p, cl, both, blocker],
        };
        assert_eq!(drain(&mut s), want, "{what}");

        // What they waited on done, the two come in, the bug first.
        for id in [blocker, child] {
            if !want.contains(&id) {
                s.start_item(id, "session-0").unwrap();
            }
            s.finish_item(id, Some("done in a test"), nothing().as_ref())
                .unwrap();
        }
        assert_eq!(drain(&mut s), vec![blocked, parent], "{what}");
    }
}

/// Sessions that start at once, each on its own connection, until the
/// list is empty (review of #635): the list is read and its first item
/// claimed in one write transaction, so each item is taken once and no
/// session is refused while the list still has one. The same for two
/// reviewers taking work in review.
///
/// On a loaded disk, a session may wait its whole busy timeout (5 s) while
/// the other one, writing in a loop, takes the lock again each time (#812):
/// SQLite tries for a lock, it does not queue for it. That refusal says
/// nothing of the list, and the session tries again. One that comes before
/// the timeout did not wait for the lock (a read that became a write), and
/// is a failure.
#[test]
fn sessions_starting_at_once_take_each_item_once() {
    use nomd_core::Kept;
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};

    // Under the 5 s of the busy timeout.
    const WAITED: Duration = Duration::from_secs(4);
    const GIVE_UP: Duration = Duration::from_secs(120);

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    topic(
        &mut s,
        "parser",
        "Lexer, parser and syntax errors of the input",
    );
    let todo: Vec<i64> = (0..16)
        .map(|n| item(&mut s, &format!("Task {n}"), &["parser"]))
        .collect();
    let review: Vec<i64> = (0..8)
        .map(|n| {
            let id = item(&mut s, &format!("Reviewed {n}"), &["parser"]);
            s.start_item(id, "session-9").unwrap();
            s.submit_review(
                id,
                Some("done in a test"),
                Some(&Kept::Nothing("nothing to keep in a test".into())),
            )
            .unwrap();
            id
        })
        .collect();
    drop(s);

    for (reviewing, all) in [(false, todo), (true, review)] {
        let barrier = Arc::new(Barrier::new(2));
        let sessions: Vec<_> = (1..=2)
            .map(|n| {
                let db = db.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
                    let holder = format!("session-{n}");
                    let parser = vec!["parser".to_owned()];
                    let mut taken = Vec::new();
                    barrier.wait();
                    let began = Instant::now();
                    loop {
                        let asked = Instant::now();
                        let got = if reviewing {
                            s.start_next_review(&holder, &parser, false)
                        } else {
                            s.start_next(&holder, &parser, false, false)
                        };
                        match got {
                            Ok(id) => taken.push(id),
                            Err(e) => {
                                let e = e.to_string();
                                let waited = asked.elapsed();
                                if e.contains("database is locked")
                                    && waited >= WAITED
                                    && began.elapsed() < GIVE_UP
                                {
                                    continue;
                                }
                                return (taken, format!("{e} (after {waited:?})"));
                            }
                        }
                    }
                })
            })
            .collect();
        let mut taken = Vec::new();
        for session in sessions {
            let (ids, refusal) = session.join().unwrap();
            let empty = if reviewing {
                "nothing to review"
            } else {
                "nothing to do"
            };
            assert!(refusal.starts_with(empty), "{refusal}");
            taken.extend(ids);
        }
        taken.sort_unstable();
        assert_eq!(taken, all, "reviewing: {reviewing}");
    }
}

#[test]
fn items_that_enter_a_topic() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut s = Store::open(&db, actor("/repo/main")).unwrap();
    topic(&mut s, "parser", "Lexer, parser and syntax errors");
    topic(&mut s, "cli", "Command line flags and terminal output");
    let old = item(&mut s, "Already there", &["parser"]);
    let start = s.event_mark().unwrap();
    let entered = |s: &Store, topics: &[&str], after: i64| -> Vec<i64> {
        let topics: Vec<String> = topics.iter().map(|t| (*t).to_owned()).collect();
        s.entered_topics(&topics, after, s.event_mark().unwrap())
            .unwrap()
            .into_iter()
            .map(|(_, i)| i.id)
            .collect()
    };
    assert_eq!(entered(&s, &["parser"], start), Vec::<i64>::new());

    // Created in it, tagged later; one of another topic, or taken out
    // since, does not come, nor does another change of an item in it.
    let new = item(&mut s, "Fix the lexer", &["parser", "cli"]);
    let later = item(&mut s, "Add --json", &["cli"]);
    let gone = item(&mut s, "Wrong topic", &["parser"]);
    remove_tag(&mut s, gone, "parser").unwrap();
    s.set_status(old, nomd_core::Status::InProgress, None)
        .unwrap();
    assert_eq!(entered(&s, &["parser"], start), [new]);
    add_tag(&mut s, later, "parser").unwrap();
    assert_eq!(entered(&s, &["parser"], start), [new, later]);
    assert_eq!(
        entered(&s, &["parser", "cli"], start),
        [new, later],
        "each once"
    );

    // The event it comes with is where the next look goes on from.
    let first = s
        .entered_topics(&["parser".into()], start, s.event_mark().unwrap())
        .unwrap()[0]
        .0;
    assert_eq!(entered(&s, &["parser"], first), [later]);

    // In a session, not what its own conversation tagged; its subagent's
    // and another session's come.
    let mark = s.event_mark().unwrap();
    s.start_session(Some("one")).unwrap();
    item(&mut s, "Mine", &["cli"]);
    s.set_agent(Some("kid".into()));
    let kids = item(&mut s, "My subagent's", &["cli"]);
    s.set_agent(None);
    let mut other = Store::open(&db, actor("/repo/main")).unwrap();
    other.start_session(Some("two")).unwrap();
    let theirs = item(&mut other, "Another session's", &["cli"]);
    assert_eq!(entered(&s, &["cli"], mark), [kids, theirs]);
}

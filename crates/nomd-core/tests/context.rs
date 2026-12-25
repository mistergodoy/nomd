mod common;

use nomd_core::context::{
    CharRatio, DEFAULT_COUNTER, GUIDE, HookLimit, LEFT_OUT_IDS, PROMPT_BUDGET, RelevanceAsk,
    RelevanceJudge, START_BUDGET, START_CHARS, Shell, TokenCounter, utf16_len,
};
use nomd_core::{Actor, ItemPatch, Kind, LinkKind, NewItem, RefKind, Status, Store};

/// Closes work as the rules ask (#229): through in_progress, with a
/// summary.
fn done(s: &mut Store, id: i64) -> nomd_core::Result<()> {
    let i = s.get_item(id)?;
    if i.kind.is_work() && i.status != nomd_core::Status::InProgress {
        s.set_status(id, nomd_core::Status::InProgress, None)?;
    }
    s.finish_item(
        id,
        Some("done in a test"),
        Some(&nomd_core::Kept::Nothing(
            "nothing to keep in a test".into(),
        )),
    )
}

fn store() -> Store {
    Store::open_in_memory(Actor {
        session_id: None,
        agent: None,
        branch: Some("main".into()),
        worktree: Some("/repo".into()),
    })
    .unwrap()
}

fn item(s: &mut Store, kind: Kind, title: &str, body: Option<&str>, files: &[&str]) -> i64 {
    let mut n = NewItem::new(kind, title);
    n.body = body.map(str::to_owned);
    n.refs = files
        .iter()
        .map(|f| (RefKind::File, (*f).to_owned()))
        .collect();
    s.create_item(n).unwrap()
}

fn prompt(s: &mut Store, text: &str) -> String {
    s.context_prompt(text, &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text
}

/// Pretend everything injected so far happened long ago, so that any
/// change made "now" counts as newer (timestamps have 1 s resolution).
fn age_injections(s: &Store) {
    s.connection()
        .execute("UPDATE injections SET at = '2000-01-01T00:00:00Z'", [])
        .unwrap();
}

#[test]
fn start_brings_rules_handoff_and_work_in_progress_once() {
    let mut s = store();
    s.create_rule("project", "Always answer in Portuguese", true)
        .unwrap();
    s.create_rule("project", "Not an always rule", false)
        .unwrap();
    let wip = item(
        &mut s,
        Kind::Task,
        "Hook installer",
        Some("writes settings.local.json"),
        &[],
    );
    s.set_status(wip, Status::InProgress, None).unwrap();
    let p0 = item(&mut s, Kind::Bug, "Crash on empty prompt", None, &[]);
    s.update_item(
        p0,
        ItemPatch {
            priority: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    item(&mut s, Kind::Task, "Low priority chore", None, &[]);
    let waiting = item(&mut s, Kind::Task, "Waiting for the API key", None, &[]);
    s.set_status(waiting, Status::Blocked, Some("the vendor"))
        .unwrap();
    s.start_session(Some("old")).unwrap();
    s.record_session("did the parser", "write the hooks")
        .unwrap();

    s.start_session(Some("new")).unwrap();
    let c = s.context_start(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    let t = &c.text;
    assert!(t.contains("Always answer in Portuguese"), "{t}");
    // A rule that is not `always`: one line in the index, not given (#170).
    assert!(
        t.contains("## other rules (the start of each: list_rules for the whole text; a message about one brings it)\nR2 (project): Not an always rule\n"),
        "{t}"
    );
    let rule_title_only: bool = s
        .connection()
        .query_row(
            "SELECT title_only FROM injections WHERE target_type = 'rule' AND target_id = 2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(rule_title_only);
    assert!(t.contains("next: write the hooks"), "{t}");
    // Items in progress, waiting and to do: the title line only (#92).
    assert!(t.contains("Hook installer"), "{t}");
    assert!(!t.contains("writes settings.local.json"), "{t}");
    assert!(t.contains("Waiting for the API key"), "{t}");
    assert!(t.contains("Crash on empty prompt"), "{t}");
    // Fewer than five to do: all of them, P2 included (#95).
    assert!(t.contains("## todo (titles of all 2)"), "{t}");
    assert!(t.contains("Low priority chore"), "{t}");
    assert!(!t.contains("did not fit the budget"), "{t}");
    assert_eq!(c.injected, 2, "rule and handoff in full");

    // The title lines are recorded with exactly what went in.
    let (title_only, text): (bool, String) = s
        .connection()
        .query_row(
            "SELECT title_only, text FROM injections WHERE target_type = 'item' AND target_id = ?1",
            [wip],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(title_only);
    // With how long it has been in progress (#119).
    assert!(
        text.starts_with(&format!("#{wip}"))
            && text.contains("Hook installer  [claimed by cli]  (since 20")
            && text.ends_with(", under an hour)\n"),
        "{text}"
    );

    // A title line does not count as given: a message about the item
    // still brings its body.
    let p = prompt(&mut s, &format!("continue #{wip}"));
    assert!(p.contains("writes settings.local.json"), "{p}");

    // A resume in the same epoch: nothing is repeated, the title lines
    // included (the conversation still has them).
    let again = s.context_resume(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    assert!(again.text.is_empty(), "{}", again.text);

    // After a compaction everything comes back.
    s.reset_context().unwrap();
    let after = s.context_start(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    assert!(after.text.contains("Always answer"), "{}", after.text);
    assert!(after.text.contains("Hook installer"), "{}", after.text);
}

fn with_priority(s: &mut Store, title: &str, priority: u8) -> i64 {
    let id = item(s, Kind::Task, title, None, &[]);
    s.update_item(
        id,
        ItemPatch {
            priority: Some(priority),
            ..Default::default()
        },
    )
    .unwrap();
    id
}

#[test]
fn start_brings_the_first_five_to_do_titles_and_says_of_how_many() {
    // #95: at least five, most urgent first, then oldest.
    let mut s = store();
    with_priority(&mut s, "Old P3 cleanup", 3);
    for n in ["first", "second", "third", "fourth"] {
        with_priority(&mut s, &format!("P2 {n}"), 2);
    }
    with_priority(&mut s, "Urgent P1", 1);
    with_priority(&mut s, "Fire P0", 0);
    s.start_session(Some("a")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(
        t.contains(
            "## todo (titles of the 5/7 most relevant: most urgent, then oldest; \
             call todo for the rest)"
        ),
        "{t}"
    );
    let order: Vec<usize> = ["Fire P0", "Urgent P1", "P2 first", "P2 second", "P2 third"]
        .iter()
        .map(|title| {
            t.find(title)
                .unwrap_or_else(|| panic!("{title} missing: {t}"))
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{t}");
    assert!(!t.contains("P2 fourth"), "{t}");
    assert!(!t.contains("Old P3 cleanup"), "{t}");

    // More than five P0/P1: every one of them still comes.
    let mut s = store();
    for n in 0..7 {
        with_priority(&mut s, &format!("Urgent number {n}"), 1);
    }
    with_priority(&mut s, "Later P2", 2);
    s.start_session(Some("b")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(
        t.contains("## todo (titles of the 7/8 most relevant"),
        "{t}"
    );
    assert!(t.contains("Urgent number 6"), "{t}");
    assert!(!t.contains("Later P2"), "{t}");
}

#[test]
fn a_long_handoff_does_not_push_out_the_to_do_titles() {
    // #98: the handoff took the whole budget and the to-do list went
    // without a word. Now both come.
    let mut s = store();
    with_priority(&mut s, "Small thing to do", 2);
    s.start_session(Some("a")).unwrap();
    let long = "Did a long piece of work on the parser. ".repeat(30);
    s.record_session(&long, "Go on with the parser").unwrap();
    s.start_session(Some("b")).unwrap();
    // The guide counts against the budget too, and so does the titles'
    // room (#154): enough for the guide, the handoff and that room.
    let budget = 1200 + DEFAULT_COUNTER.tokens(&format!("{GUIDE}\n"));
    let t = s.context_start(budget, &DEFAULT_COUNTER).unwrap().text;
    assert!(
        t.contains("Go on with the parser"),
        "the handoff stays: {t}"
    );
    assert!(t.contains("## todo (titles of all 1)"), "{t}");
    assert!(t.contains("Small thing to do"), "{t}");

    // Past `START_TITLES_MIN_PERCENT`: the cut is said.
    for n in 0..30 {
        with_priority(&mut s, &format!("Urgent with a rather long title {n}"), 1);
    }
    s.start_session(Some("c")).unwrap();
    let t = s.context_start(budget, &DEFAULT_COUNTER).unwrap().text;
    assert!(t.contains("Go on with the parser"), "{t}");
    assert!(t.contains("to-do item(s): call todo to list them\n"), "{t}");
}

#[test]
fn title_lines_that_do_not_fit_are_counted_per_section_with_where_to_list_them() {
    // #310: one count for every title line sent the agent to `todo` for
    // rules, items in progress and items waiting on something outside,
    // which it does not list, and counted a line about several items as
    // one item. Six rules that are not `always`, one task, a small budget.
    let mut s = store();
    let long = "Words of a scoped instruction, long enough to fill its index line. ".repeat(3);
    let rules: Vec<i64> = (0..6)
        .map(|n| {
            s.create_rule("project", &format!("Rule {n}: {long}"), false)
                .unwrap()
        })
        .collect();
    item(&mut s, Kind::Task, "The only task", None, &[]);
    s.start_session(Some("a")).unwrap();
    let t = s.context_start(440, &DEFAULT_COUNTER).unwrap().text;
    let shown = rules
        .iter()
        .filter(|id| t.contains(&format!("R{id} (project): ")))
        .count();
    assert!(shown > 0 && shown < rules.len(), "{t}");
    assert!(
        t.contains(&format!(
            "Title lines that did not fit the budget:\n- {} other rule(s): list_rules has them\n",
            rules.len() - shown
        )),
        "{t}"
    );
    assert!(!t.contains("more item(s)"), "{t}");
    assert_eq!(
        t.contains("The only task"),
        !t.contains("- 1 to-do item(s): call todo to list them\n"),
        "{t}"
    );

    // Every section, nothing placed: each says how many of its own did not
    // fit and where they are listed; a line about several is named.
    let mut s = store();
    for (name, description) in [
        ("parser", "Lexer, parser and syntax errors of the input"),
        ("cli", "Command line flags, exit codes and terminal output"),
    ] {
        let seen = s.list_topics().unwrap().0;
        s.create_topic(
            nomd_core::topics::NewTopic {
                name: name.into(),
                description: description.into(),
                seen_version: Some(seen),
                ..Default::default()
            },
            &nomd_core::topics::NoJudge,
        )
        .unwrap();
    }
    let tagged = |s: &mut Store, title: &str, tag: &str| {
        let mut n = NewItem::new(Kind::Task, title);
        n.tags = vec![tag.to_owned()];
        s.create_item(n).unwrap()
    };
    for n in 0..2 {
        s.create_rule("project", &format!("Scoped rule {n}"), false)
            .unwrap();
    }
    let wip = tagged(&mut s, "Being done", "parser");
    s.set_status(wip, Status::InProgress, None).unwrap();
    let outside = tagged(&mut s, "Waiting for the vendor", "parser");
    s.set_status(outside, Status::Blocked, Some("the vendor"))
        .unwrap();
    tagged(&mut s, "Fix the lexer", "parser");
    tagged(&mut s, "Add --json", "cli");
    let blocker = tagged(&mut s, "Test the grammar", "parser");
    let after = tagged(&mut s, "Write it up", "parser");
    s.link(blocker, LinkKind::Blocks, after).unwrap();
    s.set_focus(&["parser".into()]).unwrap();
    s.start_session(Some("b")).unwrap();
    let t = s.context_start(1, &DEFAULT_COUNTER).unwrap().text;
    assert!(
        t.ends_with(
            "## left out\n\
             Title lines that did not fit the budget:\n\
             - 2 other rule(s): list_rules has them\n\
             - 1 item(s) in progress: list_items with status in_progress lists them\n\
             - 1 item(s) waiting on something outside: list_items with status blocked lists them\n\
             - 2 to-do item(s): call todo to list them\n\
             - the line of the to-do items outside the focus: todo with all topics lists them\n\
             - the line of the items waiting on another item: todo ends with it\n"
        ),
        "{t}"
    );
    assert!(utf16_len(&t) <= START_CHARS, "{t}");
}

#[test]
fn prompt_selects_by_citation_path_and_text() {
    let mut s = store();
    let cited = item(&mut s, Kind::Task, "Old finished task", None, &[]);
    done(&mut s, cited).unwrap();
    let by_path = item(
        &mut s,
        Kind::Debt,
        "Store has no connection pool",
        None,
        &["crates/nomd-core/src/store.rs"],
    );
    let by_text = item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        Some("O banco fica no git-common-dir"),
        &[],
    );
    let unrelated = item(&mut s, Kind::Task, "Write the README", None, &[]);
    let closed = item(&mut s, Kind::Task, "Sessão antiga de worktree", None, &[]);
    done(&mut s, closed).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(
        &mut s,
        &format!("see #{cited}; change store.rs for the sessão em worktrees"),
    );
    assert!(
        t.contains("Old finished task"),
        "cited closed item comes: {t}"
    );
    assert!(t.contains("connection pool"), "path match: {t}");
    assert!(t.contains("Sessões compartilhadas"), "text match: {t}");
    assert!(t.contains("git-common-dir"), "body comes with it: {t}");
    assert!(!t.contains("README"), "{t}");
    assert!(
        !t.contains("Sessão antiga"),
        "closed task only when cited: {t}"
    );
    let _ = (by_path, by_text, unrelated);
}

#[test]
fn changed_files_and_path_rules() {
    let mut s = store();
    item(
        &mut s,
        Kind::Bug,
        "Parser drops BOM",
        None,
        &["src/parser/lex.rs"],
    );
    s.create_rule("src/parser/**", "Parser changes need a fuzz run", false)
        .unwrap();
    s.create_rule("docs/**", "Docs rule", false).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let changed = vec!["src/parser/lex.rs".to_owned()];
    let c = s
        .context_prompt("go on", &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    assert!(c.text.contains("Parser drops BOM"), "{}", c.text);
    let signals: Vec<(String, String)> = s
        .connection()
        .prepare(
            "SELECT target_type, signals FROM injections
              WHERE target_type <> 'text' ORDER BY target_type",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        signals,
        [
            ("item".to_owned(), "path_changed".to_owned()),
            ("rule".to_owned(), "path_changed".to_owned())
        ],
        "why each entry came is recorded"
    );
    assert!(c.text.contains("fuzz run"), "{}", c.text);
    assert!(!c.text.contains("Docs rule"), "{}", c.text);
}

/// #302: a path with line and column, as rustc, clippy and the tests write
/// it, is the file: the item that refers to it and the rule scoped to it
/// come.
#[test]
fn path_with_line_and_column_is_the_file() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Signals with points and a threshold",
        None,
        &["crates/nomd-core/src/context.rs"],
    );
    s.create_rule("**/*.rs", "Rust changes need clippy", false)
        .unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let c = s
        .context_prompt(
            "corrige o erro em crates/nomd-core/src/context.rs:1290:27",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap();
    assert!(c.text.contains("Signals with points"), "{}", c.text);
    assert!(c.text.contains("need clippy"), "{}", c.text);
    let signals: Vec<(String, String)> = s
        .connection()
        .prepare(
            "SELECT target_type, signals FROM injections
              WHERE target_type <> 'text' ORDER BY target_type",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        signals,
        [
            ("item".to_owned(), "path_in_prompt".to_owned()),
            ("rule".to_owned(), "path_in_prompt".to_owned())
        ]
    );
}

#[test]
fn blockers_and_parent_come_along() {
    let mut s = store();
    let epic = item(&mut s, Kind::Task, "Epic: hooks", None, &[]);
    let mut child = NewItem::new(Kind::Task, "Stop hook");
    child.parent_id = Some(epic);
    let child = s.create_item(child).unwrap();
    let blocker = item(&mut s, Kind::Task, "Decide session linking", None, &[]);
    s.link(blocker, LinkKind::Blocks, child).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(&mut s, &format!("work on #{child}"));
    assert!(t.contains("Epic: hooks"), "{t}");
    assert!(t.contains("Decide session linking"), "{t}");
}

#[test]
fn prompt_dedupes_until_the_item_changes_or_context_resets() {
    let mut s = store();
    let id = item(&mut s, Kind::Task, "Budget overflow index", None, &[]);
    // Created before the session: not by it.
    s.start_session(Some("a")).unwrap();
    let q = format!("#{id}");
    assert!(prompt(&mut s, &q).contains("Budget overflow"));
    assert_eq!(prompt(&mut s, &q), "", "already injected");

    // Changed by this session alone (#81): the agent made the change.
    age_injections(&s);
    s.claim(id, "session-1").unwrap();
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some("my own body".into())),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(prompt(&mut s, &q), "", "own change: not again");

    // Changed by another session: injected again, then deduped.
    s.start_session(Some("b")).unwrap();
    s.update_item(
        id,
        ItemPatch {
            body: Some(Some("now with a body".into())),
            ..Default::default()
        },
    )
    .unwrap();
    s.start_session(Some("a")).unwrap();
    assert!(
        prompt(&mut s, &q).contains("now with a body"),
        "changed: injected again"
    );
    assert_eq!(prompt(&mut s, &q), "");

    s.reset_context().unwrap();
    assert!(prompt(&mut s, &q).contains("Budget overflow"), "new epoch");
}

#[test]
fn what_the_session_created_is_not_given_back_to_it() {
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let mine = item(
        &mut s,
        Kind::Decision,
        "Weights stay until week 2",
        None,
        &[],
    );
    let q = format!("#{mine}");
    assert_eq!(prompt(&mut s, &q), "", "the agent wrote it");

    // Another session changes it: the agent no longer knows it as it is.
    s.start_session(Some("b")).unwrap();
    s.update_item(
        mine,
        ItemPatch {
            body: Some(Some("unless noise passes 50%".into())),
            ..Default::default()
        },
    )
    .unwrap();
    s.start_session(Some("a")).unwrap();
    assert!(prompt(&mut s, &q).contains("unless noise passes 50%"));

    // A compaction after the creation loses it too.
    let other = item(&mut s, Kind::Note, "Pilot started on Sunday", None, &[]);
    let q = format!("#{other}");
    assert_eq!(prompt(&mut s, &q), "");
    s.reset_context().unwrap();
    assert!(
        prompt(&mut s, &q).contains("Pilot started"),
        "after compaction"
    );
}

/// #717: an edited rule is found by its new text only, comes again to a
/// conversation that had the old one, and is refused, unchanged, where a
/// new rule would be.
#[test]
fn an_edited_rule_comes_again_with_its_new_text() {
    use nomd_core::{RulePatch, RuleTrigger};
    let text = |t: &str| RulePatch {
        text: Some(t.into()),
        ..RulePatch::default()
    };
    let mut s = store();
    let r = s
        .create_rule("project", "Deploy with the zebra script", true)
        .unwrap();
    s.start_session(Some("a")).unwrap();
    assert!(prompt(&mut s, "next step").contains("zebra script"));
    assert!(!prompt(&mut s, "next step").contains("zebra script"));

    s.start_session(Some("b")).unwrap();
    assert!(
        s.update_rule(r, text(" Deploy with the walrus script "))
            .unwrap()
    );
    assert!(
        !s.update_rule(r, text("Deploy with the walrus script"))
            .unwrap()
    );
    s.start_session(Some("a")).unwrap();
    let t = prompt(&mut s, "next step");
    assert!(t.contains("walrus script"), "changed by b: {t}");
    let found = |s: &Store, word: &str| -> i64 {
        s.connection()
            .query_row(
                "SELECT count(*) FROM rules_fts WHERE rules_fts MATCH ?1",
                [word],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!((found(&s, "zebra"), found(&s, "walrus")), (0, 1));

    // Too long to come before its command: refused, and nothing written.
    s.set_rule_triggers(r, &[RuleTrigger::Command("git tag*".into())])
        .unwrap();
    let err = s.update_rule(r, text(&"long text ".repeat(2000)));
    assert!(
        err.unwrap_err()
            .to_string()
            .contains("never come whole before the command")
    );
    assert!(s.update_rule(r, text("  ")).is_err());
    assert!(s.update_rule(99, text("x")).is_err());
    assert_eq!(
        s.list_rules(true).unwrap()[0].text,
        "Deploy with the walrus script"
    );
}

#[test]
fn a_rule_the_session_wrote_is_not_given_back_to_it() {
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let r = s
        .create_rule("project", "Commit without asking once CI is green", true)
        .unwrap();
    let t = prompt(&mut s, "next step");
    assert!(
        !t.contains("Commit without asking"),
        "the agent wrote it: {t}"
    );

    // Another session switches it off and on: news to the first one.
    s.start_session(Some("b")).unwrap();
    s.set_rule_active(r, false).unwrap();
    s.set_rule_active(r, true).unwrap();
    s.start_session(Some("a")).unwrap();
    let t = prompt(&mut s, "next step");
    assert!(t.contains("Commit without asking"), "changed by b: {t}");

    // Switched on by this session: it knows the rule as it is.
    s.set_rule_active(r, false).unwrap();
    s.reset_context().unwrap();
    s.set_rule_active(r, true).unwrap();
    s.connection()
        .execute(
            "UPDATE sessions SET context_reset_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    let t = prompt(&mut s, "next step");
    assert!(
        !t.contains("Commit without asking"),
        "switched on here: {t}"
    );

    // A compaction after the write brings it back.
    s.reset_context().unwrap();
    let t = prompt(&mut s, "next step");
    assert!(t.contains("Commit without asking"), "after compaction: {t}");
}

#[test]
fn what_does_not_fit_goes_to_the_index() {
    let mut s = store();
    let long = "x".repeat(500);
    let ids: Vec<i64> = (0..6)
        .map(|i| item(&mut s, Kind::Task, &format!("Item {i}"), Some(&long), &[]))
        .collect();
    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let q: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
    let c = s
        .context_prompt(&q.join(" "), &[], 300, &CharRatio(3.0))
        .unwrap();
    assert!(c.injected >= 1 && c.indexed >= 1, "{c:?}");
    assert!(c.text.contains("also relevant"), "{}", c.text);
    assert_eq!(c.injected + c.indexed, 6);

    // Indexed items were not recorded: they can still come in full later.
    let rest = s
        .context_prompt(&q.join(" "), &[], 100_000, &CharRatio(3.0))
        .unwrap();
    assert_eq!(rest.injected, c.indexed, "{}", rest.text);
}

#[test]
fn one_common_word_is_not_enough() {
    let mut s = store();
    item(&mut s, Kind::Note, "Migração do banco para WAL", None, &[]);
    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(
        &mut s,
        "qual o estado do banco de testes e da documentação?",
    );
    assert_eq!(t, "", "only 'banco' matches");
    let t = prompt(&mut s, "o banco está em WAL?");
    assert!(t.contains("Migração"), "{t}");
}

#[test]
fn one_name_in_the_title_is_enough() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "SQLite + FTS5 embutido, não PostgreSQL nem Dolt",
        Some("Arquivo único, sem servidor."),
        &[],
    );
    item(
        &mut s,
        Kind::Task,
        "README: pôr os números do piloto",
        Some("Já tem a comparação da busca com o PostgreSQL."),
        &[],
    );
    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = prompt(&mut s, "vamos trocar o banco para postgresql?");
    assert!(t.contains("não PostgreSQL"), "name in the title: {t}");
    assert!(!t.contains("README"), "name only in the body: {t}");
}

/// Items the search should not weigh against the ones it ranks: enough of
/// them that the terms of the tests below are rare (BM25 needs it).
fn filler(s: &mut Store) {
    for title in [
        "Write the README",
        "Pick a license",
        "Release notes for the first version",
        "Colors of the web page",
        "Time zone of the start line",
    ] {
        item(s, Kind::Task, title, None, &[]);
    }
}

#[test]
fn closed_work_does_not_set_the_bar_of_the_text_match() {
    // #249: what cannot enter uncited is left out of the search before the
    // ranking: it neither takes the candidates' places nor sets the best
    // score the ratios are measured against.
    let ask = "the upload retry backoff queue";
    for close in [
        |s: &mut Store, id| done(s, id).unwrap(),
        |s: &mut Store, id| s.set_status(id, Status::Discarded, None).unwrap(),
        |s: &mut Store, id| {
            done(s, id).unwrap();
            s.archive(id).unwrap()
        },
    ] {
        let mut s = store();
        filler(&mut s);
        let bug = item(
            &mut s,
            Kind::Bug,
            "Upload retry backoff queue fails",
            None,
            &[],
        );
        item(
            &mut s,
            Kind::Decision,
            "Transfers resume where they stopped",
            Some("An upload retry starts from the last chunk the server confirmed."),
            &[],
        );
        // No session yet: nothing is recorded as given.
        let t = prompt(&mut s, ask);
        assert!(t.contains("backoff queue fails"), "{t}");
        assert!(!t.contains("Transfers resume"), "far below the bug: {t}");

        close(&mut s, bug);
        s.ensure_session().unwrap();
        let t = prompt(&mut s, ask);
        assert!(!t.contains("backoff queue fails"), "{t}");
        assert!(
            t.contains("Transfers resume"),
            "the best that can enter: {t}"
        );
    }
}

#[test]
fn a_discarded_or_archived_decision_does_not_set_the_bar_of_a_claim() {
    // #249, the claim's side: among decisions and notes, the discarded and
    // archived ones are left out of the search before the ranking.
    for drop in [
        |s: &mut Store, id| s.set_status(id, Status::Discarded, None).unwrap(),
        |s: &mut Store, id| {
            s.set_status(id, Status::Discarded, None).unwrap();
            s.archive(id).unwrap()
        },
    ] {
        let mut s = store();
        filler(&mut s);
        let task = item(
            &mut s,
            Kind::Task,
            "Upload retry backoff queue",
            Some("Retries wait longer each time."),
            &[],
        );
        let old = item(
            &mut s,
            Kind::Decision,
            "Upload retry backoff queue in memory",
            Some("Retries wait longer each time, in a queue kept in memory."),
            &[],
        );
        let note = item(
            &mut s,
            Kind::Note,
            "Transfers resume where they stopped",
            Some("An upload retry starts from the last chunk the server confirmed."),
            &[],
        );
        let t = s
            .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
            .unwrap()
            .text;
        assert!(t.contains(&format!("#{old} ")), "{t}");
        assert!(
            !t.contains(&format!("#{note} ")),
            "far below the decision: {t}"
        );

        drop(&mut s, old);
        let t = s
            .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
            .unwrap()
            .text;
        assert!(!t.contains(&format!("#{old} ")), "{t}");
        assert!(
            t.contains(&format!("#{note} ")),
            "the best that can enter: {t}"
        );
    }
}

/// The signals' points recorded with the injection of item `id`.
fn score_and_signals(s: &Store, id: i64) -> (f64, String) {
    s.connection()
        .query_row(
            "SELECT score, signals FROM injections
              WHERE target_type = 'item' AND target_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn priority_and_work_in_progress_do_not_lift_an_item_past_the_threshold() {
    // #250: the bonuses only order. A text match below the threshold stays
    // out at P0 and in progress: the judge is not asked about it, it does
    // not enter, and its blocker does not come either.
    let ask = "the upload retry backoff queue";
    let mut s = store();
    filler(&mut s);
    let best = item(
        &mut s,
        Kind::Bug,
        "Upload retry backoff queue fails",
        None,
        &[],
    );
    let mut n = NewItem::new(Kind::Task, "Upload retry of chunks");
    n.body = Some("Chunks wait for a server answer per part".into());
    n.priority = 0;
    n.refs = vec![(RefKind::File, "src/chunks.rs".into())];
    let weak = s.create_item(n).unwrap();
    s.set_status(weak, Status::InProgress, None).unwrap();
    let blocker = item(&mut s, Kind::Task, "Pick the chunk size", None, &[]);
    s.link(blocker, LinkKind::Blocks, weak).unwrap();

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let judge = FakeJudge::new(&[format!("#{best}"), format!("#{weak}")], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    assert!(ctx.text.contains("backoff queue fails"), "{}", ctx.text);
    assert!(!ctx.text.contains("Upload retry of chunks"), "{}", ctx.text);
    assert!(!ctx.text.contains("chunk size"), "{}", ctx.text);
    assert_eq!(judge.asked.borrow()[0].2, [format!("#{best}")]);
    let t = prompt(&mut s, ask);
    assert!(!t.contains("Upload retry of chunks"), "no judge: {t}");

    // The text match is there, below the threshold: with the diff it adds
    // to it, and the item brings its blocker. The score recorded is the
    // signals' points, without the bonuses (1.7 here).
    let changed = vec!["src/chunks.rs".to_owned()];
    let t = s
        .context_prompt(ask, &changed, PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(t.contains("Upload retry of chunks"), "{t}");
    assert!(t.contains("chunk size"), "{t}");
    let (score, signals) = score_and_signals(&s, weak);
    assert_eq!(signals, "path_changed,text");
    let text = score - 4.0;
    assert!((1.25..2.0).contains(&text), "text points {text}");
}

#[test]
fn the_bonuses_order_what_reached_the_threshold() {
    let mut s = store();
    let mut ids = Vec::new();
    for (title, priority) in [("Later P3 work", 3), ("Urgent P0 work", 0)] {
        let mut n = NewItem::new(Kind::Task, title);
        n.priority = priority;
        n.refs = vec![(RefKind::File, "src/lib.rs".into())];
        ids.push(s.create_item(n).unwrap());
    }

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let t = s
        .context_prompt(
            "go on",
            &["src/lib.rs".to_owned()],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap()
        .text;
    let (later, urgent) = (t.find("Later P3").unwrap(), t.find("Urgent P0").unwrap());
    assert!(urgent < later, "{t}");
    for id in ids {
        assert_eq!(score_and_signals(&s, id), (4.0, "path_changed".to_owned()));
    }
}

#[test]
fn without_a_session_nothing_is_recorded() {
    let mut s = store();
    let id = item(&mut s, Kind::Task, "Anything", None, &[]);
    let q = format!("#{id}");
    assert!(prompt(&mut s, &q).contains("Anything"));
    assert!(
        prompt(&mut s, &q).contains("Anything"),
        "no dedupe without session"
    );
    let n: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM injections", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

/// What a judge was asked: message, handoff, candidate keys.
type Asked = (String, Option<String>, Vec<String>);

/// Keeps the keys it is given and remembers what it was asked.
struct FakeJudge {
    keep: Vec<String>,
    fail: bool,
    asked: std::cell::RefCell<Vec<Asked>>,
}

impl FakeJudge {
    fn new(keep: &[String], fail: bool) -> Self {
        FakeJudge {
            keep: keep.to_vec(),
            fail,
            asked: Default::default(),
        }
    }
}

impl RelevanceJudge for FakeJudge {
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> Result<Vec<String>, String> {
        self.asked.borrow_mut().push((
            ask.message.to_owned(),
            ask.handoff.map(str::to_owned),
            ask.candidates.iter().map(|c| c.key.clone()).collect(),
        ));
        if self.fail {
            Err("no answer".into())
        } else {
            Ok(self.keep.clone())
        }
    }
}

#[test]
fn relevance_judge_decides_only_on_weak_entries() {
    let mut s = store();
    let cited = item(&mut s, Kind::Task, "Cited task", None, &[]);
    let _named = item(
        &mut s,
        Kind::Debt,
        "Pool de conexões",
        None,
        &["src/store.rs"],
    );
    let kept = item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        Some("O banco fica no git-common-dir"),
        &[],
    );
    let dropped = item(
        &mut s,
        Kind::Note,
        "Worktrees de teste e sessões antigas",
        None,
        &[],
    );
    let in_diff = item(
        &mut s,
        Kind::Note,
        "Sobre o parser",
        None,
        &["src/parser.rs"],
    );
    s.ensure_session().unwrap();
    s.record_session("did the parser", "worktree sessions")
        .unwrap();

    let msg = format!("see #{cited} and src/store.rs: sessões em worktrees");
    let changed = vec!["src/parser.rs".to_owned()];
    let judge = FakeJudge::new(&[format!("#{kept}")], false);
    let ctx = s
        .context_prompt_with(
            &msg,
            &changed,
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&judge),
        )
        .unwrap();

    let asked = judge.asked.borrow();
    assert_eq!(asked.len(), 1);
    let (message, handoff, keys) = &asked[0];
    assert_eq!(message, &msg);
    assert!(handoff.as_deref().unwrap().contains("did the parser"));
    let mut keys = keys.clone();
    keys.sort();
    let mut want = vec![
        format!("#{kept}"),
        format!("#{dropped}"),
        format!("#{in_diff}"),
    ];
    want.sort();
    assert_eq!(keys, want, "a #N or a path the user wrote is not judged");

    let t = &ctx.text;
    assert!(
        t.contains("Cited task") && t.contains("Pool de conexões"),
        "{t}"
    );
    assert!(
        t.contains("Sessões compartilhadas"),
        "kept by the judge: {t}"
    );
    assert!(!t.contains("Worktrees de teste"), "left out: {t}");
    assert!(
        !t.contains("Sobre o parser"),
        "a diff file is weak too: {t}"
    );
    let mut gone = ctx.dropped.clone();
    gone.sort();
    let mut want = vec![format!("#{dropped}"), format!("#{in_diff}")];
    want.sort();
    assert_eq!(gone, want);
    assert_eq!(ctx.kept, [format!("#{kept}")]);
    assert_eq!(ctx.judge_error, None);
    drop(asked);
    let signals = |id: i64| -> String {
        s.connection()
            .query_row(
                "SELECT signals FROM injections WHERE target_type = 'item' AND target_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(signals(kept), "text,judged", "what the judge kept says so");
    assert_eq!(signals(cited), "cited", "a #N is never judged");

    // Given already: not judged again, and nothing to ask.
    let again = FakeJudge::new(&[], false);
    let ctx = s
        .context_prompt_with(
            &msg,
            &changed,
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&again),
        )
        .unwrap();
    let asked = again.asked.borrow();
    assert!(
        asked
            .iter()
            .all(|(_, _, k)| !k.contains(&format!("#{kept}"))),
        "{asked:?}"
    );
    assert!(!ctx.dropped.contains(&format!("#{kept}")));
}

/// #389: the message goes to the judge masked whoever calls (the hook
/// masks it before, `nomd context --prompt` gives it raw), and the
/// selection is the one the masked message makes: a word of the key
/// brings nothing.
#[test]
fn the_judge_never_gets_a_key_from_the_message() {
    let mut s = store();
    let parser = item(&mut s, Kind::Note, "Parser de configuração", None, &[]);
    let in_key = item(&mut s, Kind::Note, "Rotação da Hunter22db", None, &[]);
    s.ensure_session().unwrap();
    let raw = "parser de configuração: postgres://app:Hunter22db@db/app e \
               ghp_1234567890abcdefghijABCDEFGHIJ123456";
    let judge = FakeJudge::new(&[format!("#{parser}")], false);
    let ctx = s
        .context_prompt_with(raw, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let asked = judge.asked.borrow();
    assert_eq!(asked.len(), 1);
    let (message, _, keys) = &asked[0];
    assert_eq!(
        message,
        "parser de configuração: postgres://app:[secret: a password in a URL]@db/app e \
         [secret: a GitHub token]"
    );
    assert_eq!(
        keys,
        &[format!("#{parser}")],
        "#{in_key} is in the key only"
    );
    assert!(ctx.text.contains("Parser de configuração"), "{}", ctx.text);
    assert!(!ctx.text.contains("Hunter22db"), "{}", ctx.text);
}

#[test]
fn a_failing_judge_leaves_the_mechanical_selection() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        None,
        &[],
    );
    s.ensure_session().unwrap();
    let judge = FakeJudge::new(&[], true);
    let ctx = s
        .context_prompt_with(
            "sessões em worktrees",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&judge),
        )
        .unwrap();
    assert_eq!(ctx.judge_error.as_deref(), Some("no answer"));
    assert!(ctx.dropped.is_empty());
    assert!(ctx.text.contains("Sessões compartilhadas"), "{}", ctx.text);
    let signals: String = s
        .connection()
        .query_row(
            "SELECT signals FROM injections WHERE target_type = 'item'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        signals, "text,judge_failed",
        "not judged, and the failure says so (#291)"
    );

    // Nothing weak: the judge is not called.
    let quiet = FakeJudge::new(&[], false);
    let ctx = s
        .context_prompt_with(
            "nada a ver",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&quiet),
        )
        .unwrap();
    assert!(quiet.asked.borrow().is_empty());
    assert!(ctx.asked.is_empty());
}

/// A judge that has too little time left when it would be asked (the
/// hook's, #700).
struct Declining(std::cell::Cell<usize>);

impl RelevanceJudge for Declining {
    fn relevant(&self, _: &RelevanceAsk<'_>) -> Result<Vec<String>, String> {
        unreachable!("a judge that declines is not asked")
    }

    fn declines(&self) -> Option<String> {
        self.0.set(self.0.get() + 1);
        Some("1.2 s left".to_owned())
    }
}

/// #700 (review of 0ec07c7): a judge that declines, asked right before it
/// would be, leaves the selection as without a judge: nothing judged,
/// nothing left out, no failure said or marked; the reason goes to the
/// caller. With nothing weak, it is not even asked.
#[test]
fn a_judge_that_declines_leaves_the_selection_as_without_one() {
    let mut s = store();
    item(
        &mut s,
        Kind::Decision,
        "Sessões compartilhadas entre worktrees",
        None,
        &[],
    );
    s.ensure_session().unwrap();
    let judge = Declining(Default::default());
    let ctx = s
        .context_prompt_with(
            "sessões em worktrees",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&judge),
        )
        .unwrap();
    assert_eq!(judge.0.get(), 1);
    assert_eq!(ctx.judge_declined.as_deref(), Some("1.2 s left"));
    assert_eq!(ctx.judge_error, None);
    assert!(ctx.asked.is_empty() && ctx.dropped.is_empty());
    assert!(ctx.text.contains("Sessões compartilhadas"), "{}", ctx.text);
    let signals: String = s
        .connection()
        .query_row(
            "SELECT signals FROM injections WHERE target_type = 'item'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(signals, "text", "not judged, and nothing failed");

    let quiet = Declining(Default::default());
    let ctx = s
        .context_prompt_with(
            "nada a ver",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&quiet),
        )
        .unwrap();
    assert_eq!(quiet.0.get(), 0);
    assert_eq!(ctx.judge_declined, None);
}

#[test]
fn what_the_judge_left_out_comes_back_by_the_graph_alone() {
    // #303: the words bring a task, its parent and its blocker; the judge
    // keeps only the task. The parent and the blocker come by the graph,
    // recorded with that signal alone (not the match the judge refused),
    // and are not listed as left out.
    let ask = "upload retry backoff";
    let mut s = store();
    filler(&mut s);
    let parent = item(&mut s, Kind::Task, "Epic: upload retry backoff", None, &[]);
    let mut n = NewItem::new(Kind::Task, "Upload retry backoff for chunks");
    n.parent_id = Some(parent);
    let child = s.create_item(n).unwrap();
    let blocker = item(
        &mut s,
        Kind::Task,
        "Pick the upload retry backoff limits",
        None,
        &[],
    );
    s.link(blocker, LinkKind::Blocks, child).unwrap();
    let other = item(
        &mut s,
        Kind::Note,
        "Upload retry backoff in the CLI",
        None,
        &[],
    );

    // Created before the session: not by it.
    s.ensure_session().unwrap();
    let judge = FakeJudge::new(&[format!("#{child}")], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let mut asked = judge.asked.borrow()[0].2.clone();
    asked.sort();
    let mut want: Vec<String> = [parent, child, blocker, other]
        .iter()
        .map(|id| format!("#{id}"))
        .collect();
    want.sort();
    assert_eq!(asked, want, "all four came by the words");

    let t = &ctx.text;
    for title in ["Epic: upload", "for chunks", "backoff limits"] {
        assert!(t.contains(title), "{title}: {t}");
    }
    assert!(!t.contains("in the CLI"), "{t}");
    assert_eq!(ctx.kept, [format!("#{child}")]);
    assert_eq!(ctx.dropped, [format!("#{other}")]);
    assert_eq!(score_and_signals(&s, parent), (4.0, "parent".to_owned()));
    assert_eq!(score_and_signals(&s, blocker), (6.0, "blocker".to_owned()));
    assert_eq!(score_and_signals(&s, child).1, "text,judged");
}

#[test]
fn a_weak_entry_the_conversation_has_brings_no_blocker_or_parent() {
    // #312: the session showed a task, and a message matches it by its
    // words alone. It is not judged (it is not given again), and with a
    // judge it brings neither its parent nor its blocker: those come only
    // for what the judge kept, also when the judge is not called. With no
    // judge, or one that failed, the mechanical selection brings them.
    use nomd_core::render::History;
    let ask = "retentativa do upload na fila";
    let setup = || {
        let mut s = store();
        filler(&mut s);
        let parent = item(
            &mut s,
            Kind::Task,
            "Migrar o painel administrativo",
            None,
            &[],
        );
        let mut n = NewItem::new(Kind::Task, "Retentativa do upload na fila de envio");
        n.parent_id = Some(parent);
        let child = s.create_item(n).unwrap();
        let blocker = item(
            &mut s,
            Kind::Task,
            "Escolher o servidor de arquivos",
            None,
            &[],
        );
        s.link(blocker, LinkKind::Blocks, child).unwrap();
        let note = item(&mut s, Kind::Note, "Limites da fila de upload", None, &[]);
        // Created before the session: not by it.
        s.ensure_session().unwrap();
        let text = s.show_text(child, History::Hidden, false).unwrap();
        s.record_pull(child, "MCP show", &text).unwrap();
        (s, parent, blocker, note)
    };
    let came = |s: &Store, id: i64| -> bool {
        s.connection()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM injections
                                 WHERE origin = 'prompt' AND target_type = 'item'
                                   AND target_id = ?1)",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };

    // The judge answers on the note alone and keeps it.
    let (mut s, parent, blocker, note) = setup();
    let judge = FakeJudge::new(&[format!("#{note}")], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    assert_eq!(judge.asked.borrow().len(), 1);
    assert_eq!(judge.asked.borrow()[0].2, [format!("#{note}")]);
    assert!(ctx.text.contains("Limites da fila"), "{}", ctx.text);
    for (id, title) in [
        (parent, "Migrar o painel"),
        (blocker, "Escolher o servidor"),
    ] {
        assert!(!ctx.text.contains(title), "{}", ctx.text);
        assert!(!came(&s, id), "{title}");
    }
    assert!(ctx.dropped.is_empty(), "{:?}", ctx.dropped);

    // Nothing else to judge: not called, and still nothing by the graph.
    let quiet = FakeJudge::new(&[], false);
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&quiet))
        .unwrap();
    assert!(quiet.asked.borrow().is_empty());
    assert!(ctx.asked.is_empty());
    for (id, title) in [
        (parent, "Migrar o painel"),
        (blocker, "Escolher o servidor"),
    ] {
        assert!(!ctx.text.contains(title), "{}", ctx.text);
        assert!(!came(&s, id), "{title}");
    }

    // Nor one with too little time left (#700): with nothing to ask it,
    // its time changes nothing, and it is not asked whether it declines.
    let late = Declining(Default::default());
    let ctx = s
        .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&late))
        .unwrap();
    assert_eq!(late.0.get(), 0);
    assert_eq!(ctx.judge_declined, None);
    assert!(!came(&s, parent) && !came(&s, blocker), "{}", ctx.text);

    // No judge, or one that failed: the mechanical selection.
    let failing = FakeJudge::new(&[], true);
    for judge in [None, Some(&failing as &dyn RelevanceJudge)] {
        let (mut s, parent, blocker, _) = setup();
        let ctx = s
            .context_prompt_with(ask, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, judge)
            .unwrap();
        assert_eq!(ctx.judge_error.is_some(), judge.is_some());
        assert!(ctx.text.contains("Migrar o painel"), "{}", ctx.text);
        assert_eq!(score_and_signals(&s, parent), (4.0, "parent".to_owned()));
        assert_eq!(score_and_signals(&s, blocker), (6.0, "blocker".to_owned()));
    }
}

#[test]
fn claim_lists_related_decisions_and_notes() {
    // #97: linked, same file, text; only decisions and notes.
    let mut s = store();
    let task = item(
        &mut s,
        Kind::Task,
        "Tokenizer for the grammar",
        Some("Split source into tokens following the grammar rules."),
        &["src/lexer.rs"],
    );
    let linked = item(
        &mut s,
        Kind::Decision,
        "Hand-written parsers only",
        None,
        &[],
    );
    s.link(task, LinkKind::Related, linked).unwrap();
    let same_file = item(
        &mut s,
        Kind::Decision,
        "Lexer keeps byte offsets",
        None,
        &["src/lexer.rs"],
    );
    let by_text = item(
        &mut s,
        Kind::Note,
        "Tokenizer grammar ambiguity found",
        Some("The grammar has two token rules for the same input."),
        &[],
    );
    item(&mut s, Kind::Decision, "Use SQLite for state", None, &[]);
    item(
        &mut s,
        Kind::Task,
        "Another task on the lexer",
        None,
        &["src/lexer.rs"],
    );
    let gone = item(
        &mut s,
        Kind::Decision,
        "Old lexer choice",
        None,
        &["src/lexer.rs"],
    );
    s.set_status(gone, Status::Discarded, None).unwrap();

    // Without a judge: the mechanical ranking, linked first.
    let c = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
        .unwrap();
    let t = &c.text;
    assert!(
        t.starts_with(&format!(
            "## decisions and notes related to #{task} (titles only: call show for details)\n#{linked}"
        )),
        "{t}"
    );
    for want in [same_file, by_text] {
        assert!(t.contains(&format!("#{want} ")), "#{want} missing: {t}");
    }
    for title in ["SQLite", "Another task", "Old lexer"] {
        assert!(!t.contains(title), "{title}: {t}");
    }

    // The judge decides on all but the linked one, asked as "Work on #N".
    let judge = FakeJudge::new(&[format!("#{by_text}")], false);
    let c = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, Some(&judge))
        .unwrap();
    let asked = judge.asked.borrow();
    assert!(
        asked[0]
            .0
            .starts_with(&format!("Work on #{task} (task): Tokenizer"))
    );
    assert!(!asked[0].2.contains(&format!("#{linked}")));
    assert!(c.text.contains(&format!("#{linked} ")) && c.text.contains(&format!("#{by_text} ")));
    assert!(!c.text.contains(&format!("#{same_file} ")), "{}", c.text);
    assert_eq!(c.dropped, vec![format!("#{same_file}")]);
    assert_eq!(c.kept, [format!("#{by_text}")]);
    // A failing judge leaves the mechanical ranking.
    let failing = FakeJudge::new(&[], true);
    let c = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, Some(&failing))
        .unwrap();
    assert!(c.judge_error.is_some() && c.text.contains(&format!("#{same_file} ")));

    // In a session: recorded as pulled title lines via MCP claim, and not
    // listed again in the same epoch.
    s.start_session(Some("a")).unwrap();
    let first = s
        .context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
        .unwrap();
    assert!(!first.text.is_empty());
    let (n, via): (i64, String) = s
        .connection()
        .query_row(
            "SELECT count(*), max(via) FROM injections
              WHERE origin = 'pulled' AND title_only = 1 AND target_type = 'item'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((n, via.as_str()), (3, "MCP claim"));
    assert!(
        s.context_related(task, "MCP claim", &DEFAULT_COUNTER, None)
            .unwrap()
            .text
            .is_empty()
    );
}

#[test]
fn the_guide_states_the_start_budget() {
    // #101: the number is written in the text; it must follow the constant.
    assert!(
        GUIDE.contains(&format!("a budget of {START_BUDGET} tokens")),
        "{GUIDE}"
    );
}

/// #345, the review of 790048c: a branch's discard puts back the other
/// branches' handoffs it closed even past the budget, and the start leaves
/// out whole, named, what it cannot fit. The guide says so, and no longer
/// that what is recorded comes whole. The review of a1300ec: it names the
/// first `LEFT_OUT_IDS` of each kind and counts the rest, and the guide
/// says that, with the number the closing lines use.
#[test]
fn the_guide_says_what_the_start_leaves_out() {
    assert!(!GUIDE.contains("comes whole"), "{GUIDE}");
    for part in [
        "a discarded branch puts back, even past it, the other branches' handoffs it closed"
            .to_owned(),
        format!(
            "What the start cannot fit is left out whole; its end names up to {LEFT_OUT_IDS} of \
             a kind, for `todo`."
        ),
    ] {
        assert!(GUIDE.contains(&part), "{part:?} in {GUIDE}");
    }
}

#[test]
fn start_tells_the_time_and_how_long_things_have_been_so() {
    let mut s = store();
    let wip = item(&mut s, Kind::Task, "Pilot for a month", None, &[]);
    s.set_status(wip, Status::InProgress, None).unwrap();
    // Put in progress two days ago (#119). Events are append-only: the
    // trigger goes, in this test's database only.
    s.connection()
        .execute_batch(
            "DROP TRIGGER events_append_only;
             UPDATE events SET at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-50 hours')
              WHERE field = 'status';",
        )
        .unwrap();
    let blocker = item(&mut s, Kind::Task, "Test the subagents", None, &[]);
    let after = item(&mut s, Kind::Task, "Write it up", None, &[]);
    s.link(blocker, LinkKind::Blocks, after).unwrap();
    let decision = item(&mut s, Kind::Decision, "Jev is the judge", None, &[]);
    s.start_session(Some("old")).unwrap();
    s.record_session("did a", "do b").unwrap();

    s.start_session(Some("new")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    // The time right after the guide, local and UTC.
    assert!(t.contains(&format!("{GUIDE}\nnow: 20")), "{t}");
    assert!(t.contains(" local time (20"), "{t}");
    // How long the item has been in progress, and the handoff's age.
    assert!(
        t.contains("Pilot for a month  [claimed by cli]  (since 20"),
        "{t}"
    );
    assert!(t.contains(", 2 days)"), "{t}");
    assert!(t.contains(", under an hour ago on main)"), "{t}");
    // An item waiting on another one is not in the to-do list, but a line
    // says it exists and what holds it (#120).
    assert!(
        t.contains(&format!(
            "waiting on another item: #{after} (waits on #{blocker})"
        )),
        "{t}"
    );
    assert!(!t.contains("Write it up"), "{t}");

    // A decision brought by a message says when it was recorded.
    let p = prompt(&mut s, &format!("is #{decision} still right?"));
    assert!(p.contains("Jev is the judge  (recorded 20"), "{p}");
}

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
        s.record_pull(id, "MCP show", &text).unwrap();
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
    s.reset_context().unwrap();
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
        let seen = s.list_topics().unwrap().0;
        s.create_topic(
            nomd_core::topics::NewTopic {
                name: name.into(),
                description: description.into(),
                seen_version: Some(seen),
                ..Default::default()
            },
            &nomd_core::topics::NoJudge,
        )
        .unwrap();
    }
    let id = item(
        &mut s,
        Kind::Task,
        "Retry the upload",
        Some("first old line\nsecond old line\nthird old line"),
        &["src/old.rs"],
    );
    s.add_tag(id, "parser").unwrap();
    s.start_session(Some("a")).unwrap();
    let text = s.show_text(id, History::Hidden, false).unwrap();
    s.record_pull(id, "MCP show", &text).unwrap();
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
    s.add_tag(id, "cli").unwrap();
    s.remove_tag(id, "parser").unwrap();
    s.add_tag(id, "backup").unwrap();
    s.remove_tag(id, "backup").unwrap();
    s.add_ref(id, RefKind::File, "src/new.rs").unwrap();
    s.remove_ref(id, RefKind::File, "src/old.rs").unwrap();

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
        s.record_pull_seen(id, "MCP show", &text, mark).unwrap();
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
    s.reset_context().unwrap();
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
    s.record_pull(id, "MCP show", &text).unwrap();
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

    s.reset_context().unwrap();
    assert!(s.compact_instructions().unwrap().is_none());
}

/// Everything in the text counts against the budget: the preamble and the
/// index of what did not fit too (#154). Only the "… and N more" line may
/// go past it, so the agent knows the list is cut.
#[test]
fn the_whole_context_fits_the_budget() {
    let mut s = store();
    let mut ids = Vec::new();
    for n in 0..40 {
        ids.push(item(
            &mut s,
            Kind::Task,
            &format!("A task with a fairly long title, number {n}"),
            Some(&"Some words of body to make each block cost. ".repeat(4)),
            &[],
        ));
    }
    s.start_session(Some("a")).unwrap();
    let cites: String = ids.iter().map(|id| format!("#{id} ")).collect();
    for budget in [200, 400, 900] {
        let t = s
            .context_prompt(&cites, &[], budget, &DEFAULT_COUNTER)
            .unwrap()
            .text;
        let more = t
            .lines()
            .find(|l| l.starts_with("... and "))
            .map_or(0, |l| DEFAULT_COUNTER.tokens(&format!("{l}\n")));
        let used = DEFAULT_COUNTER.tokens(&t);
        assert!(used <= budget + more, "{used} > {budget}: {t}");
        assert!(t.contains("... and "), "the cut is said: {t}");
    }
    // The start too, guide included.
    s.start_session(Some("b")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(DEFAULT_COUNTER.tokens(&t) <= START_BUDGET, "{t}");
}

#[test]
fn always_rules_and_the_brief_go_in_whole_past_the_budget() {
    let mut s = store();
    s.set_brief(&"The project brief, long enough to cost. ".repeat(40))
        .unwrap();
    // Past the token budget, under Claude Code's limit (#244).
    let long = "Words of a standing instruction that the owner wants in every session. ".repeat(7);
    let mut rules = Vec::new();
    for n in 0..8 {
        rules.push(
            s.create_rule("project", &format!("Rule {n}: {long}"), true)
                .unwrap(),
        );
    }
    for n in 0..5 {
        item(&mut s, Kind::Task, &format!("Task number {n}"), None, &[]);
    }
    s.start_session(Some("a")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(
        DEFAULT_COUNTER.tokens(&t) > START_BUDGET,
        "past the budget: {t}"
    );
    assert!(utf16_len(&t) <= START_CHARS, "{t}");
    assert!(t.contains("The project brief"), "{t}");
    for n in 0..8 {
        assert!(t.contains(&format!("Rule {n}: ")), "rule {n} is cut: {t}");
    }
    assert!(!t.contains("Left out whole"), "{t}");
}

/// The text of every injection of the actor's session, in order.
fn recorded(s: &Store) -> String {
    s.connection()
        .query_row(
            "SELECT coalesce(group_concat(text, ''), '')
               FROM (SELECT text FROM injections WHERE session_id = ?1 ORDER BY id)",
            [s.actor().session_id.unwrap()],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn the_start_stays_under_claude_codes_limit_and_leaves_out_whole_pieces() {
    // #244: past 10,000 characters Claude Code gives the agent a file path
    // and the first 2,000. The start stays under it: what was recorded and
    // does not fit is left out whole, named, and not counted as given.
    let mut s = store();
    s.set_brief(&"The project brief, long enough to cost. ".repeat(40))
        .unwrap();
    let long = "Words of a standing instruction that the owner wants in every session. ".repeat(20);
    let mut rules = Vec::new();
    for n in 0..8 {
        rules.push(
            s.create_rule("project", &format!("Rule {n}: {long}"), true)
                .unwrap(),
        );
    }
    // More title lines than the room a rule leaves (about 1,450
    // characters), so they are cut whatever the guide's length (#345 made
    // it longer, and one rule fewer fit).
    for n in 0..40 {
        with_priority(&mut s, &format!("Urgent with a rather long title {n}"), 1);
    }
    s.start_session(Some("old")).unwrap();
    let old = s.actor().session_id.unwrap();
    // Longer than a rule: it cannot fit where the last rule did not.
    let summary = "Did a long piece of work on the parser. ".repeat(50);
    s.record_session(&summary, "write the hooks").unwrap();
    s.end_session(None).unwrap();

    s.start_session(Some("new")).unwrap();
    let t = s
        .context_start(START_BUDGET, &DEFAULT_COUNTER)
        .unwrap()
        .text;
    assert!(utf16_len(&t) <= START_CHARS, "{} characters", utf16_len(&t));
    assert!(t.contains("The project brief"), "{t}");
    assert!(s.brief_given().unwrap());
    // Each rule whole, or left out and named.
    let (inside, outside): (Vec<_>, Vec<_>) = rules
        .iter()
        .enumerate()
        .partition(|(n, _)| t.contains(&format!("Rule {n}: {}", long.trim())));
    assert!(!inside.is_empty() && !outside.is_empty(), "{t}");
    for (n, _) in &outside {
        assert!(!t.contains(&format!("Rule {n}: ")), "rule {n} is cut: {t}");
    }
    let named: Vec<String> = outside.iter().map(|(_, id)| format!("R{id}")).collect();
    assert!(
        t.contains(&format!(
            "- always rules {}: list_rules has them",
            named.join(", ")
        )),
        "{t}"
    );
    // The handoff comes after the rules: left out too, for todo.
    assert!(!t.contains("write the hooks"), "{t}");
    assert!(
        t.contains(&format!(
            "- pending handoffs of session(s) {old}: call todo for them"
        )),
        "{t}"
    );
    assert!(!s.handoff_given(old).unwrap());
    // The title lines gave way first, and the cut is said.
    assert!(t.contains("to-do item(s): call todo to list them\n"), "{t}");
    // What is recorded is what went in, and only that.
    assert_eq!(recorded(&s), t);
    let given: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM injections WHERE target_type = 'rule' AND title_only = 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(given as usize, inside.len());

    // The user's next message brings a rule the start left out.
    let (n, _) = outside[0];
    let p = prompt(&mut s, "go on");
    assert!(p.contains(&format!("Rule {n}: ")), "{p}");
}

#[test]
fn a_brief_the_start_left_out_is_not_given() {
    // #244: with little room, even the brief is left out whole, and `todo`
    // then brings it (`brief_given`).
    let mut s = store();
    s.set_brief(&"The project brief, long enough to cost. ".repeat(40))
        .unwrap();
    s.start_session(Some("a")).unwrap();
    let chars = utf16_len(GUIDE) + 2000;
    let t = s
        .context_start_within(
            false,
            START_BUDGET,
            chars,
            HookLimit::ClaudeCode,
            &DEFAULT_COUNTER,
        )
        .unwrap()
        .text;
    assert!(utf16_len(&t) <= chars, "{t}");
    assert!(!t.contains("The project brief"), "{t}");
    assert!(t.contains("- the project brief: call todo for it"), "{t}");
    assert!(!s.brief_given().unwrap());
    // After a compaction the start has its room again.
    s.reset_context().unwrap();
    s.context_start(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    assert!(s.brief_given().unwrap());
}

/// #700 (review of 0ec07c7): the start hook records its context and its
/// notes in one transaction (`Store::atomically`). One that fails after the
/// context (its notes could not be recorded) leaves nothing recorded as
/// given, the guide included, so the next message says the start did not
/// come; one that ends records them all, and the store goes on recording
/// contexts on its own.
#[test]
fn a_start_recorded_in_a_transaction_that_fails_records_nothing() {
    use nomd_core::context::Piece;
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let notes = "nomd:\n## needs attention (nomd verify)\n- a note\n";
    let failed = s.atomically(|s| -> nomd_core::Result<()> {
        let t = s.context_start(START_BUDGET, &DEFAULT_COUNTER)?.text;
        assert!(t.starts_with(GUIDE), "{t}");
        s.record_text("start", Piece::Verify, None, notes, &DEFAULT_COUNTER)?;
        Err(nomd_core::Error::Invalid("the notes failed".into()))
    });
    assert!(failed.is_err());
    assert!(!s.guide_given().unwrap());
    assert!(!s.text_given(Piece::Verify).unwrap());
    let given: i64 = s
        .connection()
        .query_row("SELECT count(*) FROM injections", [], |r| r.get(0))
        .unwrap();
    assert_eq!(given, 0);

    s.atomically(|s| {
        s.context_start(START_BUDGET, &DEFAULT_COUNTER)?;
        s.record_text("start", Piece::Verify, None, notes, &DEFAULT_COUNTER)
    })
    .unwrap();
    assert!(s.guide_given().unwrap());
    assert!(s.text_given(Piece::Verify).unwrap());
    assert!(s.connection().is_autocommit());
    let p = prompt(&mut s, "Write the parser");
    assert!(!p.contains(GUIDE), "{p}");
}

/// #707: the message hook's notice that the start did not come is told
/// once its hook wrote it, not when recorded; it is about a start that
/// began before it, not one that began after; and a new window has none.
#[test]
fn the_notice_of_a_missed_start_counts_once_written_and_for_starts_before_it() {
    use nomd_core::context::Piece;
    use std::time::{Duration, SystemTime};
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let began = SystemTime::now();
    let later = began + Duration::from_secs(60);
    assert!(!s.missed_start_told().unwrap());
    assert!(!s.missed_start_since(began).unwrap());

    let tell = |s: &mut nomd_core::Store| {
        s.atomically(|s| s.tell_missed_start("nomd: ...", &DEFAULT_COUNTER))
            .unwrap();
    };
    tell(&mut s);
    assert!(s.text_given(Piece::MissedStart).unwrap());
    assert!(!s.missed_start_told().unwrap(), "not written yet");
    assert!(s.missed_start_since(began).unwrap());
    assert!(!s.missed_start_since(later).unwrap());
    s.missed_start_written().unwrap();
    assert!(s.missed_start_told().unwrap());

    s.reset_context().unwrap();
    assert!(!s.missed_start_told().unwrap());
    assert!(!s.missed_start_since(began).unwrap());
    tell(&mut s);
    assert!(!s.missed_start_told().unwrap(), "the new window's own");

    // Recorded before the time was kept (schema 38): told, by an earlier
    // process.
    s.connection()
        .execute(
            "UPDATE sessions SET missed_start_at = NULL, missed_start_written = 1",
            [],
        )
        .unwrap();
    assert!(s.missed_start_told().unwrap());
    assert!(!s.missed_start_since(began).unwrap());
}

/// #649: the start measures itself as the harness that runs the hook
/// does. Codex counts bytes of UTF-8 (its tokens are a quarter of them):
/// rules in accented Portuguese and in Chinese, which take two and three
/// bytes a character, fill Claude Code's room in characters and go past
/// Codex's in bytes; in Codex's measure they stay under it, and what was
/// left out is named with Codex's limit.
#[test]
fn the_start_measures_as_its_harness_does() {
    let mut s = store();
    let long = "Regra em português: ação, atenção, código, não, você. 規則的文字很長。".repeat(12);
    for n in 0..16 {
        s.create_rule("project", &format!("Rule {n}: {long}"), true)
            .unwrap();
    }
    s.start_session(Some("a")).unwrap();
    let start = |s: &mut Store, limit| {
        s.context_start_within(false, START_BUDGET, START_CHARS, limit, &DEFAULT_COUNTER)
            .unwrap()
            .text
    };
    let claude = start(&mut s, HookLimit::ClaudeCode);
    assert!(utf16_len(&claude) <= START_CHARS, "{claude}");
    assert!(claude.len() > 10_000, "{} bytes", claude.len());
    assert!(
        claude.contains("under the 10,000 characters Claude Code passes on in full"),
        "{claude}"
    );
    // Another conversation, given nothing yet.
    s.start_session(Some("b")).unwrap();
    let codex = start(&mut s, HookLimit::Codex);
    assert!(codex.len() <= START_CHARS, "{} bytes", codex.len());
    assert!(
        codex.contains("under the 2,500 tokens Codex passes on in full"),
        "{codex}"
    );
    let rules = |t: &str| t.matches("Rule ").count();
    assert!(rules(&codex) < rules(&claude), "{codex}");
    assert_eq!(HookLimit::Codex.len("ação"), 6);
    assert_eq!(HookLimit::ClaudeCode.len("ação"), 4);
    assert_eq!(HookLimit::default(), HookLimit::ClaudeCode);
}

#[test]
fn what_was_recorded_is_read_whole_whatever_the_budget() {
    // #172: the budget is checked when the brief and the handoffs are
    // written; the start never cuts them, even with a small `--budget`.
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let long = "Did a long piece of work on the parser. ".repeat(40);
    s.record_session(&long, "Go on with the parser").unwrap();
    s.start_session(Some("b")).unwrap();
    let t = s.context_start(300, &DEFAULT_COUNTER).unwrap().text;
    assert!(t.contains(long.trim()), "{t}");
    assert!(t.contains("Go on with the parser"), "{t}");
    assert!(!t.contains("call todo to read it"), "{t}");
}

/// #170: a path-scoped rule keeps coming after the commit, while the
/// commit is not pushed: its files count as changed for rules.
#[test]
fn a_path_rule_comes_for_files_committed_but_not_pushed() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let git = |cwd: &std::path::Path, args: &[&str]| {
        let ok = common::command("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    let remote = dir.path().join("remote.git");
    std::fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(
        dir.path(),
        &["clone", "-q", remote.to_str().unwrap(), "work"],
    );
    let work = dir.path().join("work");
    std::fs::write(work.join("README"), "x").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "first"]);
    git(&work, &["push", "-q", "origin", "HEAD:main"]);
    git(&work, &["branch", "-q", "--set-upstream-to=origin/main"]);

    let mut s = Store::open_in_memory(Actor {
        worktree: Some(work.to_str().unwrap().to_owned()),
        branch: Some("main".into()),
        ..Actor::default()
    })
    .unwrap();
    s.create_rule("migrations/**", "Never edit a pushed migration", false)
        .unwrap();
    let ask = |s: &mut Store| {
        s.context_prompt("go on", &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap()
            .text
    };
    assert!(!ask(&mut s).contains("Never edit a pushed migration"));

    std::fs::create_dir(work.join("migrations")).unwrap();
    std::fs::write(work.join("migrations").join("0002.sql"), "-- x").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "migration"]);
    // Committed, clean worktree, not pushed: the rule still comes.
    assert!(ask(&mut s).contains("Never edit a pushed migration"));
    git(&work, &["push", "-q"]);
    assert!(!ask(&mut s).contains("Never edit a pushed migration"));
}

/// #174: a body is never cut. Up to `BODY_MAX_CHARS` it comes whole; past
/// it, only the title line, not given, so `show` brings all of it (no
/// `full`, no part of it twice).
#[test]
fn a_body_comes_whole_or_not_at_all() {
    use nomd_core::render::History;
    let mut s = store();
    let medium = format!("start {} end of the medium body", "word ".repeat(250));
    let long = format!("start {} end of the long body", "word ".repeat(900));
    let m = item(&mut s, Kind::Task, "Medium body", Some(&medium), &[]);
    let l = item(&mut s, Kind::Task, "Long body", Some(&long), &[]);
    s.start_session(Some("a")).unwrap();
    let t = prompt(&mut s, &format!("look at #{m} and #{l}"));
    assert!(t.contains("end of the medium body"), "{t}");
    assert!(!t.contains(" …"), "{t}");
    let chars = long.chars().count();
    assert!(
        t.contains(&format!(
            "Long body  (body of {chars} characters: show #{l} for it)"
        )),
        "{t}"
    );
    assert!(!t.contains("end of the long body"), "{t}");
    // Shown afterwards: whole, without `full`.
    let shown = s.show_text(l, History::Hidden, false).unwrap();
    assert!(shown.contains("end of the long body"), "{shown}");
    // The medium one was given whole: only what changed.
    let shown = s.show_text(m, History::Hidden, false).unwrap();
    assert!(!shown.contains("end of the medium body"), "{shown}");
}

/// #202: a rule's triggers bring it at the right moment. Its words in the
/// owner's message, by their stems, whatever the search made of its text
/// (the release rule of #170 missed "cria a release 0.4.0" and "faz o
/// lançamento da 0.4"); its command patterns before the agent runs a
/// command, once per conversation.
#[test]
fn a_rule_comes_with_its_words_and_its_commands() {
    use nomd_core::RuleTrigger::{Command, Words};
    let mut s = store();
    let release = "Release notes summarize the version: Upgrading, What's new, Fixes; \
                   never only the list of commits";
    let r = s
        .create_rule_with(
            "project",
            release,
            false,
            &[
                Words("release".into()),
                Words("lançamento".into()),
                Words("nova versão".into()),
                Words("publicar".into()),
                Words("tag".into()),
                Command("git tag*".into()),
                Command("gh release*".into()),
            ],
        )
        .unwrap();
    s.create_rule("project", "Parser errors carry the line and column", false)
        .unwrap();
    for m in [
        "cria a release 0.4.0",
        "publica a tag v0.4.0 no GitHub",
        "vamos lançar uma nova versão",
        "faz o lançamento da 0.4",
        "prepara as novas releases",
        "sobe a versão para 0.4.0 e publica",
    ] {
        let t = prompt(&mut s, m);
        assert!(t.contains("Release notes summarize"), "{m}: {t}");
    }
    // A phrase needs its words in order; a message about something else
    // does not bring it.
    for m in ["a versão nova do parser", "corrige o parser"] {
        assert!(!prompt(&mut s, m).contains("Release notes"), "{m}");
    }
    // Recorded in a session, with the signal that brought it.
    s.start_session(Some("cmd")).unwrap();
    assert!(prompt(&mut s, "cria a release 0.4.0").contains("Release notes"));
    let signals: String = s
        .connection()
        .query_row(
            "SELECT signals FROM injections WHERE target_type = 'rule' AND target_id = ?1",
            [r],
            |row| row.get(0),
        )
        .unwrap();
    assert!(signals.contains("trigger"), "{signals}");
    s.reset_context().unwrap();

    // Commands: once per conversation.
    let command = |s: &mut Store, c: &str| {
        s.context_command(
            c,
            Shell::Bash,
            nomd_core::context::COMMAND_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap()
        .text
    };
    assert_eq!(command(&mut s, "git status"), "");
    let t = command(&mut s, "cd repo && git tag -a v0.4.0 -m 'v0.4.0'");
    assert!(
        t.starts_with("nomd: project rules for the command you are about to run:"),
        "{t}"
    );
    assert!(t.contains(&format!("R{r} (project): Release notes")), "{t}");
    assert!(!t.contains("Parser errors"), "{t}");
    assert_eq!(
        command(&mut s, "git tag v0.4.1"),
        "",
        "the conversation has it"
    );
    // A new context epoch (a compaction) brings it again.
    s.reset_context().unwrap();
    assert!(command(&mut s, "GH_TOKEN=\"x y\" gh release create v0.4.0").contains("Release notes"));
}

/// #251: a rule that does not fit is named by its id, scope and the start
/// of its text; its whole line, as its index line, did not fit either, and
/// it became "... and 1 more" with neither. A command trigger is refused
/// on a rule too long to come before the command; one already in the
/// database still comes as its index line, which is not recorded as given.
#[test]
fn a_rule_that_does_not_fit_is_named_by_its_start() {
    use nomd_core::RuleTrigger::{Command, Words};
    use nomd_core::context::COMMAND_BUDGET;
    let mut s = store();
    let long = format!(
        "Release notes: {}",
        "summarize what the version brings, by area. ".repeat(30)
    );
    let start = format!("(project): {}", &long[..60]);
    let err = s
        .create_rule_with("project", &long, false, &[Command("git tag*".into())])
        .unwrap_err()
        .to_string();
    assert!(err.contains("before a command"), "{err}");
    assert!(s.list_rules(true).unwrap().is_empty(), "rolled back");
    let r = s
        .create_rule_with("project", &long, false, &[Words("release".into())])
        .unwrap();
    let err = s
        .set_rule_triggers(r, &[Words("release".into()), Command("git tag*".into())])
        .unwrap_err()
        .to_string();
    assert!(err.contains(&format!("R{r} would take")), "{err}");
    assert_eq!(
        s.list_rules(false).unwrap()[0].triggers,
        vec![Words("release".into())]
    );

    // A message: the rule past the budget is named, and list_rules (not
    // show, which takes an item's number) brings its text.
    let c = s
        .context_prompt("cria a release 0.4.0", &[], 300, &DEFAULT_COUNTER)
        .unwrap();
    assert_eq!((c.injected, c.indexed), (0, 1), "{}", c.text);
    assert!(c.text.contains(&format!("R{r} {start}")), "{}", c.text);
    assert!(
        c.text.contains("list_rules for a rule's text"),
        "{}",
        c.text
    );
    assert!(!c.text.contains("... and"), "{}", c.text);

    // Written before the check: before `git tag`, every time, by its start.
    s.connection()
        .execute(
            "UPDATE rules SET triggers = 'cmd:git tag*' WHERE id = ?1",
            [r],
        )
        .unwrap();
    s.start_session(Some("cmd")).unwrap();
    for _ in 0..2 {
        let c = s
            .context_command("git tag v1", Shell::Bash, COMMAND_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!((c.injected, c.indexed), (0, 1), "{}", c.text);
        assert!(c.text.contains(&format!("R{r} {start}")), "{}", c.text);
        assert!(c.text.contains("list_rules"), "{}", c.text);
        assert!(!c.text.contains("... and"), "{}", c.text);
        assert!(
            DEFAULT_COUNTER.tokens(&c.text) <= COMMAND_BUDGET,
            "{}",
            c.text
        );
    }
    let (n, titles): (i64, i64) = s
        .connection()
        .query_row(
            "SELECT COUNT(*), SUM(title_only) FROM injections
              WHERE target_type = 'rule' AND target_id = ?1",
            [r],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((n, titles), (2, 2), "named twice, given never");

    // Two rules on one command, each fitting alone: the second is named,
    // and the next command brings it whole.
    let mut s = store();
    let text = |n: u8| {
        format!(
            "Tag rule {n}: {}",
            "check the version and the notes first. ".repeat(22)
        )
        .trim()
        .to_owned()
    };
    let a = s
        .create_rule_with("project", &text(1), false, &[Command("git tag*".into())])
        .unwrap();
    let b = s
        .create_rule_with("project", &text(2), false, &[Command("git tag*".into())])
        .unwrap();
    s.start_session(Some("two")).unwrap();
    let command = |s: &mut Store| {
        s.context_command("git tag v1", Shell::Bash, COMMAND_BUDGET, &DEFAULT_COUNTER)
            .unwrap()
            .text
    };
    let t = command(&mut s);
    assert!(t.contains(&format!("R{a} (project): {}", text(1))), "{t}");
    assert!(
        t.contains(&format!("R{b} (project): Tag rule 2: check")),
        "{t}"
    );
    assert!(!t.contains(&text(2)), "{t}");
    let t = command(&mut s);
    assert!(t.contains(&format!("R{b} (project): {}", text(2))), "{t}");
    assert!(!t.contains(&format!("R{a} ")), "{t}");
}

/// The command patterns of #202: the whole command or one it chains,
/// without the assignments in front.
#[test]
fn command_patterns() {
    use nomd_core::context::command_matches;
    let m = |p: &str, c: &str| command_matches(p, c, Shell::Bash);
    assert!(m("git tag*", "git tag v1"));
    assert!(m("git tag*", "cd x && git tag v1 && git push --tags"));
    assert!(m("git tag*", "git status; git tag"));
    assert!(m("cargo run*", "RUST_LOG=debug cargo run -- todo"));
    assert!(m("cargo run*", "A='1 2' B=3 cargo run"));
    assert!(m("target/debug/nomd*", "./x | target/debug/nomd todo"));
    assert!(m("git ta?", "git tag"));
    assert!(!m("git tag*", "git status"));
    assert!(
        !m("git tag*", "echo git tag"),
        "the whole command, not a piece"
    );
    assert!(!m("git tag", "git tag v1"), "no star, the exact command");
    assert!(!m("", "git tag"));
}

/// #458: a pattern matches each command the line runs, as Bash or
/// PowerShell chains them (`if ($?) { … }`, `then`, `do`, `& "git"`), and
/// never what is only text (quotes, comments, here-documents).
#[test]
fn command_patterns_follow_the_shell() {
    use nomd_core::context::command_matches;
    let bash = |c: &str| command_matches("git tag*", c, Shell::Bash);
    let ps = |c: &str| command_matches("git tag*", c, Shell::PowerShell);

    // PowerShell 5.1 has no `&&`: the chaining its tool teaches.
    assert!(ps("cargo test; if ($?) { git tag v1.2.0 }"));
    assert!(ps("cargo test\nif ($?) {\n    git tag v1\n}"));
    assert!(ps("if (Test-Path x) { echo y } else { git tag v1 }"));
    assert!(ps("if (Test-Path x) { echo y } Else {git tag v1}"));
    assert!(ps("& \"git\" tag v1"));
    assert!(ps("& 'git' tag v1"));
    assert!(ps("$v = 1; foreach ($t in $tags) { git tag $t }"));
    // Bash's compound commands.
    assert!(bash("if cargo test; then git tag v1; fi"));
    assert!(bash("if true\nthen\n  git tag v1\nfi"));
    assert!(bash("for t in v1 v2; do git tag $t; done"));
    assert!(bash("cargo test || { echo no; exit 1; } && git tag v1"));
    assert!(bash("(cd x && git tag v1)"));
    assert!(bash("echo $(git tag -l)"));
    assert!(bash("! git tag v1"));
    assert!(bash("echo ${#a}; git tag v1"));

    // Quoted text is not a command: the false positive of #264's work.
    let heredoc = "python - <<'EOF'\nprint(\"cd x && git tag v4\")\nEOF";
    assert!(!bash(heredoc));
    assert!(bash(&format!("{heredoc}\ngit tag v1")), "after the text");
    assert!(bash("python - <<'EOF' && git tag v1\nprint(1)\nEOF"));
    assert!(!bash("cat <<EOF\ngit tag v1\nEOF"));
    assert!(!bash("cat <<-\"END\" | sh -n\n\tx; git tag v1\n\tEND"));
    assert!(!bash("cat <<A <<B\ngit tag v1\nA\ngit tag v2\nB"));
    assert!(bash("cat <<A <<B\nx\nA\ny\nB\ngit tag v3"));
    assert!(!bash("cat <<< 'a; git tag v1'"));
    assert!(!bash("echo $((1<<2)); echo 'x; git tag v1'"));
    assert!(bash("echo $((1<<2)); git tag v1"), "a shift, not a heredoc");
    assert!(!bash("echo \"a; git tag v1\""));
    assert!(!bash("echo 'a && git tag v1'"));
    assert!(!bash("python -c \"print(\\\"x; git tag v1\\\")\""));
    assert!(bash("echo \"it's\"; git tag v1"), "an apostrophe in quotes");
    assert!(bash("echo it\\'s; git tag v1"), "an escaped one");
    assert!(!bash("echo $'a\\'; git tag v1'"));
    assert!(!bash("cargo build # then; git tag v1"));
    assert!(
        bash("# let's tag it\ngit tag v1"),
        "an apostrophe in a comment"
    );
    assert!(bash("echo a#b; git tag v1"), "# inside a word");
    assert!(command_matches(
        "git commit*",
        "git commit -m \"a; b\"",
        Shell::Bash
    ));
    assert!(!ps("$m = @'\ngit tag v4; git tag v5\n'@\ngit status"));
    assert!(ps("@\"\nnotes\n\"@ | Out-File n.txt; git tag v1"));
    assert!(!ps("echo \"a`\"; git tag v1\""));
    assert!(!ps("echo 'it''s; git tag v1'"));
    assert!(!ps("<# don't; git tag v1 #> git status"));
    assert!(ps("cargo test <# ok #>; git tag v1"));

    // The same text, read by the other shell: the escapes differ.
    assert!(bash("echo \"a`\"; git tag v1\""));
    assert!(ps("Get-ChildItem \"C:\\x\\\"; git tag v1"));
    assert!(!bash("Get-ChildItem \"C:\\x\\\"; git tag v1"));
    assert!(bash("echo \"today `date`\"; git tag v1"));
    assert!(!ps("echo \"today `date`\"; git tag v1"));
}

/// #332: a pattern is matched with each command of a line on its own, so
/// one with a separator outside quotes, or with what is taken off a
/// command's front, never matches. Refused when written, by
/// `create_rule_with` and `set_rule_triggers`, with why and what to give;
/// a separator in quotes, or one that only one shell splits, stays.
#[test]
fn a_command_pattern_that_never_matches_is_refused() {
    use nomd_core::RuleTrigger::{Command, Words};
    let mut s = store();
    for (pattern, why) in [
        ("curl * | sh", "split into its commands"),
        ("*&&*", "split into its commands"),
        ("cargo test* 2>&1*", "split into its commands"),
        ("cargo test*; git tag*", "split into its commands"),
        ("if ($?) { git tag* }", "split into its commands"),
        ("echo $(git tag*)", "split into its commands"),
        ("(cd x*)", "split into its commands"),
        ("git tag* # release", "split into its commands"),
        ("then git tag*", "as `git tag*`"),
        ("RUST_LOG=debug cargo run*", "as `cargo run*`"),
        ("\"git\" tag*", "as `git tag*`"),
        ("time", "start the pattern at the program"),
    ] {
        let err = s
            .create_rule_with(
                "project",
                "Never pipe into sh",
                false,
                &[Command(pattern.into())],
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("trigger `{pattern}` never matches")),
            "{pattern}: {err}"
        );
        assert!(err.contains(why), "{pattern}: {err}");
        // Each one never matches, as it was told.
        for shell in [Shell::Bash, Shell::PowerShell] {
            let command = pattern.replace('*', "x");
            assert!(
                !nomd_core::context::command_matches(pattern, &command, shell),
                "{pattern} matched {command}"
            );
        }
    }
    assert!(s.list_rules(true).unwrap().is_empty(), "none created");

    let r = s
        .create_rule_with(
            "project",
            "Tag with notes",
            false,
            &[Words("release".into())],
        )
        .unwrap();
    let err = s
        .set_rule_triggers(
            r,
            &[
                Words("release".into()),
                Command("git tag* && git push*".into()),
            ],
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("one pattern per command"), "{err}");
    assert_eq!(
        s.list_rules(false).unwrap()[0].triggers,
        vec![Words("release".into())],
        "unchanged"
    );

    // A separator in quotes is the command's text, and Bash's `\;` its
    // argument: they can match, and stay.
    for (pattern, command, shell) in [
        (
            "git commit -m \"*|*\"",
            "git commit -m \"a|b\"",
            Shell::Bash,
        ),
        (
            "git commit -m '*(#*)'",
            "git commit -m 'Fix (#12)'",
            Shell::PowerShell,
        ),
        ("echo a\\;*", "echo a\\;b", Shell::Bash),
    ] {
        assert!(
            nomd_core::context::command_matches(pattern, command, shell),
            "{pattern}"
        );
        s.set_rule_triggers(r, &[Command(pattern.into())])
            .unwrap_or_else(|e| panic!("{pattern}: {e}"));
    }
}

/// #308: an item that cannot be read fails the context instead of leaving
/// it out in silence; a number cited that is no item is still nothing.
#[test]
fn an_item_that_cannot_be_read_is_an_error_not_an_empty_context() {
    let mut s = store();
    s.start_session(Some("cc-1")).unwrap();
    let work = s
        .create_item(NewItem::new(Kind::Task, "Write the tokenizer cache"))
        .unwrap();
    let note = s
        .create_item(NewItem::new(
            Kind::Note,
            "The tokenizer cache is keyed by hash",
        ))
        .unwrap();
    s.link(work, LinkKind::Related, note).unwrap();
    let ask = |s: &mut Store, q: &str| s.context_prompt(q, &[], PROMPT_BUDGET, &DEFAULT_COUNTER);
    ask(&mut s, "look at #999").unwrap();
    assert!(s.compact_instructions().unwrap().is_some());

    // Text that is not UTF-8 in a column only the read of the item takes.
    s.connection()
        .execute(
            "UPDATE items SET created_at = CAST(x'ff' AS TEXT) WHERE id = ?1",
            [note],
        )
        .unwrap();
    assert!(s.get_item(note).is_err());
    assert!(ask(&mut s, &format!("look at #{note}")).is_err());
    assert!(s.compact_instructions().is_err());
    assert!(
        s.context_related(work, "MCP claim", &DEFAULT_COUNTER, None)
            .is_err()
    );
}

/// #535: the related decisions in steps, the judge reading with the store
/// free: one that another call gave the conversation meanwhile is not
/// listed again, nor is one discarded meanwhile, and the rest comes.
#[test]
fn related_decisions_given_while_the_judge_reads_do_not_come_twice() {
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let first = item(&mut s, Kind::Task, "Tokenizer", None, &["src/lexer.rs"]);
    let second = item(&mut s, Kind::Task, "Lookahead", None, &["src/parser.rs"]);
    s.start_session(Some("b")).unwrap();
    let both = item(
        &mut s,
        Kind::Decision,
        "Spans are byte offsets",
        None,
        &["src/lexer.rs", "src/parser.rs"],
    );
    let gone = item(&mut s, Kind::Note, "Old", None, &["src/lexer.rs"]);
    let stays = item(&mut s, Kind::Note, "Tabs", None, &["src/lexer.rs"]);
    s.start_session(Some("a")).unwrap();

    let read = s.related_ask(first).unwrap().judge(None);
    let other = s
        .context_related(second, "MCP show", &DEFAULT_COUNTER, None)
        .unwrap();
    assert!(other.text.contains(&format!("#{both} ")), "{}", other.text);
    s.set_status(gone, Status::Discarded, None).unwrap();
    let c = s.give_related(read, "MCP claim", &DEFAULT_COUNTER).unwrap();
    assert!(c.text.contains(&format!("#{stays} ")), "{}", c.text);
    for id in [both, gone] {
        assert!(!c.text.contains(&format!("#{id} ")), "#{id}: {}", c.text);
    }
}

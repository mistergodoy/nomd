//! The start of a session: the guide, the rules, the brief, the handoffs and
//! the titles, in order, under the limit of the harness.

use super::*;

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
    let again = resume(&mut s);
    assert!(again.is_empty(), "{again}");

    // After a compaction everything comes back.
    compact(&mut s);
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
        topic(&mut s, name, description);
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
    compact(&mut s);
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

    compact(&mut s);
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

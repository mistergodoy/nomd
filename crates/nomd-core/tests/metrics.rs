use nomd_core::context::{
    DEFAULT_COUNTER, PROMPT_BUDGET, Piece, RelevanceAsk, RelevanceJudge, START_BUDGET, Signal,
};
use nomd_core::metrics::{ItemOutcome, SignalCounts};
use nomd_core::topics::{NewTopic, NoJudge};
use nomd_core::{Actor, ItemPatch, Kind, LinkKind, NewItem, RefKind, Status, Store};

#[test]
fn hits_reads_noise_and_misses() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Task, t)).unwrap();
    let hit = new(&mut s, "will be changed");
    let read = new(&mut s, "will be read");
    let noise = new(&mut s, "never touched");
    // P4, behind five others: not even a title line at start (#95).
    let low = |s: &mut Store, t: &str| {
        let mut n = NewItem::new(Kind::Task, t);
        n.priority = 4;
        s.create_item(n).unwrap()
    };
    let pulled = low(&mut s, "pulled without being given");
    let changed = low(&mut s, "changed without being given");
    new(&mut s, "fifth title line at start, never touched");
    s.create_rule("project", "always rule", true).unwrap();
    // P1: a title line at start (#92). Working on it is not a miss.
    let mut n = NewItem::new(Kind::Task, "listed by title at start");
    n.priority = 1;
    let listed = s.create_item(n).unwrap();

    s.start_session(Some("claude-1")).unwrap();
    let start = s.context_start(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    let ctx = s
        .context_prompt(
            &format!("#{hit} #{read} #{noise}"),
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap();
    assert_eq!(ctx.injected, 3);

    s.update_item(
        hit,
        ItemPatch {
            priority: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    s.record_pull(read, "MCP show", "").unwrap();
    s.record_pull(pulled, "MCP show", "").unwrap();
    s.set_status(changed, Status::InProgress, None).unwrap();
    s.record_pull(listed, "MCP show", "").unwrap();
    s.set_status(listed, Status::InProgress, None).unwrap();
    s.create_item(NewItem::new(Kind::Note, "created here: not a miss"))
        .unwrap();

    let stats = s.session_stats(10).unwrap();
    assert_eq!(stats.len(), 1);
    let st = &stats[0];
    assert_eq!(
        (st.injected, st.hits, st.read, st.noise, st.misses),
        (3, 1, 1, 1, 2),
        "{st:?}"
    );
    assert!(!st.outcomes.contains_key(&listed), "{st:?}");
    assert!(!st.missed.contains(&listed), "{st:?}");
    assert_eq!(
        st.by_signal.get(&Some(Signal::Cited)),
        Some(&SignalCounts {
            given: 3,
            hits: 1,
            read: 1,
            noise: 1
        }),
        "{st:?}"
    );
    assert_eq!(st.by_signal.len(), 1, "{st:?}");
    assert_eq!(st.rules, 1);
    assert_eq!(st.prompts_with_context, 1);
    // Every piece of the start counts, the guide included (#103).
    assert!(st.start_tokens >= start.tokens as i64, "{st:?}");
    assert!(st.prompt_tokens > 0);
}

/// #248: an item the session changed before it was given and again after
/// is a hit; the first change still makes it a miss (worked on before it
/// was given).
#[test]
fn a_change_after_the_delivery_is_a_hit_even_after_an_earlier_one() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "claimed")).unwrap();
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.set_status(id, Status::InProgress, None).unwrap();
    // The claim an hour ago. Events are append-only: the trigger goes, in
    // this test's database only.
    s.connection()
        .execute_batch(
            "DROP TRIGGER events_append_only;
             UPDATE events SET at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour')
              WHERE field = 'status';",
        )
        .unwrap();
    let ctx = s
        .context_prompt(&format!("#{id}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    assert_eq!(ctx.injected, 1);
    s.update_item(
        id,
        ItemPatch {
            priority: Some(1),
            ..Default::default()
        },
    )
    .unwrap();

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(
        (st.injected, st.hits, st.read, st.noise),
        (1, 1, 0, 0),
        "{st:?}"
    );
    assert_eq!(st.missed, vec![id], "{st:?}");
}

/// #441: within one second, the event the delivery saw tells a change
/// before it from one after it. A change before the delivery is no hit
/// and makes the item a miss (worked on before it was given); a change
/// after it is a hit, and no miss.
#[test]
fn a_change_in_the_second_of_the_delivery_goes_by_the_event_it_saw() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Task, t)).unwrap();
    let before = new(&mut s, "changed just before it was given");
    let after = new(&mut s, "changed just after it was given");
    let sid = s.start_session(Some("claude-1")).unwrap();
    let raise = |s: &mut Store, id: i64| {
        s.update_item(
            id,
            ItemPatch {
                priority: Some(1),
                ..Default::default()
            },
        )
        .unwrap()
    };
    assert!(raise(&mut s, before));
    let ctx = s
        .context_prompt(
            &format!("#{before} #{after}"),
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap();
    assert_eq!(ctx.injected, 2);
    assert!(raise(&mut s, after));
    // All in one second. Events are append-only: the trigger goes, in this
    // test's database only.
    s.connection()
        .execute_batch(
            "DROP TRIGGER events_append_only;
             UPDATE events SET at = '2000-01-01T10:00:00Z';
             UPDATE injections SET at = '2000-01-01T10:00:00Z';",
        )
        .unwrap();

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(
        st.outcomes.get(&before),
        Some(&ItemOutcome::Noise),
        "{st:?}"
    );
    assert_eq!(st.outcomes.get(&after), Some(&ItemOutcome::Hit), "{st:?}");
    assert_eq!(st.missed, vec![before], "{st:?}");

    // A delivery recorded before `seen_event` was kept goes by the time: a
    // change in its second counts as after it.
    s.connection()
        .execute("UPDATE injections SET seen_event = NULL", [])
        .unwrap();
    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(st.outcomes.get(&before), Some(&ItemOutcome::Hit), "{st:?}");
    assert_eq!(st.outcomes.get(&after), Some(&ItemOutcome::Hit), "{st:?}");
    assert!(st.missed.is_empty(), "{st:?}");
}

/// #441: the entries need not be recorded in the order their text was read
/// in: a delivery whose judge took long is recorded after one that read a
/// later event. Every delivery counts, not only the first recorded: one
/// recorded second that read the event before the first change still came
/// before that change and the first pull, so the item is a hit and no
/// miss. In one session with entries from before `seen_event` was kept,
/// each goes by its own: such a delivery by the time.
#[test]
fn every_delivery_counts_not_only_the_first_recorded() {
    use nomd_core::metrics::MissEntry;
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s
        .create_item(NewItem::new(Kind::Task, "given twice"))
        .unwrap();
    let sid = s.start_session(Some("claude-1")).unwrap();
    let deliver = |s: &mut Store| {
        let ctx = s
            .context_prompt(&format!("#{id}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 1);
    };
    deliver(&mut s);
    // A compaction: the item may come again.
    s.reset_context().unwrap();
    deliver(&mut s);
    assert!(
        s.update_item(
            id,
            ItemPatch {
                priority: Some(1),
                ..Default::default()
            },
        )
        .unwrap()
    );
    s.record_pull(id, "MCP show", "the item").unwrap();
    let c = s.connection();
    let change: i64 = c
        .query_row(
            "SELECT id FROM events WHERE session_id = ?1 AND field = 'priority'",
            [sid],
            |r| r.get(0),
        )
        .unwrap();
    let deliveries: Vec<i64> = c
        .prepare(
            "SELECT id FROM injections
              WHERE origin = 'prompt' AND target_type = 'item' AND NOT title_only ORDER BY id",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let [first, second] = deliveries[..] else {
        panic!("{deliveries:?}")
    };
    // All in the second of the change.
    c.execute(
        "UPDATE injections SET at = (SELECT at FROM events WHERE id = ?1)",
        [change],
    )
    .unwrap();
    let seen = |delivery: i64, event: Option<i64>| {
        c.execute(
            "UPDATE injections SET seen_event = ?2 WHERE id = ?1",
            (delivery, event),
        )
        .unwrap();
    };
    let stat = || s.session_stat(sid).unwrap().unwrap();

    // The first recorded read the change; the second, the event before.
    seen(first, Some(change));
    seen(second, Some(change - 1));
    let st = stat();
    assert_eq!(st.outcomes.get(&id), Some(&ItemOutcome::Hit), "{st:?}");
    assert!(st.missed.is_empty(), "{st:?}");

    // The second from before `seen_event` was kept, in the second of the
    // change: by the time, before it.
    seen(second, None);
    let st = stat();
    assert_eq!(st.outcomes.get(&id), Some(&ItemOutcome::Hit), "{st:?}");
    assert!(st.missed.is_empty(), "{st:?}");

    // And in the second after it: both came after the change, so it is no
    // hit (the pull after them is a read) and the change is the miss.
    c.execute(
        "UPDATE injections SET at = strftime('%Y-%m-%dT%H:%M:%SZ', at, '+1 second')
          WHERE id = ?1",
        [second],
    )
    .unwrap();
    let st = stat();
    assert_eq!(st.outcomes.get(&id), Some(&ItemOutcome::Read), "{st:?}");
    assert_eq!(st.missed, vec![id], "{st:?}");
    assert_eq!(
        st.miss_entries.get(&id),
        Some(&MissEntry::Change(change)),
        "{st:?}"
    );
}

/// #301: a `show` before the delivery is the agent looking for the item (a
/// miss), not a read of what was given; only a `show` after it is. Within
/// one second too: the order the entries were recorded in tells, for the
/// miss as well (#441).
#[test]
fn a_show_before_the_delivery_is_not_a_read() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Task, t)).unwrap();
    let early = new(&mut s, "looked for an hour before it was given");
    let close = new(&mut s, "looked for in the second it was given");
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.record_pull(early, "MCP show", "the item").unwrap();
    s.record_pull(close, "MCP show", "the item").unwrap();
    // A compaction: the conversation lost both, a message brings them
    // whole, and the agent leaves them alone.
    s.reset_context().unwrap();
    let ctx = s
        .context_prompt(
            &format!("#{early} #{close}"),
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap();
    assert_eq!(ctx.injected, 2);
    // `early` pulled an hour before; `close` pulled in the second of the
    // delivery.
    s.connection()
        .execute(
            "UPDATE injections SET at = CASE WHEN origin = 'pulled' AND target_id = ?1
                                             THEN '2000-01-01T09:00:00Z'
                                             ELSE '2000-01-01T10:00:00Z' END",
            [early],
        )
        .unwrap();

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(
        (st.injected, st.hits, st.read, st.noise),
        (2, 0, 0, 2),
        "{st:?}"
    );
    assert_eq!(st.outcomes.get(&early), Some(&ItemOutcome::Noise));
    assert_eq!(st.outcomes.get(&close), Some(&ItemOutcome::Noise));
    assert_eq!(
        st.by_signal.get(&Some(Signal::Cited)),
        Some(&SignalCounts {
            given: 2,
            hits: 0,
            read: 0,
            noise: 2
        }),
        "{st:?}"
    );
    // Both looked for before they were given, `close` in the same second.
    assert_eq!(st.missed, vec![early, close], "{st:?}");

    // Pulled again, after the delivery: now a read, and still a miss.
    s.record_pull(early, "MCP show", "the item").unwrap();
    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!((st.read, st.noise), (1, 1), "{st:?}");
    assert_eq!(st.outcomes.get(&early), Some(&ItemOutcome::Read));
    assert!(st.missed.contains(&early), "{st:?}");
}

#[test]
fn sessions_without_activity_are_left_out() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    s.start_session(Some("idle")).unwrap();
    assert!(s.session_stats(10).unwrap().is_empty());
}

/// A subagent gets no context: what it pulls is not a miss of the session,
/// its tokens stay apart, and its change to an item the main conversation
/// was given still makes that a hit (the work was handed to it) (#150).
#[test]
fn a_subagent_is_counted_apart() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let given = s.create_item(NewItem::new(Kind::Task, "given")).unwrap();
    let mut n = NewItem::new(Kind::Task, "only the subagent reads it");
    n.priority = 4;
    let other = s.create_item(n).unwrap();
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.context_prompt(&format!("#{given}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();

    s.set_agent(Some("agent-1".into()));
    s.record_text(
        "start",
        Piece::Guide,
        Some("SubagentStart"),
        "a guide",
        &DEFAULT_COUNTER,
    )
    .unwrap();
    s.record_pull(other, "MCP show", "the item").unwrap();
    s.set_status(given, Status::InProgress, None).unwrap();
    s.set_agent(None);

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!((st.injected, st.hits, st.misses), (1, 1, 0), "{st:?}");
    assert_eq!((st.subagents, st.subagent_pulls), (1, 1));
    assert!(st.subagent_tokens > 0);
    assert_eq!(
        st.start_tokens, 0,
        "the subagent's guide is not the session's start"
    );
}

/// #306: a subagent's pulls are the items it got whole, each once. The
/// related decisions a `start` brings as title lines are no pull, nor is a
/// second `show` of the same item; another subagent that pulls the item
/// needed it too and counts apart.
#[test]
fn a_subagents_pulls_are_the_items_it_got_whole() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let work = s.create_item(NewItem::new(Kind::Bug, "the work")).unwrap();
    for t in ["first decision", "second decision", "third decision"] {
        let d = s.create_item(NewItem::new(Kind::Decision, t)).unwrap();
        s.link(work, LinkKind::Related, d).unwrap();
    }
    let sid = s.start_session(Some("claude-1")).unwrap();

    s.set_agent(Some("agent-1".into()));
    s.record_pull(work, "MCP start", "#1 bug: the work")
        .unwrap();
    s.context_related(work, "MCP start", &DEFAULT_COUNTER, None)
        .unwrap();
    s.record_pull(work, "MCP show", "#1: nothing changed")
        .unwrap();
    s.set_agent(Some("agent-2".into()));
    s.record_pull(work, "MCP show", "#1 bug: the work").unwrap();
    s.set_agent(None);

    let titles: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM injections
              WHERE origin = 'pulled' AND target_type = 'item' AND title_only = 1
                AND agent = 'agent-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(titles, 3, "the start brought the decisions as titles");
    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!((st.subagents, st.subagent_pulls), (2, 2), "{st:?}");
}

/// #212: every line of the context history has tokens (pulls of `show`
/// and `todo` included, and old pulls recorded without them, by their kept
/// text), and the session's total is the sum of its lines.
#[test]
fn the_total_is_the_sum_of_the_history_lines() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "given")).unwrap();
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.context_start(START_BUDGET, &DEFAULT_COUNTER).unwrap();
    s.context_prompt(&format!("#{id}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    s.record_pull(id, "MCP show", "#1 task: given\nstatus: open")
        .unwrap();
    s.record_text(
        "stop",
        Piece::Stop,
        Some("Stop"),
        "record a handoff",
        &DEFAULT_COUNTER,
    )
    .unwrap();
    // A handoff read with `todo`.
    let other = s.start_session(Some("claude-0")).unwrap();
    s.record_session("did a", "do b").unwrap();
    s.set_session(Some(sid));
    let mark = s.event_mark().unwrap();
    let read = s.get_session(other).unwrap().unwrap();
    s.record_handoffs_read(&[read], "MCP todo", mark).unwrap();
    // A pull recorded before #212: no tokens, its text kept.
    s.record_pull(id, "nomd show", "#1 task: given, again")
        .unwrap();
    s.connection()
        .execute(
            "UPDATE injections SET tokens = NULL WHERE id = (SELECT max(id) FROM injections)",
            [],
        )
        .unwrap();

    let log = s.injection_log(sid).unwrap();
    for j in &log {
        assert!(j.tokens.is_some_and(|t| t > 0), "{j:?}");
    }
    let st = s.session_stat(sid).unwrap().unwrap();
    let sum: i64 = log.iter().filter_map(|j| j.tokens).sum();
    assert_eq!(st.tokens(), sum, "{st:?}");
    assert!(st.pulled_tokens > 0 && st.other_tokens > 0, "{st:?}");
    // The same total in every session listing.
    let listed = s.session_stats(10).unwrap();
    let row = listed.iter().find(|r| r.session_id == sid).unwrap();
    assert_eq!(row.tokens(), sum);
}

/// #305: the rules a shell command brings before it runs are recorded as a
/// prompt's entries, and are no message, in a session from before the log
/// (no message hook call) too: one message, then `git tag v1` and `gh
/// release create v1`, each in its own second, is one message.
#[test]
fn the_rules_a_command_brings_are_no_message() {
    use nomd_core::RuleTrigger::Command;
    use nomd_core::context::{COMMAND_BUDGET, Shell};
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "given")).unwrap();
    for (text, trigger) in [
        ("Write the release notes by hand", "git tag*"),
        ("Publish a release only after CI", "gh release*"),
    ] {
        s.create_rule_with("project", text, false, &[Command(trigger.into())])
            .unwrap();
    }
    let sid = s.start_session(Some("claude-1")).unwrap();
    let at = |s: &Store, hour: u32| {
        s.connection()
            .execute(
                "UPDATE injections SET at = ?1 WHERE at NOT LIKE '2000-%'",
                [format!("2000-01-01T{hour:02}:00:00Z")],
            )
            .unwrap();
    };
    s.set_context_via(Some("UserPromptSubmit".into()));
    s.context_prompt(&format!("#{id}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    at(&s, 10);
    let message_tokens = s.session_stat(sid).unwrap().unwrap().prompt_tokens;
    s.set_context_via(Some("PreToolUse".into()));
    for (hour, command) in [(11, "git tag v1"), (12, "gh release create v1")] {
        let c = s
            .context_command(command, Shell::Bash, COMMAND_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(c.injected, 1, "{}", c.text);
        at(&s, hour);
    }

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!((st.prompts_with_context, st.rules), (1, 2), "{st:?}");
    // Their tokens count with the messages'.
    assert!(st.prompt_tokens > message_tokens, "{st:?}");
}

/// #305: with the session's log, a message's entries are told by its hook's
/// call, not by their second: a message whose entries cross a second (the
/// line of the start that did not arrive goes before the judge runs) is
/// one, and two messages in one second are two, for the judge's failures
/// too. A message hook that gave nothing (an automatic message) is none.
#[test]
fn a_message_is_told_by_its_hook_call() {
    use nomd_core::session_log::{CallVia, NewCall};
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Note, t)).unwrap();
    new(&mut s, "Sessões compartilhadas entre worktrees");
    new(&mut s, "Parser de configuração");
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.set_context_via(Some("UserPromptSubmit".into()));
    let at = |s: &Store, second: u32| {
        s.connection()
            .execute(
                "UPDATE injections SET at = ?1 WHERE at NOT LIKE '2000-%'",
                [format!("2000-01-01T10:00:{second:02}Z")],
            )
            .unwrap();
    };
    let message = |s: &mut Store, text: &str, missed: bool, second: u32| {
        let mark = s.call_mark().unwrap();
        if missed {
            s.record_text(
                "prompt",
                Piece::MissedStart,
                None,
                "nomd: the start did not arrive",
                &DEFAULT_COUNTER,
            )
            .unwrap();
            at(s, second - 1);
        }
        let ctx = s
            .context_prompt_with(text, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, Some(&Failing))
            .unwrap();
        assert!(ctx.judge_error.is_some(), "{text}");
        at(s, second);
        let mut call = NewCall::new(CallVia::Hook, "UserPromptSubmit");
        call.args = Some(text);
        s.log_call(&mark, &call).unwrap();
    };
    let counts = |s: &Store| {
        let st = s.session_stat(sid).unwrap().unwrap();
        (st.prompts_with_context, st.prompts_judge_failed)
    };
    message(&mut s, "sessões em worktrees", true, 1);
    assert_eq!(counts(&s), (1, 1), "one message over two seconds");
    // An automatic message: its hook gives nothing.
    let mark = s.call_mark().unwrap();
    s.log_call(&mark, &NewCall::new(CallVia::Hook, "UserPromptSubmit"))
        .unwrap();
    message(&mut s, "parser de configuração", false, 1);
    assert_eq!(counts(&s), (2, 2), "two messages in one second");
}

/// A relevance judge that fails, as a revoked key or a dead network make
/// it fail.
struct Failing;

impl RelevanceJudge for Failing {
    fn relevant(&self, _: &RelevanceAsk<'_>) -> Result<Vec<String>, String> {
        Err("no answer".into())
    }
}

/// #291: the messages the relevance judge failed on count apart, and the
/// entries it let through unfiltered count under `judge_failed`, apart
/// from the ones no judge was asked about.
#[test]
fn the_messages_the_judge_failed_on_count_apart() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Note, t)).unwrap();
    new(&mut s, "Sessões compartilhadas entre worktrees");
    new(&mut s, "Parser de configuração");
    let cited = new(&mut s, "Backups antes de cada migração");
    let sid = s.start_session(Some("claude-1")).unwrap();
    // Each message in its own second, as the metrics tell them apart.
    let at = |s: &Store, hour: u32| {
        s.connection()
            .execute(
                "UPDATE injections SET at = ?1 WHERE at NOT LIKE '2000-%'",
                [format!("2000-01-01T{hour:02}:00:00Z")],
            )
            .unwrap();
    };

    // The first failure: its entries marked, and the hook's notice.
    let ctx = s
        .context_prompt_with(
            "sessões em worktrees",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&Failing),
        )
        .unwrap();
    assert!(ctx.judge_error.is_some());
    s.record_text(
        "prompt",
        Piece::JudgeFailed,
        None,
        "nomd: the relevance judge failed",
        &DEFAULT_COUNTER,
    )
    .unwrap();
    at(&s, 10);
    // A message with nothing weak: no judge asked.
    s.context_prompt(&format!("#{cited}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    at(&s, 11);
    // A later failure: no notice, its entries marked.
    let ctx = s
        .context_prompt_with(
            "parser de configuração",
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
            Some(&Failing),
        )
        .unwrap();
    assert!(ctx.judge_error.is_some());
    at(&s, 12);

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(st.prompts_with_context, 3, "{st:?}");
    assert_eq!(st.prompts_judge_failed, 2, "{st:?}");
    let given = |signal: Signal| st.by_signal.get(&Some(signal)).map_or(0, |o| o.given);
    assert_eq!(given(Signal::JudgeFailed), 2, "{st:?}");
    assert_eq!(given(Signal::Text), 2, "{st:?}");
    assert_eq!(given(Signal::Cited), 1, "{st:?}");
    assert_eq!(given(Signal::Judged), 0, "{st:?}");
}

/// A relevance judge that keeps the first `n` entries it is asked about.
struct Keeps(usize);

impl RelevanceJudge for Keeps {
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> Result<Vec<String>, String> {
        let keys = ask.candidates.iter().map(|c| c.key.clone());
        Ok(keys.take(self.0).collect())
    }
}

/// #503: what the judge did on each message is on the hook's call: one it
/// answered and left everything out of, which records nothing given,
/// counts apart from one with nothing to ask and one with no judge.
#[test]
fn what_the_judge_did_on_each_message_is_counted() {
    use nomd_core::session_log::{CallVia, JudgeOutcome, JudgeRun, NewCall};
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Note, t)).unwrap();
    new(&mut s, "Sessões compartilhadas entre worktrees");
    new(&mut s, "Parser de configuração");
    new(&mut s, "Backups antes de cada migração");
    let sid = s.start_session(Some("claude-1")).unwrap();
    let mut message = |text: &str, judge: Option<&dyn RelevanceJudge>| {
        let mark = s.call_mark().unwrap();
        let ctx = s
            .context_prompt_with(text, &[], PROMPT_BUDGET, &DEFAULT_COUNTER, judge)
            .unwrap();
        let run = JudgeRun::of(&ctx, judge.is_some());
        let mut call = NewCall::new(CallVia::Hook, "UserPromptSubmit");
        call.judge = Some(&run);
        s.log_call(&mark, &call).unwrap();
        ctx.text.is_empty()
    };
    assert!(message("sessões em worktrees", Some(&Keeps(0))));
    assert!(!message("sessões em worktrees", Some(&Keeps(1))));
    assert!(message("xyzzy", Some(&Keeps(1))));
    assert!(!message("parser de configuração", Some(&Failing)));
    assert!(!message("backups da migração", None));
    // An automatic message, or one from before v43: no count.
    let mark = s.call_mark().unwrap();
    s.log_call(&mark, &NewCall::new(CallVia::Hook, "UserPromptSubmit"))
        .unwrap();

    let judge = s.session_stat(sid).unwrap().unwrap().judge;
    let n = |o| judge.count(o);
    assert_eq!(
        [
            n(JudgeOutcome::Answered),
            n(JudgeOutcome::Idle),
            n(JudgeOutcome::Failed),
            n(JudgeOutcome::NoJudge),
            n(JudgeOutcome::Declined),
        ],
        [2, 1, 1, 1, 0]
    );
    assert_eq!((judge.asked, judge.kept, judge.waits.len()), (2, 1, 3));
    let calls = s.session_calls(sid).unwrap();
    let first = calls[0].judge.as_ref().unwrap();
    assert_eq!((first.asked, first.kept, first.dropped), (1, 0, 1));
    assert_eq!(
        calls[3].judge.as_ref().unwrap().error.as_deref(),
        Some("no answer")
    );
    assert_eq!(calls[5].judge, None);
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

/// #304: a tag or a file reference put on or taken off an item is a change
/// of it, as in the context: a hit if it was given, a miss if it was not,
/// and only after the delivery.
#[test]
fn a_tag_or_a_reference_is_a_change_of_the_item() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    topic(
        &mut s,
        "parser",
        "Reading the configuration files: parser, syntax.",
    );
    let new = |s: &mut Store, t: &str| s.create_item(NewItem::new(Kind::Decision, t)).unwrap();
    let tagged = new(&mut s, "given, then tagged");
    let filed = new(&mut s, "given, then a file added");
    let unfiled = new(&mut s, "given, then a file removed");
    let before = new(&mut s, "a file added, then given");
    let untouched = new(&mut s, "given, never touched");
    let looked_up = new(&mut s, "a file added without being given");
    s.add_ref(unfiled, RefKind::File, "src/old.rs").unwrap();
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.add_ref(before, RefKind::File, "src/a.rs").unwrap();
    let ctx = s
        .context_prompt(
            &format!("#{tagged} #{filed} #{unfiled} #{before} #{untouched}"),
            &[],
            PROMPT_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap();
    assert_eq!(ctx.injected, 5);
    s.add_tag(tagged, "parser").unwrap();
    s.add_ref(filed, RefKind::File, "src/a.rs").unwrap();
    s.remove_ref(unfiled, RefKind::File, "src/old.rs").unwrap();
    s.add_ref(looked_up, RefKind::File, "src/a.rs").unwrap();

    let st = s.session_stat(sid).unwrap().unwrap();
    for id in [tagged, filed, unfiled] {
        assert_eq!(st.outcomes[&id], ItemOutcome::Hit, "#{id}: {st:?}");
    }
    for id in [before, untouched] {
        assert_eq!(st.outcomes[&id], ItemOutcome::Noise, "#{id}: {st:?}");
    }
    assert_eq!(st.missed, vec![before, looked_up], "{st:?}");
}

/// #304: a topic merge swaps the tags of every item that had it, but the
/// session changed the topic, not the items. A tag it put itself right
/// before the merge still counts.
#[test]
fn a_topic_merge_is_no_change_of_its_items() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    topic(
        &mut s,
        "parser",
        "Reading the configuration files: parser, syntax.",
    );
    topic(
        &mut s,
        "lexer",
        "Splitting the source text into tokens: lexer, scanner.",
    );
    let new = |s: &mut Store, t: &str, tags: &[&str]| {
        let mut n = NewItem::new(Kind::Decision, t);
        n.tags = tags.iter().map(|t| t.to_string()).collect();
        s.create_item(n).unwrap()
    };
    let given = new(&mut s, "given, with the merged topic", &["lexer"]);
    new(&mut s, "with the merged topic", &["lexer"]);
    new(&mut s, "with both topics", &["lexer", "parser"]);
    let tagged = new(&mut s, "tagged right before the merge", &[]);
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.context_prompt(&format!("#{given}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
        .unwrap();
    s.add_tag(tagged, "parser").unwrap();
    assert_eq!(s.merge_topic("lexer", "parser").unwrap(), 3);

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(st.outcomes[&given], ItemOutcome::Noise, "{st:?}");
    assert_eq!(st.missed, vec![tagged], "{st:?}");
}

/// #756: a tag the session took off or swapped by hand right before merging
/// its topic is a change of the item, though its events look like the
/// merge's. A merge recorded before it said where it begins cannot tell.
#[test]
fn a_tag_changed_by_hand_right_before_the_merge_counts() {
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    topic(
        &mut s,
        "parser",
        "Reading the configuration files: parser, syntax.",
    );
    topic(
        &mut s,
        "lexer",
        "Splitting the source text into tokens: lexer, scanner.",
    );
    let new = |s: &mut Store, t: &str| {
        let mut n = NewItem::new(Kind::Decision, t);
        n.tags = vec!["lexer".to_owned()];
        s.create_item(n).unwrap()
    };
    let merged = new(&mut s, "left to the merge");
    let swapped = new(&mut s, "swapped by hand");
    let untagged = new(&mut s, "taken off by hand");
    let sid = s.start_session(Some("claude-1")).unwrap();
    s.context_prompt(
        &format!("#{merged} #{swapped} #{untagged}"),
        &[],
        PROMPT_BUDGET,
        &DEFAULT_COUNTER,
    )
    .unwrap();
    s.remove_tag(swapped, "lexer").unwrap();
    s.add_tag(swapped, "parser").unwrap();
    s.remove_tag(untagged, "lexer").unwrap();
    assert_eq!(s.merge_topic("lexer", "parser").unwrap(), 1);

    let st = s.session_stat(sid).unwrap().unwrap();
    assert_eq!(st.outcomes[&merged], ItemOutcome::Noise, "{st:?}");
    assert_eq!(st.outcomes[&swapped], ItemOutcome::Hit, "{st:?}");
    assert_eq!(st.outcomes[&untagged], ItemOutcome::Hit, "{st:?}");
}

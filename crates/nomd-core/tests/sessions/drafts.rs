//! The handoff of a session that ends without one: its draft, and the summary
//! a model writes in its place.

use super::*;

#[test]
fn a_session_that_ends_without_a_handoff_leaves_its_draft_as_one() {
    let mut s = store();
    let sid = s.start_session(Some("claude-a")).unwrap();
    // The baseline: what was already changed when it opened.
    let before = files(&["old.rs"]);
    s.note_activity(&Activity {
        files: &before,
        head: Some("1111111aaaa"),
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    let made = s.create_item(NewItem::new(Kind::Task, "made")).unwrap();
    let closed = s.create_item(NewItem::new(Kind::Task, "done")).unwrap();
    done(&mut s, closed).unwrap();
    s.claim(made, &nomd_core::session_holder(sid)).unwrap();
    let prompt = format!("Fix the upload {}", "x".repeat(400));
    let after = files(&["old.rs", "src/new.rs"]);
    s.note_activity(&Activity {
        prompt: Some(&prompt),
        files: &after,
        head: Some("2222222bbbb"),
        branch: None,
        transcript: None,
    })
    .unwrap();

    let d = s.draft(sid).unwrap();
    assert_eq!(d.files, ["src/new.rs"], "only what changed since it opened");
    assert_eq!(d.claimed, [made]);
    assert!(d.did_something());

    s.end_session(Some("2222222bbbb")).unwrap();
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    let summary = h.summary.unwrap();
    assert!(
        summary.contains("last request: \"Fix the upload"),
        "{summary}"
    );
    assert!(summary.contains('…'), "cut: {summary}");
    assert!(
        summary.contains(&format!("created #{made}, #{closed}")),
        "{summary}"
    );
    assert!(
        summary.contains("src/new.rs") && !summary.contains("old.rs"),
        "{summary}"
    );
    assert!(summary.contains("commits: 1111111..2222222"), "{summary}");
    assert!(
        h.next_step.unwrap().contains(&format!("continue #{made}")),
        "names what it held"
    );
    assert_eq!(
        s.get_item(made).unwrap().claimed_by,
        None,
        "claims released"
    );
    assert_eq!(pending(&s), vec![sid], "an automatic handoff is pending");
    assert_eq!(s.sessions_to_summarize().unwrap(), vec![sid]);
    let text = nomd_core::render::handoff(&s.get_session(sid).unwrap().unwrap());
    assert!(text.contains("automatic"), "{text}");
}

#[test]
fn a_session_that_did_nothing_leaves_no_handoff() {
    let mut s = store();
    let sid = s.start_session(Some("claude-q")).unwrap();
    s.note_activity(&Activity {
        prompt: Some("what does verify check?"),
        ..Activity::default()
    })
    .unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.summary, None);
    let draft = s.draft(sid).unwrap();
    assert_eq!(
        draft.last_prompt.as_deref(),
        Some("what does verify check?")
    );
    assert!(pending(&s).is_empty());
}

/// `prefix01.txt`, `prefix02.txt`… for each number of `range`.
fn numbered(prefix: &str, range: std::ops::RangeInclusive<usize>) -> Vec<String> {
    range.map(|i| format!("{prefix}{i:02}.txt")).collect()
}

/// What a hook in a session's turn sees: only the files.
fn saw(s: &mut Store, files: &[String]) {
    s.note_activity(&Activity {
        files,
        ..Activity::default()
    })
    .unwrap();
}

/// #284: past 50 changed files, the baseline and the files of each hook
/// are kept whole. A file the session makes after the 50th in order
/// counts, and the baseline's files do not once others leave the status.
#[test]
fn more_than_fifty_changed_files_are_compared_whole() {
    let before = numbered("b", 1..=60);

    // It makes z.txt, which sorts after all of them; then someone else
    // commits b01…b10.
    let mut s = store();
    let sid = s.start_session(Some("claude-z")).unwrap();
    saw(&mut s, &before);
    let mut now = before.clone();
    now.push("z.txt".into());
    saw(&mut s, &now);
    assert_eq!(s.draft(sid).unwrap().files, ["z.txt"]);
    saw(&mut s, &now[10..]);
    assert_eq!(s.draft(sid).unwrap().files, ["z.txt"]);
    s.end_session(None).unwrap();
    let summary = s.get_session(sid).unwrap().unwrap().summary.unwrap();
    assert!(
        summary.contains("z.txt") && !summary.contains("b5"),
        "{summary}"
    );

    // It touches nothing while someone else commits b01…b10: nothing is
    // its own, and it leaves no handoff.
    let mut s = store();
    let sid = s.start_session(Some("claude-none")).unwrap();
    saw(&mut s, &before);
    saw(&mut s, &before[10..]);
    let d = s.draft(sid).unwrap();
    assert!(d.files.is_empty(), "{:?}", d.files);
    assert!(!d.did_something());
    s.end_session(None).unwrap();
    assert_eq!(s.get_session(sid).unwrap().unwrap().summary, None);
}

/// #284: the draft names its first `SHOWN_FILES` files (12) and counts
/// the rest; all of them stay the session's between its turns.
#[test]
fn a_session_with_sixty_files_of_its_own_keeps_them_all() {
    let mut s = store();
    let sid = s.start_session(Some("claude-sixty")).unwrap();
    s.note_idle(&Activity::default()).unwrap();
    saw(&mut s, &[]);
    s.set_turn_open(true).unwrap();
    let mine = numbered("f", 1..=60);
    saw(&mut s, &mine);
    // The turn ends; someone else makes x.txt before the next message.
    s.set_turn_open(false).unwrap();
    let mut now = mine.clone();
    now.push("x.txt".into());
    let next = Activity {
        files: &now,
        ..Activity::default()
    };
    s.note_idle(&next).unwrap();
    s.note_activity(&next).unwrap();

    let d = s.draft(sid).unwrap();
    assert_eq!(d.files, mine, "x.txt came while it was idle");
    assert!(d.line().contains("60 file(s) changed"), "{}", d.line());
    let summary = d.summary();
    assert!(
        summary.contains("f01.txt, f02.txt")
            && summary.contains("f12.txt (+48 more)")
            && !summary.contains("f13.txt"),
        "{summary}"
    );
}

#[test]
fn the_agents_handoff_is_never_replaced() {
    let mut s = store();
    let sid = s.start_session(Some("claude-r")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.record_session("did x", "do y").unwrap();
    s.create_item(NewItem::new(Kind::Task, "z")).unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.summary.as_deref(), Some("did x"));
    assert_eq!(h.handoff_source, None);
    assert!(s.sessions_to_summarize().unwrap().is_empty());
}

#[test]
fn a_model_rewrites_the_draft_handoff_once() {
    let mut s = store();
    let sid = s.start_session(Some("claude-m")).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.end_session(None).unwrap();

    let job = s.take_summary_job(sid).unwrap().unwrap();
    assert_eq!(job.transcript, "/tmp/t.jsonl");
    assert!(job.draft.contains("created #1"), "{}", job.draft);
    assert!(s.take_summary_job(sid).unwrap().is_none(), "once");
    assert!(s.sessions_to_summarize().unwrap().is_empty());

    assert!(
        s.set_model_handoff(sid, "Started #1.", "Finish #1.")
            .unwrap()
    );
    let h = s.get_session(sid).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("model"));
    assert_eq!(h.summary.as_deref(), Some("Started #1."));
    assert_eq!(pending(&s), vec![sid]);

    // Resumed, it records its own: the model's is no longer wanted.
    s.start_session(Some("claude-m")).unwrap();
    s.record_session("Did #1 by hand", "Ship").unwrap();
    assert!(!s.set_model_handoff(sid, "late", "late").unwrap());
    assert_eq!(
        s.get_session(sid).unwrap().unwrap().summary.as_deref(),
        Some("Did #1 by hand")
    );
}

/// A session that ends without a handoff and has a transcript for the
/// model: its draft becomes its handoff.
fn ends_with_a_draft(s: &mut Store, external: &str, title: &str) -> i64 {
    let id = s.start_session(Some(external)).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, title)).unwrap();
    s.end_session(None).unwrap();
    let h = s.get_session(id).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    id
}

/// #333: the model's rewrite of a draft handoff is no new version. The
/// summary runs detached after the end: a session that got the draft
/// before it landed has the handoff as it is now, is not given it again,
/// and takes it over when it records its own; the next start leaves it out.
#[test]
fn a_model_rewrite_after_the_draft_was_given_is_the_same_version() {
    let mut s = store();
    let n = ends_with_a_draft(&mut s, "claude-n", "x");
    let draft = s.get_session(n).unwrap().unwrap().summary.unwrap();
    assert!(start(&mut s, "claude-n1").contains(&draft));
    let n1 = s.actor().session_id.unwrap();

    assert!(s.take_summary_job(n).unwrap().is_some());
    assert!(s.set_model_handoff(n, "Started #1.", "Finish #1.").unwrap());
    assert!(s.handoff_given(n).unwrap(), "the version it got");
    let again = resume(&mut s);
    assert!(!again.contains("Started #1."), "{again}");

    s.record_session("did N1", "do N1b").unwrap();
    assert_eq!(s.get_session(n).unwrap().unwrap().taken_over_by, Some(n1));
    assert_eq!(pending(&s), vec![n1]);
    let text = start(&mut s, "claude-n2");
    assert!(
        text.contains("did N1") && !text.contains("Started #1."),
        "{text}"
    );
}

/// #333: the model's rewrite covers what its draft covered, up to the same
/// event. What the session, resumed meanwhile, wrote after the draft still
/// asks for a handoff, and the draft made again at its end is a new version
/// for a session that got the first one.
#[test]
fn a_model_rewrite_covers_what_its_draft_covered() {
    let mut s = store();
    let n = ends_with_a_draft(&mut s, "claude-n", "x");
    start(&mut s, "claude-c");
    let c = s.actor().session_id.unwrap();
    assert!(s.handoff_given(n).unwrap());

    // N is resumed and writes before the summary lands.
    s.start_session(Some("claude-n")).unwrap();
    let y = s.create_item(NewItem::new(Kind::Task, "y")).unwrap();
    assert!(s.take_summary_job(n).unwrap().is_some());
    assert!(s.set_model_handoff(n, "Started #1.", "Finish #1.").unwrap());
    assert!(s.needs_handoff().unwrap(), "#{y} is after the handoff");

    // Its end makes the draft again, with #y: new to C.
    s.end_session(None).unwrap();
    let again = s.get_session(n).unwrap().unwrap();
    assert_eq!(again.handoff_source.as_deref(), Some("draft"));
    assert!(again.summary.unwrap().contains(&format!("#{y}")));
    s.set_session(Some(c));
    assert!(!s.handoff_given(n).unwrap(), "a new draft");
    s.record_session("did C", "do C2").unwrap();
    assert_eq!(s.get_session(n).unwrap().unwrap().taken_over_by, None);
}

#[test]
fn an_automatic_handoff_is_cut_to_the_room_left() {
    // #172: written when a session ends, it cannot be refused.
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(109);
    s.record_session(&long, "Go on with the parser").unwrap();
    let sid = s.start_session(Some("claude-m")).unwrap();
    s.note_activity(&nomd_core::draft::Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..nomd_core::draft::Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.end_session(None).unwrap();
    s.take_summary_job(sid).unwrap().unwrap();
    let summary = "The model summarized a long transcript at length. ".repeat(100);
    assert!(s.set_model_handoff(sid, &summary, "Finish #1.").unwrap());
    let h = s.get_session(sid).unwrap().unwrap();
    let got = h.summary.unwrap();
    assert!(got.ends_with('…'), "{got}");
    assert!(got.chars().count() < summary.chars().count() / 2, "{got}");
    assert!(got.chars().count() >= 200, "{got}");
    assert_eq!(h.next_step.as_deref(), Some("Finish #1."));
}

/// A session that changes files, with a long last message, and ends
/// without a handoff: its draft becomes one.
fn ends_without_a_handoff(s: &mut Store, n: usize) -> i64 {
    let sid = s.start_session(Some(&format!("claude-{n}"))).unwrap();
    works_and_ends(s, n);
    sid
}

/// The rest of [`ends_without_a_handoff`], for the session already open.
fn works_and_ends(s: &mut Store, n: usize) {
    saw(s, &[]);
    let prompt = format!(
        "Session {n}: {}",
        "go on with the parser and the lexer ".repeat(10)
    );
    let changed = numbered(&format!("crates/parser/src/lexer_{n}_"), 1..=12);
    s.note_activity(&Activity {
        prompt: Some(&prompt),
        files: &changed,
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.end_session(None).unwrap();
}

/// #286: sessions ending in a row without a handoff, with the start's
/// budget all but full. Each automatic handoff used to keep 200 + 200
/// characters however full the budget was, and they piled up past it.
/// Now one is cut to the room left, and with too little room it is
/// written whole but closed: in the history, not at the start.
#[test]
fn automatic_handoffs_never_take_the_start_past_its_budget() {
    use nomd_core::context::START_BUDGET;
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(91);
    let a = s.record_session(&long, "Go on with the parser").unwrap();

    let mut sessions = Vec::new();
    for n in 1..=10 {
        sessions.push(ends_without_a_handoff(&mut s, n));
        assert!(
            start_tokens(&s) <= START_BUDGET,
            "after {n}: {}",
            start_tokens(&s)
        );
    }
    let (mut whole, mut cut, mut closed) = (0, 0, 0);
    for &id in &sessions {
        let h = s.get_session(id).unwrap().unwrap();
        assert_eq!(h.handoff_source.as_deref(), Some("draft"));
        let summary = h.summary.clone().unwrap();
        let draft = s.draft(id).unwrap().summary();
        match (h.taken_over_at.is_some(), summary == draft) {
            (false, true) => whole += 1,
            (false, false) => {
                assert!(summary.ends_with('…'), "{summary}");
                assert!(summary.chars().count() >= 200, "{summary}");
                cut += 1;
            }
            (true, keeps_all) => {
                assert!(keeps_all, "written whole: {summary}");
                assert_eq!(h.taken_over_by, None, "no session took it over");
                closed += 1;
            }
        }
    }
    assert!(whole > 0 && cut > 0 && closed > 0, "{whole} {cut} {closed}");
    assert_eq!(whole + cut + closed, 10);
    // The event says why: no one closed it.
    let last = *sessions.last().unwrap();
    let why: String = s
        .connection()
        .query_row(
            "SELECT new_value FROM events
              WHERE target_type = 'session' AND target_id = ?1 AND field = 'taken_over'",
            [last],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(why, "no room at the start");
    // Told apart from one closed by hand (#489).
    let without = s.handoffs_without_room().unwrap();
    assert_eq!(without.len(), closed);
    assert!(without.contains(&last) && !without.contains(&a));
    let text = start(&mut s, "b");
    assert!(!text.contains(&format!("session {last} (")), "{text}");
    // One line names them, the first eight and how many more (#489).
    let said = "No room for the automatic handoff of session(s) ";
    let crowded = s.handoffs_crowded_out().unwrap();
    assert_eq!(crowded, without.iter().copied().collect::<Vec<_>>());
    let mut names = crowded
        .iter()
        .take(8)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    if closed > 8 {
        names += &format!(" and {} more", closed - 8);
    }
    assert_eq!(text.matches(said).count(), 1, "{text}");
    assert!(text.contains(&format!("{said}{names}: ")), "{text}");

    // Room again: the next one is pending.
    s.close_handoff(a).unwrap();
    assert_eq!(s.handoffs_without_room().unwrap(), without);
    let next = ends_without_a_handoff(&mut s, 11);
    assert!(pending(&s).contains(&next));
    assert!(start_tokens(&s) <= START_BUDGET);

    // Those that took the room closed, the start says no more of it.
    for id in pending(&s) {
        if id != next {
            s.close_handoff(id).unwrap();
        }
    }
    assert_eq!(s.handoffs_without_room().unwrap(), without);
    let text = start(&mut s, "c");
    assert!(text.contains(&format!("session {next} (")), "{text}");
    assert!(!text.contains(said), "{text}");
}

/// #855: what was left out is told by when each handoff was recorded, not by
/// the order the sessions opened in.
#[test]
fn a_session_opened_before_the_pending_one_is_named_when_left_out() {
    let mut s = store();
    let early = s.start_session(Some("claude-early")).unwrap();
    let past = s.start_session(Some("claude-past")).unwrap();
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(110);

    // Left out by a handoff closed since: of the past.
    start(&mut s, "full");
    let full = s.record_session(&long, "Go on with the parser").unwrap();
    s.set_session(Some(past));
    works_and_ends(&mut s, 1);
    assert_eq!(s.handoffs_crowded_out().unwrap(), [past]);
    s.close_handoff(full).unwrap();
    assert!(s.handoffs_crowded_out().unwrap().is_empty());

    // Opened before the pending one, ended after it.
    start(&mut s, "a");
    let a = s.record_session(&long, "Go on with the parser").unwrap();
    assert!(a > early);
    assert!(s.handoffs_crowded_out().unwrap().is_empty());
    s.set_session(Some(early));
    works_and_ends(&mut s, 2);
    assert!(s.handoffs_without_room().unwrap().contains(&early));
    assert_eq!(s.handoffs_crowded_out().unwrap(), [early]);

    // Recorded again while pending, it still took the room before.
    s.set_session(Some(a));
    s.record_session(&long, "Go on with the lexer").unwrap();
    assert_eq!(s.handoffs_crowded_out().unwrap(), [early]);
    let text = start(&mut s, "b");
    assert!(
        text.contains(&format!(
            "No room for the automatic handoff of session(s) {early}: "
        )),
        "{text}"
    );
}

/// #855, from the review: a handoff left out and rewritten by a model stays
/// closed. Its session resumed, it is pending since the new draft, not since
/// the rewrite: what was left out in between was not by it.
#[test]
fn a_model_rewrite_of_a_closed_handoff_does_not_make_it_pending() {
    let mut s = store();
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(110);
    start(&mut s, "full");
    let full = s.record_session(&long, "Go on with the parser").unwrap();
    let resumed = ends_without_a_handoff(&mut s, 1);
    s.take_summary_job(resumed).unwrap().unwrap();
    assert!(
        s.set_model_handoff(resumed, "Wrote the lexer", "Test it")
            .unwrap()
    );
    let other = ends_without_a_handoff(&mut s, 2);
    assert_eq!(s.handoffs_crowded_out().unwrap(), [resumed, other]);
    s.close_handoff(full).unwrap();

    // The same conversation again: its new draft fits, and is pending.
    assert_eq!(s.start_session(Some("claude-1")).unwrap(), resumed);
    works_and_ends(&mut s, 3);
    assert_eq!(pending(&s), [resumed]);
    assert!(s.handoffs_without_room().unwrap().contains(&other));
    assert!(s.handoffs_crowded_out().unwrap().is_empty());
    let reopened = |s: &Store| -> i64 {
        s.connection()
            .query_row(
                "SELECT count(*) FROM events
                  WHERE target_type = 'session' AND target_id = ?1
                    AND field = 'taken_over' AND new_value = 'pending'",
                [resumed.to_string()],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(reopened(&s), 1, "the history tells it");

    // One reopened by a draft before the history told it.
    s.connection()
        .execute_batch(
            "DROP TRIGGER events_no_delete;
             DELETE FROM events WHERE new_value = 'pending';",
        )
        .unwrap();
    assert_eq!(reopened(&s), 0);
    assert!(s.handoffs_crowded_out().unwrap().is_empty());

    // Left out since: named.
    start(&mut s, "filler");
    let filler = "Worked on a long piece of the parser and wrote it all down. ".repeat(80);
    s.record_session(&filler, "Go on with the parser").unwrap();
    let mut n = 3;
    let late = loop {
        n += 1;
        let id = ends_without_a_handoff(&mut s, n);
        if s.get_session(id).unwrap().unwrap().taken_over_at.is_some() {
            break id;
        }
    };
    assert_eq!(s.handoffs_crowded_out().unwrap(), [late]);
}

/// #286: the model's summary takes the place of the draft it rewrites. A
/// draft closed for lack of room stays closed, now with the model's text
/// whole; a pending draft whose room cannot hold 200 characters of each
/// part of the summary stays as it is.
#[test]
fn a_model_summary_takes_only_the_place_of_the_draft_it_rewrites() {
    use nomd_core::context::START_BUDGET;
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(100);
    s.record_session(&long, "Go on with the parser").unwrap();
    // A short draft: it fits whole in what is left, then the rest fills.
    let short = s.start_session(Some("claude-short")).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/short.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.end_session(None).unwrap();
    let draft = s.get_session(short).unwrap().unwrap();
    let mut n = 0;
    let closed = loop {
        n += 1;
        let id = ends_without_a_handoff(&mut s, n);
        if s.get_session(id).unwrap().unwrap().taken_over_at.is_some() {
            break id;
        }
    };
    assert!(pending(&s).contains(&short));

    let summary = "The model summarized a long transcript at length. ".repeat(20);
    let next = "Finish the lexer and its tests, then the parser's error recovery. ".repeat(5);
    s.take_summary_job(short).unwrap().unwrap();
    assert!(!s.set_model_handoff(short, &summary, &next).unwrap());
    assert_eq!(
        s.get_session(short).unwrap().unwrap(),
        draft,
        "the draft stays, pending"
    );
    assert!(start_tokens(&s) <= START_BUDGET);

    s.take_summary_job(closed).unwrap().unwrap();
    assert!(s.set_model_handoff(closed, &summary, &next).unwrap());
    let h = s.get_session(closed).unwrap().unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("model"));
    assert!(h.taken_over_at.is_some(), "still closed");
    assert_eq!(h.summary.as_deref(), Some(summary.trim()), "whole");
    assert_eq!(h.next_step.as_deref(), Some(next.trim()));
    assert!(start_tokens(&s) <= START_BUDGET);
}

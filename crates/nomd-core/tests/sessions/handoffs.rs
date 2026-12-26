//! A handoff from its writing to the session that takes it over: when one is
//! asked for, which are pending, and one written again.

use super::*;

#[test]
fn handoff_is_the_latest_session_with_a_summary() {
    let mut s = store();
    assert!(s.handoffs(1).unwrap().is_empty());
    assert!(matches!(
        s.record_session("  ", "next"),
        Err(Error::Invalid(_))
    ));

    s.record_session("did A", "do B").unwrap();
    s.record_session("did A and C", "do B").unwrap();
    let h = s.handoffs(1).unwrap().remove(0);
    assert_eq!(h.summary.as_deref(), Some("did A and C"));
    assert_eq!(h.next_step.as_deref(), Some("do B"));

    // A newer session without a summary does not hide the handoff.
    s.start_session(Some("new")).unwrap();
    assert_eq!(s.handoffs(1).unwrap()[0].id, h.id);
}

#[test]
fn handoff_is_needed_only_after_writes() {
    let mut s = store();
    s.start_session(Some("hook-1")).unwrap();
    assert!(!s.needs_handoff().unwrap(), "nothing written yet");
    let id = s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    assert!(s.needs_handoff().unwrap());
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
    done(&mut s, id).unwrap();
    assert!(s.needs_handoff().unwrap());
    // Same summary text again still counts as a new handoff.
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
}

#[test]
fn handoff_is_needed_after_a_commit() {
    use nomd_core::draft::Activity;
    let mut s = store();
    s.start_session(Some("hook-1")).unwrap();
    let at = |s: &mut Store, head: &str| {
        s.note_activity(&Activity {
            head: Some(head),
            ..Activity::default()
        })
        .unwrap();
    };
    at(&mut s, "aaa");
    assert!(!s.needs_handoff().unwrap(), "HEAD where it started");
    at(&mut s, "bbb");
    assert!(s.needs_handoff().unwrap(), "committed, no handoff yet");
    // No git at the actor's worktree here: the HEAD the hooks last saw.
    s.record_session("did x", "do y").unwrap();
    assert!(!s.needs_handoff().unwrap());
    at(&mut s, "ccc");
    assert!(s.needs_handoff().unwrap());
}

#[test]
fn a_handoff_is_pending_until_a_session_that_got_it_records_its_own() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do B").unwrap();
    assert_eq!(pending(&s), vec![a]);

    // Two sessions in parallel both receive A.
    assert!(start(&mut s, "b").contains("did A"));
    let b = s.actor().session_id.unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();

    // B records: A is carried on by B. C has not recorded yet.
    s.set_session(Some(b));
    s.record_session("did B", "do D").unwrap();
    assert_eq!(pending(&s), vec![b]);
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!(got.taken_over_by, Some(b));
    assert!(got.taken_over_at.is_some());

    // C never saw B's handoff: it stays pending beside C's own.
    s.set_session(Some(c));
    s.record_session("did C", "do E").unwrap();
    assert_eq!(pending(&s), vec![c, b]);
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(b));

    // The next session gets both, newest first, and takes both over.
    let text = start(&mut s, "d");
    let (c_at, b_at) = (text.find("did C").unwrap(), text.find("did B").unwrap());
    assert!(c_at < b_at, "{text}");
    assert!(!text.contains("did A"), "taken over: not given again");
    s.record_session("did D", "next").unwrap();
    assert_eq!(pending(&s).len(), 1);

    // The events say who took over what.
    let taken: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_type = 'session' AND field = 'taken_over'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(taken, 3);
}

#[test]
fn a_handoff_written_again_after_it_was_taken_over_is_pending_again() {
    // #211: sessions 30, 31 and 32 of the pilot.
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();

    // B is opened beside A, gets A's handoff and records its own.
    assert!(start(&mut s, "b").contains("did A"));
    let b = s.actor().session_id.unwrap();
    s.record_session("did B", "do B2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(b));

    // A goes on (compacted, it gets B's handoff) and records again.
    assert!(start(&mut s, "a").contains("did B"));
    assert_eq!(s.actor().session_id, Some(a));
    // The same text again: B saw it, it stays taken over.
    s.record_session("did A", "do A2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(b));
    // Something new: B saw an older version, A's is pending again.
    s.record_session("did A and more", "do A3").unwrap();
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!((got.taken_over_at, got.taken_over_by), (None, None));
    assert_eq!(pending(&s), vec![a], "B's taken over by A");
    let reset: String = s
        .connection()
        .query_row(
            "SELECT old_value || '>' || new_value FROM events
              WHERE target_type = 'session' AND target_id = ?1 AND field = 'taken_over'
              ORDER BY id DESC LIMIT 1",
            [a.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reset, format!("{b}>pending"));

    // B, still open, records again: it got A's handoff before A's last
    // change (in the same second: by event id, #252), so it does not take
    // the new one over (B's own, taken over by A in an older version, is
    // pending again too).
    s.set_session(Some(b));
    s.record_session("did B and more", "do B3").unwrap();
    assert_eq!(pending(&s), vec![b, a]);

    // The next session gets A's last version and carries both on.
    let text = start(&mut s, "c");
    assert!(
        text.contains("did A and more") && text.contains("do A3"),
        "{text}"
    );
    let c = s.record_session("did C", "do C2").unwrap();
    assert_eq!(pending(&s), vec![c]);
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));
}

/// #223: a handoff rewritten after the session read it is not "already in
/// this conversation": the next reading brings the new version, and then
/// recording takes it over.
#[test]
fn a_handoff_rewritten_after_it_was_read_is_given_again() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();
    assert!(s.handoff_given(a).unwrap());

    // A writes it again; C read the old one.
    s.set_session(Some(a));
    s.record_session("did A and more", "do A3").unwrap();
    s.set_session(Some(c));
    assert!(!s.handoff_given(a).unwrap(), "a new version");

    // Read again (as todo does), it is given, and C takes it over.
    read_handoffs(&mut s);
    assert!(s.handoff_given(a).unwrap());
    s.record_session("did C", "do C2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));
}

/// #309: a resume in the same epoch leaves out a handoff the conversation
/// got only as it is now: one rewritten since comes again, as in `todo`
/// (#223), and recording then takes it over.
#[test]
fn a_resume_brings_a_handoff_rewritten_after_the_start_again() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();

    // Unchanged: the conversation has it, the resume does not repeat it.
    assert!(!resume(&mut s).contains("did A"));

    // A, still open, writes it again; C is resumed.
    s.set_session(Some(a));
    s.record_session("did A and more", "do A3").unwrap();
    s.set_session(Some(c));
    let text = resume(&mut s);
    assert!(
        text.contains("did A and more") && text.contains("do A3"),
        "{text}"
    );
    assert!(s.handoff_given(a).unwrap());
    // Given now: the next resume does not repeat it.
    assert!(!resume(&mut s).contains("did A"));

    // C records its own and takes A's over.
    s.record_session("did C", "do C2").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));
}

/// What `todo` and `nomd handoff` do: the mark, then the read, then the
/// record.
fn read_handoffs(s: &mut Store) {
    let mark = s.event_mark().unwrap();
    let read = s.pending_handoffs().unwrap();
    s.record_handoffs_read(&read, "MCP todo", mark).unwrap();
}

/// The last change of session `id`'s handoff, as an event id.
fn handoff_event(s: &Store, id: i64) -> i64 {
    s.connection()
        .query_row(
            "SELECT max(id) FROM events
              WHERE target_type = 'session' AND target_id = ?1
                AND field IN ('summary', 'next_step')",
            [id.to_string()],
            |r| r.get(0),
        )
        .unwrap()
}

/// #252: a handoff rewritten in the same second as its delivery, or
/// between the read and the record, is not counted as seen: the session
/// does not take over a version it never got. Event ids decide, as for
/// items (#132); rows without `seen_event` still compare by time.
#[test]
fn a_handoff_rewritten_in_the_same_second_as_its_delivery_is_not_seen() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.record_session("did A", "do A2").unwrap();
    assert!(start(&mut s, "c").contains("did A"));
    let c = s.actor().session_id.unwrap();

    // A rewrites it; the delivery to C is dated the same second.
    s.set_session(Some(a));
    s.record_session("did A and more", "do A3").unwrap();
    s.connection()
        .execute(
            "UPDATE injections SET at = (SELECT max(at) FROM events) WHERE session_id = ?1",
            [c],
        )
        .unwrap();
    s.set_session(Some(c));
    assert!(!s.handoff_given(a).unwrap(), "the new version is not seen");
    s.record_session("did C", "do C2").unwrap();
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!((got.taken_over_at, got.taken_over_by), (None, None));

    // `todo` reads it, and A rewrites it before the read is recorded.
    let mark = s.event_mark().unwrap();
    let read = s.pending_handoffs().unwrap();
    assert!(read.iter().any(|h| h.id == a));
    s.set_session(Some(a));
    s.record_session("did A, more and more", "do A4").unwrap();
    s.set_session(Some(c));
    s.record_handoffs_read(&read, "MCP todo", mark).unwrap();
    assert!(!s.handoff_given(a).unwrap(), "read before the rewrite");
    // What is recorded is the version read.
    let text: String = s
        .connection()
        .query_row(
            "SELECT text FROM injections WHERE session_id = ?1 AND target_type = 'session'
              ORDER BY id DESC LIMIT 1",
            [c],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        text.contains("did A and more") && !text.contains("more and more"),
        "{text}"
    );
    s.record_session("did C again", "do C3").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, None);

    // Read again after the rewrite: given, and C takes it over.
    read_handoffs(&mut s);
    assert!(s.handoff_given(a).unwrap());
    s.record_session("did C and A4", "do C4").unwrap();
    assert_eq!(s.get_session(a).unwrap().unwrap().taken_over_by, Some(c));

    // A row from before the marks compares by time: at or after the last
    // change counts as seen, before it does not.
    s.set_session(Some(a));
    s.record_session("did A5", "do A6").unwrap();
    s.set_session(Some(c));
    read_handoffs(&mut s);
    assert!(s.handoff_given(a).unwrap());
    let last = handoff_event(&s, a);
    s.connection()
        .execute(
            "UPDATE injections SET seen_event = NULL,
                    at = (SELECT at FROM events WHERE id = ?2)
              WHERE session_id = ?1",
            [c, last],
        )
        .unwrap();
    assert!(s.handoff_given(a).unwrap(), "same second, by time");
    s.connection()
        .execute(
            "UPDATE injections SET at = '2000-01-01T00:00:00Z' WHERE session_id = ?1",
            [c],
        )
        .unwrap();
    assert!(!s.handoff_given(a).unwrap(), "before the change, by time");
}

/// #258: a handoff only a subagent of the session read is not taken over
/// when the main conversation records: it never had it, and cannot carry
/// it on. Read by the main conversation, it is.
#[test]
fn a_handoff_only_a_subagent_read_is_not_taken_over_by_the_main_conversation() {
    let mut s = store();
    start(&mut s, "a");
    let a = s.actor().session_id.unwrap();
    // B, opened beside A, records its handoff after A started.
    start(&mut s, "b");
    let b = s.record_session("did B", "do B2").unwrap();

    // A subagent of A reads it (`todo`); the main conversation did not.
    s.set_session(Some(a));
    s.set_agent(Some("sub-1".into()));
    read_handoffs(&mut s);
    assert!(s.handoff_given(b).unwrap());
    s.set_agent(None);
    assert!(!s.handoff_given(b).unwrap());
    s.record_session("did A", "do A2").unwrap();
    let got = s.get_session(b).unwrap().unwrap();
    assert_eq!((got.taken_over_at, got.taken_over_by), (None, None));
    assert_eq!(pending(&s), vec![b, a]);

    // The main conversation reads it: recording again takes it over.
    read_handoffs(&mut s);
    s.record_session("did A and B2", "do A3").unwrap();
    assert_eq!(s.get_session(b).unwrap().unwrap().taken_over_by, Some(a));
    assert_eq!(pending(&s), vec![a]);
}

#[test]
fn a_handoff_can_be_closed_by_hand() {
    let mut s = store();
    let a = s.record_session("did A", "do B").unwrap();
    // Without a session (plain CLI): closed by nobody.
    s.set_session(None);
    s.close_handoff(a).unwrap();
    let got = s.get_session(a).unwrap().unwrap();
    assert!(got.taken_over_at.is_some());
    assert_eq!(got.taken_over_by, None);
    assert!(pending(&s).is_empty());
    assert!(
        s.close_handoff(a)
            .unwrap_err()
            .to_string()
            .contains("already")
    );

    let empty = s.start_session(Some("no-summary")).unwrap();
    assert!(
        s.close_handoff(empty)
            .unwrap_err()
            .to_string()
            .contains("no handoff")
    );
}

/// Whether the handoff is pending is read under the lock of the write that
/// closes it (#321): one another session takes over between the call and
/// its write is refused, and its history keeps that take-over alone.
#[test]
fn closing_a_handoff_sees_it_as_its_write_finds_it() {
    use std::sync::{Arc, Mutex};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    let mut s = open(&path);
    let a = s.record_session("did A", "do B").unwrap();
    s.set_session(None);
    let mut other = open(&path);
    let b = other.start_session(Some("b")).unwrap();
    let mark = Arc::new(Mutex::new(0));

    let (take, after) = (Mutex::new(Some(other)), Arc::clone(&mark));
    s.set_interrupt(Some(Arc::new(move || {
        if let Some(mut o) = take.lock().unwrap().take() {
            o.close_handoff(a).unwrap();
            *after.lock().unwrap() = o.event_mark().unwrap();
        }
        false
    })));
    let e = s.close_handoff(a).unwrap_err().to_string();
    s.set_interrupt(None);
    assert!(
        e.contains(&format!("already taken over by session {b}")),
        "{e}"
    );
    let got = s.get_session(a).unwrap().unwrap();
    assert_eq!(got.taken_over_by, Some(b));
    assert_eq!(s.event_mark().unwrap(), *mark.lock().unwrap());
}

#[test]
fn migrating_marks_every_handoff_but_the_latest_as_taken_over() {
    use rusqlite::Connection;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("state.db");
    {
        // A database at schema 6: each session got only the latest handoff.
        let conn = Connection::open(&path).unwrap();
        for sql in &nomd_core::db::MIGRATIONS[..6] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 6).unwrap();
        conn.execute_batch(
            "INSERT INTO sessions(id, started_at, summary, next_step) VALUES
               (1, '2026-12-01T10:00:00Z', 'one', 'n1'),
               (2, '2026-12-02T10:00:00Z', NULL, NULL),
               (3, '2026-12-03T10:00:00Z', 'three', 'n3'),
               (4, '2026-12-04T10:00:00Z', 'four', 'n4');",
        )
        .unwrap();
    }
    let s = open(&path);
    let one = s.get_session(1).unwrap().unwrap();
    assert_eq!(one.taken_over_by, Some(3));
    assert_eq!(one.taken_over_at.as_deref(), Some("2026-12-03T10:00:00Z"));
    assert_eq!(s.get_session(3).unwrap().unwrap().taken_over_by, Some(4));
    assert_eq!(pending(&s), vec![4]);
    assert_eq!(s.get_session(2).unwrap().unwrap().taken_over_at, None);
}

/// #285: the end of a session releases its claims after its handoff is
/// written. Resumed with nothing new, it is not asked for a handoff again,
/// and ending again keeps the one it had: the draft that names what it
/// held, or the model's rewrite of it.
#[test]
fn a_session_resumed_with_nothing_new_keeps_its_handoff() {
    let mut s = store();
    let sid = s.start_session(Some("claude-c")).unwrap();
    s.note_activity(&Activity {
        transcript: Some("/tmp/t.jsonl"),
        ..Activity::default()
    })
    .unwrap();
    let held = s.create_item(NewItem::new(Kind::Task, "held")).unwrap();
    s.claim(held, &nomd_core::session_holder(sid)).unwrap();
    s.end_session(None).unwrap();
    assert_eq!(last_claim_event(&s, held), (None, None));
    let first = s.get_session(sid).unwrap().unwrap();
    assert_eq!(first.handoff_source.as_deref(), Some("draft"));
    let next = first.next_step.unwrap();
    assert!(next.contains(&format!("continue #{held}")), "{next}");

    s.start_session(Some("claude-c")).unwrap();
    assert!(!s.needs_handoff().unwrap(), "nothing new since its handoff");
    s.end_session(None).unwrap();
    let again = s.get_session(sid).unwrap().unwrap();
    assert_eq!(again.next_step.as_deref(), Some(next.as_str()));

    // Rewritten by the model: a resume with nothing new leaves it.
    assert!(s.take_summary_job(sid).unwrap().is_some());
    assert!(
        s.set_model_handoff(sid, "Started the task.", "Finish it.")
            .unwrap()
    );
    s.start_session(Some("claude-c")).unwrap();
    s.end_session(None).unwrap();
    let model = s.get_session(sid).unwrap().unwrap();
    assert_eq!(model.handoff_source.as_deref(), Some("model"));
    assert_eq!(model.next_step.as_deref(), Some("Finish it."));
    assert!(s.sessions_to_summarize().unwrap().is_empty());

    // The agent's own handoff, recorded while it held a claim: the same.
    let other = s.start_session(Some("claude-d")).unwrap();
    let mine = s.create_item(NewItem::new(Kind::Task, "mine")).unwrap();
    s.claim(mine, &nomd_core::session_holder(other)).unwrap();
    s.record_session("started it", "finish it").unwrap();
    s.end_session(None).unwrap();
    s.start_session(Some("claude-d")).unwrap();
    assert!(!s.needs_handoff().unwrap());
}

/// A resume of session `ext`, then one turn: the message `prompt` with the
/// worktree as `before`, the turn leaving it as `after`, and the end of the
/// process (the agent records no handoff). Answers the session's handoff.
fn resumed_turn(
    s: &mut Store,
    ext: &str,
    prompt: &str,
    before: (&[String], &str),
    after: (&[String], &str),
) -> nomd_core::Session {
    let id = s.start_session(Some(ext)).unwrap();
    hook(s, true, None, before.0, before.1);
    s.set_turn_open(false).unwrap();
    hook(s, true, Some(prompt), before.0, before.1);
    s.set_turn_open(true).unwrap();
    // The Stop hook: what moved in the turn is the session's.
    hook(s, false, None, after.0, after.1);
    s.set_turn_open(false).unwrap();
    hook(s, true, None, after.0, after.1);
    s.end_session(Some(after.1)).unwrap();
    s.get_session(id).unwrap().unwrap()
}

/// #362: a session resumed after nomd wrote its automatic handoff gets a
/// new one at its end when it did something since, as `did_something`
/// counts it: wrote to the database, committed, or changed files. It used
/// to be made again only after a write: one that only edited files and
/// committed kept the last request, the files and the commits of before
/// the resume. One that only answered a question keeps its handoff.
#[test]
fn a_resumed_session_that_only_changes_files_or_commits_gets_a_new_handoff() {
    let (a, b, c) = ("1111111aaaa", "2222222bbbb", "3333333cccc");
    let none: &[String] = &[];
    let new = files(&["src/new.rs"]);
    let mut s = store();
    let sid = s.start_session(Some("claude-r")).unwrap();
    hook(&mut s, true, None, none, a);
    hook(&mut s, true, Some("first request"), none, a);
    s.set_turn_open(true).unwrap();
    let one = s.create_item(NewItem::new(Kind::Task, "one")).unwrap();
    hook(&mut s, false, None, none, a);
    s.set_turn_open(false).unwrap();
    s.end_session(Some(a)).unwrap();
    let first = s.get_session(sid).unwrap().unwrap().summary.unwrap();
    assert!(first.contains("\"first request\""), "{first}");

    // It only makes a file.
    let h = resumed_turn(&mut s, "claude-r", "second request", (none, a), (&new, a));
    let summary = h.summary.unwrap();
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    assert!(
        summary.contains("\"second request\"")
            && summary.contains(&format!("created #{one}"))
            && summary.contains("src/new.rs"),
        "{summary}"
    );
    assert_eq!(pending(&s), vec![sid]);

    // It only commits it.
    let h = resumed_turn(&mut s, "claude-r", "third request", (&new, a), (none, b));
    let summary = h.summary.unwrap();
    assert!(
        summary.contains("\"third request\"")
            && summary.contains("commits: 1111111..2222222")
            && !summary.contains("src/new.rs"),
        "{summary}"
    );

    // It only answers a question: the handoff stays.
    let h = resumed_turn(&mut s, "claude-r", "a question", (none, b), (none, b));
    assert_eq!(h.summary.as_deref(), Some(summary.as_str()));

    // Rewritten by the model, it is made from the draft again after a
    // file changed.
    assert!(s.take_summary_job(sid).unwrap().is_some());
    assert!(s.set_model_handoff(sid, "Made #1.", "Go on.").unwrap());
    let h = resumed_turn(&mut s, "claude-r", "fourth request", (none, b), (&new, b));
    assert_eq!(h.handoff_source.as_deref(), Some("draft"));
    assert!(
        h.summary.as_deref().unwrap().contains("\"fourth request\""),
        "{:?}",
        h.summary
    );

    // Someone else commits its file while it is idle: not its work. HEAD
    // and the file left the handoff, which stays.
    let before = s.get_session(sid).unwrap().unwrap().summary;
    let h = resumed_turn(&mut s, "claude-r", "another question", (none, c), (none, c));
    assert_eq!(h.summary, before);

    // It restores a file it had changed: the handoff names it no more.
    let h = resumed_turn(&mut s, "claude-r", "fifth request", (none, c), (&new, c));
    assert!(h.summary.unwrap().contains("src/new.rs"));
    let h = resumed_turn(&mut s, "claude-r", "undo it", (&new, c), (none, c));
    let summary = h.summary.unwrap();
    assert!(
        summary.contains("\"undo it\"") && !summary.contains("src/new.rs"),
        "{summary}"
    );
}

/// #285: the claims of a subagent released when it stops are not a write
/// of the session's: a handoff recorded before is still current.
#[test]
fn a_subagents_claims_released_when_it_stops_ask_for_no_handoff() {
    let mut s = store();
    let sid = s.start_session(Some("claude-s")).unwrap();
    let id = s.create_item(NewItem::new(Kind::Task, "x")).unwrap();
    s.claim(id, &nomd_core::conversation_holder(sid, Some("agent-1")))
        .unwrap();
    s.record_session("a subagent works on x", "read its report")
        .unwrap();
    s.end_agent("agent-1").unwrap();
    assert_eq!(last_claim_event(&s, id), (None, None));
    assert!(!s.needs_handoff().unwrap());
}

/// A session on a side branch takes over only that branch's handoffs: the
/// base's work goes on there, and its next session must get the handoff
/// (#149). A session on the base takes over whatever it received. A
/// discarded branch gives back the handoffs from elsewhere it closed.
#[test]
fn a_side_branch_takes_over_only_its_own_handoffs() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "a");
    let a = s.record_session("did A on main", "do B").unwrap();

    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    assert!(start(&mut s, "b").contains("did A on main"));
    let b = s.record_session("tried on feat", "go on on feat").unwrap();
    assert_eq!(pending(&s), vec![b, a], "main's stays pending");

    // The next one on feat carries on feat's, not main's.
    start(&mut s, "c");
    let c = s.record_session("more on feat", "merge feat").unwrap();
    assert_eq!(pending(&s), vec![c, a]);
    assert_eq!(s.get_session(b).unwrap().unwrap().taken_over_by, Some(c));

    // Back on main: everything it received.
    s.set_location(Some("main".into()), Some("/repo".into()));
    start(&mut s, "d");
    let d = s.record_session("merged feat", "release").unwrap();
    assert_eq!(pending(&s), vec![d]);

    // A session on a branch closes main's handoff by hand; the branch is
    // discarded: the handoff is pending again. The branch's own stay.
    s.set_location(Some("spike".into()), Some("/wt/spike".into()));
    start(&mut s, "e");
    s.close_handoff(d).unwrap();
    let e = s.record_session("spiked", "drop it").unwrap();
    assert_eq!(pending(&s), vec![e]);
    s.set_location(Some("main".into()), Some("/repo".into()));
    let plan = s.discard_plan("spike").unwrap();
    assert_eq!(plan.handoffs, [d]);
    s.discard_branch("spike").unwrap();
    assert_eq!(pending(&s), vec![e, d]);
    assert!(s.discard_plan("spike").is_err(), "already discarded");
}

/// #260: a handoff from outside the hooks' sessions (a person at a
/// terminal) goes into a session of its own, ended at once, and the next
/// session gets it. The agent's session open in the worktree keeps its own
/// handoff to write, and the actor's session is left as it was. Refused,
/// it leaves no session behind.
#[test]
fn a_handoff_apart_takes_no_open_sessions_place() {
    let mut s = store();
    let agent = s.start_session(Some("claude-1")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "The agent's work"))
        .unwrap();
    // The person's process: no session.
    s.set_session(None);
    let own = s
        .record_handoff_apart(None, "the owner's text", "a step")
        .unwrap();
    assert_ne!(own, agent);
    assert_eq!(s.actor().session_id, None);
    let h = s.get_session(own).unwrap().unwrap();
    assert_eq!(
        (h.external_id, h.summary.as_deref(), h.next_step.as_deref()),
        (None, Some("the owner's text"), Some("a step"))
    );
    assert!(h.ended_at.is_some());
    let a = s.get_session(agent).unwrap().unwrap();
    assert_eq!((a.summary, a.ended_at), (None, None));
    // What it recorded is that session's doing.
    let own_events: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events
              WHERE target_type = 'session' AND target_id = ?1 AND session_id = ?1",
            [own],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(own_events, 3, "summary, next step, end");
    assert_eq!(pending(&s), vec![own]);
    s.set_session(Some(agent));
    assert!(s.needs_handoff().unwrap(), "the agent's is still due");
    s.set_session(None);

    // Past the start budget: refused, and no session is left.
    let sessions = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    let before = sessions(&s);
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(240);
    let err = s
        .record_handoff_apart(None, &long, "Go on")
        .unwrap_err()
        .to_string();
    assert!(err.contains("past the 3500"), "{err}");
    assert_eq!(sessions(&s), before);
    assert_eq!(pending(&s), vec![own]);
}

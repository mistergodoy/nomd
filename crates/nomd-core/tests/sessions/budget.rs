//! The budget the brief, the objective and the pending handoffs share (#172),
//! and the handoffs a discarded branch puts back even past it (#345).

use super::*;

/// Whether the start text `t` has session `id`'s handoff whole and once
/// (`Some(true)`), or gives no part of it: neither its heading line nor
/// the start of what it did or of what comes next (`Some(false)`). Never
/// cut, nor both (#244): `None` otherwise. Which ones it names as left out
/// is [`named_left_out`]'s.
fn handoff_at_start(s: &Store, t: &str, id: i64) -> Option<bool> {
    let h = s.get_session(id).unwrap().unwrap();
    let (summary, next) = (h.summary.unwrap(), h.next_step.unwrap());
    let whole = format!("done: {summary}\nnext: {next}\n");
    let head = |text: &str| text.chars().take(24).collect::<String>();
    let part = [
        format!("session {id} ("),
        format!("done: {}", head(&summary)),
        format!("next: {}", head(&next)),
    ]
    .iter()
    .any(|p| t.contains(p.as_str()));
    match (t.matches(whole.as_str()).count(), part) {
        (1, true) => Some(true),
        (0, false) => Some(false),
        _ => None,
    }
}

/// Every id the start text `t` names as a pending handoff left out, in
/// order, and the count its closing line gives past them, as it gives it
/// (#244, #437): `None` with no count, `Some(0)` for an "and 0 more" (the
/// review of ce390c6 tells them apart), `([], None)` with no such line. Two
/// such lines, or one that does not read so, fail.
fn named_left_out(t: &str) -> (Vec<i64>, Option<usize>) {
    let lines: Vec<&str> = t
        .lines()
        .filter_map(|l| l.strip_prefix("- pending handoffs of session(s) "))
        .collect();
    let [line] = lines.as_slice() else {
        assert!(lines.is_empty(), "one line at most: {t}");
        return (Vec::new(), None);
    };
    let list = line.strip_suffix(": call todo for them").expect(t);
    let (ids, more) = match list.split_once(" and ") {
        Some((ids, more)) => {
            let more = more.strip_suffix(" more").expect(t);
            (ids, Some(more.parse().expect(t)))
        }
        None => (list, None),
    };
    let ids = ids.split(", ").map(|n| n.parse().expect(t)).collect();
    (ids, more)
}

/// What the start text `t` had placed when the turn of session `id`'s
/// pending handoff came: the handoffs come newest first, each where it
/// fits, so `t` up to the first older one it gave, or to the end of the
/// pending handoffs.
fn placed_before(s: &Store, t: &str, id: i64) -> String {
    let section = t.find("## pending handoffs\n").expect(t);
    let end = t[section + 1..]
        .find("\n## ")
        .map_or(t.len(), |i| section + 1 + i + 1);
    pending(s)
        .into_iter()
        .filter(|&older| older < id)
        .filter_map(|older| t.find(&format!("session {older} (")))
        .min()
        .map_or(&t[..end], |at| &t[..at])
        .to_owned()
}

/// The start text `t` gives each of the pending handoffs `ids` (all of
/// them, newest first, as the start places them) whole but those in `out`,
/// and gives no part of these: each would have taken the text past
/// `START_CHARS` where its turn came. Its closing line names exactly the
/// first `LEFT_OUT_IDS` of `out`, in that order, and counts the rest, if
/// there is any: no id more, none less, no other count (the review of
/// a1300ec), and no count at all, not even "and 0 more", when it names
/// them all (the review of ce390c6). Only those it gave count as given,
/// so `todo` brings the others (#244, #437).
fn start_leaves_out_exactly(s: &Store, t: &str, ids: &[i64], out: &[i64]) {
    use nomd_core::context::{LEFT_OUT_IDS, START_CHARS, utf16_len};
    assert!(utf16_len(t) <= START_CHARS, "{} characters", utf16_len(t));
    assert_eq!(pending(s), ids, "every pending handoff, in order");
    for &id in ids {
        let left = out.contains(&id);
        assert_eq!(
            handoff_at_start(s, t, id),
            Some(!left),
            "session {id}, left out: {left}: {t}"
        );
        assert_eq!(s.handoff_given(id).unwrap(), !left, "session {id}");
        if left {
            let h = s.get_session(id).unwrap().unwrap();
            let would =
                utf16_len(&placed_before(s, t, id)) + utf16_len(&nomd_core::render::handoff(&h));
            assert!(would > START_CHARS, "session {id} fits: {would}: {t}");
        }
    }
    let left: Vec<i64> = ids.iter().copied().filter(|id| out.contains(id)).collect();
    assert_eq!(left, out, "left out, in the start's order");
    let named = out.len().min(LEFT_OUT_IDS);
    let rest = out.len() - named;
    assert_eq!(
        named_left_out(t),
        (out[..named].to_vec(), (rest > 0).then_some(rest)),
        "named and counted as left out: {t}"
    );
}

/// Each of `ids` is pending again: neither taken over nor closed, with
/// its close on `branch` reverted and one `pending` event of the discard
/// (#345).
fn put_back(s: &Store, ids: &[i64], branch: &str) {
    for &id in ids {
        let h = s.get_session(id).unwrap().unwrap();
        assert_eq!((h.taken_over_at, h.taken_over_by), (None, None), "{id}");
        assert_eq!(take_over_events(s, id, branch), (1, 0), "{id}");
        let undo = format!("discard:{branch}");
        assert_eq!(take_over_events(s, id, &undo), (1, 1), "{id}");
    }
}

/// #345, the owner's answer (20/12/2026): the start budget is a guide, not
/// a ceiling on a discard. Every handoff from elsewhere the branch closed is
/// pending again, even past it; the start reads each whole or names it as
/// left out, exactly those that do not fit. The budget still holds where
/// someone chooses what to write: `record_session` and `set_brief` are
/// refused until enough are closed.
#[test]
fn a_discard_puts_back_its_handoffs_even_past_the_start_budget() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "a");
    let a = s
        .record_session(
            &"Did a long piece of A on main. ".repeat(170),
            "Go on with A",
        )
        .unwrap();

    // On feat, A's handoff is closed by hand (as a `record_session` the
    // budget refuses says to, #172), and feat records its own: it fits.
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    start(&mut s, "b");
    s.close_handoff(a).unwrap();
    let b = s
        .record_session(&"Tried B on feat, at length. ".repeat(100), "Drop feat")
        .unwrap();
    assert_eq!(pending(&s), vec![b]);
    let before = start_tokens(&s);
    assert!(before <= 3500, "{before}");

    // The plan and the discard put A back, past the budget.
    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_plan("feat").unwrap().handoffs, [a]);
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [a]);
    assert_eq!(pending(&s), vec![b, a]);
    put_back(&s, &[a], "feat");
    let after = start_tokens(&s);
    assert!(after > 3500, "{before} -> {after}");
    assert!(s.discard_plan("feat").is_err(), "discarded");

    // The next start gives feat's whole (the newest, first) and leaves A
    // out whole, named: it does not fit after feat's.
    let t = start(&mut s, "c");
    start_leaves_out_exactly(&s, &t, &[b, a], &[a]);

    // A session that got neither records its own: refused, as a brief is,
    // naming the handoffs to close.
    s.start_session(Some("d")).unwrap();
    let err = s
        .record_session("short", "nothing")
        .unwrap_err()
        .to_string();
    for part in [
        "past the 3500".to_owned(),
        "close_handoff".to_owned(),
        format!("session {a}"),
        format!("session {b}"),
    ] {
        assert!(err.contains(&part), "{part:?} in {err}");
    }
    assert!(s.set_brief("A short brief.").is_err());
    // Closing feat's own, whose work the discard reverted, makes room.
    s.close_handoff(b).unwrap();
    s.record_session("short", "nothing").unwrap();
}

/// #345, the owner's answer: handoffs put back that take the start past
/// its budget even alone, with nothing pending to close and no brief, are
/// put back too, all of them. The start leaves out whole, named for
/// `todo`, exactly those that do not fit under the harness's limit where
/// their turn comes (newest first): an older one that fits after one left
/// out still comes whole.
#[test]
fn a_discard_puts_back_handoffs_past_the_budget_even_alone() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    // Three handoffs of main, each closed on feat as it comes: A short, C
    // and E long.
    let mut closed = Vec::new();
    for (what, long) in [("A", false), ("C", true), ("E", true)] {
        s.set_location(Some("main".into()), Some("/repo".into()));
        start(&mut s, what);
        let summary = if long {
            format!("Did a long piece of {what} on main. ").repeat(140)
        } else {
            format!("Did {what} on main.")
        };
        let id = s
            .record_session(&summary, &format!("Go on with {what}"))
            .unwrap();
        s.set_location(Some("feat".into()), Some("/wt/feat".into()));
        s.start_session(Some("feat")).unwrap();
        s.close_handoff(id).unwrap();
        closed.push(id);
    }
    let &[a, c, e] = closed.as_slice() else {
        unreachable!()
    };
    let b = s.record_session("Tried on feat", "Drop feat").unwrap();
    // feat's own closed too, on feat: it stays closed (the branch module's
    // docs), so nothing is pending and there is no brief.
    s.close_handoff(b).unwrap();
    assert_eq!(pending(&s), Vec::<i64>::new());
    assert_eq!(start_tokens(&s), 0);

    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_plan("feat").unwrap().handoffs, [a, c, e]);
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [a, c, e]);
    assert_eq!(pending(&s), vec![e, c, a]);
    put_back(&s, &[a, c, e], "feat");
    assert!(start_tokens(&s) > 3500, "{}", start_tokens(&s));

    // E comes whole; C does not fit after it and is left out whole, named,
    // not counted as given; A, short, still fits and comes whole.
    let t = start(&mut s, "d");
    start_leaves_out_exactly(&s, &t, &[e, c, a], &[c]);
    // The review of a1300ec: the check is exact. An id more (one that is
    // no session), or a count where there is none, fails it; the review of
    // ce390c6: so does "and 0 more", as the start names every one left out.
    let line = format!("- pending handoffs of session(s) {c}");
    assert!(t.contains(&format!("{line}: call todo for them\n")), "{t}");
    for wrong in [
        t.replace(&line, &format!("{line}, 999")),
        t.replace(&line, &format!("{line}, {a}")),
        t.replace(&line, &format!("{line} and 1 more")),
        t.replace(&line, &format!("{line} and 0 more")),
    ] {
        assert_ne!(wrong, t);
        assert!(misnamed(&s, &wrong, &[e, c, a], &[c]), "{wrong}");
    }
}

/// Whether [`start_leaves_out_exactly`] fails on the start text `t`.
fn misnamed(s: &Store, t: &str, ids: &[i64], out: &[i64]) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        start_leaves_out_exactly(s, t, ids, out)
    }))
    .is_err()
}

/// #345, the review of a1300ec: ten long handoffs of main, closed on feat
/// and put back by its discard. The start gives the newest whole and
/// leaves the nine others out whole: it names the first eight
/// (`LEFT_OUT_IDS`, the number the guide says) and says there is one
/// more; `todo` brings them all (none counts as given). The check of what
/// it names is exact: an id more, one fewer, two swapped or another count
/// fails it.
#[test]
fn a_discard_of_many_handoffs_names_the_first_left_out_and_counts_the_rest() {
    use nomd_core::context::LEFT_OUT_IDS;
    let (mut s, ids) = discard_of_long_handoffs(10);
    let t = start(&mut s, "n");
    let out = &ids[1..];
    assert_eq!(out.len(), LEFT_OUT_IDS + 1);
    start_leaves_out_exactly(&s, &t, &ids, out);
    let named: Vec<String> = out[..LEFT_OUT_IDS].iter().map(i64::to_string).collect();
    let line = format!(
        "- pending handoffs of session(s) {} and 1 more: call todo for them\n",
        named.join(", ")
    );
    assert!(t.contains(&line), "{line:?} in {t}");

    let (first, second) = (out[0], out[1]);
    let head = |a: i64, b: i64| format!("session(s) {a}, {b}, ");
    for wrong in [
        t.replace(&line, &line.replacen(" and", ", 999 and", 1)),
        t.replace(
            &line,
            &line.replacen(" and", &format!(", {} and", out[LEFT_OUT_IDS]), 1),
        ),
        t.replace(
            &line,
            &line.replacen(&head(first, second), &format!("session(s) {first}, "), 1),
        ),
        t.replace(
            &line,
            &line.replacen(&head(first, second), &head(second, first), 1),
        ),
        t.replace(&line, &line.replacen("1 more", "2 more", 1)),
        t.replace(&line, &line.replacen(" and 1 more", "", 1)),
    ] {
        assert_ne!(wrong, t);
        assert!(misnamed(&s, &wrong, &ids, out), "{wrong}");
    }
}

/// #345, the review of ce390c6: one more long handoff than `LEFT_OUT_IDS`,
/// put back by a discard. The start gives the newest whole and leaves out
/// exactly `LEFT_OUT_IDS`: it names them all and gives no count, not
/// "and 0 more". The check requires it: a count of 0 or 1 after them, or
/// one fewer named with "and 1 more" (a cap of one less), fails it.
#[test]
fn a_discard_that_leaves_out_as_many_as_the_start_names_gives_no_count() {
    use nomd_core::context::LEFT_OUT_IDS;
    let (mut s, ids) = discard_of_long_handoffs(LEFT_OUT_IDS + 1);
    let t = start(&mut s, "n");
    let out = &ids[1..];
    assert_eq!(out.len(), LEFT_OUT_IDS);
    start_leaves_out_exactly(&s, &t, &ids, out);
    let named: Vec<String> = out.iter().map(i64::to_string).collect();
    let line = format!(
        "- pending handoffs of session(s) {}: call todo for them\n",
        named.join(", ")
    );
    assert!(t.contains(&line), "{line:?} in {t}");
    assert!(!t.contains(" more: call todo"), "{t}");

    let cap = |named: &[String]| {
        format!(
            "- pending handoffs of session(s) {} and 1 more: call todo for them\n",
            named.join(", ")
        )
    };
    for wrong in [
        t.replace(&line, &line.replacen(": call", " and 0 more: call", 1)),
        t.replace(&line, &line.replacen(": call", " and 1 more: call", 1)),
        t.replace(&line, &cap(&named[..LEFT_OUT_IDS - 1])),
    ] {
        assert_ne!(wrong, t);
        assert!(misnamed(&s, &wrong, &ids, out), "{wrong}");
    }
}

/// `n` long handoffs of main, each closed on feat as it comes, and feat's
/// own closed on it, then feat discarded from main: the store and the `n`
/// put back, newest first (the start's order). Each takes over half of
/// what the start reads, so it gives only the newest whole.
fn discard_of_long_handoffs(n: usize) -> (Store, Vec<i64>) {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    let mut closed = Vec::new();
    for k in 1..=n {
        let what = format!("H{k:02}");
        s.set_location(Some("main".into()), Some("/repo".into()));
        start(&mut s, &what);
        let id = s
            .record_session(
                &format!("{what}: did a long piece on main. ").repeat(140),
                &format!("Go on with {what}"),
            )
            .unwrap();
        s.set_location(Some("feat".into()), Some("/wt/feat".into()));
        s.start_session(Some("feat")).unwrap();
        s.close_handoff(id).unwrap();
        closed.push(id);
    }
    let b = s.record_session("Tried on feat", "Drop feat").unwrap();
    s.close_handoff(b).unwrap();
    assert_eq!(pending(&s), Vec::<i64>::new());

    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_branch("feat").unwrap().handoffs, closed);
    put_back(&s, &closed, "feat");
    closed.reverse();
    (s, closed)
}

/// #345, the review of 790048c: the discard puts back every handoff from
/// elsewhere the branch closed, the base's and another branch's (#59, the
/// owner's answer of 20/12/2026), and leaves the branch's own as it left
/// them: one taken over by the next session on it, one closed by hand on
/// it, and the last one, pending. They tell of the work the discard
/// reverts (the branch module's docs).
#[test]
fn a_discard_leaves_the_branchs_own_handoffs_as_it_left_them() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "m");
    let m = s.record_session("Did M on main", "Go on with M").unwrap();
    s.set_location(Some("other".into()), Some("/wt/other".into()));
    start(&mut s, "o");
    let o = s.record_session("Did O on other", "Go on with O").unwrap();
    assert_eq!(pending(&s), vec![o, m]);

    // On feat: main's and other's closed by hand; feat's first handoff
    // taken over by the next session there, whose own the third closes by
    // hand before writing the last.
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    start(&mut s, "f1");
    s.close_handoff(m).unwrap();
    s.close_handoff(o).unwrap();
    let f1 = s.record_session("Did F1 on feat", "Go on with F1").unwrap();
    start(&mut s, "f2");
    let f2 = s.record_session("Did F2 on feat", "Go on with F2").unwrap();
    start(&mut s, "f3");
    s.close_handoff(f2).unwrap();
    let f3 = s.record_session("Did F3 on feat", "Drop feat").unwrap();
    assert_eq!(pending(&s), vec![f3]);
    fn by(s: &Store, id: i64) -> Option<i64> {
        s.get_session(id).unwrap().unwrap().taken_over_by
    }
    let (taken, closed) = (by(&s, f1), by(&s, f2));
    assert_eq!((taken, closed), (Some(f2), Some(f3)));

    s.set_location(Some("main".into()), Some("/repo".into()));
    assert_eq!(s.discard_plan("feat").unwrap().handoffs, [m, o]);
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [m, o]);
    assert_eq!(pending(&s), vec![f3, o, m]);
    put_back(&s, &[m, o], "feat");
    // feat's own, as feat left them: their events stand.
    assert_eq!((by(&s, f1), by(&s, f2)), (taken, closed));
    for id in [f1, f2] {
        assert_eq!(take_over_events(&s, id, "feat"), (1, 1), "{id}");
        assert_eq!(take_over_events(&s, id, "discard:feat"), (0, 0), "{id}");
    }

    // The next start brings what is pending, whole, and none of feat's
    // closed ones.
    let t = start(&mut s, "n");
    start_leaves_out_exactly(&s, &t, &[f3, o, m], &[]);
    for id in [f1, f2] {
        assert!(!t.contains(&format!("session {id} (")), "{id}: {t}");
    }
}

/// `taken_over` events of session `id`'s handoff on `branch`, and how many
/// of them are not reverted.
fn take_over_events(s: &Store, id: i64, branch: &str) -> (i64, i64) {
    s.connection()
        .query_row(
            "SELECT count(*), count(*) - count(reverted_at) FROM events
              WHERE target_type = 'session' AND target_id = ?1
                AND field = 'taken_over' AND branch = ?2",
            rusqlite::params![id.to_string(), branch],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// #345, from the review: a handoff closed on the branch, written again by
/// its session (pending again, #211) and closed there again has two
/// `taken_over` events on the branch. The discard puts it back once, with
/// one event, and marks both closes reverted.
#[test]
fn a_handoff_closed_twice_on_the_branch_is_put_back_once() {
    let mut s = store();
    s.set_base_branch("main").unwrap();
    start(&mut s, "a");
    let a = s.record_session("Did A on main", "Go on with A").unwrap();

    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    start(&mut s, "b");
    s.close_handoff(a).unwrap();
    let b = s.record_session("Tried B on feat", "Drop feat").unwrap();

    // A's session writes its handoff again, on main: pending again.
    s.set_location(Some("main".into()), Some("/repo".into()));
    s.start_session(Some("a")).unwrap();
    s.record_session("Did more of A on main", "Go on with A, again")
        .unwrap();
    assert_eq!(pending(&s), vec![b, a]);

    // Closed again on feat.
    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    s.start_session(Some("b")).unwrap();
    s.close_handoff(a).unwrap();
    assert_eq!(pending(&s), vec![b]);
    assert_eq!(take_over_events(&s, a, "feat"), (2, 2));

    s.set_location(Some("main".into()), Some("/repo".into()));
    let plan = s.discard_plan("feat").unwrap();
    assert_eq!(plan.handoffs, [a], "put back once");
    let done = s.discard_branch("feat").unwrap();
    assert_eq!(done.handoffs, [a]);
    assert_eq!(pending(&s), vec![b, a]);
    // Both closes reverted, one put back.
    assert_eq!(take_over_events(&s, a, "feat"), (2, 0));
    assert_eq!(take_over_events(&s, a, "discard:feat"), (1, 1));
}

#[test]
fn a_handoff_past_the_start_budget_is_refused_when_written() {
    // #172: the start reads the brief and the pending handoffs whole, so
    // their budget is checked when they are written.
    let mut s = store();
    start(&mut s, "a");
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(109);
    let a = s.record_session(&long, "Go on with the parser").unwrap();
    // A session that did not get it (in parallel): it stays pending.
    s.start_session(Some("b")).unwrap();
    let err = s
        .record_session(&long, "And the lexer too")
        .unwrap_err()
        .to_string();
    assert!(err.contains("past the 3500"), "{err}");
    assert!(
        err.contains("close_handoff") && err.contains(&format!("session {a}")),
        "{err}"
    );
    assert_eq!(pending(&s), vec![a], "nothing was recorded");
    let b = s
        .record_session("Short: lexer started", "Finish the lexer")
        .unwrap();
    assert_eq!(pending(&s), vec![b, a]);

    // The brief shares the budget.
    let err = s
        .set_brief(&"The project brief, a long one. ".repeat(60))
        .unwrap_err()
        .to_string();
    assert!(err.contains("shorten the brief"), "{err}");
    assert_eq!(s.brief().unwrap(), None);
}

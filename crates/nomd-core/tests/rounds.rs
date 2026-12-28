//! Review rounds by agents (#431, decision #434): candidates out of the
//! items until promoted, batches two reviewers never share, one write per
//! verdict, and a promotion that never makes an item twice.

mod common;

use common::{BUSY_WAIT, invalid, open, past_the_lock, topic};
use nomd_core::context::DEFAULT_COUNTER;
use nomd_core::rounds::{Candidate, NewCandidate, Next, Promoted, Severity, Verdict, VerdictGiven};
use nomd_core::{Actor, Error, Kind, LinkKind, NewItem, RefKind, Store};

fn store() -> Store {
    common::based(Actor::default())
}

fn found(title: &str) -> NewCandidate {
    NewCandidate {
        title: title.into(),
        ..NewCandidate::default()
    }
}

fn verdict(s: &mut Store, id: i64, v: Verdict) {
    s.give_verdict(id, &VerdictGiven::new(v, "checker"))
        .unwrap();
}

/// Promotes the candidate `read` as `item`, with nothing against the
/// objective.
fn promote_as(s: &mut Store, read: &Candidate, item: NewItem) -> nomd_core::Result<Promoted> {
    s.promote_candidate(read, item, |_| Ok(None))
        .map(|(made, _)| made)
}

fn promote(s: &mut Store, id: i64) -> nomd_core::Result<Promoted> {
    let c = s.candidate(id)?;
    let item = s.promotion_item(&c)?;
    promote_as(s, &c, item)
}

fn items(s: &Store) -> i64 {
    s.connection()
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap()
}

/// The time as the store writes it, by its clock.
fn clock(s: &Store) -> String {
    s.connection()
        .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now')", [], |r| {
            r.get(0)
        })
        .unwrap()
}

/// Waits until the store's clock is past `at` (it keeps the second), so
/// that a write from then on keeps another time. The tests never write a
/// time themselves (review of 92cd504): that would be a write outside the
/// store's, with no event, and not what the store does.
fn after(s: &Store, at: &str) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while clock(s).as_str() <= at {
        assert!(
            std::time::Instant::now() < until,
            "the clock stayed at {at}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The field of each event written on candidate `id` after event `since`.
fn fields_since(s: &Store, id: i64, since: i64) -> Vec<Option<String>> {
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT field FROM events
              WHERE target_type = 'round_candidate' AND target_id = ?1 AND id > ?2
              ORDER BY id",
        )
        .unwrap();
    stmt.query_map(rusqlite::params![id.to_string(), since], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Decision #434's point: nothing of a round reaches what reads the items
/// (the to-do list, the search, the start of a session, a message's
/// context, the export, what the judge of a new item is shown) until it is
/// promoted; then its item does, as any other.
#[test]
fn candidates_stay_out_of_everything_that_reads_the_items() {
    let mut s = store();
    let review = s
        .create_item(NewItem::new(Kind::Task, "Review the parser"))
        .unwrap();
    let round = s.open_round(review, None, "orchestrator").unwrap();
    let word = "zanzibarquux";
    let ids = s
        .add_candidates(
            round,
            &[NewCandidate {
                body: Some(format!("The {word} buffer overflows on long lines.")),
                evidence: Some(format!("{word}.rs:12")),
                ..found(&format!("Overflow in the {word} buffer"))
            }],
            "finder",
        )
        .unwrap();
    s.start_session(Some("cc-1")).unwrap();
    let hidden = |s: &mut Store| {
        let todo = s.todo().unwrap();
        assert!(todo.iter().all(|i| !i.title.contains(word)));
        assert!(s.search(word, 20).unwrap().is_empty());
        assert!(
            s.similar_items(
                Kind::Bug,
                &format!("Overflow in the {word} buffer"),
                None,
                None,
                5
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            s.related_items(&format!("{word} buffer"), None, None, 5)
                .unwrap()
                .is_empty()
        );
        let start = s.context_start(4000, &DEFAULT_COUNTER).unwrap().text;
        assert!(!start.contains(word), "{start}");
        let prompt = s
            .context_prompt(
                &format!("fix the {word} overflow"),
                &[],
                4000,
                &DEFAULT_COUNTER,
            )
            .unwrap()
            .text;
        assert!(!prompt.contains(word), "{prompt}");
        assert!(!nomd_core::export::export(s).unwrap().contains(word));
    };
    hidden(&mut s);
    verdict(&mut s, ids[0], Verdict::Confirmed);
    hidden(&mut s);

    let made = promote(&mut s, ids[0]).unwrap().item;
    assert_eq!(s.search(word, 20).unwrap()[0].id, made);
    assert!(nomd_core::export::export(&s).unwrap().contains(word));
    assert!(s.todo().unwrap().iter().any(|i| i.id == made));
}

/// The entry refuses what an item's creation would, so the writer fixes
/// it there: a secret in any text, a topic the project lacks, a cited
/// item that does not exist, a candidate of another round. A list is
/// added whole or not at all, the refusal naming which one.
#[test]
fn the_entry_refuses_what_an_item_would_and_a_list_goes_whole() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let other = s.open_round(review, Some("Second look"), "o").unwrap();
    let elsewhere = s.add_candidates(other, &[found("Elsewhere")], "f").unwrap()[0];

    let secret = NewCandidate {
        evidence: Some(
            "curl -H 'Authorization: token ghp_1234567890abcdefghijklmnopqrstuvwxyzAB'".into(),
        ),
        ..found("Token in the logs")
    };
    let m = invalid(s.add_candidates(round, &[secret], "f"));
    assert!(
        m.contains("the evidence looks like it holds a secret"),
        "{m}"
    );
    assert!(!m.contains("ghp_"), "never echoed: {m}");
    let m = invalid(s.add_candidates(
        round,
        &[NewCandidate {
            tags: vec!["nowhere".into()],
            ..found("Tagged")
        }],
        "f",
    ));
    assert!(m.contains("not a topic"), "{m}");
    let m = invalid(s.add_candidates(
        round,
        &[NewCandidate {
            cites: vec![99],
            ..found("Cites")
        }],
        "f",
    ));
    assert!(m.contains("#99, which does not exist"), "{m}");
    let m = invalid(s.add_candidates(
        round,
        &[NewCandidate {
            related: vec![elsewhere],
            ..found("Related")
        }],
        "f",
    ));
    assert!(m.contains("not a candidate of round"), "{m}");
    assert!(invalid(s.add_candidates(round, &[found("Two\nlines")], "f")).contains("line break"));

    let m = invalid(s.add_candidates(
        round,
        &[
            found("Fine"),
            NewCandidate {
                cites: vec![99],
                ..found("Not fine")
            },
        ],
        "f",
    ));
    assert!(m.starts_with("candidate 2 of 2 (Not fine): "), "{m}");
    assert!(s.candidates(round, None).unwrap().is_empty(), "none added");
    // Named by its title, the one refused for a secret in it: masked, never
    // echoed (review of ea568ec).
    let m = invalid(s.add_candidates(
        round,
        &[
            found("Fine"),
            found("Token ghp_1234567890abcdefghijklmnopqrstuvwxyzAB in the logs"),
        ],
        "f",
    ));
    assert!(
        m.starts_with("candidate 2 of 2 (Token [secret: ") && m.contains("] in the logs): "),
        "{m}"
    );
    assert!(m.contains("the title looks like it holds a secret"), "{m}");
    assert!(!m.contains("ghp_"), "never echoed: {m}");
    assert!(s.candidates(round, None).unwrap().is_empty(), "none added");

    // A list's candidates may bear on each other by the ids they get.
    let ids = s
        .add_candidates(round, &[found("First"), found("Second")], "f")
        .unwrap();
    let third = s
        .add_candidates(
            round,
            &[NewCandidate {
                related: vec![ids[0]],
                ..found("Third")
            }],
            "f",
        )
        .unwrap()[0];
    assert_eq!(s.candidate(ids[0]).unwrap().related, vec![third]);
    assert_eq!(s.candidate(third).unwrap().related, vec![ids[0]]);

    s.close_round(round, false).unwrap();
    assert!(invalid(s.add_candidates(round, &[found("Late")], "f")).contains("closed"));
}

/// Batches by unit (a unit's candidates together, one too big split),
/// then `next`: the holder's own batch while it has candidates to check
/// (taken back after a cut), else the first free one; a batch taken over
/// by name.
#[test]
fn batches_go_by_unit_and_next_takes_one_back_after_a_cut() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let in_unit = |unit: &str, title: &str| NewCandidate {
        unit: Some(unit.into()),
        ..found(title)
    };
    let ids = s
        .add_candidates(
            round,
            &[
                in_unit("b.rs", "b1"),
                in_unit("a.rs", "a1"),
                in_unit("b.rs", "b2"),
                in_unit("c.rs", "c1"),
                in_unit("b.rs", "b3"),
                NewCandidate {
                    files: vec!["a.rs".into()],
                    ..found("a2 by its file")
                },
            ],
            "f",
        )
        .unwrap();
    let made = s.make_batches(round, 2, true).unwrap();
    let units: Vec<(&str, usize)> = made
        .iter()
        .map(|b| (b.label.as_str(), b.candidates))
        .collect();
    assert_eq!(
        units,
        vec![("a.rs", 2), ("b.rs", 2), ("b.rs, c.rs", 2)],
        "a unit's together, b.rs split"
    );
    assert!(
        s.make_batches(round, 2, true).unwrap().is_empty(),
        "all in one"
    );

    let Next::Taken { batch, pending, .. } = s.next_batch(round, "checker-1", None).unwrap() else {
        panic!("a batch is free");
    };
    assert_eq!(batch.id, made[0].id);
    assert_eq!(
        pending.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![ids[1], ids[5]]
    );
    verdict(&mut s, ids[1], Verdict::Refuted);
    // Cut off, the same name gets its batch back, with what is left.
    let Next::Taken {
        batch,
        again,
        pending,
        ..
    } = s.next_batch(round, "checker-1", None).unwrap()
    else {
        panic!("its batch");
    };
    assert!(again);
    assert_eq!(batch.id, made[0].id);
    assert_eq!(
        pending.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![ids[5]]
    );
    // Another takes the next free one.
    let Next::Taken { batch, .. } = s.next_batch(round, "checker-2", None).unwrap() else {
        panic!("a batch is free");
    };
    assert_eq!(batch.id, made[1].id);
    // Taken over by name.
    let Next::Taken { batch, from, .. } =
        s.next_batch(round, "checker-3", Some(made[1].id)).unwrap()
    else {
        panic!("taken over");
    };
    assert_eq!((batch.id, from.as_deref()), (made[1].id, Some("checker-2")));
    let Next::Taken { batch, .. } = s.next_batch(round, "checker-2", None).unwrap() else {
        panic!("the last free one");
    };
    assert_eq!(batch.id, made[2].id);
    let Next::Nothing { held } = s.next_batch(round, "checker-4", None).unwrap() else {
        panic!("none free");
    };
    assert_eq!(held.len(), 3);

    // Status reads it all back after the cut.
    let st = s.round_status(round).unwrap();
    assert_eq!((st.candidates, st.pending, st.unbatched), (6, 5, 0));
    assert_eq!(st.verdicts.get(&Verdict::Refuted), Some(&1));
    assert_eq!(st.batches[0].holder.as_deref(), Some("checker-1"));
}

/// Two reviewers asking at once, each from its own connection (its own
/// process, in a round): every batch goes to one of them. On a loaded disk,
/// one refused after its whole busy timeout asks again (#861,
/// [`past_the_lock`]).
#[test]
fn two_reviewers_asking_at_once_never_get_the_same_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut s = open(&path);
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let all: Vec<NewCandidate> = (0..24).map(|n| found(&format!("Finding {n}"))).collect();
    s.add_candidates(round, &all, "f").unwrap();
    assert_eq!(s.make_batches(round, 2, false).unwrap().len(), 12);
    drop(s);

    let reviewers: Vec<_> = (0..4)
        .map(|n| {
            let path = path.clone();
            std::thread::spawn(move || {
                let mut s = open(&path);
                let mut got = Vec::new();
                for _ in 0..3 {
                    let next = past_the_lock(BUSY_WAIT, || {
                        s.next_batch(round, &format!("checker-{n}"), None)
                    });
                    let Next::Taken { batch, pending, .. } = next.unwrap() else {
                        break;
                    };
                    got.push(batch.id);
                    // Checked, so the next call takes another.
                    for c in pending {
                        past_the_lock(BUSY_WAIT, || {
                            s.give_verdict(c.id, &VerdictGiven::new(Verdict::Refuted, "x"))
                        })
                        .unwrap();
                    }
                }
                got
            })
        })
        .collect();
    let mut taken: Vec<i64> = reviewers
        .into_iter()
        .flat_map(|r| r.join().unwrap())
        .collect();
    taken.sort_unstable();
    let before = taken.len();
    taken.dedup();
    assert_eq!(before, 12, "every batch taken");
    assert_eq!(taken.len(), 12, "none twice");
}

/// What the tests with connections writing at once ask again (#861): only
/// what the lock refused after a whole wait for it. A refusal by the lock
/// that did not wait, and any other error however late, fail the test.
#[test]
fn only_a_whole_wait_for_the_lock_is_asked_again() {
    use std::time::Duration;

    const LOCKED: &str = "database error: database is locked";
    const TAKES: Duration = Duration::from_millis(20);
    // Refused twice with `error`, each after `TAKES`, then answered: how
    // many times it was asked, a whole wait being `wait`, and what came of
    // it.
    let asked = |error: &'static str, wait: Duration| {
        let mut times = 0;
        let got = past_the_lock(wait, || {
            times += 1;
            if times > 2 {
                return Ok("answered");
            }
            std::thread::sleep(TAKES);
            Err(error)
        });
        (times, got.map_err(|(e, _)| e))
    };
    assert_eq!(asked(LOCKED, TAKES), (3, Ok("answered")));
    assert_eq!(asked(LOCKED, Duration::from_secs(60)), (1, Err(LOCKED)));
    assert_eq!(asked("not found", TAKES), (1, Err("not found")));
}

/// A verdict is one write; what it may say is checked: a duplicate names
/// one candidate of the round or one item; a promoted candidate is not
/// judged again.
#[test]
fn verdicts_say_what_they_may() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let ids = s
        .add_candidates(round, &[found("One"), found("Two"), found("Three")], "f")
        .unwrap();
    let dup = |of: Option<i64>, item: Option<i64>| {
        let mut v = VerdictGiven::new(Verdict::Duplicate, "c");
        v.duplicate_of = of;
        v.duplicate_item = item;
        v
    };
    assert!(invalid(s.give_verdict(ids[1], &dup(None, None))).contains("names what it repeats"));
    assert!(invalid(s.give_verdict(ids[1], &dup(Some(ids[0]), Some(review)))).contains("one"));
    assert!(invalid(s.give_verdict(ids[1], &dup(Some(ids[1]), None))).contains("itself"));
    let mut v = VerdictGiven::new(Verdict::Refuted, "c");
    v.duplicate_of = Some(ids[0]);
    assert!(invalid(s.give_verdict(ids[1], &v)).contains("only a duplicate"));
    assert!(matches!(
        s.give_verdict(ids[1], &dup(None, Some(77))),
        Err(Error::NotFound(77))
    ));
    s.give_verdict(ids[1], &dup(Some(ids[0]), None)).unwrap();
    s.give_verdict(ids[2], &dup(None, Some(review))).unwrap();
    // The last verdict counts, with its corrections.
    let mut v = VerdictGiven::new(Verdict::Uncertain, "c");
    v.note = Some("could not reproduce".into());
    s.give_verdict(ids[0], &v).unwrap();
    let mut v = VerdictGiven::new(Verdict::Confirmed, "checker-2");
    v.severity = Some(Severity::Critical);
    v.kind = Some(Kind::Debt);
    v.not_same_as = vec![review];
    s.give_verdict(ids[0], &v).unwrap();
    let c = s.candidate(ids[0]).unwrap();
    assert_eq!(
        (
            c.verdict,
            c.severity,
            c.kind,
            c.verdict_note,
            c.verdict_by.as_deref()
        ),
        (
            Some(Verdict::Confirmed),
            Severity::Critical,
            Kind::Debt,
            None,
            Some("checker-2")
        )
    );
    assert_eq!(c.not_same_as, vec![review]);
    promote(&mut s, ids[0]).unwrap();
    assert!(
        invalid(s.give_verdict(ids[0], &VerdictGiven::new(Verdict::Refuted, "c")))
            .contains("already promoted")
    );
    // Only a confirmed one is promoted.
    assert!(invalid(promote(&mut s, ids[1])).contains("not confirmed (duplicate)"));
}

/// Two candidates never end up as duplicates of each other, which would keep
/// neither: the candidate named must not repeat another, and the refusal says
/// which one to name. A round already so is not closed without `force` (#826).
#[test]
fn duplicates_always_leave_one_candidate_kept() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let names = ["One", "Two", "Three", "Four"].map(found);
    let c = s.add_candidates(round, &names, "f").unwrap();
    let dup = |of: i64| {
        let mut v = VerdictGiven::new(Verdict::Duplicate, "c");
        v.duplicate_of = Some(of);
        v
    };
    s.give_verdict(c[0], &dup(c[1])).unwrap();
    // The other way round: refused, and nothing written.
    let m = invalid(s.give_verdict(c[1], &dup(c[0])));
    assert!(m.contains(&format!("C{} is already a duplicate of C{}", c[0], c[1])));
    assert_eq!(s.candidate(c[1]).unwrap().verdict, None);
    // One that repeats another is not named: the one kept is, however far.
    s.give_verdict(c[1], &dup(c[2])).unwrap();
    let m = invalid(s.give_verdict(c[3], &dup(c[0])));
    assert!(
        m.contains(&format!("C{} duplicate --of C{})", c[3], c[2])),
        "{m}"
    );
    // Nor does a longer way round come back.
    let m = invalid(s.give_verdict(c[2], &dup(c[0])));
    assert!(m.contains("the finding would be lost"), "{m}");
    // A duplicate of an item may be named: the finding is recorded there.
    let mut v = VerdictGiven::new(Verdict::Duplicate, "c");
    v.duplicate_item = Some(review);
    s.give_verdict(c[2], &v).unwrap();
    s.give_verdict(c[3], &dup(c[2])).unwrap();

    // A cycle from before the refusal: C3 repeats C1, which repeats C2,
    // which repeats C3. C4 only leads to it.
    s.connection()
        .execute(
            "UPDATE round_candidates SET duplicate_item = NULL, duplicate_of = ?1 WHERE id = ?2",
            [c[0], c[2]],
        )
        .unwrap();
    let m = invalid(s.give_verdict(c[3], &dup(c[0])));
    assert!(m.contains("a verdict of its own"), "{m}");
    let m = invalid(s.close_round(round, false));
    let lost = format!("C{}, C{}, C{} of round", c[0], c[1], c[2]);
    assert!(m.starts_with(&lost), "{m}");
    // One verdict of its own is enough, and mends it.
    verdict(&mut s, c[2], Verdict::Refuted);
    s.close_round(round, false).unwrap();
}

/// A duplicate whose candidate became a duplicate itself, later, keeps its
/// verdict open to correction: the same one again is taken, with no cycle in
/// it. One in a cycle from before the refusal is not (#826).
#[test]
fn a_duplicate_is_given_again_after_its_candidate_became_one() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let names = ["One", "Two", "Three", "Four"].map(found);
    let c = s.add_candidates(round, &names, "f").unwrap();
    let dup = |of: i64, note: &str| {
        let mut v = VerdictGiven::new(Verdict::Duplicate, "c");
        v.duplicate_of = Some(of);
        v.note = Some(note.to_owned());
        v
    };
    s.give_verdict(c[0], &dup(c[1], "first")).unwrap();
    s.give_verdict(c[1], &dup(c[2], "later")).unwrap();
    verdict(&mut s, c[2], Verdict::Confirmed);
    promote(&mut s, c[2]).unwrap();

    s.give_verdict(c[0], &dup(c[1], "corrected")).unwrap();
    let one = s.candidate(c[0]).unwrap();
    assert_eq!(one.duplicate_of, Some(c[1]));
    assert_eq!(one.verdict_note.as_deref(), Some("corrected"));
    // Another candidate naming it now is told which one is kept.
    let m = invalid(s.give_verdict(c[3], &dup(c[1], "new")));
    assert!(m.contains(&format!("--of C{})", c[2])), "{m}");
    // And the one kept may be named instead.
    s.give_verdict(c[0], &dup(c[2], "direct")).unwrap();
    assert_eq!(s.candidate(c[0]).unwrap().duplicate_of, Some(c[2]));

    s.connection()
        .execute(
            "UPDATE round_candidates SET duplicate_of = ?1 WHERE id = ?2",
            [c[1], c[0]],
        )
        .unwrap();
    s.connection()
        .execute(
            "UPDATE round_candidates SET duplicate_of = ?1 WHERE id = ?2",
            [c[0], c[1]],
        )
        .unwrap();
    let m = invalid(s.give_verdict(c[0], &dup(c[1], "again")));
    assert!(m.contains("the finding would be lost"), "{m}");
}

/// `force` closes a round whose duplicates repeat each other.
#[test]
fn force_closes_a_round_with_a_cycle_of_duplicates() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let c = s
        .add_candidates(round, &[found("One"), found("Two")], "f")
        .unwrap();
    let mut v = VerdictGiven::new(Verdict::Duplicate, "c");
    v.duplicate_item = Some(review);
    for (id, of) in [(c[0], c[1]), (c[1], c[0])] {
        s.give_verdict(id, &v).unwrap();
        s.connection()
            .execute(
                "UPDATE round_candidates SET duplicate_item = NULL, duplicate_of = ?1
                  WHERE id = ?2",
                [of, id],
            )
            .unwrap();
    }
    assert!(invalid(s.close_round(round, false)).contains("duplicates of each other"));
    s.close_round(round, true).unwrap();
}

/// The item a candidate becomes, and a promotion that never makes one
/// twice: the priority from the severity, the text, the files, the topics
/// of the items citing its files, links to what it cites and between
/// promoted candidates, either way.
#[test]
fn a_promotion_makes_its_item_once_with_its_links() {
    let mut s = store();
    topic(&mut s, "parser", "Reading source files into a tree.");
    let mut old = NewItem::new(Kind::Bug, "Lexer breaks on tabs");
    old.refs = vec![(RefKind::File, "src/lexer.rs".into())];
    old.tags = vec!["parser".into()];
    let old = s.create_item(old).unwrap();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "orchestrator").unwrap();
    let ids = s
        .add_candidates(
            round,
            &[
                NewCandidate {
                    severity: Some(Severity::High),
                    body: Some("The last token is lost.".into()),
                    evidence: Some("lexer.rs:40 returns before the push".into()),
                    scenario: Some("a file without a final newline".into()),
                    category: Some("correctness".into()),
                    confidence: Some(nomd_core::rounds::Confidence::High),
                    files: vec!["src/lexer.rs".into()],
                    cites: vec![old],
                    ..found("Lexer drops the last token")
                },
                NewCandidate {
                    lead: true,
                    kind: Some(Kind::Debt),
                    severity: Some(Severity::Low),
                    ..found("Look at the lexer's buffering")
                },
            ],
            "finder-1",
        )
        .unwrap();
    let third = s
        .add_candidates(
            round,
            &[NewCandidate {
                related: vec![ids[0], ids[1]],
                ..found("Token loss also in the preprocessor")
            }],
            "finder-2",
        )
        .unwrap()[0];
    for id in [ids[0], ids[1], third] {
        let mut v = VerdictGiven::new(Verdict::Confirmed, "checker");
        v.note = Some("reproduced".into());
        s.give_verdict(id, &v).unwrap();
    }

    let c = s.candidate(ids[0]).unwrap();
    let item = s.promotion_item(&c).unwrap();
    assert_eq!((item.kind, item.priority), (Kind::Bug, 1));
    assert_eq!(
        item.tags,
        vec!["parser".to_owned()],
        "from the item citing its file"
    );
    assert_eq!(item.refs, vec![(RefKind::File, "src/lexer.rs".to_owned())]);
    let body = item.body.clone().unwrap();
    assert_eq!(
        body,
        format!(
            "The last token is lost.\n\nEvidence: lexer.rs:40 returns before the push\n\n\
             Scenario: a file without a final newline\n\nFrom review round {round} \
             (#{review}), candidate C{}: severity high, category correctness, confidence \
             high; found by finder-1, confirmed by checker: reproduced",
            ids[0]
        )
    );

    let before = items(&s);
    let first = promote_as(&mut s, &c, item.clone()).unwrap();
    assert_eq!(first.linked, vec![old]);
    // Again: refused, nothing made.
    assert!(invalid(promote_as(&mut s, &c, item)).contains("already promoted"));
    assert_eq!(items(&s), before + 1);
    // The third bears on the first (promoted: linked) and the second (not
    // yet); the second, promoted after, links back to it.
    let third_made = promote(&mut s, third).unwrap();
    assert_eq!(third_made.linked, vec![first.item]);
    let second = promote(&mut s, ids[1]).unwrap();
    assert_eq!(second.linked, vec![third_made.item]);
    let lead = s.get_item(second.item).unwrap();
    assert_eq!((lead.kind, lead.priority), (Kind::Debt, 3));
    assert!(lead.body.unwrap().contains(", a lead: severity low"));
    let shown = s.show(first.item).unwrap();
    let mut linked: Vec<i64> = shown.links.iter().map(|l| l.other_id).collect();
    linked.sort_unstable();
    assert_eq!(linked, vec![old, third_made.item]);
    assert!(shown.links.iter().all(|l| l.kind == LinkKind::Related));

    let st = s.round_status(round).unwrap();
    assert_eq!((st.promoted, st.to_promote), (3, 0));
    let summary = s.round_summary(round).unwrap();
    assert!(
        summary.contains("3 candidate(s) (1 lead(s)): 3 confirmed"),
        "{summary}"
    );
    assert!(
        summary.contains(&format!(
            "- #{} P1 bug: Lexer drops the last token",
            first.item
        )),
        "{summary}"
    );
    s.close_round(round, false).unwrap();
    assert!(invalid(s.close_round(round, false)).contains("closed"));
}

/// The promotion's own write refuses what changed under it, and then
/// makes nothing: a candidate no longer confirmed, one promoted since, a
/// round closed since.
#[test]
fn a_promotion_refused_under_the_lock_makes_nothing() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let ids = s
        .add_candidates(round, &[found("One"), found("Two")], "f")
        .unwrap();
    verdict(&mut s, ids[0], Verdict::Confirmed);
    verdict(&mut s, ids[1], Verdict::Confirmed);
    let c = s.candidate(ids[0]).unwrap();
    let item = s.promotion_item(&c).unwrap();
    verdict(&mut s, ids[0], Verdict::Refuted);
    let before = items(&s);
    assert!(invalid(promote_as(&mut s, &c, item)).contains("not confirmed"));
    assert_eq!(items(&s), before);

    // Closing waits for the confirmed ones, unless forced.
    assert!(invalid(s.close_round(round, false)).contains("1 confirmed candidate(s)"));
    let c = s.candidate(ids[1]).unwrap();
    let item = s.promotion_item(&c).unwrap();
    s.close_round(round, true).unwrap();
    assert!(invalid(promote_as(&mut s, &c, item)).contains("closed"));
    assert_eq!(items(&s), before);
}

/// #668: a decision is promoted by what the caller makes of the objective,
/// read in the write: refused by it, nothing is made. It is not asked about
/// another kind.
#[test]
fn a_decision_is_promoted_by_what_is_made_of_the_objective() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let decision = |title: &str| NewCandidate {
        kind: Some(Kind::Decision),
        ..found(title)
    };
    let ids = s
        .add_candidates(
            round,
            &[
                decision("Uploads are dropped when the disk is full"),
                found("Retry loop never ends"),
                decision("Uploads are kept a week"),
            ],
            "f",
        )
        .unwrap();
    for id in &ids {
        verdict(&mut s, *id, Verdict::Confirmed);
    }
    s.set_objective("Never lose an upload.").unwrap();
    let before = items(&s);
    let read = |s: &Store, id: i64| {
        let c = s.candidate(id).unwrap();
        let item = s.promotion_item(&c).unwrap();
        (c, item)
    };
    let (c, item) = read(&s, ids[0]);
    let m = invalid(s.promote_candidate(&c, item.clone(), |now| {
        assert_eq!(now, Some("Never lose an upload."));
        Err(Error::Invalid("it diverges".into()))
    }));
    assert_eq!(m, "it diverges");
    assert_eq!(items(&s), before);
    assert_eq!(s.candidate(ids[0]).unwrap().item_id, None);
    // Another kind goes, and nothing is asked about it.
    let (bug, as_item) = read(&s, ids[1]);
    s.promote_candidate(&bug, as_item, |_| panic!("not a decision"))
        .unwrap();
    // What the check makes of the objective decides.
    let (made, task) = s.promote_candidate(&c, item, |_| Ok(None)).unwrap();
    assert!(task.is_none() && s.get_item(made.item).unwrap().kind == Kind::Decision);
    // No objective: nothing to check it against.
    s.set_objective("").unwrap();
    let (c, item) = read(&s, ids[2]);
    s.promote_candidate(&c, item, |now| {
        assert_eq!(now, None);
        Ok(None)
    })
    .unwrap();
}

/// Closeness among a round's candidates, read when asked: the same
/// finding written twice is close; candidates that only share the code's
/// words are listed, not read as alike.
#[test]
fn similar_candidates_find_the_same_finding_written_twice() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let ids = s
        .add_candidates(
            round,
            &[
                NewCandidate {
                    body: Some("The migration leaves the search index stale after a crash.".into()),
                    ..found("Search index stale after a crash during migration")
                },
                NewCandidate {
                    body: Some("Killed while migrating, the search index is stale.".into()),
                    ..found("Migration crash leaves the search index stale")
                },
                NewCandidate {
                    body: Some("The migration's backup is not removed after a crash.".into()),
                    ..found("Backup kept forever")
                },
                found("Typo in the README"),
            ],
            "f",
        )
        .unwrap();
    let close = s.similar_candidates(ids[0], 5).unwrap();
    assert_eq!(close[0].candidate.id, ids[1]);
    assert!(close[0].alike);
    assert!(close.iter().all(|c| c.candidate.id != ids[3]));
    if let Some(backup) = close.iter().find(|c| c.candidate.id == ids[2]) {
        assert!(!backup.alike, "shares the code's words only");
    }
    assert!(s.similar_candidates(ids[3], 5).unwrap().is_empty());
}

/// A promotion makes its item from the candidate as it was read, and the
/// judge was asked about that one: changed under it (another reviewer
/// corrects the severity and keeps it confirmed), the write refuses it and
/// makes nothing, and the next promotion makes it as it is then. A
/// candidate added since that bears on it changes no item: only its links.
#[test]
fn a_promotion_refuses_a_candidate_changed_since_it_was_read() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let id = s.add_candidates(round, &[found("One")], "f").unwrap()[0];
    verdict(&mut s, id, Verdict::Confirmed);
    let read = s.candidate(id).unwrap();
    let item = s.promotion_item(&read).unwrap();
    assert_eq!(item.priority, 2, "medium");

    let mut v = VerdictGiven::new(Verdict::Confirmed, "other-checker");
    v.severity = Some(Severity::Critical);
    s.give_verdict(id, &v).unwrap();
    let before = items(&s);
    let m = invalid(promote_as(&mut s, &read, item));
    assert!(
        m.contains(&format!("C{id} changed since it was read")),
        "{m}"
    );
    assert_eq!(items(&s), before);
    assert_eq!(s.candidate(id).unwrap().item_id, None);

    let read = s.candidate(id).unwrap();
    let item = s.promotion_item(&read).unwrap();
    let later = s
        .add_candidates(
            round,
            &[NewCandidate {
                related: vec![id],
                ..found("Two")
            }],
            "f",
        )
        .unwrap()[0];
    let made = promote_as(&mut s, &read, item).unwrap().item;
    assert_eq!(
        s.get_item(made).unwrap().priority,
        0,
        "critical, as it is now"
    );
    assert_eq!(s.candidate(later).unwrap().related, vec![id]);
}

/// The same verdict given again, by the same reviewer, in the same second
/// (review of 6bcaf36): no field changes, but it is a write on the
/// candidate, with its event, and its revision moves on, so a promotion
/// made from the reading before it is refused as any other.
#[test]
fn the_same_verdict_again_refuses_a_promotion_read_before_it() {
    let mut s = store();
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let round = s.open_round(review, None, "o").unwrap();
    let id = s.add_candidates(round, &[found("One")], "f").unwrap()[0];
    verdict(&mut s, id, Verdict::Confirmed);

    // In the same second as the reading, by the clock, not by a time the
    // test writes (review of 92cd504). When the clock turned in between,
    // the verdict's time moved too, and its event with the revision: that
    // try proves nothing, and the next starts from a new reading, in the
    // second that has just begun.
    let (read, item, now) = (0..5)
        .find_map(|_| {
            let read = s.candidate(id).unwrap();
            let item = s.promotion_item(&read).unwrap();
            verdict(&mut s, id, Verdict::Confirmed);
            let now = s.candidate(id).unwrap();
            (now.verdict_at == read.verdict_at).then_some((read, item, now))
        })
        .expect("the same verdict again in the same second");
    assert!(now.revision > read.revision, "{now:?} after {read:?}");
    assert_eq!(
        fields_since(&s, id, read.revision),
        [Some("verdict".to_owned())],
        "the verdict's own event alone moved the revision on"
    );
    assert_eq!(
        Candidate {
            revision: read.revision,
            ..now
        },
        read,
        "nothing but the revision tells them apart"
    );
    let before = items(&s);
    let m = invalid(promote_as(&mut s, &read, item));
    assert!(
        m.contains(&format!("C{id} changed since it was read")),
        "{m}"
    );
    assert_eq!(items(&s), before);

    // A candidate added since that bears on it writes its own event, not
    // this one's: a reading of it still promotes it.
    let read = s.candidate(id).unwrap();
    let item = s.promotion_item(&read).unwrap();
    s.add_candidates(
        round,
        &[NewCandidate {
            related: vec![id],
            ..found("Two")
        }],
        "f",
    )
    .unwrap();
    assert_eq!(s.candidate(id).unwrap().revision, read.revision);
    promote_as(&mut s, &read, item).unwrap();
}

/// Every write of a round is an event, as any write (decision #13, review
/// of ea568ec and of 6bcaf36): opening and closing it, a candidate added
/// and each reference it was added with, a batch made and each candidate
/// put in it, a batch reserved and taken over, each field a verdict
/// changes (the verdict always, even the same again; its time when it
/// moved), the item a promotion made. With the branch it was written on, and none of
/// it a branch's pending work: a round's write registers no branch.
#[test]
fn every_write_of_a_round_is_an_event() {
    let mut s = Store::open_in_memory(Actor {
        branch: Some("main".into()),
        worktree: Some("/repo".into()),
        ..Actor::default()
    })
    .unwrap();
    s.set_base_branch("main").unwrap();
    topic(&mut s, "parser", "Reading source files into a tree.");
    let review = s.create_item(NewItem::new(Kind::Task, "Review")).unwrap();
    let start: i64 = s
        .connection()
        .query_row("SELECT max(id) FROM events", [], |r| r.get(0))
        .unwrap();

    s.set_location(Some("feat".into()), Some("/wt/feat".into()));
    let round = s.open_round(review, None, "o").unwrap();
    // Its references are each an event (review of 6bcaf36), the same file
    // given twice once.
    let one = NewCandidate {
        files: vec!["src/a.rs".into(), "src/a.rs".into()],
        tags: vec!["parser".into()],
        cites: vec![review],
        ..found("One")
    };
    let c0 = s.add_candidates(round, &[one], "f").unwrap()[0];
    let two = NewCandidate {
        related: vec![c0],
        ..found("Two")
    };
    let c1 = s.add_candidates(round, &[two], "f").unwrap()[0];
    let ids = [c0, c1];
    assert!(
        s.list_branches().unwrap().is_empty(),
        "no branch registered by a round's writes"
    );
    s.set_location(Some("main".into()), Some("/repo".into()));
    let batch = s.make_batches(round, 5, false).unwrap()[0].id;
    s.next_batch(round, "checker", None).unwrap();
    s.next_batch(round, "checker", None).unwrap();
    s.next_batch(round, "other", Some(batch)).unwrap();
    let mut v = VerdictGiven::new(Verdict::Confirmed, "checker");
    v.severity = Some(Severity::High);
    v.not_same_as = vec![review];
    s.give_verdict(ids[0], &v).unwrap();
    let at0 = s.candidate(ids[0]).unwrap().verdict_at.unwrap();
    // The same verdict again in another second: its time changes, and that
    // is an event too (review of 6bcaf36). Another second by the clock,
    // waited for, not a time the test writes (review of 92cd504).
    after(&s, &at0);
    s.give_verdict(ids[0], &v).unwrap();
    let at1 = s.candidate(ids[0]).unwrap().verdict_at.unwrap();
    assert!(at1 > at0, "{at1} after {at0}");
    verdict(&mut s, ids[1], Verdict::Refuted);
    let at2 = s.candidate(ids[1]).unwrap().verdict_at.unwrap();
    let made = promote(&mut s, ids[0]).unwrap().item;
    s.close_round(round, false).unwrap();
    let closed = s.round(round).unwrap().closed_at.unwrap();

    type Row = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT target_type, target_id, action, field, old_value, new_value, branch
               FROM events WHERE id > ?1 AND target_type LIKE 'round%' ORDER BY id",
        )
        .unwrap();
    let got: Vec<Row> = stmt
        .query_map([start], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(stmt);
    let ev = |target: &str,
              id: i64,
              action: &str,
              field: Option<&str>,
              old: Option<&str>,
              new: Option<&str>,
              branch: &str|
     -> Row {
        (
            target.into(),
            id.to_string(),
            action.into(),
            field.map(Into::into),
            old.map(Into::into),
            new.map(Into::into),
            Some(branch.into()),
        )
    };
    let (b, item, made_s) = (batch.to_string(), review.to_string(), made.to_string());
    let label = format!("C{c0} to C{c1}");
    let cand = "round_candidate";
    let upd = "update";
    let c0_s = c0.to_string();
    assert_eq!(
        got,
        vec![
            ev("round", round, "create", None, None, Some("Review"), "feat"),
            ev(cand, c0, "create", None, None, Some("One"), "feat"),
            ev(cand, c0, upd, Some("file"), None, Some("src/a.rs"), "feat"),
            ev(cand, c0, upd, Some("tag"), None, Some("parser"), "feat"),
            ev(cand, c0, upd, Some("item"), None, Some(&item), "feat"),
            ev(cand, c1, "create", None, None, Some("Two"), "feat"),
            ev(cand, c1, upd, Some("candidate"), None, Some(&c0_s), "feat"),
            ev(
                "round_batch",
                batch,
                "create",
                None,
                None,
                Some(&label),
                "main"
            ),
            ev(cand, c0, upd, Some("batch_id"), None, Some(&b), "main"),
            ev(cand, c1, upd, Some("batch_id"), None, Some(&b), "main"),
            ev(
                "round_batch",
                batch,
                upd,
                Some("holder"),
                None,
                Some("checker"),
                "main"
            ),
            ev(
                "round_batch",
                batch,
                upd,
                Some("holder"),
                Some("checker"),
                Some("other"),
                "main"
            ),
            ev(
                cand,
                c0,
                upd,
                Some("verdict"),
                None,
                Some("confirmed"),
                "main"
            ),
            ev(
                cand,
                c0,
                upd,
                Some("verdict_by"),
                None,
                Some("checker"),
                "main"
            ),
            ev(cand, c0, upd, Some("verdict_at"), None, Some(&at0), "main"),
            ev(
                cand,
                c0,
                upd,
                Some("severity"),
                Some("medium"),
                Some("high"),
                "main"
            ),
            ev(
                cand,
                c0,
                upd,
                Some("not_same_as"),
                None,
                Some(&item),
                "main"
            ),
            ev(
                cand,
                c0,
                upd,
                Some("verdict"),
                Some("confirmed"),
                Some("confirmed"),
                "main"
            ),
            ev(
                cand,
                c0,
                upd,
                Some("verdict_at"),
                Some(&at0),
                Some(&at1),
                "main"
            ),
            ev(
                cand,
                c1,
                upd,
                Some("verdict"),
                None,
                Some("refuted"),
                "main"
            ),
            ev(
                cand,
                c1,
                upd,
                Some("verdict_by"),
                None,
                Some("checker"),
                "main"
            ),
            ev(cand, c1, upd, Some("verdict_at"), None, Some(&at2), "main"),
            ev(cand, c0, upd, Some("item_id"), None, Some(&made_s), "main"),
            ev(
                "round",
                round,
                upd,
                Some("closed_at"),
                None,
                Some(&closed),
                "main"
            ),
        ]
    );
    assert!(
        s.list_branches().unwrap().is_empty(),
        "nothing of feat is pending"
    );

    // On a branch merged long ago, a round's write leaves it merged, and
    // verify does not read it as a late write of that branch.
    s.connection()
        .execute(
            "INSERT INTO branches(name, state, resolved_at)
             VALUES ('old', 'merged', '2000-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    s.set_location(Some("old".into()), Some("/wt/old".into()));
    s.open_round(review, Some("Late look"), "o").unwrap();
    let states: Vec<String> = s
        .list_branches()
        .unwrap()
        .into_iter()
        .map(|b| b.state)
        .collect();
    assert_eq!(states, ["merged"]);
    let late: Vec<String> = s
        .verify(None, nomd_core::verify::VerifyOptions::default())
        .unwrap()
        .into_iter()
        .map(|f| f.message)
        .filter(|m| m.contains("after it was resolved"))
        .collect();
    assert!(late.is_empty(), "{late:?}");
}

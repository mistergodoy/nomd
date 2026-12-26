//! Due dates: a calendar day, its period, and what a review of a recurring
//! item does to it.

use super::*;

/// A day `days` from today (local date), as stored: `YYYY-MM-DD`.
fn day(s: &Store, days: i64) -> String {
    s.connection()
        .query_row(
            "SELECT date('now', 'localtime', ?1 || ' days')",
            [format!("{days:+}")],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn due_dates_recur_and_the_start_warns_of_them() {
    // #122.
    let mut s = store();
    let mut n = NewItem::new(Kind::Task, "Weekly review");
    n.due = Some(day(&s, -1));
    n.every = Some(7);
    let review = s.create_item(n).unwrap();
    let mut n = NewItem::new(Kind::Task, "Renew the certificate");
    n.due = Some(day(&s, 3));
    let renew = s.create_item(n).unwrap();
    let mut n = NewItem::new(Kind::Task, "Far away");
    n.due = Some(day(&s, 10));
    s.create_item(n).unwrap();

    // Validation: a real day, and a period needs a date.
    let mut n = NewItem::new(Kind::Task, "x");
    n.due = Some("2026-02-30".into());
    assert!(invalid(s.create_item(n)).contains("YYYY-MM-DD"));
    let mut n = NewItem::new(Kind::Task, "x");
    n.every = Some(7);
    assert!(invalid(s.create_item(n)).contains("needs a due date"));
    let mut n = NewItem::new(Kind::Task, "x");
    n.due = Some(day(&s, 1));
    n.every = Some(0);
    assert!(invalid(s.create_item(n)).contains("1 or more"));
    assert!(invalid(s.recurring_reviewed(renew)).contains("not recurring"));

    // Overdue and within 3 days, soonest first; not the one 10 days out.
    let soon: Vec<(i64, i64)> = s
        .due_soon(3)
        .unwrap()
        .into_iter()
        .map(|(i, d)| (i.id, d))
        .collect();
    assert_eq!(soon, vec![(review, -1), (renew, 3)]);
    let start = s
        .context_start(
            nomd_core::context::START_BUDGET,
            &nomd_core::context::DEFAULT_COUNTER,
        )
        .unwrap()
        .text;
    let line = start.lines().find(|l| l.starts_with("due: ")).unwrap();
    assert_eq!(
        line,
        format!(
            "due: #{review} Weekly review (every 7 days), 1 day overdue; \
             #{renew} Renew the certificate, in 3 days \
             (a recurring one, once reviewed: update_item reviewed)"
        )
    );

    // Reviewed a day late: the schedule holds (due + 7, not today + 7).
    assert_eq!(s.recurring_reviewed(review).unwrap(), day(&s, 6));
    let show = nomd_core::render::detail(&s.show(review).unwrap());
    assert!(
        show.contains(&format!("due: {} (every 7 days)", day(&s, 6))),
        "{show}"
    );
    // Done: no warning any more.
    done(&mut s, renew).unwrap();
    assert!(s.due_soon(3).unwrap().is_empty());

    // Clearing the date takes the period with it; the history has both.
    s.update_item(
        review,
        ItemPatch {
            due: Some(None),
            ..Default::default()
        },
    )
    .unwrap();
    let i = s.get_item(review).unwrap();
    assert_eq!((i.due, i.every), (None, None));
    let fields: Vec<String> = s
        .item_events(review)
        .unwrap()
        .into_iter()
        .filter_map(|e| e.field)
        .collect();
    // Cleared, the period goes before the date (the database never holds
    // a period without one).
    assert_eq!(fields, ["due", "every", "due"]);
}

/// #328: a period is at most 3650 days, and a next date past the year 9999
/// is refused by name, not with SQLite's error. An item stored with a
/// longer period still takes other changes, and a shorter period.
#[test]
fn a_period_has_a_limit_and_reviewed_refuses_a_date_that_does_not_exist() {
    let mut s = store();
    let every = |n: i64| ItemPatch {
        every: Some(Some(n)),
        ..Default::default()
    };
    let mut n = NewItem::new(Kind::Task, "Metrics review");
    n.due = Some("2026-12-31".into());
    n.every = Some(20_261_231);
    assert!(invalid(s.create_item(n.clone())).contains("up to 3650"));
    n.every = Some(3650);
    let id = s.create_item(n).unwrap();
    assert!(invalid(s.update_item(id, every(3651))).contains("up to 3650"));
    assert_eq!(s.get_item(id).unwrap().every, Some(3650));

    // Stored before the limit.
    s.connection()
        .execute("UPDATE items SET every = 20261231 WHERE id = ?1", [id])
        .unwrap();
    let e = invalid(s.recurring_reviewed(id));
    assert!(
        e.contains("every 20261231 days") && e.contains("past the year 9999"),
        "{e}"
    );
    let title = ItemPatch {
        title: Some("Weekly metrics review".into()),
        ..Default::default()
    };
    assert!(s.update_item(id, title).unwrap());
    assert!(s.update_item(id, every(7)).unwrap());
    s.recurring_reviewed(id).unwrap();

    // The last days there are, with a period within the limit.
    let last = ItemPatch {
        due: Some(Some("9999-12-31".into())),
        ..Default::default()
    };
    s.update_item(id, last).unwrap();
    assert!(invalid(s.recurring_reviewed(id)).contains("past the year 9999"));
    assert_eq!(s.get_item(id).unwrap().due.as_deref(), Some("9999-12-31"));
}

/// #316: reviewed with other fields writes them together; refused, it
/// writes none of them.
#[test]
fn reviewed_goes_with_the_other_fields_in_one_write() {
    let mut s = store();
    let mut n = NewItem::new(Kind::Task, "Review the dependencies");
    n.due = Some(day(&s, -1));
    n.every = Some(7);
    let review = s.create_item(n).unwrap();
    let mut n = NewItem::new(Kind::Task, "Renew the certificate");
    n.due = Some(day(&s, 3));
    let renew = s.create_item(n).unwrap();

    // What the review found is written with the date it moves to.
    assert!(
        s.update_item(
            review,
            ItemPatch {
                body: Some(Some("Reviewed: all current".into())),
                priority: Some(1),
                reviewed: true,
                ..Default::default()
            },
        )
        .unwrap()
    );
    let i = s.get_item(review).unwrap();
    assert_eq!(i.due, Some(day(&s, 6)));
    assert_eq!(i.body.as_deref(), Some("Reviewed: all current"));
    assert_eq!(i.priority, 1);

    // The date it sets itself: not with due or every.
    for patch in [
        ItemPatch {
            due: Some(Some(day(&s, 9))),
            ..Default::default()
        },
        ItemPatch {
            every: Some(Some(3)),
            ..Default::default()
        },
        ItemPatch {
            due: Some(None),
            ..Default::default()
        },
    ] {
        let patch = ItemPatch {
            reviewed: true,
            ..patch
        };
        assert!(invalid(s.update_item(review, patch)).contains("not with due or every"));
    }
    // Not recurring: the body given with it is not written either.
    let patch = ItemPatch {
        body: Some(Some("Renewed".into())),
        reviewed: true,
        ..Default::default()
    };
    assert!(invalid(s.update_item(renew, patch)).contains("not recurring"));
    let i = s.get_item(renew).unwrap();
    assert_eq!((i.body, i.due), (None, Some(day(&s, 3))));
    // Nor the date when a tag is refused after it.
    let patch = ItemPatch {
        add_tags: vec!["no-such-topic".into()],
        reviewed: true,
        ..Default::default()
    };
    assert!(s.update_item(review, patch).is_err());
    assert_eq!(s.get_item(review).unwrap().due, Some(day(&s, 6)));
}

/// A due date is a calendar day, and a period needs one: in the database
/// too, not only in the code.
#[test]
fn due_dates_are_days_in_the_database() {
    let mut s = store();
    let a = task(&mut s, "a");
    let c = s.connection();
    for sql in [
        "UPDATE items SET due = '2026-02-30' WHERE id = 1",
        "UPDATE items SET due = 'tomorrow' WHERE id = 1",
        "UPDATE items SET every = 7 WHERE id = 1",
        "INSERT INTO items(kind, title, every, search_title) VALUES ('task', 't', 7, 't')",
    ] {
        let e = c.execute(sql, []).unwrap_err();
        assert!(e.to_string().contains("calendar day"), "{sql}: {e}");
    }
    c.execute(
        "UPDATE items SET due = '2026-12-31', every = 7 WHERE id = ?1",
        [a],
    )
    .unwrap();
}

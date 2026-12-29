//! `/todo`: the to-do list, and what is in progress, in review and waiting.

use std::collections::BTreeMap;

use nomd_core::{Item, Progress, Status, Store, Waiting};

use super::i18n::{t, tf};
use super::items::{item_table, item_table_noted, progress_text};
use super::layout::layout;
use super::owner::release_links;
use super::pieces::{item_links, note};
use super::{Res, Tags};

/// The page: what can be started, then a section for each reason work is not
/// in that list.
pub(super) fn todo(store: &Store) -> Res {
    let tags = store.tags_by_item()?;
    let todo = store.todo()?;
    let work = store.work_sections(&[], false)?;
    let of = |status: Status| -> Vec<&Item> {
        work.iter()
            .filter(|(s, _)| *s == status)
            .flat_map(|(_, items)| items)
            .collect()
    };
    let plain = BTreeMap::new();
    let started = of(Status::InProgress);
    let waiting = store.waiting_on_items()?;
    let outside = of(Status::Blocked);
    let progress = store.progress_by_item()?;
    let mut outside_notes = release_links(&outside);
    for i in &outside {
        if let Some(p) = progress.get(&i.id) {
            let note = outside_notes.entry(i.id).or_default();
            if !note.is_empty() {
                note.push_str(" · ");
            }
            note.push_str(&progress_text(*p));
        }
    }
    let c = [
        format!(
            "<p class=\"count-line\">{}</p>",
            tf("{} item(s)", &[&todo.len()])
        ),
        item_table(&todo.iter().collect::<Vec<_>>(), &tags, false),
        // Work already started is not in the list (#233).
        section(
            "in-progress",
            t("In progress"),
            &tf(
                "{} item(s) already started: not in the list of what can be started.",
                &[&started.len()],
            ),
            &started,
            &tags,
            &plain,
        ),
        // Done and waiting for another conversation's review (#553), and
        // waiting on the owner's answer (#554).
        section(
            "review",
            t("Awaiting review"),
            t(
                "Done and submitted: another conversation approves or returns each \
                 (start with review).",
            ),
            &of(Status::Review),
            &tags,
            &plain,
        ),
        section(
            "owner",
            t("Waiting on you"),
            t("Each waits on a question only the owner answers: answer it on Waiting on you."),
            &of(Status::AwaitingOwner),
            &tags,
            &plain,
        ),
        // What would be here but waits on another item (#120): listed with
        // what holds it, so it is not invisible everywhere.
        section(
            "waiting",
            t("Waiting on another item"),
            &tf(
                "{} item(s) that will come into the list when what holds them is done: \
                 an open blocker (a blocks link) or an open child.",
                &[&waiting.len()],
            ),
            &waiting.iter().map(|w| &w.item).collect::<Vec<_>>(),
            &tags,
            &waiting_notes(&waiting, &progress),
        ),
        // What would be here but waits on something outside the project
        // (#199, status blocked, #15): each row says what, from its reason.
        section(
            "blocked",
            t("Waiting on something outside"),
            &tf(
                "{} item(s) waiting on something outside the project; each says what.",
                &[&outside.len()],
            ),
            &outside,
            &tags,
            &outside_notes,
        ),
    ]
    .concat();
    Ok(layout(
        store,
        t("TODO"),
        "todo",
        t(
            "What can be done now: open tasks, debts and bugs with no open blocker and \
             no open child. The to-do list.",
        ),
        &c,
    ))
}

/// A section below the list: its title and what it says of its items, then
/// the items, with `notes` under some titles; nothing when it has none.
fn section(
    anchor: &str,
    title: &str,
    said: &str,
    items: &[&Item],
    tags: &Tags,
    notes: &BTreeMap<i64, String>,
) -> String {
    if items.is_empty() {
        return String::new();
    }
    format!(
        "<h2 id=\"{anchor}\">{title}</h2>{}{}",
        note(said),
        item_table_noted(items, tags, false, notes)
    )
}

/// What holds each item that waits on another, by its id: its open blockers
/// and its open children, and how many of its children are done (`progress`),
/// also when none is open.
fn waiting_notes(waiting: &[Waiting], progress: &BTreeMap<i64, Progress>) -> BTreeMap<i64, String> {
    waiting
        .iter()
        .map(|w| {
            let mut parts = Vec::new();
            if !w.blockers.is_empty() {
                parts.push(tf("waits on {}", &[&item_links(&w.blockers)]));
            }
            if !w.children.is_empty() {
                parts.push(tf("open children: {}", &[&item_links(&w.children)]));
            }
            parts.extend(progress.get(&w.item.id).map(|p| progress_text(*p)));
            (w.item.id, parts.join(" · "))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Kind, NewItem};

    use crate::web::tests::{get, store};

    #[test]
    fn todo_lists_what_waits_on_another_item() {
        let mut s = store();
        let first = s
            .create_item(NewItem::new(Kind::Task, "Test the subagents"))
            .unwrap();
        let after = s
            .create_item(NewItem::new(Kind::Task, "Write it up"))
            .unwrap();
        s.link(first, nomd_core::LinkKind::Blocks, after).unwrap();
        let p = get(&s, "/todo");
        // Not in the list, but in its own section, with what holds it (#120).
        let (list, waiting) = p.body.split_once("<h2 id=\"waiting\">").unwrap();
        assert!(list.contains("Test the subagents"));
        assert!(!list.contains("Write it up"));
        assert!(waiting.starts_with("Waiting on another item</h2>"));
        assert!(waiting.contains("Write it up"));
        assert!(waiting.contains(&format!("waits on <a href=\"/item/{first}\">#{first}</a>")));
        // The Start tab points at it.
        assert!(get(&s, "/").body.contains("1 waiting on another item →"));
        // In Portuguese too.
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("Esperando outro item"), "{pt}");
    }

    #[test]
    fn a_plan_shows_how_many_of_its_steps_are_done() {
        // #905.
        let mut s = store();
        let step = |title: &str| nomd_core::PlanStep {
            item: NewItem::new(Kind::Task, title),
            after: None,
        };
        let steps = ["One", "Two", "Three"].map(step).to_vec();
        let plan = s
            .create_plan(NewItem::new(Kind::Task, "The plan"), steps)
            .unwrap();
        let holder = s.actor().holder();
        s.start_item(plan.steps[0], &holder).unwrap();
        let kept = nomd_core::Kept::Nothing("a test".into());
        s.finish_item(plan.steps[0], Some("Did it"), Some(&kept))
            .unwrap();
        for page in ["/todo", "/items", &format!("/item/{}", plan.id)] {
            assert!(get(&s, page).body.contains("1 of 3 done"), "{page}");
            let pt = get(&s, &format!("/pt{page}")).body;
            assert!(pt.contains("1 de 3 concluídos"), "{page}");
        }
    }

    #[test]
    fn a_blocked_plan_with_every_step_done_shows_it() {
        // #905: held by another item, then by something outside.
        let mut s = store();
        let step = nomd_core::PlanStep {
            item: NewItem::new(Kind::Task, "One"),
            after: None,
        };
        let plan = s
            .create_plan(NewItem::new(Kind::Task, "The plan"), vec![step])
            .unwrap();
        let holder = s.actor().holder();
        s.start_item(plan.steps[0], &holder).unwrap();
        let kept = nomd_core::Kept::Nothing("a test".into());
        s.finish_item(plan.steps[0], Some("Did it"), Some(&kept))
            .unwrap();
        let blocker = s
            .create_item(NewItem::new(Kind::Task, "Something else"))
            .unwrap();
        s.link(blocker, nomd_core::LinkKind::Blocks, plan.id)
            .unwrap();
        let p = get(&s, "/todo").body;
        let (_, waiting) = p.split_once("<h2 id=\"waiting\">").unwrap();
        assert!(waiting.contains("1 of 1 done"), "{waiting}");
        s.set_status(plan.id, Status::Blocked, Some("a token"))
            .unwrap();
        let p = get(&s, "/todo").body;
        let (_, blocked) = p.split_once("<h2 id=\"blocked\">").unwrap();
        assert!(blocked.contains("1 of 1 done"), "{blocked}");
    }

    #[test]
    fn todo_lists_the_items_in_progress_apart() {
        // #233: started work is not in the list of what can be started.
        let mut s = store();
        let started = s
            .create_item(NewItem::new(Kind::Task, "The month-long pilot"))
            .unwrap();
        s.create_item(NewItem::new(Kind::Task, "Next thing"))
            .unwrap();
        s.set_status(started, Status::InProgress, None).unwrap();
        let p = get(&s, "/todo");
        let (list, rest) = p.body.split_once("<h2 id=\"in-progress\">").unwrap();
        assert!(list.contains("Next thing") && !list.contains("The month-long pilot"));
        assert!(rest.starts_with("In progress</h2>"));
        assert!(rest.contains("The month-long pilot"));
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("já começados"), "{pt}");
    }

    #[test]
    fn todo_lists_what_waits_on_something_outside() {
        // #199.
        let mut s = store();
        let p = get(&s, "/todo");
        assert!(
            !p.body.contains("id=\"blocked\""),
            "none blocked: no section"
        );
        let id = s
            .create_item(NewItem::new(Kind::Task, "Publish the crate"))
            .unwrap();
        s.set_status(id, Status::Blocked, Some("a token from the owner"))
            .unwrap();
        let p = get(&s, "/todo");
        let (list, blocked) = p.body.split_once("<h2 id=\"blocked\">").unwrap();
        assert!(!list.contains("Publish the crate"));
        assert!(blocked.starts_with("Waiting on something outside</h2>"));
        assert!(blocked.contains("1 item(s) waiting on something outside the project"));
        assert!(blocked.contains("Publish the crate"));
        assert!(
            blocked.contains("waiting on: a token from the owner"),
            "{blocked}"
        );
        let pt = get(&s, "/pt/todo").body;
        assert!(pt.contains("Esperando algo de fora"), "{pt}");
        assert!(
            pt.contains("1 item(ns) esperando algo de fora do projeto"),
            "{pt}"
        );
    }
}

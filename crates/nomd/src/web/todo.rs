//! `/todo`: the to-do list, and what is in progress, in review and waiting.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use nomd_core::{Item, ItemFilter, Kind, Status, Store};

use super::Res;
use super::i18n::{t, tf};
use super::items::{item_table, item_table_noted};
use super::layout::layout;
use super::owner::release_notes;

pub(super) fn todo(store: &Store) -> Res {
    let tags = store.tags_by_item()?;
    let todo = store.todo()?;
    let mut c = format!(
        "<p class=\"count-line\">{}</p>",
        tf("{} item(s)", &[&todo.len()])
    );
    c.push_str(&item_table(&todo.iter().collect::<Vec<_>>(), &tags, false));

    // Work already started is not in the list (#233): it has its section.
    let in_progress = store.list_items(&ItemFilter {
        statuses: vec![Status::InProgress],
        ..ItemFilter::default()
    })?;
    if !in_progress.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"in-progress\">{}</h2><p class=\"note\">{}</p>",
            t("In progress"),
            tf(
                "{} item(s) already started: not in the list of what can be started.",
                &[&in_progress.len()]
            )
        );
        c.push_str(&item_table(
            &in_progress.iter().collect::<Vec<_>>(),
            &tags,
            false,
        ));
    }

    // Done and waiting for another conversation's review (#553), and
    // waiting on the owner's answer (#554).
    for (status, anchor, title, note) in [
        (
            Status::Review,
            "review",
            t("Awaiting review"),
            t(
                "Done and submitted: another conversation approves or returns each \
               (start with review).",
            ),
        ),
        (
            Status::AwaitingOwner,
            "owner",
            t("Waiting on you"),
            t("Each waits on a question only the owner answers: answer it on Waiting on you."),
        ),
    ] {
        let these = store.list_items(&ItemFilter {
            statuses: vec![status],
            ..ItemFilter::default()
        })?;
        if these.is_empty() {
            continue;
        }
        let _ = write!(
            c,
            "<h2 id=\"{anchor}\">{title}</h2><p class=\"note\">{note}</p>"
        );
        c.push_str(&item_table(&these.iter().collect::<Vec<_>>(), &tags, false));
    }

    // What would be here but waits on another item (#120): listed with
    // what holds it, so it is not invisible everywhere.
    let waiting = store.waiting_on_items()?;
    if !waiting.is_empty() {
        let link = |ids: &[i64]| {
            ids.iter()
                .map(|i| format!("<a href=\"/item/{i}\">#{i}</a>"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let notes: BTreeMap<i64, String> = waiting
            .iter()
            .map(|w| {
                let mut parts = Vec::new();
                if !w.blockers.is_empty() {
                    parts.push(tf("waits on {}", &[&link(&w.blockers)]));
                }
                if !w.children.is_empty() {
                    parts.push(tf("open children: {}", &[&link(&w.children)]));
                }
                (w.item.id, parts.join(" · "))
            })
            .collect();
        let items: Vec<&Item> = waiting.iter().map(|w| &w.item).collect();
        let _ = write!(
            c,
            "<h2 id=\"waiting\">{}</h2><p class=\"note\">{}</p>",
            t("Waiting on another item"),
            tf(
                "{} item(s) that will come into the list when what holds them is done: \
                 an open blocker (a blocks link) or an open child.",
                &[&waiting.len()]
            )
        );
        c.push_str(&item_table_noted(&items, &tags, false, &notes));
    }

    // What would be here but waits on something outside the project
    // (#199, status blocked, #15): each row says what, from its reason.
    let blocked = store.list_items(&ItemFilter {
        statuses: vec![Status::Blocked],
        kinds: vec![Kind::Task, Kind::Debt, Kind::Bug],
        ..ItemFilter::default()
    })?;
    if !blocked.is_empty() {
        let _ = write!(
            c,
            "<h2 id=\"blocked\">{}</h2><p class=\"note\">{}</p>",
            t("Waiting on something outside"),
            tf(
                "{} item(s) waiting on something outside the project; each says what.",
                &[&blocked.len()]
            )
        );
        let blocked: Vec<&Item> = blocked.iter().collect();
        c.push_str(&item_table_noted(
            &blocked,
            &tags,
            false,
            &release_notes(&blocked),
        ));
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::NewItem;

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

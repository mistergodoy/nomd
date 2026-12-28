//! `/` (Start): what a session reads when it starts.

use std::fmt::Write as _;

use nomd_core::context::GUIDE;
use nomd_core::{Item, Rule, Status, Store};

use super::handoff::{open_sessions_section, session_card};
use super::i18n::{t, tf};
use super::items::{item_table, item_table_noted};
use super::layout::layout;
use super::markdown::{inline_code, text};
use super::owner::release_links;
use super::pieces::{empty, esc, note, section_head};
use super::rules::rule_card;
use super::{Res, Tags};

/// The page: what the start of a session gives, in the order it gives it.
pub(super) fn start(store: &Store) -> Res {
    let tags = store.tags_by_item()?;
    let c = [
        guide_section(),
        project_section(store)?,
        always_rules(store)?,
        handoffs(store)?,
        started_work(store, &tags)?,
        to_do_section(store, &tags)?,
    ]
    .concat();
    Ok(layout(
        store,
        t("Start"),
        "start",
        t(
            "What an agent gets when a session starts: the usage guide, the project brief and \
             objective, the always-on rules and the pending handoffs in full; the other open \
             sessions; the work in progress, in review, waiting on you or on something outside \
             and the first to-do items (at least 5, most urgent, then oldest) as one title line \
             each. Not shown here: the current time, what is due soon, the \"needs attention\" \
             section (what nomd verify found), the Markdown files to convert and one line for \
             each rule that is not always on (they are on Rules).",
        ),
        &c,
    ))
}

/// The link to the page that has the rest of a section.
fn more(href: &str, label: &str) -> String {
    format!("<p class=\"more\"><a href=\"{href}\">{label}</a></p>")
}

/// The same text opens every session, before the brief, and is the MCP
/// server's instructions. It lives in the binary, not in the database.
fn guide_section() -> String {
    format!(
        "<section><h2>{}</h2>\
         <article class=\"card guide\"><div class=\"body\">{}</div></article>{}</section>",
        t("Usage guide"),
        inline_code(&text(GUIDE)),
        note(t(
            "Built into this nomd version, the same in every project: \
                it opens every session and is the MCP server's instructions."
        ))
    )
}

/// The name (#902), the brief, and the objective below it, as the start of a
/// session shows them (#668); a name that is only the folder's, which the
/// session does not get, with how to give one.
fn project_section(store: &Store) -> Res {
    let mut c = format!("<section><h2>{}</h2>", t("Project"));
    match (store.name()?, store.shown_name()?) {
        (Some(name), _) => {
            let _ = write!(c, "<p><strong>{}</strong></p>", esc(&name));
        }
        (None, Some(folder)) => c.push_str(&note(&tf(
            "Shown as {}, the name of its folder: <code>nomd name \"…\"</code> gives it another.",
            &[&format!("<strong>{}</strong>", esc(&folder))],
        ))),
        (None, None) => {}
    }
    match store.brief()? {
        Some(b) => {
            let _ = write!(
                c,
                "<article class=\"card brief\"><div class=\"body\">{}</div></article>",
                text(&b)
            );
        }
        None => {
            c.push_str(&empty(t(
                "No project brief yet: <code>nomd brief --set \"…\"</code> \
                 or the MCP tool <code>set_brief</code>.",
            )));
        }
    }
    let _ = write!(c, "<h3>{}</h3>", t("Objective"));
    match store.objective()? {
        Some(o) => {
            let _ = write!(
                c,
                "<article class=\"card objective\"><div class=\"body\">{}</div></article>{}",
                text(&o),
                note(t(
                    "Where the project wants to go. A new decision that diverges from it goes \
                     to you as a question (Waiting on you)."
                ))
            );
        }
        None => {
            c.push_str(&empty(t(
                "No objective yet: <code>nomd objective --set \"…\"</code> \
                 or the MCP tool <code>set_objective</code>. Where the project wants to go: \
                 a new decision that diverges from it goes to you as a question.",
            )));
        }
    }
    c.push_str("</section>");
    Ok(c)
}

fn always_rules(store: &Store) -> Res {
    let always: Vec<Rule> = store
        .list_rules(false)?
        .into_iter()
        .filter(|r| r.always)
        .collect();
    let mut c = format!("<section><h2>{}</h2>", t("Always-on rules"));
    if always.is_empty() {
        c.push_str(&empty(t("No always-on rule.")));
    }
    for r in &always {
        c.push_str(&rule_card(r, ""));
    }
    c.push_str(&more("/rules", t("All rules →")));
    c.push_str("</section>");
    Ok(c)
}

/// The pending handoffs, then the other open sessions, if there are any.
fn handoffs(store: &Store) -> Res {
    let pending = store.pending_handoffs()?;
    let mut c = section_head(t("Pending handoffs"), pending.len());
    if pending.is_empty() {
        c.push_str(&empty(t("No pending handoff.")));
    }
    for s in &pending {
        c.push_str(&session_card(s, false));
    }
    c.push_str(&more("/handoff", t("Earlier sessions →")));
    c.push_str("</section>");
    let open = store.open_sessions()?;
    if !open.is_empty() {
        c.push_str(&open_sessions_section(
            store,
            &open.iter().collect::<Vec<_>>(),
        )?);
    }
    Ok(c)
}

/// What is started, and what waits on someone, in the order the session
/// starts with (#591): another conversation's review, the owner, something
/// outside. The agent gets one title line per item in these lists and in the
/// to-do one (#92).
fn started_work(store: &Store, tags: &Tags) -> Res {
    let work = store.work_sections(&[], false)?;
    let mut c = String::new();
    // Work in progress is said to be none; the others are not there then.
    if !work.iter().any(|(status, _)| *status == Status::InProgress) {
        let _ = write!(
            c,
            "<section><h2>{}</h2>{}</section>",
            t("In progress"),
            empty(t("Nothing in progress."))
        );
    }
    for (status, items) in &work {
        let title = match status {
            Status::Review => t("Awaiting review"),
            Status::AwaitingOwner => t("Waiting on you"),
            Status::Blocked => t("Waiting on something outside"),
            _ => t("In progress"),
        };
        let items: Vec<&Item> = items.iter().collect();
        let _ = write!(
            c,
            "<section><h2>{title}</h2>{}",
            item_table_noted(&items, tags, false, &release_links(&items))
        );
        if *status == Status::AwaitingOwner {
            c.push_str(&more("/owner", t("Answer them →")));
        }
        c.push_str("</section>");
    }
    Ok(c)
}

/// The same selection the start of a session injects (#98), with the line it
/// ends its to-do list with (#120).
fn to_do_section(store: &Store, tags: &Tags) -> Res {
    let (todo, total) = store.start_todo()?;
    let todo: Vec<&Item> = todo.items.iter().collect();
    let cut = todo.len() < total;
    let count = if cut {
        format!("{}/{total}", todo.len())
    } else {
        total.to_string()
    };
    let mut c = section_head(t("TODO"), count);
    c.push_str(&if todo.is_empty() {
        empty(t("Nothing to do."))
    } else {
        item_table(&todo, tags, false)
    });
    if cut {
        c.push_str(&more("/todo", &tf("All {} to-do items →", &[&total])));
    }
    let waiting = store.waiting_on_items()?.len();
    if waiting > 0 {
        c.push_str(&more(
            "/todo#waiting",
            &tf("{} waiting on another item →", &[&waiting]),
        ));
    }
    c.push_str("</section>");
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Kind, NewItem};

    use crate::web::tests::{get, ids, store};

    #[test]
    fn start_shows_rules_handoff_and_todo() {
        let s = store();
        let p = get(&s, "/");
        assert_eq!(p.status, 200);
        assert!(p.body.contains("Answer in Portuguese"));
        assert!(
            !p.body.contains("Every parser change"),
            "path rules are not always-on"
        );
        assert!(p.body.contains("Did the first part"));
        assert!(p.body.contains("Write the rest"));
        assert_eq!(ids(&p), vec![1]);
        // What a start brings and this page leaves out is said (#410).
        assert!(
            p.body
                .contains("one line for each rule that is not always on")
        );
    }

    #[test]
    fn start_lists_the_to_do_items_the_session_start_injects() {
        let mut s = store();
        // #1 (P1) is already to do; seven more P2, the last one in progress.
        let more: Vec<i64> = (0..7)
            .map(|n| {
                s.create_item(NewItem::new(Kind::Task, format!("Step {n}")))
                    .unwrap()
            })
            .collect();
        s.set_status(more[6], Status::InProgress, None).unwrap();
        let (shown, total) = s.start_todo().unwrap();
        let shown = shown.items;
        assert_eq!(total, 7);
        let p = get(&s, "/");
        assert!(p.body.contains("<span class=\"count\">5/7</span>"));
        assert!(p.body.contains("All 7 to-do items →"));
        let mut want = vec![more[6]];
        want.extend(shown.iter().map(|i| i.id));
        assert_eq!(ids(&p), want, "in progress first, then the same five");
        assert_eq!(&want[1..], &[1, more[0], more[1], more[2], more[3]]);
    }

    /// A handoff nomd recorded closed, with no room at the start, says so
    /// (#489): "closed" read as someone having closed it.
    #[test]
    fn a_handoff_left_out_of_the_start_says_why() {
        let mut s = store();
        let by_hand = s.handoffs(1).unwrap()[0].id;
        s.set_session(None);
        s.close_handoff(by_hand).unwrap();
        // Handoffs until none fits, however short.
        for words in [1000, 100, 10, 1] {
            loop {
                s.start_session(None).unwrap();
                let full = s.record_session(&"word ".repeat(words), "go on").is_err();
                s.end_session(None).unwrap();
                if full {
                    break;
                }
            }
        }
        let left = s.start_session(Some("ext-left")).unwrap();
        s.create_item(NewItem::new(Kind::Task, "Left behind"))
            .unwrap();
        s.end_session(None).unwrap();
        assert!(s.handoffs_without_room().unwrap().contains(&left));

        for target in ["/handoff?limit=1000".to_owned(), format!("/session/{left}")] {
            let body = get(&s, &target).body;
            let card = body.split(&format!("id=\"s-{left}\"")).nth(1).unwrap();
            let card = card.split("</header>").next().unwrap();
            assert!(card.contains(": no room at the start</span>"), "{card}");
        }
        let body = get(&s, &format!("/session/{by_hand}")).body;
        assert!(body.contains("badge st-done\">closed "), "{body}");
        assert!(!body.contains("no room at the start"), "{body}");
        let pt = get(&s, &format!("/pt/session/{left}")).body;
        assert!(pt.contains(": sem espaço no início</span>"), "{pt}");
    }

    #[test]
    fn start_shows_the_brief_first() {
        let mut s = store();
        assert!(get(&s, "/").body.contains("No project brief yet"));
        s.set_brief("A tracker for agents.\nRust, SQLite.").unwrap();
        let body = get(&s, "/").body;
        let brief = body.find("A tracker for agents.").unwrap();
        assert!(brief < body.find("Answer in Portuguese").unwrap());
    }

    /// #668: the objective, below the brief, with what it is for.
    #[test]
    fn start_shows_the_objective_below_the_brief() {
        let mut s = store();
        s.set_brief("A tracker for agents.").unwrap();
        assert!(get(&s, "/").body.contains("No objective yet"));
        s.set_objective("A local memory for any harness.\nEasy to leave.")
            .unwrap();
        let body = get(&s, "/").body;
        let brief = body.find("A tracker for agents.").unwrap();
        let objective = body.find("A local memory for any harness.").unwrap();
        assert!(brief < objective, "{body}");
        assert!(objective < body.find("Answer in Portuguese").unwrap());
        // Review of 39a57ad: not that every decision is checked, which an
        // import with no judge does not do before it records one.
        assert!(body.contains("A new decision that diverges from it goes to you as a question"));
        assert!(!body.contains("Every new decision is checked"));
        assert!(!body.contains("No objective yet"));
        let pt = get(&s, "/pt/").body;
        assert!(pt.contains("<h3>Objetivo</h3>"), "{pt}");
        assert!(
            pt.contains("Uma decisão nova que diverge dele vai para você como pergunta"),
            "{pt}"
        );
    }

    #[test]
    fn start_shows_the_usage_guide_before_the_brief() {
        let mut s = store();
        s.set_brief("A tracker for agents.").unwrap();
        let body = get(&s, "/").body;
        let guide = body.find("Usage guide").unwrap();
        assert!(guide < body.find("A tracker for agents.").unwrap());
        assert!(body.contains("<code>record_session</code>"), "{body}");
        assert!(!body.contains("`record_session`"));
    }
}

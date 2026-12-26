//! `/` (Start): what a session reads when it starts.

use std::fmt::Write as _;

use nomd_core::context::GUIDE;
use nomd_core::{Item, ItemFilter, Rule, Status, Store};

use super::Res;
use super::handoff::{open_sessions_section, session_card};
use super::i18n::{t, tf};
use super::items::{item_table, item_table_noted};
use super::layout::layout;
use super::markdown::{inline_code, text};
use super::owner::release_links;
use super::rules::rule_card;

pub(super) fn start(store: &Store) -> Res {
    let tags = store.tags_by_item()?;
    let mut c = String::new();

    // The same text opens every session, before the brief, and is the MCP
    // server's instructions. It lives in the binary, not in the database.
    let _ = write!(
        c,
        "<section><h2>{}</h2>\
         <article class=\"card guide\"><div class=\"body\">{}</div></article>\
         <p class=\"note\">{}</p></section>",
        t("Usage guide"),
        inline_code(&text(GUIDE)),
        t("Built into this nomd version, the same in every project: \
           it opens every session and is the MCP server's instructions.")
    );

    let _ = write!(c, "<section><h2>{}</h2>", t("Project"));
    match store.brief()? {
        Some(b) => {
            let _ = write!(
                c,
                "<article class=\"card brief\"><div class=\"body\">{}</div></article>",
                text(&b)
            );
        }
        None => {
            let _ = write!(
                c,
                "<p class=\"empty\">{}</p>",
                t("No project brief yet: <code>nomd brief --set \"…\"</code> \
                   or the MCP tool <code>set_brief</code>.")
            );
        }
    }
    // Below the brief, as the start of a session shows it (#668).
    let _ = write!(c, "<h3>{}</h3>", t("Objective"));
    match store.objective()? {
        Some(o) => {
            let _ = write!(
                c,
                "<article class=\"card objective\"><div class=\"body\">{}</div></article>\
                 <p class=\"note\">{}</p>",
                text(&o),
                t(
                    "Where the project wants to go. A new decision that diverges from it goes \
                   to you as a question (Waiting on you)."
                )
            );
        }
        None => {
            let _ = write!(
                c,
                "<p class=\"empty\">{}</p>",
                t("No objective yet: <code>nomd objective --set \"…\"</code> \
                   or the MCP tool <code>set_objective</code>. Where the project wants to go: \
                   a new decision that diverges from it goes to you as a question.")
            );
        }
    }
    c.push_str("</section>");

    let _ = write!(c, "<section><h2>{}</h2>", t("Always-on rules"));
    let always: Vec<Rule> = store
        .list_rules(false)?
        .into_iter()
        .filter(|r| r.always)
        .collect();
    if always.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No always-on rule."));
    }
    for r in &always {
        c.push_str(&rule_card(r, ""));
    }
    let _ = write!(
        c,
        "<p class=\"more\"><a href=\"/rules\">{}</a></p></section>",
        t("All rules →")
    );

    let pending = store.pending_handoffs()?;
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2>",
        t("Pending handoffs"),
        pending.len()
    );
    if pending.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No pending handoff."));
    }
    for s in &pending {
        c.push_str(&session_card(s, false));
    }
    let _ = write!(
        c,
        "<p class=\"more\"><a href=\"/handoff\">{}</a></p></section>",
        t("Earlier sessions →")
    );
    if !store.open_sessions()?.is_empty() {
        c.push_str(&open_sessions_section(store, None)?);
    }

    let open = store.list_items(&ItemFilter::default())?;
    let in_progress: Vec<&Item> = open
        .iter()
        .filter(|i| i.status == Status::InProgress)
        .collect();
    // The agent gets one title line per item in the lists from here on (#92):
    // what is started, what waits on someone, and the to-do list.
    let _ = write!(c, "<section><h2>{}</h2>", t("In progress"));
    if in_progress.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("Nothing in progress."));
    } else {
        c.push_str(&item_table(&in_progress, &tags, false));
    }
    c.push_str("</section>");

    // Then what waits on someone, in the order the session starts with
    // (#591): another conversation's review, the owner, something outside.
    for (status, title) in [
        (Status::Review, t("Awaiting review")),
        (Status::AwaitingOwner, t("Waiting on you")),
        (Status::Blocked, t("Waiting on something outside")),
    ] {
        let these: Vec<&Item> = open.iter().filter(|i| i.status == status).collect();
        if these.is_empty() {
            continue;
        }
        let _ = write!(c, "<section><h2>{title}</h2>");
        c.push_str(&item_table_noted(
            &these,
            &tags,
            false,
            &release_links(&these),
        ));
        if status == Status::AwaitingOwner {
            let _ = write!(
                c,
                "<p class=\"more\"><a href=\"/owner\">{}</a></p>",
                t("Answer them →")
            );
        }
        c.push_str("</section>");
    }

    // The same selection the start of a session injects (#98).
    let (todo, total) = store.start_todo()?;
    let todo = todo.items;
    let count = if todo.len() == total {
        total.to_string()
    } else {
        format!("{}/{total}", todo.len())
    };
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{count}</span></h2>",
        t("TODO")
    );
    if todo.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("Nothing to do."));
    } else {
        c.push_str(&item_table(&todo.iter().collect::<Vec<_>>(), &tags, false));
    }
    if todo.len() < total {
        let _ = write!(
            c,
            "<p class=\"more\"><a href=\"/todo\">{}</a></p>",
            tf("All {} to-do items →", &[&total])
        );
    }
    // The line the start of a session ends its to-do list with (#120).
    let waiting = store.waiting_on_items()?;
    if !waiting.is_empty() {
        let _ = write!(
            c,
            "<p class=\"more\"><a href=\"/todo#waiting\">{}</a></p>",
            tf("{} waiting on another item →", &[&waiting.len()])
        );
    }
    c.push_str("</section>");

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

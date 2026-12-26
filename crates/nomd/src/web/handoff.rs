//! `/handoff`: the handoffs, pending and taken over, and the open sessions
//! with their drafts.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use nomd_core::{Session, Store, render};

use super::Res;
use super::i18n::{t, tf};
use super::layout::{esc, layout, select};
use super::markdown::text;
use super::query::Params;

/// How many of the newest handoffs `/handoff` goes through for the ones
/// already taken over, unless `limit` says otherwise. The pending ones and
/// the open sessions are all shown.
const HANDOFF_LIMIT: usize = 30;

pub(super) fn handoff(store: &Store, q: &Params) -> Res {
    // 0 is read as not given, as text that is not a number (#380): it
    // showed no session, as if there were none.
    let limit = q
        .get("limit")
        .and_then(|l| l.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(HANDOFF_LIMIT);
    let branch = q.get("branch");
    let sessions = store.handoffs(limit)?;
    // Every pending one, whatever the limit: they are what comes next.
    let pending = store.pending_handoffs()?;
    // Branches seen in the sessions shown, the pending and the open ones
    // (#427: theirs were left out, and a branch with only an open session
    // could not be picked), plus the one asked for.
    let open = store.open_sessions()?;
    let mut branches: BTreeSet<&str> = sessions
        .iter()
        .chain(&pending)
        .chain(&open)
        .filter_map(|s| s.branch.as_deref())
        .collect();
    branches.extend(branch);
    let mut c = String::new();
    c.push_str("<form class=\"filters\" method=\"get\" action=\"/handoff\">");
    c.push_str(&select(
        "branch",
        t("Branch"),
        t("any"),
        branch,
        branches.iter().map(|b| (*b, *b)),
    ));
    let _ = write!(
        c,
        "<label>{}</label><button>{}</button> <a href=\"/handoff\">{}</a></form>",
        tf(
            "Show {} sessions",
            &[&format!(
                "<input type=\"number\" name=\"limit\" min=\"1\" value=\"{limit}\">"
            )]
        ),
        t("Apply"),
        t("Clear")
    );
    let on_branch = |s: &&Session| branch.is_none_or(|b| s.branch.as_deref() == Some(b));
    let pending: Vec<&Session> = pending.iter().filter(on_branch).collect();
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2><p class=\"note\">{}</p>",
        t("Pending"),
        pending.len(),
        t(
            "Given at the start of every session until a session that received \
           them records its own handoff, or they are closed (<code>nomd handoff --close N</code>)."
        )
    );
    if pending.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No pending handoff."));
    }
    for s in pending {
        c.push_str(&session_card(s, false));
    }
    c.push_str("</section>");
    c.push_str(&open_sessions_section(store, branch)?);
    let taken: Vec<&Session> = sessions
        .iter()
        .filter(on_branch)
        .filter(|s| s.taken_over_at.is_some())
        .collect();
    let _ = write!(
        c,
        "<section><h2>{} <span class=\"count\">{}</span></h2>",
        t("Taken over"),
        taken.len()
    );
    if taken.is_empty() {
        let _ = write!(
            c,
            "<p class=\"empty\">{}</p>",
            t("None among the sessions shown.")
        );
    }
    let no_room = store.handoffs_without_room()?;
    for s in taken {
        c.push_str(&session_card(s, no_room.contains(&s.id)));
    }
    c.push_str("</section>");
    Ok(layout(
        store,
        t("Handoff"),
        "handoff",
        t("What each session did and the next step, newest first: what HANDOFF.md used to hold."),
        &c,
    ))
}

/// Session `s` and its handoff. `no_room`: nomd recorded it closed, with
/// no room at the start (#489), and it says so instead of "closed".
pub(super) fn session_card(s: &Session, no_room: bool) -> String {
    let pending = s.taken_over_at.is_none();
    let mut head = format!(
        "<strong><a href=\"/session/{}\">{}</a></strong>",
        s.id,
        tf("Session {}", &[&s.id])
    );
    match (&s.taken_over_at, s.taken_over_by) {
        (None, _) if s.ended_at.is_none() && s.summary.is_none() => {
            let _ = write!(head, " <span class=\"badge st-open\">{}</span>", t("open"));
        }
        (None, _) => {
            let _ = write!(
                head,
                " <span class=\"badge st-in_progress\">{}</span>",
                t("pending")
            );
        }
        (Some(at), Some(by)) => {
            // To that session's own page, as the card's title does: an
            // anchor (#s-N) only works where its card is drawn on the same
            // page, never on /session/N (#404).
            let _ = write!(
                head,
                " <span class=\"badge st-done\">{}</span>",
                tf(
                    "taken over by {} {}",
                    &[
                        &format!("<a href=\"/session/{by}\">{}</a>", tf("session {}", &[&by])),
                        &esc(&render::time(at))
                    ]
                )
            );
        }
        (Some(at), None) => {
            let at = esc(&render::time(at));
            let _ = write!(
                head,
                " <span class=\"badge st-done\">{}</span>",
                if no_room {
                    tf("left out {}: no room at the start", &[&at])
                } else {
                    tf("closed {}", &[&at])
                }
            );
        }
    }
    let _ = write!(
        head,
        " <span class=\"muted\">{}",
        esc(&render::time(&s.started_at))
    );
    if let Some(e) = &s.ended_at {
        let _ = write!(head, " → {}", esc(&render::time(e)));
    }
    head.push_str("</span>");
    if let Some(src) = render::handoff_source(s) {
        let _ = write!(
            head,
            " <span class=\"badge st-auto\" title=\"{}\">{}</span>",
            esc(src),
            t("automatic")
        );
    }
    if let Some(b) = &s.branch {
        let _ = write!(head, " <span class=\"badge\">{}</span>", esc(b));
    }
    if let Some(c) = &s.commit_hash {
        let _ = write!(head, " <code>{}</code>", esc(&c[..c.len().min(10)]));
    }
    let class = if pending {
        "card session pending"
    } else {
        "card session"
    };
    let mut out = format!(
        "<article class=\"{class}\" id=\"s-{}\"><header>{head}</header>",
        s.id
    );
    if let Some(sum) = &s.summary {
        let _ = write!(
            out,
            "<h3>{}</h3><div class=\"body\">{}</div>",
            t("Done"),
            text(sum)
        );
    }
    if let Some(n) = &s.next_step {
        let _ = write!(
            out,
            "<h3>{}</h3><div class=\"body\">{}</div>",
            t("Next"),
            text(n)
        );
    }
    out.push_str("</article>");
    out
}

/// A session still open: what its draft says so far.
pub(super) fn open_session_card(store: &Store, s: &Session) -> Res {
    let d = store.draft(s.id)?;
    let mut out = session_card(s, false);
    out.truncate(out.len() - "</article>".len());
    let _ = write!(
        out,
        "<h3>{} <span class=\"muted\">{}</span></h3>\
         <div class=\"body\">{}</div></article>",
        t("So far"),
        tf(
            "(nomd's draft, last seen {})",
            &[&esc(&render::time(&d.seen))]
        ),
        text(&d.summary())
    );
    Ok(out)
}

/// The "Open sessions" section: sessions running in parallel, or dead
/// before SessionEnd (closed by `verify` after a quiet day). `branch`:
/// only those on it, as `/handoff?branch=` filters the page (#427); the
/// Start page gives none.
pub(super) fn open_sessions_section(store: &Store, branch: Option<&str>) -> Res {
    let open: Vec<Session> = store
        .open_sessions()?
        .into_iter()
        .filter(|s| branch.is_none_or(|b| s.branch.as_deref() == Some(b)))
        .collect();
    let mut c = format!(
        "<section><h2>{} <span class=\"count\">{}</span></h2><p class=\"note\">{}</p>",
        t("Open sessions"),
        open.len(),
        t(
            "No handoff yet. One that ends without recording it gets an automatic \
           handoff from this draft."
        )
    );
    if open.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No open session."));
    }
    for s in &open {
        c.push_str(&open_session_card(store, s)?);
    }
    c.push_str("</section>");
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Kind, NewItem};

    use crate::web::tests::{get, store};

    #[test]
    fn handoff_shows_open_sessions_and_automatic_handoffs() {
        use nomd_core::draft::Activity;
        let mut s = store();
        s.start_session(Some("ext-open")).unwrap();
        s.note_activity(&Activity {
            prompt: Some("halfway through <the parser>"),
            ..Activity::default()
        })
        .unwrap();
        s.create_item(NewItem::new(Kind::Bug, "Found while parsing"))
            .unwrap();
        let auto = s.start_session(Some("ext-auto")).unwrap();
        s.create_item(NewItem::new(Kind::Task, "Left behind"))
            .unwrap();
        s.end_session(None).unwrap();

        let p = get(&s, "/handoff");
        let (pending, rest) = p.body.split_once("Open sessions").unwrap();
        assert!(
            pending.contains(&format!("id=\"s-{auto}\"")),
            "auto is pending"
        );
        assert!(pending.contains("st-auto"), "marked automatic");
        assert!(
            rest.contains("halfway through &lt;the parser&gt;"),
            "escaped draft"
        );
        assert!(rest.contains("badge st-open"));
        assert!(get(&s, "/").body.contains("Open sessions"));
    }

    #[test]
    fn handoff_splits_pending_and_taken_over() {
        let mut s = store();
        let first = s.handoffs(1).unwrap()[0].id;
        s.start_session(Some("ext-2")).unwrap();
        let second = s.record_session("Did the second part", "Ship it").unwrap();
        s.close_handoff(first).unwrap();

        let p = get(&s, "/handoff");
        let (pending, taken) = p.body.split_once("Taken over").unwrap();
        assert!(pending.contains("Did the second part"));
        assert!(!pending.contains("Did the first part"));
        assert!(taken.contains("Did the first part"));
        let link = format!("taken over by <a href=\"/session/{second}\">");
        assert!(taken.contains(&link));
        // On the first session's own page too, where the card of the one
        // that took over is not drawn: a link, not a dead anchor (#404).
        let own = get(&s, &format!("/session/{first}")).body;
        assert!(own.contains(&link), "{own}");
        assert!(!own.contains("href=\"#s-"), "{own}");
        assert!(
            get(&s, &format!("/pt/session/{first}"))
                .body
                .contains(&format!(
                    "<a href=\"/pt/session/{second}\">sessão {second}</a>"
                )),
            "kept under /pt/"
        );
        assert!(
            !get(&s, "/").body.contains("Did the first part"),
            "start: pending only"
        );
        let p = get(&s, "/handoff?branch=other");
        assert!(!p.body.contains("Did the second part"));
        // A limit of 0 is not given (#380): not a page with no session.
        let p = get(&s, "/handoff?limit=0");
        assert!(p.body.contains("Did the first part"), "{}", p.body);
        assert!(p.body.contains(&format!("value=\"{HANDOFF_LIMIT}\"")));
    }

    /// The text of the page's "Open sessions" section, title included.
    fn open_section(body: &str) -> &str {
        let (_, rest) = body.split_once("Open sessions").unwrap();
        rest.split_once("</section>").unwrap().0
    }

    /// `/handoff?branch=` filters the open sessions as it does the
    /// handoffs, and the branches of the open and pending sessions are
    /// in the selector, whatever the limit (#427).
    #[test]
    fn handoff_branch_filter_reaches_open_sessions_and_the_selector() {
        // The store's handoff, on main, is pending; one on feat/y too,
        // older than the newest one, on main.
        let mut s = store();
        s.set_location(Some("feat/y".into()), None);
        s.start_session(Some("ext-y")).unwrap();
        s.record_session("Did the y part", "Finish y").unwrap();
        s.set_location(Some("main".into()), None);
        s.start_session(Some("ext-m")).unwrap();
        s.record_session("Did the main part", "Ship main").unwrap();
        // Two open sessions, on main and on feat/x; the page is read from
        // a third one, which open_sessions leaves out as the current one.
        let on_main = s.start_session(Some("ext-open-main")).unwrap();
        s.set_location(Some("feat/x".into()), None);
        let on_x = s.start_session(Some("ext-open-x")).unwrap();
        s.set_location(Some("main".into()), None);
        s.start_session(Some("ext-viewer")).unwrap();
        let card = |id: i64| format!("id=\"s-{id}\"");

        let all = get(&s, "/handoff").body;
        let open = open_section(&all);
        assert!(open.contains("<span class=\"count\">2</span>"), "{open}");
        assert!(open.contains(&card(on_main)) && open.contains(&card(on_x)));

        let x = get(&s, "/handoff?branch=feat/x").body;
        let open = open_section(&x);
        assert!(open.contains("<span class=\"count\">1</span>"), "{open}");
        assert!(open.contains(&card(on_x)), "{open}");
        assert!(!open.contains(&card(on_main)), "{open}");
        assert!(x.contains("<option value=\"feat/x\" selected>feat/x</option>"));

        let y = get(&s, "/handoff?branch=feat/y").body;
        let open = open_section(&y);
        assert!(open.contains("<span class=\"count\">0</span>"), "{open}");
        assert!(open.contains("No open session."), "{open}");
        assert!(y.contains("Did the y part"));
        assert!(!y.contains("Did the main part"));

        // With a limit of 1 the sessions shown are only the newest
        // handoff, on main: feat/x (open) and feat/y (pending) still
        // come from the other lists.
        let one = get(&s, "/handoff?limit=1").body;
        for b in ["main", "feat/x", "feat/y"] {
            assert!(
                one.contains(&format!("<option value=\"{b}\">{b}</option>")),
                "{b}: {one}"
            );
        }

        // The Start page shows every open session, on any branch.
        let start = get(&s, "/").body;
        let open = open_section(&start);
        assert!(open.contains(&card(on_main)) && open.contains(&card(on_x)));
    }
}

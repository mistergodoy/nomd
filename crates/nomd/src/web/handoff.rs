//! `/handoff`: the handoffs, pending and taken over, and the open sessions
//! with their drafts.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use nomd_core::{Session, Store, render};

use super::Res;
use super::i18n::{t, tf};
use super::layout::layout;
use super::markdown::text;
use super::pieces::{
    automatic_badge, code, empty, esc, limit_field, note, section_head, select, session_link,
};
use super::query::Params;

/// How many of the newest handoffs `/handoff` goes through for the ones
/// already taken over, unless `limit` says otherwise. The pending ones and
/// the open sessions are all shown.
const HANDOFF_LIMIT: usize = 30;

pub(super) fn handoff(store: &Store, q: &Params) -> Res {
    let limit = q.positive("limit").unwrap_or(HANDOFF_LIMIT);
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
        "{}<button>{}</button> <a href=\"/handoff\">{}</a></form>",
        limit_field(limit),
        t("Apply"),
        t("Clear")
    );
    let on_branch = |s: &&Session| branch.is_none_or(|b| s.branch.as_deref() == Some(b));
    let pending: Vec<&Session> = pending.iter().filter(on_branch).collect();
    c.push_str(&section_head(t("Pending"), pending.len()));
    c.push_str(&note(t(
        "Given at the start of every session until a session that received \
         them records its own handoff, or they are closed (<code>nomd handoff --close N</code>).",
    )));
    if pending.is_empty() {
        c.push_str(&empty(t("No pending handoff.")));
    }
    for s in pending {
        c.push_str(&session_card(s, false));
    }
    c.push_str("</section>");
    let open: Vec<&Session> = open.iter().filter(on_branch).collect();
    c.push_str(&open_sessions_section(store, &open)?);
    let taken: Vec<&Session> = sessions
        .iter()
        .filter(on_branch)
        .filter(|s| s.taken_over_at.is_some())
        .collect();
    c.push_str(&section_head(t("Taken over"), taken.len()));
    if taken.is_empty() {
        c.push_str(&empty(t("None among the sessions shown.")));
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
    card(s, no_room, "")
}

/// A session still open ([`is_open`]): what its draft says so far.
pub(super) fn open_session_card(store: &Store, s: &Session) -> Res {
    let d = store.draft(s.id)?;
    let so_far = format!(
        "<h3>{} <span class=\"muted\">{}</span></h3><div class=\"body\">{}</div>",
        t("So far"),
        tf(
            "(nomd's draft, last seen {})",
            &[&esc(&render::time(&d.seen))]
        ),
        text(&d.summary())
    );
    Ok(card(s, false, &so_far))
}

/// Whether session `s` runs still and recorded no handoff, as
/// [`Store::open_sessions`] has it.
pub(super) fn is_open(s: &Session) -> bool {
    s.ended_at.is_none() && s.summary.is_none()
}

/// Whether session `s` ended and left no handoff: nothing of it waits to
/// be taken over (#843).
fn left_none(s: &Session) -> bool {
    s.ended_at.is_some() && s.summary.is_none()
}

/// A session: its [`card_head`], what its handoff says, and `more` (HTML).
fn card(s: &Session, no_room: bool, more: &str) -> String {
    let class = if s.taken_over_at.is_none() && !left_none(s) {
        "card session pending"
    } else {
        "card session"
    };
    let mut c = format!(
        "<article class=\"{class}\" id=\"s-{}\"><header>{}</header>",
        s.id,
        card_head(s, no_room)
    );
    for (title, said) in [(t("Done"), &s.summary), (t("Next"), &s.next_step)] {
        if let Some(said) = said {
            let _ = write!(
                c,
                "<h3>{title}</h3><div class=\"body\">{}</div>",
                text(said)
            );
        }
    }
    c.push_str(more);
    c.push_str("</article>");
    c
}

/// Its number, where its handoff stands, when it ran and on what.
fn card_head(s: &Session, no_room: bool) -> String {
    let mut c = format!(
        "<strong><a href=\"/session/{}\">{}</a></strong> {} <span class=\"muted\">{}",
        s.id,
        tf("Session {}", &[&s.id]),
        state_badge(s, no_room),
        esc(&render::time(&s.started_at))
    );
    if let Some(e) = &s.ended_at {
        let _ = write!(c, " → {}", esc(&render::time(e)));
    }
    c.push_str("</span>");
    if let Some(automatic) = automatic_badge(s) {
        let _ = write!(c, " {automatic}");
    }
    if let Some(b) = &s.branch {
        let _ = write!(c, " <span class=\"badge\">{}</span>", esc(b));
    }
    if let Some(hash) = &s.commit_hash {
        let _ = write!(c, " {}", code(render::commit(hash)));
    }
    c
}

/// Where the handoff of session `s` stands; `no_room` as in [`session_card`].
fn state_badge(s: &Session, no_room: bool) -> String {
    let time = |at: &str| esc(&render::time(at));
    let (class, said) = match (&s.taken_over_at, s.taken_over_by) {
        (None, _) if is_open(s) => ("open", t("open").to_owned()),
        (None, _) if left_none(s) => ("discarded", t("no handoff").to_owned()),
        (None, _) => ("in_progress", t("pending").to_owned()),
        // To that session's own page, as the card's title does: an anchor
        // (#s-N) only works where its card is drawn on the same page, never
        // on /session/N (#404).
        (Some(at), Some(by)) => (
            "done",
            tf("taken over by {} {}", &[&session_link(by), &time(at)]),
        ),
        (Some(at), None) if no_room => (
            "done",
            tf("left out {}: no room at the start", &[&time(at)]),
        ),
        (Some(at), None) => ("done", tf("closed {}", &[&time(at)])),
    };
    format!("<span class=\"badge st-{class}\">{said}</span>")
}

/// The "Open sessions" section: sessions running in parallel, or dead
/// before SessionEnd (closed by `verify` after a quiet day). `open`: those
/// to show, as `/handoff?branch=` filters them (#427).
pub(super) fn open_sessions_section(store: &Store, open: &[&Session]) -> Res {
    let mut c = section_head(t("Open sessions"), open.len());
    c.push_str(&note(t(
        "No handoff yet. One that ends without recording it gets an automatic \
         handoff from this draft.",
    )));
    if open.is_empty() {
        c.push_str(&empty(t("No open session.")));
    }
    for s in open {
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

    /// The page of a session that ended without a handoff says so, in both
    /// languages, not that one is pending (#843).
    #[test]
    fn a_session_that_left_no_handoff_is_not_pending() {
        let mut s = store();
        let pending = s.handoffs(1).unwrap()[0].id;
        let quiet = s.start_session(Some("ext-quiet")).unwrap();
        s.end_session(None).unwrap();
        assert!(s.get_session(quiet).unwrap().unwrap().summary.is_none());

        let own = get(&s, &format!("/session/{quiet}")).body;
        assert!(
            own.contains("<span class=\"badge st-discarded\">no handoff</span>"),
            "{own}"
        );
        assert!(!own.contains(">pending</span>"), "{own}");
        assert!(!own.contains("card session pending"), "{own}");
        let pt = get(&s, &format!("/pt/session/{quiet}")).body;
        assert!(pt.contains(">sem handoff</span>"), "{pt}");

        // One that waits to be taken over still says pending.
        let own = get(&s, &format!("/session/{pending}")).body;
        assert!(own.contains(">pending</span>"), "{own}");
        assert!(own.contains("card session pending"), "{own}");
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

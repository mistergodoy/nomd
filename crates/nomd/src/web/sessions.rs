//! `/sessions`: every session that got context or wrote.

use std::fmt::Write as _;

use nomd_core::metrics::SessionStats;
use nomd_core::{Session, Store, render};

use super::Res;
use super::i18n::{t, tf};
use super::layout::layout;
use super::pieces::{automatic_badge, empty, esc, limit_field};
use super::query::Params;

/// How many sessions `/sessions` shows unless `limit` says otherwise.
const SESSIONS_LIMIT: usize = 50;

/// `/sessions`: every session that got context or wrote to the database,
/// newest first, with what became of what it was given (`nomd stats`).
pub(super) fn sessions(store: &Store, q: &Params) -> Res {
    let limit = q.positive("limit").unwrap_or(SESSIONS_LIMIT);
    let stats = store.session_stats(limit)?;
    let mut c = format!(
        "<form class=\"filters\" method=\"get\" action=\"/sessions\">{}<button>{}</button></form>",
        limit_field(limit),
        t("Apply")
    );
    if stats.is_empty() {
        c.push_str(&empty(t(
            "No session yet: they start with the hooks or the MCP server.",
        )));
        return Ok(layout(store, t("Sessions"), "sessions", "", &c));
    }
    c.push_str(&totals(&stats));
    c.push_str("<table class=\"sessions\"><thead><tr>");
    for (label, num) in [
        ("Session", true),
        ("Started", false),
        ("Ended", false),
        ("Branch", false),
        ("Handoff", false),
        ("Start tokens", true),
        ("Message tokens", true),
        ("Pulled tokens", true),
        ("Other tokens", true),
        ("Messages", true),
        ("Items", true),
        ("Hit", true),
        ("Read", true),
        ("Noise", true),
        ("Miss", true),
    ] {
        let class = if num { " class=\"num\"" } else { "" };
        let _ = write!(c, "<th{class}>{}</th>", t(label));
    }
    c.push_str("</tr></thead><tbody>");
    for st in &stats {
        c.push_str(&session_row(store, st)?);
    }
    c.push_str("</tbody></table>");
    let intro = t(
        "What each session was given and what became of it: hit (changed), read (pulled \
         with show), noise (never touched), miss (looked up without being given). \
         Tokens are estimated.",
    );
    Ok(layout(store, t("Sessions"), "sessions", intro, &c))
}

/// What the sessions shown were given, all together, and what became of it.
/// There is one at least.
fn totals(stats: &[SessionStats]) -> String {
    let sum = |f: fn(&SessionStats) -> i64| stats.iter().map(f).sum::<i64>();
    let sessions = stats.len() as i64;
    let given = sum(|s| s.injected);
    let pct = |x: i64| if given > 0 { x * 100 / given } else { 0 };
    let (hits, read, noise) = (sum(|s| s.hits), sum(|s| s.read), sum(|s| s.noise));
    format!(
        "<p class=\"count-line\">{}</p>",
        tf(
            "{} session(s): ~{} tokens of context per session; of {} items given, {} changed \
             ({}%), {} read ({}%), {} noise ({}%); {} looked up without being given.",
            &[
                &sessions,
                &(sum(|s| s.tokens()) / sessions),
                &given,
                &hits,
                &pct(hits),
                &read,
                &pct(read),
                &noise,
                &pct(noise),
                &sum(|s| s.misses)
            ]
        )
    )
}

fn session_row(store: &Store, st: &SessionStats) -> Res {
    let s = store.get_session(st.session_id)?;
    let ended = match s.as_ref().and_then(|s| s.ended_at.as_deref()) {
        Some(e) => esc(&render::time(e)),
        None => format!("<span class=\"badge st-open\">{}</span>", t("open")),
    };
    let handoff = s.as_ref().map_or_else(String::new, handoff_badge);
    let mut c = format!(
        "<tr><td class=\"num\"><a href=\"/session/{0}\">{0}</a></td><td class=\"when\">{1}</td>\
         <td class=\"when\">{ended}</td><td>{2}</td><td>{handoff}</td>",
        st.session_id,
        esc(&render::time(&st.started_at)),
        esc(st.branch.as_deref().unwrap_or(""))
    );
    for n in [
        st.start_tokens,
        st.prompt_tokens,
        st.pulled_tokens,
        st.other_tokens,
        st.prompts_with_context,
        st.injected,
        st.hits,
        st.read,
        st.noise,
        st.misses,
    ] {
        let _ = write!(c, "<td class=\"num\">{n}</td>");
    }
    c.push_str("</tr>");
    Ok(c)
}

/// The handoff of a session in one badge: by the agent, automatic, none.
fn handoff_badge(s: &Session) -> String {
    if s.summary.is_none() {
        return format!("<span class=\"muted\">{}</span>", t("none"));
    }
    automatic_badge(s)
        .unwrap_or_else(|| format!("<span class=\"badge st-done\">{}</span>", t("by the agent")))
}

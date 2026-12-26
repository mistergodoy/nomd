//! `/sessions`: every session that got context or wrote.

use std::fmt::Write as _;

use nomd_core::{Session, Store, render};

use super::Res;
use super::i18n::{t, tf};
use super::layout::{esc, layout};
use super::query::Params;

/// How many sessions `/sessions` shows unless `limit` says otherwise.
const SESSIONS_LIMIT: usize = 50;

/// `/sessions`: every session that got context or wrote to the database,
/// newest first, with what became of what it was given (`nomd stats`).
pub(super) fn sessions(store: &Store, q: &Params) -> Res {
    let limit = q
        .get("limit")
        .and_then(|l| l.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(SESSIONS_LIMIT);
    let stats = store.session_stats(limit)?;
    let mut c = format!(
        "<form class=\"filters\" method=\"get\" action=\"/sessions\">\
         <label>{}</label><button>{}</button></form>",
        tf(
            "Show {} sessions",
            &[&format!(
                "<input type=\"number\" name=\"limit\" min=\"1\" value=\"{limit}\">"
            )]
        ),
        t("Apply")
    );
    if stats.is_empty() {
        let _ = write!(
            c,
            "<p class=\"empty\">{}</p>",
            t("No session yet: they start with the hooks or the MCP server.")
        );
        return Ok(layout(store, t("Sessions"), "sessions", "", &c));
    }
    let n = stats.len() as i64;
    let tokens: i64 = stats.iter().map(|s| s.tokens()).sum();
    let given: i64 = stats.iter().map(|s| s.injected).sum();
    let sum = |f: fn(&nomd_core::metrics::SessionStats) -> i64| stats.iter().map(f).sum::<i64>();
    let pct = |x: i64| if given > 0 { x * 100 / given } else { 0 };
    let (hits, read, noise, misses) = (
        sum(|s| s.hits),
        sum(|s| s.read),
        sum(|s| s.noise),
        sum(|s| s.misses),
    );
    let _ = write!(
        c,
        "<p class=\"count-line\">{}</p>",
        tf(
            "{} session(s): ~{} tokens of context per session; of {} items given, {} changed \
             ({}%), {} read ({}%), {} noise ({}%); {} looked up without being given.",
            &[
                &n,
                &(tokens / n),
                &given,
                &hits,
                &pct(hits),
                &read,
                &pct(read),
                &noise,
                &pct(noise),
                &misses
            ]
        )
    );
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
        let s = store.get_session(st.session_id)?;
        let ended = match s.as_ref().and_then(|s| s.ended_at.as_deref()) {
            Some(e) => esc(&render::time(e)),
            None => format!("<span class=\"badge st-open\">{}</span>", t("open")),
        };
        let handoff = s.as_ref().map_or_else(String::new, handoff_badge);
        let _ = write!(
            c,
            "<tr><td class=\"num\"><a href=\"/session/{0}\">{0}</a></td><td class=\"when\">{1}</td>\
             <td class=\"when\">{ended}</td><td>{2}</td><td>{handoff}</td>\
             <td class=\"num\">{3}</td><td class=\"num\">{4}</td><td class=\"num\">{5}</td>\
             <td class=\"num\">{6}</td><td class=\"num\">{7}</td><td class=\"num\">{8}</td>\
             <td class=\"num\">{9}</td><td class=\"num\">{10}</td>\
             <td class=\"num\">{11}</td><td class=\"num\">{12}</td></tr>",
            st.session_id,
            esc(&render::time(&st.started_at)),
            esc(st.branch.as_deref().unwrap_or("")),
            st.start_tokens,
            st.prompt_tokens,
            st.pulled_tokens,
            st.other_tokens,
            st.prompts_with_context,
            st.injected,
            st.hits,
            st.read,
            st.noise,
            st.misses
        );
    }
    c.push_str("</tbody></table>");
    let intro = t(
        "What each session was given and what became of it: hit (changed), read (pulled \
         with show), noise (never touched), miss (looked up without being given). \
         Tokens are estimated.",
    );
    Ok(layout(store, t("Sessions"), "sessions", intro, &c))
}

/// The handoff of a session in one badge: by the agent, automatic, none.
fn handoff_badge(s: &Session) -> String {
    match (&s.summary, render::handoff_source(s)) {
        (None, _) => format!("<span class=\"muted\">{}</span>", t("none")),
        (Some(_), Some(src)) => format!(
            "<span class=\"badge st-auto\" title=\"{}\">{}</span>",
            esc(src),
            t("automatic")
        ),
        (Some(_), None) => format!("<span class=\"badge st-done\">{}</span>", t("by the agent")),
    }
}

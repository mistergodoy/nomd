//! `/session/N`: a session's handoff, its numbers and its log (`session_log`).

use std::fmt::Write as _;

use nomd_core::Store;
use nomd_core::metrics::SessionStats;

use super::handoff::{open_session_card, session_card};
use super::i18n::{t, tf};
use super::layout::layout;
use super::pieces::{fact, item_links};
use super::query::Params;
use super::session_log::log_section;
use super::{Res, no_page};

/// `/session/N`: the session's handoff (or its draft, if open), its numbers
/// and its log (#499, [`log_section`]).
pub(super) fn session(store: &Store, id: i64, q: &Params) -> Res {
    let (Some(s), Some(st)) = (store.get_session(id)?, store.session_stat(id)?) else {
        return Err(no_page());
    };
    let card = if s.ended_at.is_none() && s.summary.is_none() {
        open_session_card(store, &s)?
    } else {
        session_card(&s, store.handoffs_without_room()?.contains(&id))
    };
    let c = [card, numbers(&st), log_section(store, id, &st, q)?].concat();
    Ok(layout(store, &tf("Session {}", &[&id]), "sessions", "", &c))
}

/// The context it got, what became of the items in it, and which it went for
/// without having been given.
fn numbers(st: &SessionStats) -> String {
    let given = tf(
        "{}: {} hit, {} read, {} noise",
        &[&st.injected, &st.hits, &st.read, &st.noise],
    );
    let missed = if st.missed.is_empty() {
        t("none").to_owned()
    } else {
        item_links(&st.missed)
    };
    let mut c = format!(
        "<section><h2>{}</h2><dl class=\"facts\">{}{}{}</dl>",
        t("Numbers"),
        fact(t("Context"), &context_line(st)),
        fact(t("Items given"), &given),
        fact(t("Missed"), &missed)
    );
    if st.by_signal.keys().any(Option::is_some) {
        c.push_str(&signals_table(st));
    }
    c.push_str("</section>");
    c
}

/// The sum of the log's entries of context (#212), subagents' included.
fn context_line(st: &SessionStats) -> String {
    let mut line = tf(
        "~{} tokens: {} at start, {} over {} message(s), {} pulled by the agent, {} \
         from the Stop hook and compactions",
        &[
            &(st.tokens() + st.subagent_tokens),
            &st.start_tokens,
            &st.prompt_tokens,
            &st.prompts_with_context,
            &st.pulled_tokens,
            &st.other_tokens,
        ],
    );
    if st.subagent_tokens > 0 {
        line.push_str(&tf("; {} to subagents", &[&st.subagent_tokens]));
    }
    // What the judge was to filter went in unfiltered (#291).
    if st.prompts_judge_failed > 0 {
        line.push_str(&tf(
            "; the relevance judge failed on {} of the messages",
            &[&st.prompts_judge_failed],
        ));
    }
    line
}

/// What became of the items each signal brought.
fn signals_table(st: &SessionStats) -> String {
    let mut c = format!(
        "<table class=\"signals\"><thead><tr><th>{}</th><th class=\"num\">{}</th>\
         <th class=\"num\">{}</th><th class=\"num\">{}</th><th class=\"num\">{}</th>\
         </tr></thead><tbody>",
        t("Signal"),
        t("Items"),
        t("Hit"),
        t("Read"),
        t("Noise")
    );
    for (signal, o) in &st.by_signal {
        let _ = write!(
            c,
            "<tr><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
            signal.map_or(t("(not recorded)"), |s| s.as_str()),
            o.given,
            o.hits,
            o.read,
            o.noise
        );
    }
    c.push_str("</tbody></table>");
    c
}

#[cfg(test)]
mod tests;
